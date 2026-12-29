//! The game side of the RE2 script VM: the flag banks and script variables,
//! and the instructions that build the room's interaction areas.

use super::opcode::Op;
use super::vm::{Host, Step};
use crate::game::{Door, GameState, ROOM_ACTION_SLOTS, RoomAction, RoomActionKind};
use crate::state::{RoomId, Zone};

/// The flag banks `ck` and `set` index: every entry of `Flg_addr`
/// (`0x53B218`), 0 to 39. The original's banks overlap in memory (bank 9,
/// `fg_map`, is five words long and bank 35's second word is its first),
/// while each bank here is eight words of its own, so an index past a bank's
/// real size doesn't alias as the original's would. No script uses one.
pub const BANKS: usize = 40;
/// The banks a save from before the map's banks holds, 0 to 31; a save
/// keeps banks 32 to 39 after the rest of its fields.
const SAVE_BANKS: usize = 32;

/// RE2's script state, which has no RE1 counterpart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Re2State {
    /// `fg_room_enemy`'s low byte: what the room's dogs told each other.
    pub room_enemy: u8,
    /// `Em30_me_tate` (`0x68961C`): the shots the vines alone have taken.
    /// A template vine's init clears it, and nothing else does.
    pub vine_hits: u32,
    /// The flag banks; a bit is `0x80000000 >> (index & 31)` of word
    /// `(index >> 5) & 7`.
    pub banks: [[u32; 8]; BANKS],
    /// The script variables (`scd_variables`).
    pub vars: [u16; 256],
    /// The interaction areas' gates, by action slot.
    pub gates: [ActionGate; ROOM_ACTION_SLOTS],
    /// `door_locks`: the unlocked doors' bits.
    pub door_locks: [u32; 2],
    /// While an authored setup runs (a setup script, or a driver's `game`
    /// calls before its first tick): the flag bits it wrote and their
    /// values, which the room's rerun applies to the flags the boot found.
    pub authored_flags: Option<Box<AuthoredFlags>>,
    /// `Scr_quake`'s step (`0x98F263`), which only a quake moves on.
    pub quake: u8,
    /// The self-destruct clock's work.
    pub clock: crate::game::clock2::Clock,
    /// `sce_rnd`'s state.
    pub random: u32,
    /// `Xa_control`'s voice line.
    pub voice: VoiceLine,
    /// How long the oracle's recording held each voice line,
    /// in its order. With sound the original ends a line by DirectSound's
    /// clock, so its length in ticks follows the recording's pace.
    pub voice_ticks: std::collections::VecDeque<u32>,
    /// `xa_vol`'s level for the voice channel (`0x693E88`), 0 to 127.
    pub xa_volume: u8,
    /// The camera `cut_old` returns to.
    pub cut_old: u8,
    /// `scd_var_cut` as the tick began: the cut on screen, which
    /// `Swap_Cbuff` loaded at the previous frame's end. A cut `Cut_check`
    /// switched to this tick isn't on it yet.
    pub shown_cut: u8,
    /// `fg_status`'s `0x80`, which the aim routine (`pl_mv_05`) raises each
    /// frame and `Player_move` clears: while it is set at the frame's end,
    /// `Swap_Cbuff` loads no background, so a cut `Cut_check` switched to
    /// waits there and `scd_var_cut`, the cut on screen, stays.
    pub view_held: bool,
    /// `BYTE_0098f07b`, the pending `Bg_loadPC`: `Swap_Cbuff` loads the cut's
    /// view and background at the tick's end and skips two frames
    /// ([`crate::transition::PresentSkip`]). `cut_chg` (unless its bit 7 is
    /// set) and `cut_old` raise it even for the cut already on screen;
    /// `Swap_Cbuff` itself raises it for a zone's change.
    pub bg_load: bool,
    /// A `cut_chg` with bit 7 moved the cut this tick: `Cut_chg` sets
    /// `scd_var_cut` with the live cut and drops the pending load, so
    /// `Swap_Cbuff` sees no change to load.
    pub cut_no_load: bool,
    /// The cut on screen while a `cut_chg` with bit 7 has moved the live cut
    /// with no load: `Swap_Cbuff` loads nothing, so the old cut's picture,
    /// view and masks stay up (the models drawn through its view) until the
    /// next load. `None` while the live cut is the one on screen.
    pub view_cut: Option<usize>,
    /// `BYTE_0068984a`: the green light of the lab's emergency
    /// ([`Re2State::lab_lit`]) has been on a picture, and stays for the game.
    pub lab_light: bool,
    /// The cut on screen was loaded in one of the light's rooms before the
    /// light came on (`BYTE_00689848` at 0), so it stays as it was until the
    /// next load.
    pub unlit_view: bool,
    /// Interaction-area events waiting for the VM (`Sce_event`): task, event.
    pub pending_events: Vec<(u8, u8)>,
    /// `Sce_Damage` areas that fired and haven't acted yet: the box, the kind
    /// and the damage. `Sce_at`'s walk takes each as its area answers, and
    /// one a script fired before it starts.
    pub pending_damage: Vec<([i16; 4], u8, i16)>,
    /// Where `Sce_at`'s damage areas pushed the player to, for the engine's
    /// own player to take once the walk is over.
    pub damage_pushed: Option<[i32; 3]>,
    /// `fg_stop & 0x2000000` while `Sce_at` runs: the status screen's open and
    /// a door that waits for a fade stop the scheduler. Of the area handlers only
    /// `Sce_Event` tests it, so an event area starts nothing. `Sce_Door` acts
    /// through `Game_loop`'s mode switch, which on the open's ticks takes the
    /// status path instead ([`Self::stopped_door`]); every other kind acts as it
    /// would.
    pub areas_stopped: bool,
    /// `Sce_Door` (`0x4E9460`) opened a door in a stopped pass: it sets
    /// `Game` to 1, raises `fg_stop` and stores the area in
    /// `em_die_table[0x54]`, and nothing more. `Game_loop`'s case 1 goes to
    /// `Set_door` only while `fg_status` has no `0x8000`, which the status
    /// open has, so the door is dropped and case 1 instead sets the open's
    /// fade again once it is done: the open starts over.
    pub stopped_door: bool,
    /// `scd_var_cut`, the cut `Snd_se_3D` places every positional sound
    /// from: the tick's cut when it starts, the new room's entry cut at a
    /// load, and moved at once by a script's `cut_chg` or `cut_old`
    /// (`FUN_004e5020`). The player's cut check doesn't move it: `Swap_Cbuff`
    /// brings it up at the frame's end. `None` falls back to the tick's cut.
    pub var_cut: Option<u8>,
    /// A cut a setup chose (`set_room_camera`): it is `scd_var_cut` until a
    /// script pass has read it, as in a game that was playing on it, while
    /// the load's cut stays on screen until the first tick's `Swap_Cbuff`.
    pub authored_var_cut: Option<u8>,
    /// Camera-table edits waiting for the room (`cut_be_set`, `cut_replace`).
    pub pending_cuts: Vec<CutEdit>,
    /// The zone record `Cut_check` walks from (`0x988634`, which only
    /// `Cut_change` writes) while it isn't the first that reads the live
    /// cut: `Cut_replace` leaves it where it was when the live cut is its
    /// first camera, on a list that now reads the second.
    pub cut_list: Option<usize>,
    /// How many times `Cut_change` has run ([`GameState::set_camera_cut`]),
    /// so that a queued `cut_replace` knows whether one came after it.
    ///
    /// [`GameState::set_camera_cut`]: crate::game::GameState::set_camera_cut
    pub cut_changes: u32,
    /// Collision-record edits waiting for the room (`sca_id_set`).
    pub pending_sca: Vec<(u8, u16)>,
    /// Floor-zone switches waiting for the room (`flr_set`): the zone and
    /// whether it goes on.
    pub pending_flr: Vec<(u8, u8)>,
    /// The room's collision records as the scripts' pass began, which
    /// `Sce_85` looks through.
    pub sca: Vec<crate::state::ScaRect>,
    /// A door has just handed back, and `fg_stop` hasn't come down yet.
    pub door_settling: bool,
    /// A start's load has just ended: its last stopped pass, the push out of
    /// the bodies in play, hasn't run yet.
    pub start_settling: bool,
    /// The cut a start's last stopped pass left on screen, and whether that
    /// pass (an enemy's init) had a view pending, until the first live tick's
    /// `Swap_Cbuff`. The stopped passes loaded that view, so its
    /// [`STATUS_CUT_CHANGED`] is down again by the second live tick.
    pub start_view: Option<(usize, bool)>,
    /// The same tick, as the enemy slots see it.
    pub door_stop: bool,
    /// `fg_rbj_set` (bank 30) as this load's `rbj_reset` found it: the room
    /// animation banks `Replace_rdt` dropped before `Rbj_set` chooses.
    pub rbj_dropped: Option<u32>,
    /// The room bank's table and tones as the sound code reads them after
    /// this load's `rbj_reset`, whose `Replace_rdt` leaves their pointers off
    /// the sound sections ([`crate::se2::RoomSound`]); none in a room that
    /// ran none, or without the room's RDT.
    pub room_sound: Option<std::sync::Arc<crate::se2::RoomSound>>,
    /// A room has loaded since the last sounds played: its `Snd_room_load`
    /// (`0x4EC7D0`) released the room's and the enemies' buffers
    /// (`SsUnloadGroup(2)` and `(3)`), whatever room it was, so what still
    /// plays of them is to stop.
    pub release_room_sounds: bool,
    /// The tick after a door's settling tick, a start's load, the title's
    /// hand-over or a screen's close: `fg_stop` (`0xEF000000`) comes down
    /// only after `Pad_set` has masked the pad with it.
    pub door_key_stop: bool,
    /// A door's hand-back tick (`door_settling`) still has `fg_stop`'s
    /// `0xEF000000` up for `Om_move` (`0x08000000`), which it skips, and for
    /// `Sce_Event` (`0x02000000`), which starts nothing.
    pub objects_key_stop: bool,
    /// `BYTE_0098F07A` at 4 or 5: `WinMain` holds each frame twice as long as
    /// play's, and counts it so. Mr. X's end and the alligator's have it, and
    /// `Status` and the doors, which write the rate as they start and end,
    /// put it down.
    pub slow_frames: bool,
    /// The scripts opened a door this tick (`aot_on` on a door's area). The
    /// original's scripts run after `Player_move` and its cut check, and
    /// `Sce_Door` stops both from the next tick; the port runs the scripts
    /// first, so the player, the cut and the characters sit this tick out.
    pub script_door: bool,
    /// The bits of `fg_stop` that something has lowered since the last door
    /// opened, which only means anything while `script_door` is up:
    /// `Sce_Door` raises the top eight there and then, and a task that runs
    /// later in the same pass may take some down again.
    pub door_stops_lowered: u32,
    /// A door's load is under way: the speed the last room left, which the
    /// load's `Pl_init` keeps.
    pub door_spd: Option<[i16; 3]>,
    /// A door's load is under way: the `nFloor` its data gives the player
    /// (`Set_door`'s `+0xB`).
    pub door_floor: Option<u8>,
    /// `St_exit`'s stash (`0x692D64`, marked by `0x692D63`) of the equipped
    /// item and its slot, which a used Valve Handle (0x32) or item 0x43 or
    /// 0x4B puts down until the status screen's next start.
    pub equip_stash: Option<(Option<u8>, Option<usize>)>,
    /// `0x692FAC`: `scd_var_cut` as the last status task's start found it
    /// (`Status`, `0x501CCC`), which picks room 60E's floor
    /// ([`crate::game::status2::map::floor_of`]). No save keeps it, and
    /// neither a new game nor a load writes it: a game goes on with
    /// the process's last ([`crate::ui::ScreenStatics::re2_status_cut`]).
    pub status_cut: u8,
    /// What each task's `work_set` selected.
    pub work: [Work; TASK_SLOTS],
    /// Each task's `Speed_set`s: speeds of position and rotation, then what
    /// `Add_aspeed` adds to them. `Work_set` clears them.
    pub speeds: [[i16; 12]; TASK_SLOTS],
    /// A scripted move of the player, applied at the next tick.
    pub pending_player: PendingPlayer,
    /// `Key`, the pad as the scripts read it.
    pub key: u16,
    /// `Key_trg`, the keys that rose this tick.
    pub key_trg: u16,
    /// A stop was masking `key` last tick.
    pub key_was_stopped: bool,
    /// This frame's [`Self::set_key`] has run: the room tick's, or the one
    /// the session runs for a frame the status screen, the map, the box or
    /// another screen owns (`Psx_main` runs `Pad_set` on every frame).
    pub key_read: bool,
    /// Characters in the enemy slots.
    pub characters: Characters,
    /// Each character slot's parts' world matrices (`Joint_trans2`'s, at
    /// `pSin_parts_ptr + 0x48` a part), composed for the frame before
    /// `Om_trans`: what an object hung on a character's joint composes on.
    /// Empty for a slot with no character in play.
    pub character_joints: Vec<Vec<crate::anim::Mat4x3>>,
    /// Room flags of `plc_dest`s on works that aren't modelled, not yet raised.
    pub unmodelled_arrivals: Vec<u8>,
    /// A room's load is running its init scripts.
    pub room_loading: bool,
    /// The player's `PLAYER_WORK`.
    pub player: crate::player2::Work,
    /// The player's `Sca_old_x` and `Sca_old_z` as the scripts' pass finds
    /// them.
    pub player_sca_old: [i32; 2],
    /// The room's running scripts.
    pub vm: Option<Box<super::vm::Vm>>,
    /// Scenario B (`FG_STATUS_SCENARIO`).
    pub scenario_b: bool,
    /// `Item_work`'s eleventh slot (`0x98ED5C`): the lighter or the lockpick,
    /// `[id, count]`, which the eight slots and their count don't see.
    pub personal_item: [u8; 2],
    /// `Item_boxwork` (`0x98ED60`): the item box's 64 slots, `[id, count,
    /// mark]`, the mark 3 for a two-slot weapon.
    pub item_box: [[u8; 3]; crate::game::itembox2::BOX_SLOTS],
    /// `File_tag_bk` (`0x98EE60`): the files held, three binders of eight
    /// (byte `binder * 8 + slot`), [`NO_FILE`] for none.
    pub files: [u8; FILE_SLOTS],
    /// The title's `hard_mode` and `censorship_off` as the new game's setup
    /// keeps them in the saved work (`0x98EF2C`, `0x98EF2D`, `FUN_004b73c0`);
    /// a load puts them back (`Title_game_init`).
    pub hard_mode: bool,
    pub censorship_off: bool,
    /// The room music table (`bgm_tbl`).
    pub bgm: crate::bgm2::BgmTable,
    /// The main music playing.
    pub main_music: Option<u8>,
    /// The music and ambience's channels.
    pub music: crate::bgm2::Music,
    /// A held door's `Set_room` already ran `Snd_bgm_set` for the room it loads.
    pub music_set: bool,
    /// `Esp_`: the effect sprites.
    pub effects: crate::esp2::Effects,
    /// The view of the cut on screen (`set_shown_view`), as the engine
    /// leaves it for the bodies' draw.
    pub shown_view: Option<crate::state::Zone>,
    /// The room's mirror and the camera it is seen from
    /// ([`Self::set_shown_view`]), while it shows anything.
    pub(crate) shown_mirror: Option<(Mirror, [i32; 3])>,
    /// `se_on`'s sounds, not yet played.
    pub sounds: Vec<SoundRequest>,
    /// The effects' sounds, not yet played: `Esp_`'s run after
    /// `Player_move`, so they follow the player's footsteps and weapon.
    pub effect_sounds: Vec<SoundRequest>,
    /// `sce_scr_move`: how far the background has scrolled down.
    pub scroll: i16,
    /// How many cells of the room's water are drawn in finer pieces.
    pub water_div: WaterDiv,
    /// The room's `Cc_work`s (`0x980B00`), in the order `Obj_model_set` made
    /// them.
    pub colour_changes: Vec<crate::col_chg2::ColourChange>,
    /// How many palettes each object's texture was given for them at the
    /// load ([`crate::col_chg2::make_palettes`]).
    pub colour_palettes: Vec<u8>,
    /// `Can_draw` (`0x68058D`), `sce_line_main`'s line of the screen: while
    /// it isn't 0 the tick leaves the objects' pass and the message's to the
    /// frame's draw, which a skipped frame doesn't reach.
    pub can_draw: u8,
    /// The line the frame on screen was torn at (`DrawMonitorEffect`), 0 for
    /// none.
    pub torn_line: u8,
    /// `mirror_set`'s plane (`0x989E75` to `0x989E7B`), which the mirrored
    /// drawing reads while `fg_status`'s 0x10000 is up. Nothing clears it: the
    /// next `mirror_set` writes over it.
    pub mirror: Mirror,
    /// `Rnd`, for what's ported to its stream. A save doesn't hold it: the
    /// room's load seeds it.
    pub rnd: crate::zombie2::Rnd,
    /// What `kara_rootck2`'s frame holds before it runs, which a search
    /// that finds no route takes `Dest` from. It is what the session's
    /// drawing left on the stack, so a run hands over its reference's
    /// (`set_re2_root_stack`), and a save doesn't hold it.
    pub root_stack: crate::zombie2::RootStack,
    /// `DWORD_006894f8`: the `Work_no` of the licker whose tongue is out.
    /// `Em_24`'s own is `DWORD_00689538`, but no room has both kinds.
    pub tongue_owner: u8,
    /// How far the tongue's shapes are blended in in the data of the lickers'
    /// two models, `Em_22`'s and `Em_24`'s, which a room loads afresh. (In the
    /// original each `Emd_load` is its own copy, and `Sce_em_set` loads again
    /// when the enemy set just before had another id. No room sets both ids,
    /// and only 204's scripts set a licker after another enemy: a copy for
    /// each id is enough so far.)
    pub tongue_weights: [crate::zombie2::licker::TongueWeights; 2],
    /// `BYTE_00689610`: `Em_2D`'s wait before the next wake groan.
    pub em2d_groan: u8,
    /// The cockroaches' swarm (`Em_29`): `DWORD_00689590`, the ticks with
    /// more than two on the player, `0x689594`, how many are on the player,
    /// `0x689598`, the attach points taken, and `0x68959C`, the player was
    /// killed. Every roach's init zeroes them; a room's load doesn't.
    pub swarm: [u32; 4],
    /// `DWORD_009888d8`'s low byte: the draw buffer, which `Swap_Cbuff` flips
    /// once a frame ([`Self::swap_draw_buffer`]).
    pub draw_buffer: u8,
    /// This frame's [`Self::swap_draw_buffer`] has run: the room tick's. The
    /// session clears it before a frame and runs the flip itself for a frame
    /// of `Psx_main`'s that ran no room tick.
    pub buffer_swapped: bool,
    /// This frame's `Snd_se_call` has run ([`crate::bgm::apply_live`]), as
    /// [`Self::buffer_swapped`].
    pub music_stepped: bool,
    /// Its `Cd_system_control`, as [`Self::music_stepped`].
    pub voice_stepped: bool,
    /// How many of play's 30ths of a second have passed since the last frame,
    /// for what plays by the clock (a voice's line, a track): 1, 2 after a
    /// slowed frame ([`Self::slow_frames`]), and 0 on the first of the two
    /// that a screen at 60 a second takes for one. Always 1 without sound.
    pub clock_steps: u8,
    /// The session has sound, a cutscene skip's too, whose mixer is parked.
    pub sound: bool,
    /// The frame is one of play's with sound: its rate says how long it is.
    pub play_clock: bool,
    /// `BYTE_00989eeb`: the room's enemies so far.
    pub enemies: u8,
    /// `Se_tmp0`: the sound types of the room's enemies, as `sce_em_set` saw them.
    pub sound_types: [u8; 2],
    /// `BYTE_0098e543`: the enemy sound bank `Sce_se_set` chose for the room.
    pub enemy_bank: Option<u8>,
    /// The room's load has yet to finish: its last pass runs `Esp_move`.
    pub load_pass: bool,
    /// `Sce_espr_on`s whose `Get_matrix` is someone's, for the characters' models
    /// to answer. The player's own `M` (selector 1) comes with the position and
    /// facing it had at the opcode: its translation is `Pos` itself, which the
    /// pass's `pos_set` and `add_speed` write at once, and its rotation is the
    /// last `Joint_trans2`'s (the facing on the surface it stands on), which a
    /// `dir_set` doesn't reach until the draw.
    ///
    /// A call on the world's matrix (`None`) or an object's that the pass
    /// makes after one of those waits behind it, the object's `Work_m` as
    /// the opcode found it beside it: the pool gives out its slots in the
    /// order of the calls. A kill later in the pass that takes a waiting
    /// call notes how many were waiting then (the last field): the call is
    /// still made, and killed before the call that came after the kill.
    pub(crate) pending_esprs: Vec<PendingEspr>,
    /// `Sce_fade_set`s and `Sce_fade_adjust`s to fade 0, the session's own,
    /// for the end of the tick.
    pub screen_fades: Vec<FadeWrite>,
    /// Fades 1 to 3, over fade 0, and what each drew this tick.
    pub fades: [crate::transition::Fade; 3],
    pub fades_drawn: [Option<crate::transition::Overlay>; 3],
    /// The films play: the original's `MovieEnable == 0`. The oracle runs with
    /// the films off (`MovieEnable = 0` in `config.ini`), so a trace does too.
    pub films: bool,
    /// The film `movie_on` asked for, for the engine to play (`Movie_r0 == 1`).
    pub film: Option<u8>,
    /// `Movie_set`'s last write this tick: the frames `WinMain` holds.
    pub movie_set: Option<u8>,
    /// `movie_on`'s `SsClose`: every sound stops. It holds how many of
    /// [`Self::sounds`] were asked for before it, which it stops too.
    pub sound_close: Option<usize>,
    /// `SsInit2`: the sound comes back, and the music that `SsClose` stopped
    /// starts again from its start.
    pub sound_init: bool,
    /// `Spl_pos_ck_timer` (`0x53cdef`): `Sherry_move`'s count to its enemy
    /// check. A static of the original that nothing resets, not a room, a new
    /// game nor a load: only a fresh process starts it at 0x0F.
    pub spl_pos_ck_timer: u8,
    /// The nearest-enemy cache's distances (`0x692fc8`): `Spl_enemy_ck`
    /// rewrites them only in a room with enemies, so a room without any keeps
    /// the last room's, or a fresh process's 0. Another static.
    pub nearest_dist: [u16; 3],
    /// The slots of the enemies `Spl_enemy_ck` last listed (`0x692fe0` to
    /// `0x692fe8`), nearest first: the `spe` field's.
    pub nearest_slots: [Option<usize>; 3],
    /// `saved_splayer_health` (`0x98ee7c`): the partner's life, 200 at a new
    /// game.
    pub partner_life: i16,
    /// `BYTE_0098ee7b`'s bit 0: the partner is poisoned.
    pub partner_poisoned: bool,
    /// `pPl.Id` (`0x989EF8`): the character the player is, Leon 0, Claire 1,
    /// Ada 0xE, Sherry 0xF. [`crate::state::RoomId::player_flag`] stays the
    /// scenario's, which picks the RDT and the room's sound folder.
    pub pl_id: u8,
    /// The player wears the shirt Leon is shot in
    /// ([`crate::game::pl_change2::dress`]).
    pub bloodied: bool,
    /// What `St_chenge_pl` and `Set_room` keep of the scenario's character
    /// while Ada or Sherry plays ([`crate::game::pl_change2`]).
    pub pl_stash: PlStash,
    /// Extreme Battle's three stage times, in the clock's seconds
    /// (`0x98EF20`..): stage F's, the next stages' and the last's, which
    /// `Ex_trans_mv00` keeps as each ends.
    pub ex_times: [u32; 3],
    /// What the last of its own doors left for the next.
    pub ex_door_words: crate::game::ex_door2::Words,
    /// `inventory_size` (`0x98E9A4`): the inventory's slots.
    pub inventory_size: u8,
    /// The extras word (`0x98E9C4`), a flag word read as the banks are
    /// ([`Self::infinite`]): a weapon whose bit is up never runs out
    /// (`Tama_ck_i`, `Tama_decrease_i`) and its count shows the infinity
    /// sign. The status screen's Konami code sets it
    /// ([`Self::step_konami_code`]); `Save_push` keeps it. Every game starts
    /// with the gatling gun's bit up (`Stage_init_item`), and ARRANGE MODE's
    /// with the lowest too (`0x5018B0`).
    pub extras: u32,
    /// `St_code_pos` (`0x689EAC`): how much of the Konami code the status
    /// screen has seen. `Stage_init_item` clears it.
    pub konami_pos: u8,
    /// `BYTE_00691F40`: the code's last entry was its first, so the next one
    /// puts the extras word back.
    pub konami_on: bool,
    /// The save place (`0x98E9A7`), which `Sce_Save` copies from its area
    /// and the save block keeps. Like the original's global it stays
    /// across rooms.
    pub save_place: u8,
    /// The save count's high byte: `0x98E9BC`'s low word is the count, of
    /// which the state byte [`crate::game::STATE_BYTE_SAVES`] is the low byte.
    pub saves_high: u8,
    /// The handgun's first frame (`0x53A30B`) as the process's loads of it
    /// have left it: the session's screen statics', put here each tick.
    pub handgun: crate::player2::HandgunFrame,
    /// The zombies killed (`0x98E9B8`): `Em10_Die` counts each body once.
    pub kills: u16,
    /// The first aid sprays used (`0x98E9BA`, `St_com_use_equip`): the
    /// results take 15 off a score for each.
    pub sprays: u16,
    /// The clears before this game (`0x98EE7A`), which the next scenario's
    /// game takes from the cleared one's (`FUN_004b73c0`).
    pub clears: u8,
    /// `nExtremeLv` (`0x98E9AE`): the next scenario's game takes the
    /// cleared one's save count into it (`FUN_004b73c0`).
    pub extreme_level: u16,
    /// `Bgm_vol` and `Sfx_vol` as the save work holds them (`0x98E9A9` and
    /// `0x98E9A8`), music first, in percent: the run's volumes, which a new
    /// game copies in (`FUN_004b73c0`) and `Save_push` again on each save,
    /// and which `Load_pop` gives back. The save keeps them in its block
    /// ([`crate::save::SaveFile::volumes`]), not in this state's bytes.
    /// `None` when the game wasn't given them, and from a save from before
    /// them, whose load leaves the run's volumes as they are.
    pub volumes: Option<[u8; 2]>,
    /// What the scripts' `se_vol` has made of the effects volume
    /// ([`SeVol`]).
    pub se_vol: SeVol,
    /// The run's speaker mode is MONO (`SpeakerConfig` 1): `Snd_se_3D`
    /// hears a sound by its whole distance, with no pan, and `SsCreateBuffer`
    /// makes a buffer of one channel. [`Self::set_mono`] sets it.
    pub mono: bool,
}

/// `St_chenge_pl`'s and `Set_room`'s stash of the scenario's character: the
/// slots at `0x9888DC`, `DWORD_009888d8`'s bytes 2 and 3, and the save
/// block's life and poison words (`0x98E9B6`, `0x98E9AB`, `0x98E9AC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlStash {
    /// `Item_work`'s eleven entries, `[id, count, mark]`.
    pub slots: [[u8; 3]; 11],
    /// The equipped slot (`St+8`'s low byte), 0x80 for none.
    pub equip_slot: u8,
    /// `inventory_size`.
    pub size: u8,
    /// `WORD_0098e9b6`: the stashed life, which `Save_push` also writes.
    pub life: i16,
    /// `BYTE_0098e9ab`: `poison_timer`.
    pub poison_timer: u8,
    /// `WORD_0098e9ac`: `poison_status`.
    pub poison_status: u16,
}

impl Default for PlStash {
    /// `Title_game_init`'s new game: the life word at 200.
    fn default() -> Self {
        Self {
            slots: [[0; 3]; 11],
            equip_slot: 0,
            size: 0,
            life: 200,
            poison_timer: 0,
            poison_status: 0,
        }
    }
}

/// What a script did to a fade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FadeWrite {
    Set { kind: u8, mask: u8, add: i16 },
    Adjust(i16),
}

impl FadeWrite {
    pub fn apply(self, fade: &mut crate::transition::Fade) {
        match self {
            Self::Set { kind, mask, add } => fade.set_scripted(kind, mask, add),
            Self::Adjust(state) => fade.set_state(state),
        }
    }
}

/// [`Re2State::se_vol_level`] with `effects` as `Sfx_vol`.
pub fn scaled_level(volume: u16, effects: u8) -> u8 {
    (u32::from(volume) * u32::from(effects) / 100).min(0x7f) as u8
}

/// One sound `se_on` asked for, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundRequest {
    pub id: crate::se2::SoundId,
    pub pos: [i32; 3],
    /// The cut `Snd_se_3D` placed it from (`scd_var_cut`), for a script's
    /// `se_on`, which a later `cut_chg` or `cut_old` in the same pass
    /// mustn't move. `None` is placed from the live cut when the tick's
    /// sounds play ([`Re2State::placement_cut`]): every other sound starts
    /// after the scripts, as in `Game_loop`.
    pub cut: Option<u8>,
    /// Played by `Snd_se_enem` rather than `Snd_se_on`, which leaves out
    /// `Snd_se_on`'s per-room levels ([`crate::se2::positional_volume`]).
    pub enemy: bool,
    /// What a script's `se_on` found in the room bank after an `rbj_reset`,
    /// before the script's next instruction ([`GameState::read_room_tone`]).
    /// Every other sound reads it as it plays.
    pub tone: Option<crate::se2::RoomTone>,
    /// `Sfx_vol` as a script's `se_on` found it, which a `se_vol` later in
    /// the same pass doesn't change ([`Re2State::sfx_vol`]).
    pub effects: Option<u8>,
}

impl SoundRequest {
    pub fn new(id: crate::se2::SoundId, pos: [i32; 3]) -> Self {
        Self {
            id,
            pos,
            cut: None,
            enemy: false,
            tone: None,
            effects: None,
        }
    }

    /// An enemy's sound, as `Snd_se_enem` plays it.
    pub fn enemy(id: crate::se2::SoundId, pos: [i32; 3]) -> Self {
        Self {
            enemy: true,
            ..Self::new(id, pos)
        }
    }
}

/// `pos_set` and `dir_set` on the player.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PendingPlayer {
    pub pos: Option<[i32; 3]>,
    pub angle: Option<u16>,
    /// A warp, which also moves `Old_x` and `Old_z`. A script's `pos_set`
    /// leaves them, so the next push starts from the last tick.
    pub warp: Option<[i32; 3]>,
    /// `Sca_old_x` and `Sca_old_z` (`member_set` 0x27 and 0x28): where the
    /// next `Sca_ck_em` takes the player to have come from.
    pub sca_old: [Option<i16>; 2],
}

/// An edit of the room's camera switch zones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutEdit {
    /// `obj_model_set`'s attribute 2, or a water object: the object's model
    /// blends, mixing with the background by `mix`.
    BlendObject {
        slot: u8,
        mix: crate::model::PacketMix,
    },
    /// `cut_be_set`: entry `index` of camera `cut`'s zones gets gate `value`.
    SetGate { cut: u8, index: u8, value: u8 },
    /// `cut_replace`: swap two camera ids across every zone's `cam_from` and
    /// `cam_to`. `changes` is [`Re2State::cut_changes`] as the opcode ran:
    /// its last step looks at the record `Cut_check` walks from, which a
    /// `Cut_change` later in the same pass points anew.
    Replace { a: u8, b: u8, changes: u32 },
    /// `Sce_Hikidashi`'s open: the corners of camera `cut`'s view quad
    /// (the first zone `Ccut_searc` finds for it), which the original writes
    /// through `Cut_change`'s pointer (`0x988634`).
    ViewQuad { cut: u8, corners: [[i16; 2]; 4] },
    /// `light_*_set`: light `index` of camera `cut`'s record.
    Light {
        cut: u8,
        index: u8,
        change: LightChange,
    },
}

/// What `light_pos_set`, `light_kido_set` and `light_color_set` write, and the
/// kind the Super Tyrant's `FUN_00481f30` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightChange {
    Pos {
        axis: u8,
        value: i16,
    },
    Radius(u16),
    Color([u8; 3]),
    /// Kind 0, a light with a place.
    Point,
}

/// A `work_set` target: the player, or a character in an enemy slot.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    #[default]
    Player,
    Character(u8),
    /// `pOm`'s slot.
    Object(u8),
    Other,
}

/// What `kage_set` asks of a body's `KAGE_WORK`. A script makes a corpse's pool
/// of blood with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kage {
    pub color: u32,
    pub half: (i32, i32),
    /// `Off_x` and `Off_z`, which `MulKage` turns with the body.
    pub off: (i32, i32),
}

/// `_Spl`'s character: a body and a `PLAYER_WORK`, driven by the room's scripts.
#[derive(Debug, Clone)]
pub struct Character {
    /// `Id`, which chooses what runs it. A script can change it (`member_set`).
    pub id: u8,
    /// The id the room loaded its model and animations for, which a change of
    /// `Id` keeps: Marvin turns into a zombie in his own body.
    pub model: u8,
    /// `sce_em_set`'s floor, model type and dead flag, which a zombie it
    /// becomes starts with.
    pub em_set: (u8, u8, u8),
    /// The meshes and textures its parts draw, where they change.
    pub arms: Arms,
    /// `Be_flg`, whose first bit is whether it's in play.
    pub be_flg: u32,
    pub work: crate::player2::Work,
    pub body: crate::player::PlayerState,
    /// `Type`, whose `0x400` gives it to `Spl_Auto` rather than the scripts.
    /// For the partner it is the live `Type`, whose low nibble `Sherry_move`
    /// writes; `work.kind` holds only what stops it being moved.
    pub kind: u16,
    /// `sce_em_set`'s last two words: `Em_init_move`'s second `_Spl`.
    pub start: (u16, u16),
    /// `+0x1fa`: its sound type, which chooses the room's enemy bank.
    pub sound_type: u8,
    /// The room's load places it, rather than a script during play.
    pub with_room: bool,
    /// `+0x1F0`: how far it was from the player when it last ran.
    pub distance: u32,
    /// `+0xB` (member 9): the area `Sce_at_check`'s enemy pass last found it
    /// in, [`NO_AREA`] once the scripts' pass after it has ended.
    pub area: u8,
    /// `pSub1_kan_t_ptr` once a zombie has hold of it: that zombie's own.
    pub held_bank: Option<std::sync::Arc<crate::game::PlayerDamageBank>>,
    /// What it needs if `Em_Zombie` runs it.
    pub zombie: Option<crate::zombie2::Zombie>,
    /// `splayer_work`'s own words, for `Spl_Root_ck_sys` and `Spl_Auto`:
    /// placed with any character in that slot.
    pub partner: Option<Box<crate::partner2::Partner>>,
    /// The last `kage_set`, in place of `Em_init`'s shadow.
    pub kage: Option<Kage>,
    /// `L_spl` (`+0x1F4`): how far it was from the partner when
    /// `Spl_enemy_ck` last measured it, with its place on her list in the top
    /// two bits. `Sce_em_set` starts it at 0.
    pub l_spl: u32,
    /// `Dir_spl` (`+0x1F8`): the way from it to the partner when she last
    /// listed it.
    pub dir_spl: u16,
}

impl Character {
    /// Where the head is for who looks at it: part `Neck_no`'s `Workm`, as a
    /// shot and a partner's list have it. `Player_move` runs after the enemies
    /// and before the draw (`Game_loop`, `0x4BF810`), so its `Pl_neck` and
    /// `Rot_neck` find it where the last draw left it, not where the body's
    /// run has put it since. A script character's is
    /// [`crate::player2::Neck::workm`].
    pub(crate) fn neck_place(&self) -> Option<[i32; 3]> {
        match &self.zombie {
            Some(zombie) => zombie.shot_part(zombie.neck_no(self.id, self.work.kind)),
            None => self.work.neck.drawn(),
        }
    }
}

/// Which meshes and textures a character's parts draw, where its init and its
/// call by `Id` in `_Spl` change them: Marvin's arms with the fade between his
/// two sets, the hand that holds a gun, and the parts with blood on them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Arms {
    /// The joints draw the spare meshes: Marvin's arms as a zombie's, or
    /// another's right hand with a gun in it.
    pub swapped: bool,
    /// Ticks of `Spl_chenge00`'s fade so far: the first part's `Poly_rgb`
    /// climbs to `0x40` and back.
    pub fade: u8,
    /// The fade has run (`Timer0` is 2), and doesn't run again.
    pub faded: bool,
    /// A bit for each mesh that `Texture_Move` put on the texture's page 2,
    /// where the character is wounded.
    pub wounded: u32,
}

/// `xa_vol`'s default, which the room load and a new game set.
pub const XA_VOLUME: u8 = 120;

/// `Snd_xa_vol` (`0x434AB0`, channel 7): DirectSound's millibels for an
/// `xa_vol` level. The voice channel takes the level as it is, without the
/// master volume the other channels are scaled by.
pub fn xa_millibels(level: u8) -> i32 {
    let level = i32::from(level);
    let millibels = if level < 0x20 {
        level * 259 - 10_000
    } else {
        (level * 9 - 0x477) * 2
    };
    millibels.clamp(-10_000, 0)
}

/// `xa_on`'s line, which `wsleep` waits out. A save doesn't hold it, so a line
/// doesn't outlast the load.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceLine {
    /// The pack entry `xa_on` asked for, until the engine has its length.
    pub request: Option<String>,
    /// Ticks of `Xa_control` left: its two steps either side of the count.
    pub ticks: u32,
    /// `ticks` is a recording's own count, of frames at any rate, and not the
    /// line's length by the clock ([`Re2State::clock_steps`]).
    pub frames: bool,
    /// The bit came down on this tick. `Xa_control` runs after the tasks, so
    /// `Die` sees it up until the next.
    pub ended: bool,
}

impl VoiceLine {
    /// `Xa_control`'s steps from the frame that finds the line's buffer
    /// stopped: that one, and the next, which takes the bit down.
    const LAST_STEPS: u32 = 2;

    /// The line's buffer plays on for `steps` with no `Xa_control` to find it
    /// over.
    pub fn play_on(&mut self, steps: u32) {
        if self.ticks > Self::LAST_STEPS {
            self.ticks = self.ticks.saturating_sub(steps).max(Self::LAST_STEPS);
        }
    }

    /// `SsStopAll` has stopped the line's buffer: the next `Xa_control` finds
    /// it over. A recording's own count has the stop in it.
    pub fn stop_buffer(&mut self) {
        if !self.frames {
            self.ticks = self.ticks.min(Self::LAST_STEPS);
        }
    }
}

/// The enemy slots' characters. A save doesn't hold them: the room's scripts
/// make them again.
#[derive(Debug, Clone, Default)]
pub struct Characters(pub Vec<Option<Box<Character>>>);

impl PartialEq for Characters {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Characters {}

/// `File_tag_bk`'s 24 bytes: three binders of eight files.
pub const FILE_SLOTS: usize = 24;
/// A slot of `File_tag_bk` holding no file.
pub const NO_FILE: u8 = 0xFF;

/// `Random_base` (`0x695E58`) as `scd_init` sets it.
const RANDOM_START: u32 = 0x1382_01C3;

/// The save count's high byte in [`Re2State::to_save_bytes`]'s `bytes`, 0
/// in a save from before it.
pub fn saves_high_in(bytes: &[u8]) -> u8 {
    bytes.get(SAVE_LEN_NO_SAVES_HIGH).copied().unwrap_or(0)
}

/// Whether the game [`Re2State::to_save_bytes`]'s `bytes` hold is on EASY,
/// as `Card_access` keeps it for a card's row (`fg_status`'s `0x4000000`).
pub fn easy_in(bytes: &[u8]) -> bool {
    let mut state = Re2State::default();
    state.load_save_bytes(bytes).is_some() && state.easy()
}

/// The save place and `fg_status` of the game [`Re2State::to_save_bytes`]'s
/// `bytes` load, which the title's prologue chooses its sequence by
/// (`Prologue_load`); `None` for bytes a load rejects, and for a save from
/// before the save place.
pub fn start_in(bytes: &[u8]) -> Option<(u8, u32)> {
    bytes.get(SAVE_LEN_NO_PLACE)?;
    let mut state = Re2State::default();
    state.load_save_bytes(bytes)?;
    Some((state.save_place, state.banks[usize::from(STATUS_BANK)][0]))
}

/// The player's id and the level of the Extreme Battle game
/// [`Re2State::to_save_bytes`]'s `bytes` load; `None` for any other game's.
pub fn extreme_in(bytes: &[u8]) -> Option<(u8, u16)> {
    let mut state = Re2State::default();
    state.load_save_bytes(bytes)?;
    state
        .flag(0, FG_SYSTEM_EXTREME)
        .then_some((state.pl_id, state.vars[VAR_EX_LEVEL]))
}

/// The 1-based stage of the room the last door left ([`VAR_LAST_RDT`]), from
/// the bytes of [`Re2State::to_save_bytes`]; 0 where no door has been used
/// since the game started or was loaded.
pub fn last_stage_in(bytes: &[u8]) -> Option<u8> {
    let mut state = Re2State::default();
    state.load_save_bytes(bytes)?;
    Some((state.vars[VAR_LAST_RDT] >> 8) as u8)
}

/// The bytes of [`Re2State::to_save_bytes`].
const SAVE_LEN: usize = SAVE_LEN_NO_POISON + 2;
/// A save from before the player's poison.
const SAVE_LEN_NO_POISON: usize = SAVE_LEN_NO_SPRAYS + 2;
/// A save from before the sprays' count.
const SAVE_LEN_NO_SPRAYS: usize = SAVE_LEN_NO_EX_TIMES + 12;
/// A save from before Extreme Battle's stage times.
const SAVE_LEN_NO_EX_TIMES: usize = SAVE_LEN_NO_COUNTS + 5;
/// A save from before the kills, the clears and `nExtremeLv`.
const SAVE_LEN_NO_COUNTS: usize = SAVE_LEN_NO_EXTRAS + 4;
/// A save from before the extras word.
const SAVE_LEN_NO_EXTRAS: usize = SAVE_LEN_NO_SAVES_HIGH + 1;
/// A save from before the save count's high byte.
const SAVE_LEN_NO_SAVES_HIGH: usize = SAVE_LEN_NO_PLACE + 1;
/// A save from before the save place.
const SAVE_LEN_NO_PLACE: usize = SAVE_LEN_NO_PLAYER + 2;
/// A save from before the player's id and slot count.
const SAVE_LEN_NO_PLAYER: usize = SAVE_LEN_NO_PARTNER + 3;
/// A save from before the partner's life and poison.
const SAVE_LEN_NO_PARTNER: usize = SAVE_LEN_NO_FILES + FILE_SLOTS;
/// A save from before the files held.
const SAVE_LEN_NO_FILES: usize = SAVE_LEN_NO_MAP + (BANKS - SAVE_BANKS) * 8 * 4;
/// A save from before banks 32 to 39 (the map's, `fg_map_c`, `fg_map_i`,
/// `fg_item_2` and the floors').
const SAVE_LEN_NO_MAP: usize = SAVE_LEN_NO_CHOICE + 2;
/// A save from before the new-game choice's two bytes.
const SAVE_LEN_NO_CHOICE: usize = SAVE_LEN_NO_BOX + crate::game::itembox2::BOX_SLOTS * 3;
/// A save from before the item box's slots.
const SAVE_LEN_NO_BOX: usize = (SAVE_BANKS * 8 + 2) * 4 + 512 + crate::bgm2::ROOMS * 2 + 7;
/// A save from before the personal item's two bytes.
const SAVE_LEN_NO_PERSONAL: usize = SAVE_LEN_NO_BOX - 2;

/// `fg_system`'s `0x20`: EASY.
const FG_SYSTEM_EASY: u8 = 26;
/// `fg_system`'s `0x40`: `censorship_off`'s bit.
const FG_SYSTEM_CENSORSHIP_OFF: u8 = 25;
/// `fg_system`'s `0x80000`: EASY with `censorship_off`.
const FG_SYSTEM_EASY_CENSORSHIP_OFF: u8 = 12;
/// `fg_system`'s `0x200`: a film plays (`Init_movie_work` raises it, the
/// film's end clears it). `Psx_main`'s pause gate reads it.
pub const FG_SYSTEM_MOVIE: u8 = 22;
/// `fg_system`'s `0x4000000`: the player's death, which `Game_loop` starts
/// `Die` on. arklay's own latch is [`crate::player2::Work::die_start`]; this
/// is the bit as a script writes it.
pub const FG_SYSTEM_DIE: u8 = 5;
/// `fg_system`'s `0x2000`: the attract demo. The music's calls do nothing
/// under it ([`crate::bgm2`]).
pub const FG_SYSTEM_DEMO: u8 = 18;
/// `fg_system`'s `0x8`: the 4th Survivor's or To-fu's game (SPECIAL's
/// extras), which `Title_game_init` starts with no prologue.
pub const FG_SYSTEM_EXTRA: u8 = 28;
/// `fg_system`'s `0x1`: To-fu's, with [`FG_SYSTEM_EXTRA`].
pub const FG_SYSTEM_TOFU: u8 = 31;
/// `fg_system`'s `0x10`: room 304's opening of an extra mode's game has
/// played in full, which its script raises as it starts it. `Init_global`
/// keeps it and nothing lowers it, so it lasts as long as the process: the
/// next extra mode's game starts at the opening's second half.
pub const FG_SYSTEM_EXTRA_OPENED: u8 = 27;
/// `fg_status`'s `0x2000000`: an extra mode's game (`Title_game_init`'s
/// step 1 raises it with [`FG_SYSTEM_EXTRA`]).
pub const FG_STATUS_EXTRA: u8 = 6;
/// `fg_status`'s `0x8`, `0x4` and `0x2`: the quakes `Scr_effect` moves the
/// frame by, the first over the second, and the bit that keeps them still
/// ([`crate::game::GameState::tick_re2_quake`]).
pub const STATUS_QUAKE: u8 = 28;
pub const STATUS_QUAKE_2: u8 = 29;
pub const STATUS_QUAKE_OFF: u8 = 30;
/// `fg_status`'s `0x8000000`: the clock runs ([`crate::game::clock2`]). The
/// self-destruct's scripts raise it, and in an extra mode's game
/// ([`FG_SYSTEM_EXTRA`]) the script map's cancel (`0x4FBE50`).
pub const FG_STATUS_CLOCK: u8 = 4;
/// `fg_system`'s `0x4`: the self-destruct's time is up, and `Game_loop` only
/// draws from here on.
pub const FG_SYSTEM_TIME_UP: u8 = 29;
/// `fg_system`'s `0x1000000`: Extreme Battle's game (`FUN_004B73C0` raises
/// it on SPECIAL's EX.BATTLE).
pub const FG_SYSTEM_EXTREME: u8 = 7;
/// `fg_status`'s `0x4000` (flag 1:17), which Extreme Battle's confirm
/// raises with [`FG_SYSTEM_EXTREME`].
pub const FG_STATUS_EXTREME: u8 = 17;
/// `scd_variables[30]` and `[31]` (`WORD_0098EB20`, `WORD_0098EB22`):
/// Extreme Battle's character (0 Leon, 1 Claire, 2 Ada, 3 Chris) and its
/// level, 1 to 3.
pub const VAR_EX_CHARACTER: usize = 30;
pub const VAR_EX_LEVEL: usize = 31;
/// The banks `FUN_004E3A20`'s placement is kept in: bank 8's last byte
/// (`DWORD_0098EBD0`) and its complement in bank 36's (`BYTE_0098EE9C`).
pub const EX_PLACEMENT_BANK: u8 = 8;
pub const EX_PLACEMENT_NOT_BANK: u8 = 36;
/// `fg_zapping`'s bank, and its flag 63: Extreme Battle's door (`Ex_door`)
/// runs in place of the next door.
pub const ZAPPING_BANK: u8 = 29;
pub const EX_DOOR_FLAG: u8 = 63;
/// `fg_common`'s flag `Door_snd_trans` raises with the last bomb's music.
pub const EX_LAST_BOMB_FLAG: u8 = 0xFC;
/// `fg_system`'s `0x8000`, which `Init_movie_work` clears. No reader is known.
pub const FG_SYSTEM_8000: u8 = 16;
/// `fg_status`'s `0x4000000`: EASY's.
const FG_STATUS_EASY: u8 = 5;
/// `fg_status`'s `0x40000000`: scenario B.
const FG_STATUS_SCENARIO_B: u8 = 1;
/// `fg_system`'s `0x200000`: the game is cleared. Room 11C's `main_02`
/// raises it (`set(0, 10, 1)`), and `Game_loop` chains the results on it
/// (`Result`, [`crate::result2`]). `Stage_init_item` tests it before it
/// gives EASY's hint file, which a new game after the clear's save doesn't
/// get.
pub const FG_SYSTEM_RESULT: u8 = 10;

/// The extras word (`0x98E9C4`) as `Stage_init_item` leaves it: the gatling
/// gun's bit (`Flg_on(&0x98E9C4, 0x12)`).
pub const EXTRAS_START: u32 = 0x8000_0000 >> 0x12;

/// The script's task slots.
const TASK_SLOTS: usize = super::vm::TASKS;
/// `set 2, 7`: `FG_STOP_DISABLE_INPUT`, a cutscene holding the player's input.
pub(crate) const STOP_BANK: u8 = 2;
/// `fg_stop`'s `0x10000000`, which holds `Esp_move`.
const STOP_EFFECTS: u8 = 3;
/// `fg_common`.
pub const COMMON_BANK: u8 = 4;
/// `Pri_be_flg`: a bank per camera, 13 onwards, with a bit per mask group.
const MASK_BANK: usize = 13;
/// How many cameras `Pri_be_flg` has a bank for.
const MASK_BANKS: usize = 16;
const STOP_INPUT: u8 = 7;
/// `fg_stop`'s `0x02000000`, which holds `Sce_scheduler` and `Sce_Event`.
const STOP_SCHEDULER: u8 = 6;
/// `Spl_Init`'s `Atd[0].W`, by id from 0x40.
const CHARACTER_SIZES: [u16; 28] = [
    500, 350, 500, 350, 86, 250, 86, 350, 450, 350, 450, 350, 0, 0, 0, 250, 450, 350, 450, 350,
    450, 350, 450, 350, 450, 350, 450, 450,
];
/// The bits of `fg_system` a loaded game takes from its save: `0x20`,
/// `0x80000` and `0x40`, which `Load_pop` and `Title_game_init` raise again,
/// Extreme Battle's, and the extras' two with room 304's `0x10`. The
/// original's save doesn't hold those three: `Init_global`'s mask,
/// `0x1000899`, leaves them as the session had them. Its `0x80` and `0x800`
/// stay up as well, and arklay leaves both out.
pub const FG_SYSTEM_LOADED: u32 = 0x0108_0079;
/// `fg_status`'s bank, whose bit picks the second `fg_enemy`.
pub const STATUS_BANK: u8 = 1;
/// `fg_status`'s `0x800000` (flag 1:8): a weapon that never runs out was in
/// use, 50 points off the results' score.
pub const STATUS_ENDLESS: u8 = 8;
/// `fg_status`'s `0x80` ([`Re2State::view_held`]).
pub const STATUS_VIEW_HELD: u8 = 24;
/// `fg_status`'s `0x200`: room 613's terminal took the name, and the
/// fingerprint is next (`Computer600`).
pub const STATUS_REGISTERED: u8 = 22;
/// `fg_status`'s `0x8000`: a status task's window is up (`Sce_Item`,
/// `0x4E96C0`, raises it as it opens the get-item window).
pub const STATUS_WINDOW: u8 = 16;
const STATUS_ENEMY_FLAGS: u8 = 6;
/// `fg_status`'s bit for the character whose voices play: 1 is Claire.
pub const STATUS_PLAYER: u8 = 0;
/// `fg_status`'s `0x10000000`: the partner is with the player.
const PARTNER_BIT: u8 = 3;
/// `fg_status`'s `0x10000`: the room has a mirror (`Mirror_set`,
/// `Sce_mirror_init`). `Set_room`'s mask lowers it on the next load.
pub const MIRROR_STATUS: u8 = 15;
/// `fg_status`'s `0x400000` (1:9): a room's load pass raises it for the
/// room's picture to stay off as the door ends (`Set_door`), which takes it.
const DOOR_END_NO_PICTURE: u8 = 9;

/// `mirror_set`'s plane: the axis it's across (`DWORD_00989e74`'s second
/// byte: 0 z, 1 x, 2 y), where on it (the third and fourth bytes), and the
/// span of the view's other axis that shows the reflection (`WORD_00989e7a`
/// to `WORD_00989e78`, which `Mirror_in_view` reads).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mirror {
    pub axis: u8,
    pub at: i16,
    pub from: i16,
    pub to: i16,
}

impl Mirror {
    /// The coordinate the plane is across, x, y or z; none for an axis
    /// `mirror_set` doesn't have.
    pub fn across(self) -> Option<usize> {
        [2, 0, 1].get(usize::from(self.axis)).copied()
    }

    /// `Mirror_trans`' test (`0x4C5600`): whether the mirror shows a body at
    /// `at` from a cut whose camera is at `view`. One across y shows them
    /// all, whatever its span.
    pub fn shows_body(self, view: [i32; 3], at: [i32; 3]) -> bool {
        self.axis == 2 || crate::esp2::mirror_shows(view, self, at)
    }
}
/// `fg_status`'s `0x2000`: `Om_move` pushed an object this tick.
const PUSH_BIT: u8 = 18;
/// `fg_stop`'s `0x8000000`: the objects don't move.
pub(crate) const OBJECTS_STOP_BIT: u8 = 4;
/// The partner's life and `Max_life`: `saved_splayer_health` at a new game,
/// and what `Spl_in45`, `Spcl_ret` and `Sce_heal_partner` give her.
pub const PARTNER_LIFE: i16 = 200;

/// `Plc_ret`'s `Type`: a player's high byte keeps only its low nibble, and
/// everyone loses `0x4000` and `0x1000` (`& 0xAF`), so a scene character goes
/// to `Spl_Auto` as a partner would.
fn plc_ret_kind(id: u8, kind: u16) -> u16 {
    let kind = if id < 0x10 { kind & 0x0FFF } else { kind };
    kind & 0xAFFF
}

/// `Splc_sce` (opcode 0x71, `0x4e8d00`) on the task's work, whose partner
/// bit the caller clears: back to the scripts (`Spl_Scenario`, standing),
/// looking ahead, a scene character's `Type` and no life.
fn splc_sce(character: &mut Character) {
    character.work.routine = [4, 6, 0, 0];
    character.work.neck.target = None;
    character.work.neck.flags = 0x92;
    character.kind = (character.kind & !0x400) | 0x5000;
    if let Some(partner) = character.partner.as_deref_mut() {
        partner.life = -1;
        partner.max_life = -1;
    }
}

/// `Spcl_ret` (opcode 0x70, arklay's `splc_ret`, `0x4e8c70`) on the task's
/// work, whose partner bit the caller raises: back to `Spl_Auto`, looking at
/// the player, the partner's `Type` and her saved life. Sherry is no longer
/// lost.
fn splc_ret(character: &mut Character, life: i16) {
    character.work.routine = [1, 0, 0, 0];
    character.work.neck.target = Some(0);
    character.work.neck.flags = 0;
    character.kind = (character.kind & 0xAFFF) | 0x400;
    let sherry = matches!(character.id, 0x45 | 0x4F);
    if let Some(partner) = character.partner.as_deref_mut() {
        partner.life = life;
        partner.max_life = PARTNER_LIFE;
        if sherry {
            partner.state &= !crate::partner2::STATE_LOST;
        }
    }
}
/// `fg_status`'s `0x20`: a voice line is playing, and `wsleep` waits.
pub const STATUS_VOICE: u8 = 26;
/// A scene is running: the bars come down and the menus stay shut.
pub const STATUS_SCENE: u8 = 27;
/// `fg_status`'s `0x100000`: the cut changed. `Cut_chg` and `Cut_old_0`
/// raise it, and `Swap_Cbuff` with a load; `Psx_main` clears it (with
/// `0x200000`) after the tasks. Room 409's events wait on it for the next cut.
pub const STATUS_CUT_CHANGED: u8 = 11;
/// `fg_status`'s `0x100`: the camera's lock. `Cut_chg` sets it, `Cut_old_0`
/// clears it and `Cut_auto` clears it for operand 1, else sets it.
pub const STATUS_CUT_LOCK: u8 = 23;
/// `fg_status`'s `0x80000`: the scripts of [`LAB_LIGHT_ROOMS`] raise it while
/// flag 4:164, the lab's emergency, is up.
pub const STATUS_LAB_LIGHT: u8 = 12;
/// The rooms of stage 6 that `Bg_load`, `Psp_set` and `Get_rgb2` light green.
pub const LAB_LIGHT_ROOMS: [u8; 8] = [0x09, 0x0A, 0x0B, 0x0C, 0x0E, 0x0F, 0x10, 0x16];
/// `fg_status`'s `0x300000`, which `Psx_main` clears after the tasks.
pub const STATUS_TICK_BITS: u32 = 0x0030_0000;
/// `fg_status`'s `0x40`, under which `Game_loop` takes no START: the bit as
/// a script or a drawer writes it. The player's routines' is
/// [`crate::player2::Work::holds_game`].
pub const STATUS_HOLD: u8 = 25;
/// What `Set_room` keeps of `fg_status` on every load (`0x4DE93E`): indices
/// 0 to 11 and 17. The scene, the voice line, the camera's lock and the
/// quakes go.
pub const SET_ROOM_STATUS_KEEP: u32 = 0xFFF0_4000;

/// `Flg_addr[30]` is `fg_rbj_set` (`0x989E68`): the room animation banks
/// `rbj_reset` drops, bank 0 on bit 31.
pub const RBJ_BANK: u8 = 30;
/// `fg_enemy_0`'s bank: stages below this keep theirs there, `Sce_em_set` says.
const ENEMY_BANK: u8 = 6;
/// The banks beside `fg_enemy_0` and `fg_enemy_1` (0x98EEB0 and 0x98EED0,
/// banks 38 and 39) where `Sce_em_set2` puts an enemy its draw places.
const ENEMY_CHANCE_BANK: u8 = 38;
const CAMPAIGN_ENEMY_STAGES: u8 = 3;
/// `Sce_em_set`'s flag of someone who can't die.
pub const NO_ENEMY_FLAG: u8 = 0xFF;
/// `splayer_work`'s place among the characters, after `enemy_work`'s 32:
/// `Set_enemy_work` looks through all 32, and rooms of young spiders place 27.
pub const SPLAYER_SLOT: usize = 32;

/// `Mizu_div_max` and `Mizu_div_ctr`
/// (`GameState::draw_re2_water`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WaterDiv {
    /// The most cells drawn in pieces between two passes of the scripts:
    /// `mizu_div_set`'s, 0 as a room loads.
    pub max: u8,
    /// How many have been.
    pub drawn: u8,
    /// How many the last draw pass had left to it.
    pub left: u8,
}
pub(crate) const CHARACTER_SLOTS: usize = SPLAYER_SLOT + 1;
/// `sce_em_set`'s slot for `splayer_work`.
const SPLAYER_OPERAND: i64 = 255;
/// `FlagGroup::Message`, `fg_message`: bit 31 is a question's answer, `no`.
const MESSAGE_BANK: u8 = 11;

/// The bit of `fg_message`'s last byte, the message's state, that a flag of
/// its bank is. The other banks' flags, and the word's other bytes, have none.
pub(crate) fn message_bit(bank: u8, index: u8) -> Option<u8> {
    (bank == MESSAGE_BANK && (24..32).contains(&index)).then(|| 0x80 >> (index - 24))
}
/// The item-collected flag bank (`FlagGroup::Item`).
pub const ITEM_BANK: u8 = 8;
/// `fg_scenario` (`0x98EB2C`).
pub const SCENARIO_BANK: u8 = 3;

/// Whether `Sce_fade_adjust` leaves the fade as it is in room `room` of the
/// 1-based `scd_var_stage` `stage` (a letter stage's is its stage's,
/// [`crate::state::RoomId::re2_stage`]): rooms 609 to 60C, 60E to 610 and 616 while
/// `fg_status`'s 0x80000 (`lit`) is up. Room 60D is held too when
/// `FUN_00442e40` reads `Marni`'s 0x6000, which it doesn't under the
/// recordings' renderer: `fade_60d`'s init adjusts fade 1 as arklay does.
fn fade_adjust_held(stage: u8, room: u8, lit: bool) -> bool {
    stage == 6 && lit && LAB_LIGHT_ROOMS.contains(&room)
}

/// `fg_item_2` (`0x98EBD4`), the item flags of the stages from `scd_var_stage`
/// 4 up.
pub const ITEM_BANK_2: u8 = 34;

/// The bank `Item_aot_set`, `St_get_item` and `St_get_file` keep an item's
/// taken flag in: `fg_item` below `scd_var_stage` 4 (the room's 1-based
/// stage below 5), `fg_item_2` from there on.
pub fn item_bank(stage: u8) -> u8 {
    if stage.saturating_sub(1) < 4 {
        ITEM_BANK
    } else {
        ITEM_BANK_2
    }
}
/// The bank beside [`item_bank`]'s that `Sce_8d` raises an item's flag in
/// when its draw places it (`Flg_addr[36]` below `scd_var_stage` 4, else
/// `Flg_addr[37]`): nothing reads it, and bank 36's last byte is the
/// bombs' complement ([`EX_PLACEMENT_NOT_BANK`]).
pub fn item_chance_bank(stage: u8) -> u8 {
    if stage.saturating_sub(1) < 4 { 36 } else { 37 }
}
/// `fg_use` (`0x989ED8`): the key items the areas under the player want. A
/// USE area (`Sce_Flg_chg`) raises the item's bit while the player's probe is
/// in it, and `Sce_work_clr` clears the bank's first four words each pass.
pub const FG_USE_BANK: u8 = 10;
/// The ink ribbon's item id.
pub const ITEM_INK_RIBBON: u8 = 0x1E;

/// Whether picked-up `item` joins a stack: the get-item window's check
/// (`0x4FD5C0`) merges the ammunition, the ink ribbon and the small key.
pub fn item_stacks(item: u8) -> bool {
    (0x14..=0x1F).contains(&item)
}

/// HARD's ammunition counts, the table `Sce_Item` (`0x4E96F0`) and
/// `St_get_item` (`0x4FD88A`) both apply: the handgun rounds' 15 becomes 10
/// and any other count 20 (`SUB AX,0xF; NEG; SBB; AND 0xA; ADD 0xA`), and the
/// shells, magnum, grenade, flame, acid rounds and bolts get a fixed count.
/// The rest are left alone.
fn hard_item_count(item: u8, count: u8) -> u8 {
    match item {
        0x14 if count == 15 => 10,
        0x14 => 20,
        0x15 => 5,
        0x16 => 6,
        0x18..=0x1A => 4,
        0x1D => 12,
        _ => count,
    }
}

/// `Sce_Item`'s rewrite of an item area's count (`0x4E96E4`), which it
/// writes back into the area, before the check sees it: ARRANGE MODE's ink
/// ribbons come two at a time, then HARD's table (`hard_item_count`).
///
/// The take ([`st_get_item_count`]) applies HARD's table to the same area
/// again, and the table isn't idempotent for the handgun rounds: an area of
/// 15 is 10 at the check and 20 at the take, the count the inventory gets.
pub fn sce_item_count(item: u8, count: u8, difficulty: crate::zombie2::Difficulty) -> u8 {
    let count = if difficulty.uncensored && item == 0x1E {
        2
    } else {
        count
    };
    if difficulty.hard {
        hard_item_count(item, count)
    } else {
        count
    }
}

/// `St_get_item`'s rewrite at the take (sub 3, `0x4FD88A`): HARD's table
/// alone, on the area [`sce_item_count`] already rewrote.
pub fn st_get_item_count(item: u8, count: u8, difficulty: crate::zombie2::Difficulty) -> u8 {
    if difficulty.hard {
        hard_item_count(item, count)
    } else {
        count
    }
}

/// The most of `item` one slot holds: byte 0 of the executable's item table
/// (`0x53DE28`, eight bytes an id). A weapon's is its magazine.
pub fn item_max(item: u8) -> u8 {
    const MAX: [u8; 0x20] = [
        0, 1, 18, 13, 18, 8, 8, 5, 7, 250, 250, 250, 18, 6, 100, 100, // 0x00
        100, 4, 100, 15, 250, 250, 250, 100, 250, 250, 250, 100, 100, 240, 250, 250, // 0x10
    ];
    // Past 0x1F every id holds one, but for the two the table gives more.
    MAX.get(usize::from(item)).copied().unwrap_or(match item {
        0x65 => 5,
        0x67 => 6,
        _ => 1,
    })
}

/// The get-item window's slot for `amount` of `item` (`St_get_check`,
/// `0x4FD5C0`): the first stack of the same id with room for all of it,
/// else a new slot, else the message that refuses it: the inventory is
/// full, or it has one slot free and the item is a two-slot weapon
/// (`Check_item_space`, `0x502570`). The pick-up never splits.
pub fn item_get_slot(
    inventory: &[crate::game::InventoryItem],
    capacity: usize,
    item: u8,
    amount: u8,
) -> Result<ItemGetSlot, u8> {
    if item_stacks(item) {
        let room = item_max(item).saturating_sub(amount);
        if let Some(index) = inventory
            .iter()
            .position(|stack| stack.id == item && stack.quantity <= room)
        {
            return Ok(ItemGetSlot::Merge(index));
        }
    }
    // `Search_item(1)`: the empty slots, wherever they are.
    let held = inventory.iter().filter(|stack| stack.id != 0).count();
    match capacity.saturating_sub(held) {
        0 => Err(MESSAGE_FULL),
        1 if crate::game::itembox2::is_wide(item) => Err(MESSAGE_NO_ROOM_WIDE),
        _ => Ok(ItemGetSlot::New),
    }
}

/// Where [`item_get_slot`] puts a pick-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemGetSlot {
    /// Onto the stack in this slot.
    Merge(usize),
    /// Into the first free slot, or, a two-slot weapon, into the first two
    /// slots with the rest moved down (`Set_item`, `0x502820`).
    New,
}

/// `Sce_at`'s door lock key values.
pub const KEY_UNLOCK: u8 = 0xFE;
pub const KEY_LOCKED: u8 = 0xFF;

/// The executable's system messages (its table at `0x5324D8`), by the
/// original's ids; the pack's language file carries message `n` as
/// `MESSAGE_<nn>`.
/// The get-item window's question, "Will you take the item?" with yes/no.
pub const MESSAGE_TAKE: u8 = 0;
/// "You can't carry any more items."
pub const MESSAGE_FULL: u8 = 1;
/// The get-item window's refusal of a two-slot weapon with one slot free.
pub const MESSAGE_NO_ROOM_WIDE: u8 = 4;
/// The get-item window's "You've taken the item."
pub const MESSAGE_TAKEN: u8 = 6;
/// The file pick-up's "filed" message (`St_get_file`'s sub 6, `Mess_set(0xAF0010, 0xE400, 10, 0)`).
pub const MESSAGE_FILED: u8 = 10;
/// The first item id that is a file (`St_init02`: an id above 0x67), file `id - 0x68`.
pub const FIRST_FILE_ITEM: u8 = 0x68;

/// The file an item area's id stands for, if it is one.
pub fn file_of_item(id: u8) -> Option<u8> {
    id.checked_sub(FIRST_FILE_ITEM)
}

/// The global message id of door message 0 (the executable's door table at
/// `0x52F9B4`); door message `n` is `DOOR_MESSAGES + n`.
pub const DOOR_MESSAGES: u8 = 0x21;
/// `Sce_Door`'s message for a door a key just opened: "You have used the
/// item."
pub const DOOR_USED_KEY: u8 = 5;
/// "You unlocked it.", for a door that unlocks from this side.
pub const DOOR_UNLOCKED: u8 = 0xA;
/// "It's locked from inside."
pub const DOOR_LOCKED_OTHER_SIDE: u8 = 0xB;
/// "It's locked.", the door messages' plain lock.
pub const DOOR_LOCKED: u8 = 0xC;
/// The door messages' count.
const DOOR_MESSAGE_COUNT: u8 = 0x18;

/// The global message id of door message `door`.
pub const fn door_message(door: u8) -> u8 {
    DOOR_MESSAGES + door
}

/// The door message `Sce_Door` shows for a locked door whose key the player
/// lacks: `key - 0x4C`, the message that names the key's lock. A key the
/// table has no message for shows the plain lock.
pub fn door_locked_message(key: u8) -> u8 {
    match key.checked_sub(0x4C) {
        Some(door) if door < DOOR_MESSAGE_COUNT => door_message(door),
        _ => door_message(DOOR_LOCKED),
    }
}

/// The script variables the engine owns (`scd_var_*`).
pub const VAR_FORWARD_AREA: usize = 0;
pub const VAR_BODY_AREA: usize = 1;
/// `scd_var_used_item` (`0x98EAE8`): the key item USE gave, for one pass.
pub const VAR_USED_ITEM: usize = 2;
/// Variable 3 (`0x98EAEA`): the area's first data word, the item, that the
/// get-item window's take wrote (`St_get_item`), for one pass.
pub const VAR_TAKEN_ITEM: usize = 3;
/// `scd_var_last_rdt` (`0x98EB1A`): the room a door left, its 1-based stage
/// times 0x100 plus its room (`Set_door`).
pub const VAR_LAST_RDT: usize = 27;
/// The two variables `Sce_work_clr_set` sets to `0xFFFF` on every room load.
const ROOM_VARS: [usize; 2] = [33, 34];
const VAR_STAGE: u8 = 24;
const VAR_ROOM: u8 = 25;
const VAR_CUT: u8 = 26;

/// RE2's `Sce_at_jump_tbl` indices (`SceKind`).
pub const SCE_AUTO: u8 = 0;
const SCE_DOOR: u8 = 1;
const SCE_ITEM: u8 = 2;
pub const SCE_MESSAGE: u8 = 4;
pub const SCE_EVENT: u8 = 5;
/// `Sce_Flg_chg`'s area (`0x4E9830`): sets or clears a flag while the probe
/// is inside it.
pub const SCE_FLAG_CHANGE: u8 = 6;
/// `Sce_Water`'s area: the player's `Water` while inside it.
pub const SCE_WATER: u8 = 7;
/// `Sce_Move`'s area (`0x4E98A0`): moves its caller by the area's words.
pub const SCE_MOVE: u8 = 8;
pub const SCE_SAVE: u8 = 9;
const SCE_ITEMBOX: u8 = 10;
/// `Sce_Hikidashi`'s area (`0x4E9CB0`): a drawer
/// ([`crate::game::hikidashi2`]).
pub const SCE_HIKIDASHI: u8 = 13;
pub const SCE_DAMAGE: u8 = 11;
/// `Sce_Status`'s area (`0x4E9C80`): opens the status screen.
pub const SCE_STATUS: u8 = 12;
/// `Sce_Windows` (`0x4EA0B0`): game mode 7, the computer
/// ([`crate::game::computer2`]).
pub const SCE_WINDOWS: u8 = 14;

impl Default for Re2State {
    fn default() -> Self {
        Self {
            room_enemy: 0,
            bloodied: false,
            vine_hits: 0,
            banks: {
                let mut banks = [[0; 8]; BANKS];
                banks[MASK_BANK..MASK_BANK + MASK_BANKS].fill([u32::MAX; 8]);
                banks
            },
            vars: [0; 256],
            gates: [ActionGate::default(); ROOM_ACTION_SLOTS],
            door_locks: [0; 2],
            authored_flags: None,
            random: RANDOM_START,
            cut_old: 0,
            shown_cut: 0,
            view_held: false,
            bg_load: false,
            cut_no_load: false,
            lab_light: false,
            unlit_view: false,
            view_cut: None,
            quake: 0,
            clock: Default::default(),
            voice: VoiceLine::default(),
            voice_ticks: Default::default(),
            xa_volume: XA_VOLUME,
            pending_events: Vec::new(),
            pending_damage: Vec::new(),
            damage_pushed: None,
            areas_stopped: false,
            stopped_door: false,
            var_cut: None,
            authored_var_cut: None,
            pending_cuts: Vec::new(),
            cut_list: None,
            cut_changes: 0,
            pending_sca: Vec::new(),
            pending_flr: Vec::new(),
            sca: Vec::new(),
            door_settling: false,
            start_settling: false,
            start_view: None,
            door_stop: false,
            rbj_dropped: None,
            room_sound: None,
            release_room_sounds: false,
            door_key_stop: false,
            objects_key_stop: false,
            slow_frames: false,
            script_door: false,
            door_stops_lowered: 0,
            door_spd: None,
            door_floor: None,
            equip_stash: None,
            status_cut: 0,
            work: [Work::Player; TASK_SLOTS],
            speeds: [[0; 12]; TASK_SLOTS],
            pending_player: PendingPlayer::default(),
            key: 0,
            key_trg: 0,
            key_was_stopped: false,
            key_read: false,
            characters: Characters::default(),
            character_joints: Vec::new(),
            unmodelled_arrivals: Vec::new(),
            room_loading: false,
            player_sca_old: [0; 2],
            player: crate::player2::Work::default(),
            vm: None,
            scenario_b: false,
            personal_item: [0; 2],
            item_box: [[0; 3]; crate::game::itembox2::BOX_SLOTS],
            files: [NO_FILE; FILE_SLOTS],
            hard_mode: false,
            censorship_off: false,
            bgm: Default::default(),
            main_music: None,
            music: Default::default(),
            music_set: false,
            effects: Default::default(),
            shown_view: None,
            shown_mirror: None,
            sounds: Vec::new(),
            effect_sounds: Vec::new(),
            scroll: 0,
            water_div: WaterDiv::default(),
            colour_changes: Vec::new(),
            colour_palettes: Vec::new(),
            can_draw: 0,
            torn_line: 0,
            mirror: Mirror::default(),
            rnd: Default::default(),
            tongue_owner: 0,
            tongue_weights: Default::default(),
            em2d_groan: 0,
            swarm: [0; 4],
            root_stack: crate::zombie2::RootStack::RECORDED,
            draw_buffer: 0,
            buffer_swapped: false,
            music_stepped: false,
            voice_stepped: false,
            clock_steps: 1,
            sound: false,
            play_clock: false,
            enemies: 0,
            sound_types: [0; 2],
            enemy_bank: None,
            load_pass: false,
            pending_esprs: Vec::new(),
            screen_fades: Vec::new(),
            fades: [crate::transition::Fade::inactive(); 3],
            fades_drawn: [None; 3],
            films: false,
            film: None,
            movie_set: None,
            sound_close: None,
            sound_init: false,
            spl_pos_ck_timer: crate::partner2::SPL_POS_CK_START,
            nearest_dist: [0; 3],
            nearest_slots: [None; 3],
            partner_life: PARTNER_LIFE,
            partner_poisoned: false,
            pl_id: 0,
            handgun: crate::player2::HandgunFrame::default(),
            pl_stash: PlStash::default(),
            ex_times: [0; 3],
            ex_door_words: Default::default(),
            inventory_size: crate::game::INVENTORY_SLOTS_JILL as u8,
            extras: EXTRAS_START,
            konami_pos: 0,
            konami_on: false,
            save_place: 0,
            saves_high: 0,
            kills: 0,
            sprays: 0,
            clears: 0,
            extreme_level: 0,
            volumes: None,
            se_vol: SeVol::default(),
            mono: false,
        }
    }
}

impl Re2State {
    /// The option screen's speaker mode, for what is loaded and panned from
    /// here on.
    pub fn set_mono(&mut self, mono: bool) {
        self.mono = mono;
        self.music.one_speaker = mono;
    }

    /// How many of play's 30ths of a second this frame lasts, once its tasks
    /// have set its rate, where [`Self::clock_steps`] is the last one's.
    pub fn frame_steps(&self) -> u8 {
        if self.play_clock {
            1 + u8::from(self.slow_frames)
        } else {
            self.clock_steps
        }
    }

    /// `Swap_Cbuff`'s (0x4C4460) last line: the other half of the double
    /// buffer is the one drawn to next. `Psx_main` (0x4C3C70) calls it at the
    /// end of every frame, whichever task the frame ran (the room's, a
    /// door's, the status screen's), but for the 32 frames on which it
    /// darkens the room a door leaves instead (`fg_system`'s `0x10000`) and
    /// the frames of the pause, which return before it. A film is `WinMain`'s
    /// `Movie` in `Psx_main`'s place, so its frames flip nothing. A room tick
    /// here flips it before it runs, so what a frame reads is what the frame
    /// before left.
    pub fn swap_draw_buffer(&mut self) {
        self.draw_buffer ^= 1;
        self.buffer_swapped = true;
    }

    /// `scd_var_cut` (variable 26) as it stands: [`Self::var_cut`], else the
    /// cut on screen as the tick began. `Cut_check` doesn't move it, so on
    /// the tick of a zone's switch, or while the aim holds the view, it is
    /// not the live cut.
    pub fn scd_var_cut(&self) -> u8 {
        self.var_cut.unwrap_or(self.shown_cut)
    }

    /// The state a save keeps: the flags, variables, door locks and music
    /// table. The rest belongs to the room, and the room's init rebuilds it.
    pub fn to_save_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(SAVE_LEN);
        for word in self.banks[..SAVE_BANKS]
            .iter()
            .flatten()
            .chain(&self.door_locks)
        {
            out.extend_from_slice(&word.to_le_bytes());
        }
        for var in &self.vars {
            out.extend_from_slice(&var.to_le_bytes());
        }
        for room in self.bgm.words() {
            out.extend_from_slice(&room.to_le_bytes());
        }
        out.extend_from_slice(&self.random.to_le_bytes());
        out.push(u8::from(self.scenario_b));
        out.extend_from_slice(&self.personal_item);
        out.extend(self.item_box.iter().flatten());
        out.push(u8::from(self.hard_mode));
        out.push(u8::from(self.censorship_off));
        for word in self.banks[SAVE_BANKS..].iter().flatten() {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(&self.files);
        out.extend_from_slice(&self.partner_life.to_le_bytes());
        out.push(u8::from(self.partner_poisoned));
        // `Save_push`'s `player_index` and `inventory_size`.
        out.push(self.pl_id);
        out.push(self.inventory_size);
        // `Save_push`'s save place.
        out.push(self.save_place);
        out.push(self.saves_high);
        out.extend_from_slice(&self.extras.to_le_bytes());
        out.extend_from_slice(&self.kills.to_le_bytes());
        out.push(self.clears);
        out.extend_from_slice(&self.extreme_level.to_le_bytes());
        // Extreme Battle's stage times, in the saved work (`0x98EF20`).
        for time in self.ex_times {
            out.extend_from_slice(&time.to_le_bytes());
        }
        out.extend_from_slice(&self.sprays.to_le_bytes());
        // `Save_push`'s `poison_status` and `poison_timer`.
        out.push(u8::from(self.player.poisoned));
        out.push(self.player.poison_timer);
        out
    }

    /// Whether `item`'s bit of the extras word is up (`Flg_ck(&0x98E9C4,
    /// item)`): a weapon that never runs out.
    pub fn infinite(&self, item: u8) -> bool {
        self.extras & (0x8000_0000 >> (item & 31)) != 0
    }

    /// `St_ck_konamicode` (`0x502CB0`), which `Status` (`0x501BD0`) runs on
    /// every tick of the status task from its start, with `Pad_set`'s
    /// trigger word: up, up, down, down, left, right, left, right and the
    /// aim key, each a press of its own; any other press starts it over. Its
    /// first entry raises the extras word's bits 0 to 23 (`| 0xFFFFFF00`:
    /// every weapon never runs out), the next puts the word back to its 0x1
    /// with the gatling gun's (0x12) raised, and so on in turn.
    pub fn step_konami_code(&mut self, trigger: u16) {
        const CODE: [u16; 9] = [
            0x1000, 0x1000, 0x4000, 0x4000, 0x8000, 0x2000, 0x8000, 0x2000, 0x0008,
        ];
        if trigger & CODE[usize::from(self.konami_pos)] == 0 {
            if trigger != 0 {
                self.konami_pos = 0;
            }
            return;
        }
        self.konami_pos += 1;
        if usize::from(self.konami_pos) < CODE.len() {
            return;
        }
        self.konami_pos = 0;
        if self.konami_on {
            self.extras &= 1;
            self.extras |= EXTRAS_START;
        } else {
            self.extras |= 0xFFFF_FF00;
        }
        self.konami_on = !self.konami_on;
    }

    /// `Sce_heal_partner` (opcode 0x89, `0x4e8d70`): the partner's poison
    /// goes, and her life, saved and in play, is 200 of 200.
    pub fn heal_partner(&mut self) {
        self.partner_poisoned = false;
        self.partner_life = PARTNER_LIFE;
        let partner = self
            .characters
            .0
            .get_mut(SPLAYER_SLOT)
            .and_then(|character| character.as_deref_mut())
            .and_then(|character| character.partner.as_deref_mut());
        if let Some(partner) = partner {
            partner.life = PARTNER_LIFE;
            partner.max_life = PARTNER_LIFE;
        }
    }

    /// `St_file_set` (`0x5023B0`): put `file` in the first free slot of
    /// `File_tag_bk`, so a binder fills from slot 0 and the next starts after
    /// its eight. Returns the slot, or `None` when all 24 are held.
    pub fn file_set(&mut self, file: u8) -> Option<usize> {
        let slot = self.files.iter().position(|&held| held == NO_FILE)?;
        self.files[slot] = file;
        Some(slot)
    }

    /// `scd_init`'s random base, which every game starts from, a load too:
    /// the original's save doesn't hold it. The room's set-up steps it once
    /// before its first scripts (`Sce_scheduler_set`).
    pub fn start_random(&mut self) {
        self.random = RANDOM_START;
    }

    /// `Sce_rnd_set`: `Random_base`'s step, or under Extreme Battle
    /// (`fg_system`'s `0x1000000`) a draw of `Rnd`, which leaves
    /// `Random_base` as it is.
    pub fn sce_rnd_set(&mut self) {
        if self.flag(0, FG_SYSTEM_EXTREME) {
            let draw = self.rnd.draw();
            self.vars[usize::from(crate::scd2::vm::RANDOM_VAR)] = u16::from(draw);
            return;
        }
        let base = self.random;
        let twice = base.wrapping_mul(2);
        let sum = ((base & 0x7FFF_FFFF) >> 15).wrapping_add(base);
        self.random = ((sum ^ twice) & 0xFFFF) ^ twice;
        self.vars[usize::from(crate::scd2::vm::RANDOM_VAR)] = self.random as u16;
    }

    /// Restore [`Self::to_save_bytes`]; `None` for bytes of another length.
    pub fn load_save_bytes(&mut self, bytes: &[u8]) -> Option<()> {
        if bytes.len() != SAVE_LEN
            && bytes.len() != SAVE_LEN_NO_POISON
            && bytes.len() != SAVE_LEN_NO_SPRAYS
            && bytes.len() != SAVE_LEN_NO_EX_TIMES
            && bytes.len() != SAVE_LEN_NO_COUNTS
            && bytes.len() != SAVE_LEN_NO_EXTRAS
            && bytes.len() != SAVE_LEN_NO_SAVES_HIGH
            && bytes.len() != SAVE_LEN_NO_PLACE
            && bytes.len() != SAVE_LEN_NO_PLAYER
            && bytes.len() != SAVE_LEN_NO_PARTNER
            && bytes.len() != SAVE_LEN_NO_FILES
            && bytes.len() != SAVE_LEN_NO_MAP
            && bytes.len() != SAVE_LEN_NO_CHOICE
            && bytes.len() != SAVE_LEN_NO_BOX
            && bytes.len() != SAVE_LEN_NO_PERSONAL
        {
            return None;
        }
        let mut words = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|raw| u32::from_le_bytes(*raw));
        for word in self.banks[..SAVE_BANKS]
            .iter_mut()
            .flatten()
            .chain(&mut self.door_locks)
        {
            *word = words.next()?;
        }
        // A save from before bank 31 was `fg_key` kept a script's `set 31:n`
        // apart from the locks: merge it into them.
        let old_keys = std::mem::take(&mut self.banks[usize::from(KEY_BANK)]);
        self.door_locks[0] |= old_keys[0];
        self.door_locks[1] |= old_keys[1];
        let rest = &bytes[(SAVE_BANKS * 8 + 2) * 4..];
        let (vars, rest) = rest.split_at(512);
        for (var, raw) in self.vars.iter_mut().zip(vars.as_chunks::<2>().0) {
            *var = u16::from_le_bytes(*raw);
        }
        let (rooms, rest) = rest.split_at(crate::bgm2::ROOMS * 2);
        for (room, raw) in self
            .bgm
            .words_mut()
            .iter_mut()
            .zip(rooms.as_chunks::<2>().0)
        {
            *room = u16::from_le_bytes(*raw);
        }
        self.random = u32::from_le_bytes(rest[..4].try_into().ok()?);
        self.scenario_b = rest[4] != 0;
        self.personal_item = [
            rest.get(5).copied().unwrap_or(0),
            rest.get(6).copied().unwrap_or(0),
        ];
        let boxed = rest.get(7..).unwrap_or(&[]);
        for (index, slot) in self.item_box.iter_mut().enumerate() {
            for (byte, value) in slot.iter_mut().enumerate() {
                *value = boxed.get(index * 3 + byte).copied().unwrap_or(0);
            }
        }
        let choice = rest
            .get(7 + crate::game::itembox2::BOX_SLOTS * 3..)
            .unwrap_or(&[]);
        self.hard_mode = choice.first().is_some_and(|&byte| byte != 0);
        self.censorship_off = choice.get(1).is_some_and(|&byte| byte != 0);
        // A save from before them loads with the map's banks clear.
        let mut map = bytes
            .get(SAVE_LEN_NO_MAP..SAVE_LEN_NO_FILES.min(bytes.len()))
            .unwrap_or(&[])
            .as_chunks::<4>()
            .0
            .iter();
        for word in self.banks[SAVE_BANKS..].iter_mut().flatten() {
            *word = map.next().map_or(0, |raw| u32::from_le_bytes(*raw));
        }
        // A save from before the files loads with every slot empty.
        let files = bytes.get(SAVE_LEN_NO_FILES..).unwrap_or(&[]);
        for (index, file) in self.files.iter_mut().enumerate() {
            *file = files.get(index).copied().unwrap_or(NO_FILE);
        }
        // A save from before them has the new game's: 200, not poisoned.
        let partner = bytes.get(SAVE_LEN_NO_PARTNER..).unwrap_or(&[]);
        self.partner_life = match partner {
            [low, high, ..] => i16::from_le_bytes([*low, *high]),
            _ => PARTNER_LIFE,
        };
        self.partner_poisoned = partner.get(2).is_some_and(|&byte| byte & 1 != 0);
        // A save from before them keeps the id the caller set (the
        // scenario's character) and eight slots.
        if let [id, size, ..] = bytes.get(SAVE_LEN_NO_PLAYER..).unwrap_or(&[]) {
            self.pl_id = *id;
            self.inventory_size = *size;
        }
        // A save from before it keeps the place the caller set (the new
        // game's).
        if let Some(&place) = bytes.get(SAVE_LEN_NO_PLACE) {
            self.save_place = place;
        }
        // A save from before it has made fewer than 256 saves.
        self.saves_high = bytes.get(SAVE_LEN_NO_SAVES_HIGH).copied().unwrap_or(0);
        // A save from before it has none of the word's bits.
        self.extras = bytes
            .get(SAVE_LEN_NO_EXTRAS..SAVE_LEN_NO_COUNTS)
            .and_then(|raw| raw.try_into().ok())
            .map_or(0, u32::from_le_bytes);
        // A save from before them has none of these counts.
        let counts = bytes
            .get(SAVE_LEN_NO_COUNTS..SAVE_LEN_NO_EX_TIMES)
            .unwrap_or(&[]);
        if let [k0, k1, clears, e0, e1] = *counts {
            self.kills = u16::from_le_bytes([k0, k1]);
            self.clears = clears;
            self.extreme_level = u16::from_le_bytes([e0, e1]);
        } else {
            self.kills = 0;
            self.clears = 0;
            self.extreme_level = 0;
        }
        // A save from before them has no stage's time.
        let times = bytes
            .get(SAVE_LEN_NO_EX_TIMES..SAVE_LEN_NO_SPRAYS)
            .unwrap_or(&[]);
        self.ex_times = [0; 3];
        for (time, raw) in self.ex_times.iter_mut().zip(times.as_chunks::<4>().0) {
            *time = u32::from_le_bytes(*raw);
        }
        // A save from before it has used none.
        self.sprays = match bytes.get(SAVE_LEN_NO_SPRAYS..SAVE_LEN_NO_POISON) {
            Some(&[low, high]) => u16::from_le_bytes([low, high]),
            _ => 0,
        };
        // A save from before it isn't poisoned.
        (self.player.poisoned, self.player.poison_timer) = match bytes.get(SAVE_LEN_NO_POISON..) {
            Some(&[poisoned, timer]) => (poisoned != 0, timer),
            _ => (false, 0),
        };
        Some(())
    }

    /// The title's new-game choice, as the original's game starts with it:
    /// the difficulty confirm's EASY (`fg_system`'s `0x20`) and `hard_mode`,
    /// ARRANGE MODE's `censorship_off` and the title's `fg_system` `0x40` for
    /// it (`Title_sel_menu`), and `Title_game_init`'s new-game step, which
    /// raises `fg_status`'s `0x4000000` under EASY and `fg_system`'s
    /// `0x80000` under EASY with `censorship_off`.
    pub fn start_new_game(&mut self, easy: bool, hard_mode: bool, censorship_off: bool) {
        self.set_flag(0, FG_SYSTEM_EASY, u8::from(easy));
        self.set_flag(0, FG_SYSTEM_CENSORSHIP_OFF, u8::from(censorship_off));
        self.set_flag(
            0,
            FG_SYSTEM_EASY_CENSORSHIP_OFF,
            u8::from(easy && censorship_off),
        );
        self.set_flag(STATUS_BANK, FG_STATUS_EASY, u8::from(easy));
        self.hard_mode = hard_mode;
        self.censorship_off = censorship_off;
    }

    /// `fg_status`'s `0x4000000`: the game is on EASY.
    pub fn easy(&self) -> bool {
        self.flag(STATUS_BANK, FG_STATUS_EASY)
    }

    /// Whether `Stage_init_item` (`0x500EE0`) gives a new game EASY's
    /// handgun bullets: `fg_system`'s `0x20` (the difficulty confirm's EASY)
    /// without its `0x80000` (EASY in ARRANGE MODE,
    /// [`Self::gets_easy_arsenal`]).
    pub fn gets_easy_ammo(&self) -> bool {
        self.flag(0, FG_SYSTEM_EASY) && !self.flag(0, FG_SYSTEM_EASY_CENSORSHIP_OFF)
    }

    /// Whether `Stage_init_item` (`0x500EE0`) gives a new game the weapons
    /// that never run out: `fg_system`'s `0x20` and `0x80000`, EASY in
    /// ARRANGE MODE.
    pub fn gets_easy_arsenal(&self) -> bool {
        self.flag(0, FG_SYSTEM_EASY) && self.flag(0, FG_SYSTEM_EASY_CENSORSHIP_OFF)
    }

    /// Whether `Stage_init_item` (`0x500EE0`, asm `0x5012E5`) gives a new
    /// game EASY's hint file: on EASY, without `fg_system`'s `0x200000`, and
    /// not in scenario B (`fg_status`'s `0x40000000`).
    pub fn gets_hint_file(&self) -> bool {
        self.easy() && !self.flag(0, FG_SYSTEM_RESULT) && !self.in_scenario_b()
    }

    /// `fg_status`'s `0x40000000`: scenario B's game.
    pub fn in_scenario_b(&self) -> bool {
        self.scenario_b || self.flag(STATUS_BANK, FG_STATUS_SCENARIO_B)
    }

    /// The choice's two bytes, and Extreme Battle's level, as the
    /// routines that read them see them.
    pub fn difficulty(&self) -> crate::zombie2::Difficulty {
        crate::zombie2::Difficulty {
            hard: self.hard_mode,
            uncensored: self.censorship_off,
            level: self.vars[VAR_EX_LEVEL] as i16,
        }
    }

    /// Whether a script holds the player's input, or a door has just handed
    /// back: the original's first tick of play after a door still has
    /// `Xa_play`: voice `no` of bank `stage` (a room's stage, or 0), for the
    /// character in play, and `fg_status`'s `0x20` while it sounds.
    pub fn xa_play(&mut self, stage: u8, no: u8) {
        let player = u8::from(self.flag(STATUS_BANK, STATUS_PLAYER));
        self.voice.request = Some(format!("voice/{player}/{stage:02}_{no:02x}.wav"));
        self.set_flag(STATUS_BANK, STATUS_VOICE, 1);
    }

    /// `fg_stop` at `0xEF000000`, input bit included, when `Pad_set` maps the
    /// pad, so a direction held through the door moves the player a tick
    /// later ([`Self::door_key_stop`]).
    pub fn input_stopped(&self) -> bool {
        self.flag(STOP_BANK, STOP_INPUT) || self.door_key_stop
    }

    /// `fg_stop`'s `0x1000000` as it stands: `Game_loop` tests it after the
    /// scripts, before it takes START or the map key.
    pub fn input_stop_raised(&self) -> bool {
        self.flag(STOP_BANK, STOP_INPUT)
    }

    pub fn set_input_stop(&mut self, stopped: bool) {
        self.set_flag(STOP_BANK, STOP_INPUT, u8::from(stopped));
    }

    /// The `em` and `es` trace fields: a character's position, facing and
    /// motion.
    /// The zombies in play: the oracle's `zm` field.
    pub fn zombie_trace(&self) -> String {
        let rows: Vec<String> = self
            .characters
            .0
            .iter()
            .enumerate()
            .filter_map(|(slot, character)| {
                let character = character.as_deref()?;
                let zombie = character.zombie.as_ref()?;
                if character.be_flg & 1 == 0 {
                    return None;
                }
                let (routine, motion) = character.work.trace_fields();
                let [x, y, z] = character.body.pos;
                Some(format!(
                    "{slot}:{},{x},{y},{z},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                    character.id,
                    character.body.angle & 0x0FFF,
                    routine[0],
                    routine[1],
                    motion[0],
                    motion[1],
                    motion[2],
                    motion[3],
                    motion[4],
                    character.work.kind,
                    zombie.life,
                    motion[6],
                    motion[7],
                    motion[8],
                ))
            })
            .collect();
        if rows.is_empty() {
            "-".to_string()
        } else {
            rows.join(";")
        }
    }

    /// The parts of the zombies in play that are hidden or coloured: the
    /// oracle's `zp` field. Each is the slot, the mask of the parts of
    /// `0..Parts_num` that `Be_flg` doesn't draw, part 0's `Poly_rgb`, and the
    /// wrapping sum of every part's.
    pub fn zombie_parts_trace(&self) -> String {
        let rows: Vec<String> = self
            .characters
            .0
            .iter()
            .enumerate()
            .filter_map(|(slot, character)| {
                let character = character.as_deref()?;
                let zombie = character.zombie.as_ref()?;
                let count = usize::from(zombie.parts_num);
                if character.be_flg & 1 == 0 || count == 0 {
                    return None;
                }
                let mask = if count >= 32 {
                    u32::MAX
                } else {
                    (1 << count) - 1
                };
                let mut hidden = character.work.hidden_parts & mask;
                // The licker's tongue is drawn only while it's out
                // (`tongue_move` sets its `Be_flg`).
                if zombie
                    .licker
                    .as_ref()
                    .is_some_and(|licker| licker.tongue_weights().is_none())
                {
                    hidden |= 1 << crate::zombie2::licker::TONGUE_PART;
                }
                let colours = &character.work.part_rgb[..count];
                if hidden == 0
                    && colours
                        .iter()
                        .all(|&rgb| rgb == crate::player2::DEFAULT_PART_RGB)
                {
                    return None;
                }
                let sum = colours
                    .iter()
                    .fold(0u32, |sum, &rgb| sum.wrapping_add(rgb & 0x00FF_FFFF));
                Some(format!(
                    "{slot}:{hidden:x},{:06x},{sum:x}",
                    colours[0] & 0x00FF_FFFF
                ))
            })
            .collect();
        if rows.is_empty() {
            "-".to_string()
        } else {
            rows.join(";")
        }
    }

    /// Where the parts of the enemies that place their own
    /// ([`crate::zombie2::places_own_parts`]) hang from their parents: the
    /// oracle's `zo` field. Each is the slot, then the place of every part
    /// from part 1 on, x, y and z in turn.
    pub fn zombie_offsets_trace(&self) -> String {
        let rows: Vec<String> = self
            .characters
            .0
            .iter()
            .enumerate()
            .filter_map(|(slot, character)| {
                let character = character.as_deref()?;
                let zombie = character.zombie.as_ref()?;
                if character.be_flg & 1 == 0
                    || !crate::zombie2::places_own_parts(character.id)
                    || zombie.part_places.len() < 2
                {
                    return None;
                }
                let places: Vec<String> = zombie.part_places[1..]
                    .iter()
                    .flatten()
                    .map(i16::to_string)
                    .collect();
                Some(format!("{slot}:{}", places.join(",")))
            })
            .collect();
        if rows.is_empty() {
            "-".to_string()
        } else {
            rows.join(";")
        }
    }

    /// Where each zombie in play is heading: the oracle's `zd` field, the
    /// slot and `Dest` (`+0x1c4`, `+0x1c6`). `Root_ck` writes it. Neither
    /// `Sce_em_set` nor `Em10_Init` does: the new work is allocated at
    /// `Mem_top`, so it starts as whatever last sat at that address.
    pub fn zombie_dest_trace(&self) -> String {
        let rows: Vec<String> = self
            .characters
            .0
            .iter()
            .enumerate()
            .filter_map(|(slot, character)| {
                let character = character.as_deref()?;
                character.zombie.as_ref()?;
                if character.be_flg & 1 == 0 {
                    return None;
                }
                let [x, z] = character.work.dest;
                Some(format!("{slot}:{x},{z}"))
            })
            .collect();
        if rows.is_empty() {
            "-".to_string()
        } else {
            rows.join(";")
        }
    }

    /// Each live work in an enemy slot and its `Root_ck` turn (`+0x150`):
    /// the oracle's `rc` field, `slot:id,turn`. A zombie's is its own, a
    /// scene character's its work's.
    pub fn root_turn_trace(&self) -> String {
        let rows: Vec<String> = self
            .characters
            .0
            .iter()
            .enumerate()
            .take(SPLAYER_SLOT)
            .filter_map(|(slot, character)| {
                let character = character.as_deref()?;
                if character.be_flg & 1 == 0 {
                    return None;
                }
                let turn = character
                    .zombie
                    .as_ref()
                    .map_or(character.work.root_turn, crate::zombie2::Zombie::root_turn);
                Some(format!("{slot}:{},{turn}", character.id))
            })
            .collect();
        if rows.is_empty() {
            "-".to_string()
        } else {
            rows.join(";")
        }
    }

    pub fn character_trace(&self, slot: usize) -> Option<[i32; 16]> {
        let character = self.characters.0.get(slot)?.as_deref()?;
        if character.zombie.is_some() {
            return None;
        }
        let (routine, motion) = character.work.trace_fields();
        let [x, y, z] = character.body.pos;
        Some([
            i32::from(character.id),
            x,
            y,
            z,
            i32::from(character.body.angle & 0x0FFF),
            i32::from(routine[0]),
            i32::from(routine[1]),
            motion[0],
            motion[1],
            motion[2],
            motion[3],
            motion[4],
            motion[5],
            motion[6],
            motion[7],
            motion[8],
        ])
    }

    /// The `spe` field: what the partner's `Spl_enemy_ck` left. The cache's
    /// three distances and the slots it listed (`-` for none), then, after a
    /// `|`, each zombie in play as its slot, `L_spl` in hex and, if listed,
    /// `Dir_spl`.
    pub fn partner_enemy_trace(&self) -> String {
        let [d0, d1, d2] = self.nearest_dist;
        let [s0, s1, s2] = self
            .nearest_slots
            .map(|slot| slot.map_or("-".to_string(), |slot| slot.to_string()));
        let rows: Vec<String> = self
            .characters
            .0
            .iter()
            .enumerate()
            .take(SPLAYER_SLOT)
            .filter_map(|(slot, character)| {
                let character = character.as_deref()?;
                character.zombie.as_ref()?;
                if character.be_flg & 1 == 0 {
                    return None;
                }
                Some(if character.l_spl & crate::partner2::L_SPL_LISTED != 0 {
                    format!("{slot}:{:x},{}", character.l_spl, character.dir_spl)
                } else {
                    format!("{slot}:{:x}", character.l_spl)
                })
            })
            .collect();
        let rows = if rows.is_empty() {
            "-".to_string()
        } else {
            rows.join(";")
        };
        format!("{d0},{d1},{d2},{s0},{s1},{s2}|{rows}")
    }

    /// The `spc` field: the partner's climb and water words, `-` with no
    /// character there. `Water` (`+0x10C`), `nFloor` (`+0x106`), `Damage_cnt`
    /// (`+0x1D3`) and `Be_flg`'s 4.
    pub fn partner_climb_trace(&self) -> String {
        let Some(character) = self
            .characters
            .0
            .get(SPLAYER_SLOT)
            .and_then(|character| character.as_deref())
            .filter(|character| character.zombie.is_none() && character.id >= 0x40)
        else {
            return "-".to_string();
        };
        let work = &character.work;
        format!(
            "{},{},{},{}",
            work.water,
            work.floor,
            work.damage_cnt,
            character.be_flg & crate::partner2::BE_CLIMBING
        )
    }

    /// The `spl` field: `splayer_work`'s own words for `Spl_Auto`, `-` with no
    /// character there. `Type`, the follow point, its state, distance and
    /// wall turn, the wall and touch counts, the wait, `Timer0` to `Timer3`,
    /// `Dest`, the life, `Sca_info`'s 1, `Root_ck`'s turn,
    /// `Spl_pos_ck_timer`, `Neck_flg` and `At_em_flg`, which only the
    /// player's `Oba_ck_em2` writes and so is 0 here.
    pub fn partner_trace(&self) -> String {
        let Some(character) = self
            .characters
            .0
            .get(SPLAYER_SLOT)
            .and_then(|character| character.as_deref())
            .filter(|character| character.zombie.is_none() && character.id >= 0x40)
        else {
            return "-".to_string();
        };
        let Some(p) = character.partner.as_deref() else {
            return "-".to_string();
        };
        let [dest_x, dest_z] = character.work.dest;
        format!(
            "{:x},{},{},{:x},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:x},0",
            character_kind(character),
            p.soba[0],
            p.soba[1],
            p.state,
            p.dist,
            p.turn,
            p.stuck,
            p.touch,
            p.wait,
            p.timer0,
            p.timer1,
            p.timer2,
            p.timer3,
            dest_x,
            dest_z,
            p.life,
            p.max_life,
            u8::from(p.sca_hit),
            p.root_cnt,
            self.spl_pos_ck_timer,
            character.work.neck.flags,
        )
    }

    /// `Player_move` returns at once, its poison included, under `fg_stop`'s
    /// top bit, which a door the scripts opened this tick has raised by the
    /// original's next pass ([`Self::script_door`]).
    pub fn player_move_stopped(&self) -> bool {
        self.script_door_stops(0) || self.player_stopped()
    }

    /// Whether a door the scripts opened this tick holds `fg_stop`'s bit
    /// `index` up: it raised it, unless a later task of the same pass has
    /// lowered it since. Room 401's event 12 runs its `set 2, 1, 0` on every
    /// tick of its scene, and the partner walks on through the door's tick.
    fn script_door_stops(&self, index: u8) -> bool {
        self.script_door && self.door_stops_lowered & (0x8000_0000 >> index) == 0
    }

    /// `fg_stop`'s second bit keeps `splayer_work` from running, and its third
    /// the enemy slots. A door the scripts opened this tick has raised them all
    /// before the enemies' pass ([`Self::script_door`]).
    pub fn character_stopped(&self, slot: usize) -> bool {
        let index = if slot == SPLAYER_SLOT { 1 } else { 2 };
        self.script_door_stops(index) || self.flag(STOP_BANK, index)
    }

    pub fn enemies_stopped(&self) -> bool {
        self.flag(STOP_BANK, 2)
    }

    pub fn set_enemies_stopped(&mut self, stopped: bool) {
        self.set_flag(STOP_BANK, 2, u8::from(stopped));
    }

    /// `fg_stop`'s top bit, which keeps `Player_move` from running.
    /// The end of `Pad_set`: a stop leaves only some of the keys, and the
    /// tick it ends on raises none of them.
    pub fn set_key(&mut self, word: u16) {
        let stopped = self.input_stopped();
        let key = if stopped {
            word & crate::player2::KEYS_IN_A_STOP
        } else {
            word
        };
        let previous = if self.key_was_stopped && !stopped {
            key
        } else {
            self.key
        };
        self.key_trg = (previous ^ key) & key;
        self.key = key;
        self.key_was_stopped = stopped;
    }

    /// Before this tick's [`Self::set_key`]: whether it will raise no
    /// `Key_trg`, being the first after a stop (`0x689B3C`).
    pub fn presses_lost(&self) -> bool {
        self.key_was_stopped && !self.input_stopped()
    }

    /// `Key = 0xFFFF`, as the press that turns a message's page, answers it or
    /// closes it leaves it (`Mess_disp`, `0x4C8DCE`; `Branch_disp`,
    /// `0x4C9593`): the next `Pad_set` finds no key newly down, and what is
    /// held keeps working.
    pub fn forget_presses(&mut self) {
        self.key = 0xFFFF;
    }

    pub fn player_stopped(&self) -> bool {
        self.flag(STOP_BANK, 0)
    }

    /// `fg_stop`'s `0x10000000`, which `Esp_move` tests: only the kinds that
    /// move under a stop move.
    pub fn effects_stopped(&self) -> bool {
        self.flag(STOP_BANK, STOP_EFFECTS)
    }

    /// `fg_stop & 0x2000000` where `Sce_Event` (`0x4E9800`) tests it, whoever
    /// raised it: a script's message, the status screen's room ticks or a
    /// door's hand-back.
    pub(crate) fn events_stopped(&self) -> bool {
        self.areas_stopped || self.objects_key_stop || self.flag(STOP_BANK, STOP_SCHEDULER)
    }

    /// `fg_stop`, for `Die`.
    pub(crate) fn fg_stop_mut(&mut self) -> &mut u32 {
        &mut self.banks[usize::from(STOP_BANK)][0]
    }

    /// `Sce_work_clr`'s `fg_tick`, which is the room bank's second word: the
    /// flags a walk's end raises for one pass of the scripts.
    /// `Sce_se_set`: choose the room's enemy bank from its enemies' sound types,
    /// and mark who plays the bank's second half.
    pub fn sce_se_set(&mut self) {
        let chosen = crate::se2::enemy_bank(self.sound_types);
        self.enemy_bank = chosen.map(|(bank, _)| bank);
        let Some((_, swapped)) = chosen else {
            return;
        };
        for character in self.characters.0.iter_mut().flatten() {
            if character.be_flg & 1 != 0
                && crate::se2::second_half(character.sound_type, self.sound_types, swapped)
            {
                character.be_flg |= 0x2000;
            }
        }
    }

    /// The oracle's `fguse` (`fg_use`'s four words as their bytes), `scv`
    /// (variables 0 to 3) and `atsce` (the player's `At_sce_no`), what
    /// `Sce_work_clr` and `Sce_work_clr_at` reset.
    pub fn script_work_trace(&self) -> String {
        let fg_use: String = self.banks[usize::from(FG_USE_BANK)][..4]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let vars = self.vars[..4]
            .iter()
            .map(|var| format!("{var:04x}"))
            .collect::<Vec<_>>()
            .join(",");
        format!("fguse={fg_use} scv={vars} atsce={:02x}", self.player.at_sce)
    }

    /// The cut a sound is placed from: the one a script's `se_on` saw, or
    /// else the live `scd_var_cut` ([`Self::var_cut`]). `None` is the tick's
    /// cut.
    pub fn placement_cut(&self, placed: Option<u8>) -> Option<u8> {
        placed.or(self.var_cut)
    }

    /// `Sce_work_clr` (`0x4E3DA0`), at the end of every `Sce_scheduler_main`
    /// pass and before a room's init scripts: variables 0 to 3 go back to
    /// `0xFFFF`, and `fg_tick` and `fg_use`'s four words to 0, so a USE's
    /// item, an area's key item and the areas the player was in last one
    /// pass. `Mizu_div_ctr` goes to 0 too: the draw may divide the water's
    /// cells again ([`WaterDiv`]).
    pub fn sce_work_clr(&mut self) {
        self.vars[..4].fill(0xFFFF);
        self.water_div.drawn = 0;
        if let Some(words) = self.banks.get_mut(usize::from(ROOM_BANK)) {
            words[1] = 0;
        }
        if let Some(words) = self.banks.get_mut(usize::from(FG_USE_BANK)) {
            words[..4].fill(0);
        }
        for flag in std::mem::take(&mut self.unmodelled_arrivals) {
            self.raise_room_flag(flag);
        }
    }

    /// `Sce_work_clr_at` (`0x4E3DE0`), after [`Self::sce_work_clr`] at the
    /// end of `Sce_scheduler_main`'s pass: the player and every enemy in play
    /// forget their area, so a script sees only the one the last `Sce_at`
    /// found them in. The partner isn't in its walk.
    pub fn sce_work_clr_at(&mut self) {
        self.player.at_sce = NO_AREA;
        // `enemy_work` (`0x98A114`) starts past `splayer_work` (`0x98A110`):
        // the partner keeps its last area.
        for (slot, character) in self.characters.0.iter_mut().enumerate() {
            if slot != SPLAYER_SLOT
                && let Some(character) = character.as_deref_mut()
                && character.be_flg & 1 != 0
            {
                character.area = NO_AREA;
            }
        }
    }

    /// `Flg_on(&fg_room, ...)`, a finished scripted walk's.
    pub fn raise_room_flag(&mut self, flag: u8) {
        self.set_flag(ROOM_BANK, flag, 1);
    }

    /// `pTbefore_func`, which `Game_loop` calls just before each `Joint_trans2`.
    pub fn tick_before(&mut self) {
        for character in self.characters.0.iter_mut().flatten() {
            if character.be_flg & 1 == 0 {
                continue;
            }
            let Some(zombie) = character.zombie.as_mut() else {
                continue;
            };
            if let Some(licker) = zombie.licker.as_mut() {
                if character.work.routine[0] == 0 {
                    // `Em22_Init` sets the function, and hasn't run: its
                    // first tick was a stopped one. (The draw that tick, with
                    // its parts not posed yet, isn't kept: its first drool
                    // after it is at 0.)
                    continue;
                }
                licker.latch_undriven();
                crate::zombie2::licker::before(
                    licker,
                    zombie.life,
                    &mut character.be_flg,
                    &mut self.rnd,
                    &mut self.effects,
                );
            }
        }
    }

    /// `Esp_move`: its draws come from the game's stream, and its sounds join the rest.
    ///
    /// `player` is the player's place, angle and life, for what an effect
    /// follows and hits.
    /// [`Self::tick_effects`] under `fg_stop`'s `0x10000000` or not,
    /// whatever the bank holds now: a get-item window's frame
    /// ([`crate::game::GameState::re2_item_get_effects_frame`]).
    pub fn tick_effects_as(
        &mut self,
        stopped: bool,
        sca: Option<&crate::state::Sca>,
        player: Option<([i32; 3], u16, &mut i16)>,
    ) {
        let held = self.flag(STOP_BANK, STOP_EFFECTS);
        self.set_flag(STOP_BANK, STOP_EFFECTS, u8::from(stopped));
        self.tick_effects(sca, player);
        self.set_flag(STOP_BANK, STOP_EFFECTS, u8::from(held));
    }

    pub fn tick_effects(
        &mut self,
        sca: Option<&crate::state::Sca>,
        player: Option<([i32; 3], u16, &mut i16)>,
    ) {
        self.draw_works(sca, player.as_ref().map(|(pos, angle, _)| (*pos, *angle)));
        self.tick_esp_move(sca, player);
    }

    /// `Game_loop`'s draw of the works in play, on every tick that draws,
    /// START's and a stopped one too: each has its `Ground` found, then its
    /// parts placed. `player` is where the player stands.
    pub fn draw_works(&mut self, sca: Option<&crate::state::Sca>, player: Option<([i32; 3], u16)>) {
        self.find_grounds(sca, player.map(|(_, angle)| angle));
        // The draw composes the player's parts where the pushes and the
        // scripts left the body, before the enemies' `Joint_trans2` reads
        // part 0 for a pulled arm.
        if let Some((pos, angle)) = player {
            crate::player2::move_parts(&mut self.player, pos, angle);
            if self.player.be_flg & 1 != 0 {
                self.player.keep_kage();
            }
        }
        self.tick_parts_down(sca);
    }

    /// `Ground` of each work with `Be_flg`'s bit 0, and the place its draw
    /// lights it from ([`crate::player2::Work::lit_at`]), whatever its `Type` or
    /// `fg_stop` hold of it: `Sca_ck_hit` with the room's objects under its
    /// shadow's `pPos` ([`crate::player2::Work::ground`]). What `pPos` points
    /// at is mostly a part's `Workm`, which the draw composes only after.
    fn find_grounds(&mut self, sca: Option<&crate::state::Sca>, facing: Option<u16>) {
        let objects = &self.effects.object_records;
        if let Some(angle) = facing
            && self.player.be_flg & 1 != 0
        {
            self.player.lit_at = Some(self.player.kage_at);
            self.player.find_ground(sca, objects, angle);
        }
        for character in self.characters.0.iter_mut().flatten() {
            let character = character.as_mut();
            if character.be_flg & 1 == 0 {
                continue;
            }
            let at = match &character.zombie {
                Some(zombie) => {
                    let part = zombie.kage_part(character.id, character.work.kind);
                    // One on a part of the player's has its own place there in
                    // `Pos` until the draw turns it into the room's.
                    let pos = character.work.super_local;
                    zombie.ground_place(part, pos.unwrap_or(character.body.pos))
                }
                None => character.work.kage_at,
            };
            let mask = crate::character2::ground_mask(character.id);
            let ground = crate::objects::sca_ck_hit(sca, objects, at, 0, mask).height as i16;
            character.work.ground = ground;
            match &mut character.zombie {
                Some(zombie) => {
                    let part0 = zombie.ground_place(Some(0), character.body.pos);
                    character.work.lit_at = Some(part0);
                    if let Some(licker) = zombie.licker.as_mut()
                        && character.work.routine[0] != 0
                    {
                        licker.size_shadow(part0, ground);
                    }
                }
                // Its own tick has composed the parts already.
                None => {
                    character.work.lit_at = Some(character.work.kage_at);
                    character.work.keep_kage();
                }
            }
        }
    }

    /// The mirror the room has now ([`MIRROR_STATUS`]).
    pub(crate) fn room_mirror(&self) -> Option<Mirror> {
        self.flag(STATUS_BANK, MIRROR_STATUS).then_some(self.mirror)
    }

    /// The cut on screen, whose view (`DWORD_00988630`) the draw pass tests:
    /// only `Swap_Cbuff` moves it on, after the draw.
    pub(crate) fn drawn_cut(&self) -> usize {
        self.view_cut.unwrap_or(usize::from(self.shown_cut))
    }

    /// Before [`Self::tick_effects`]: the view its bodies are drawn through,
    /// and the mirror they may be drawn in.
    pub(crate) fn set_shown_view(&mut self, room: &crate::state::RoomState) {
        self.shown_view = room.shown_view(self.drawn_cut());
        self.shown_mirror = self.seen_mirror(room);
    }

    /// The room's mirror, and the camera of the script's cut (`scd_var_cut`)
    /// that `Mirror_in_view` goes by.
    fn seen_mirror(&self, room: &crate::state::RoomState) -> Option<(Mirror, [i32; 3])> {
        let cut = room.cuts.get(usize::from(self.scd_var_cut()))?;
        Some((self.room_mirror()?, cut.pos))
    }

    /// `Eff_sprt_trans`, the frame's draw of the effects after `Esp_move`, for
    /// what it does to them: [`crate::esp2::Effects::drop_past_buffer`]. It
    /// tests the view of the cut on screen ([`Self::drawn_cut`]) and what the
    /// room's mirror shows ([`Self::seen_mirror`]).
    pub(crate) fn draw_effects(&mut self, room: &crate::state::RoomState) {
        let cut = self.drawn_cut();
        let mirror = self.seen_mirror(room);
        let reflected = |at: [i32; 3]| {
            mirror.is_some_and(|(mirror, camera)| crate::esp2::mirror_shows(camera, mirror, at))
        };
        self.effects.drop_past_buffer(
            (self.room_mirror()).map(|_| &reflected as &dyn Fn([i32; 3]) -> bool),
            |x, z| room.in_view_of_cut(cut, x, z).unwrap_or(false),
        );
    }

    /// `Joint_trans2`, which comes just before `Esp_move` in the draw pass,
    /// makes `Parts_down`'s calls: the zombies' thrown parts fall. A body in
    /// the room's mirror goes through `Joint_trans2` again for its reflection
    /// (`Mirror_trans`), so its parts move twice.
    pub fn tick_parts_down(&mut self, sca: Option<&crate::state::Sca>) {
        let root = self
            .player
            .parts
            .first()
            .copied()
            .flatten()
            .or(self.player.root);
        for (slot, character) in self.characters.0.iter_mut().enumerate() {
            let Some(character) = character.as_deref_mut() else {
                continue;
            };
            let Some(zombie) = character.zombie.as_mut() else {
                // Part `Neck_no` as the draw left it: a script or an object
                // may have moved the body since its routine placed the head.
                if character.be_flg & 1 != 0 {
                    let work = &mut character.work;
                    let neck = (work.neck.joint).map_or(crate::player2::NECK_JOINT, usize::from);
                    let part = work.parts.get(neck).copied().flatten();
                    work.neck.workm = part.map(|part| part.t).or(work.neck.position);
                }
                continue;
            };
            // The draw pass ends a body's turn with `Old_x` to `Old_z`,
            // which are words.
            if character.be_flg & 1 != 0 {
                zombie.old_drawn = Some(character.body.pos.map(|at| i32::from(at as i16)));
                // A body on a part of the player's isn't placed by its `Pos`.
                if character.be_flg & 0x300_0000 != 0x300_0000 {
                    zombie.place_drawn(&character.body, &character.work);
                }
            }
            let [x, _, z] = character.body.pos;
            let view = self.shown_view;
            let out_of_view = character.be_flg & 0x80000 != 0
                || view.is_some_and(|view| !view.contains_signed(x, z));
            if character.be_flg & 1 != 0 {
                zombie.place_by_size(character.id, out_of_view, &character.work);
            }
            zombie.compose_pulled(root);
            let of = crate::zombie2::DrawnBody {
                slot: slot as u8,
                be_flg: character.be_flg,
                facing: character.body.angle,
                out_of_view,
                view,
            };
            let (rnd, effects) = (&mut self.rnd, &mut self.effects);
            zombie.parts_down(&mut character.work, &of, rnd, effects, sca);
            if character.be_flg & 1 != 0
                && self
                    .shown_mirror
                    .is_some_and(|(mirror, camera)| mirror.shows_body(camera, character.body.pos))
            {
                zombie.reflected_parts_down(&mut character.work, &of, rnd, effects, sca);
            }
            // The pass goes by a body that is out of play.
            if character.be_flg & 1 != 0 {
                zombie.keep_draw();
            }
        }
    }

    /// A script's kill of the waiting calls `taken` names: each is noted
    /// with how many calls wait now ([`Self::pending_esprs`]).
    fn kill_pending_esprs(&mut self, taken: impl Fn(&EsprCall, Option<EsprMatrix>) -> bool) {
        let asked = self.pending_esprs.len();
        for pending in &mut self.pending_esprs {
            if pending.killed_at.is_none() && taken(&pending.call, pending.matrix) {
                pending.killed_at = Some(asked);
            }
        }
    }

    /// How many waiting calls no kill has taken, for the tests.
    #[cfg(test)]
    fn pending_esprs_left(&self) -> usize {
        let left = self.pending_esprs.iter();
        left.filter(|pending| pending.killed_at.is_none()).count()
    }

    /// The own `M` (`+0x24`) of the work in `slot`: its place is `Pos` itself.
    fn work_own_m(&self, slot: usize) -> Option<crate::player2::Matrix> {
        let character = self.characters.0.get(slot)?.as_deref()?;
        let drawn = character.zombie.as_ref().and_then(|z| z.last_turn());
        Some(crate::player2::Matrix {
            m: drawn.unwrap_or_else(|| character.work.body_rotation(character.body.angle)),
            t: character.body.pos,
        })
    }

    /// The parts' `Workm` that this tick's `Joint_trans2` leaves, for the
    /// effects on a part ([`crate::esp2::Effects::anchors`]): the player's as
    /// its move and the pushes left them, an enemy's as its run and
    /// `Parts_down` did. A part that has none keeps the last matrix its slots
    /// took, as the original's pointer does. A body's own `M` is where the
    /// body is now, `M`'s place being `Pos` itself; `player` is the player's.
    fn anchor_matrices(
        &self,
        player: Option<[i32; 3]>,
    ) -> Vec<(crate::esp2::Anchor, crate::player2::Matrix)> {
        use crate::esp2::{Body, OWN_M};
        self.effects
            .anchors_in_use()
            .into_iter()
            .filter_map(|anchor| {
                let part = usize::from(anchor.part);
                let matrix = match anchor.body {
                    Body::Player if anchor.part == OWN_M => self
                        .player
                        .drawn_turn
                        .zip(player)
                        .map(|(m, t)| crate::player2::Matrix { m, t }),
                    Body::Partner if anchor.part == OWN_M => self.work_own_m(SPLAYER_SLOT),
                    Body::Enemy(slot) if anchor.part == OWN_M => self.work_own_m(usize::from(slot)),
                    Body::Player => self.player.parts.get(part).copied().flatten(),
                    Body::Partner => self
                        .characters
                        .0
                        .get(SPLAYER_SLOT)
                        .and_then(Option::as_deref)
                        .and_then(|character| character.work.workm(part)),
                    Body::Enemy(slot) => self
                        .characters
                        .0
                        .get(usize::from(slot))
                        .and_then(Option::as_deref)
                        .and_then(|character| match character.zombie.as_ref() {
                            Some(zombie) => zombie.drawn_part(part),
                            // A scene's character, which a script's effect
                            // can be on.
                            None => character.work.workm(part),
                        }),
                    Body::Object(slot) => {
                        self.effects.object_worlds.get(usize::from(slot)).copied()
                    }
                }?;
                Some((anchor, matrix))
            })
            .collect()
    }

    /// What the work in `slot` (an enemy's, a scene character's or the
    /// partner's) holds now at the fields of [`crate::heap2::Held`] that are
    /// followed, which its memory keeps past the room for the next work put
    /// there.
    pub(crate) fn work_held(&self, slot: usize) -> Option<crate::heap2::Held> {
        let character = self.characters.0.get(slot)?.as_deref()?;
        let work = &character.work;
        let zombie = character.zombie.as_ref();
        Some(crate::heap2::Held {
            dest: Some(work.dest),
            spd: work.spd.map(Some),
            d_life_u: zombie.is_none().then_some(work.d_life_u),
            motion: Some([work.move_cnt, work.hokan]),
            spit_wait: zombie.and_then(|zombie| crate::zombie2::spit_wait(character.id, zombie)),
            ..Default::default()
        })
    }

    /// The partner as `FUN_004d8260` tests her: `splayer_work` when one
    /// follows (`fg_status`'s `0x10000000`), in play (`Be_flg`'s 1) and with
    /// neither of `Type`'s `0xC000`.
    fn partner_target(&self) -> Option<crate::esp2::Target> {
        if !self.partner_bit() {
            return None;
        }
        let character = self.characters.0.get(SPLAYER_SLOT)?.as_deref()?;
        let words = character.partner.as_deref()?;
        if character.be_flg & 1 == 0 || character_kind(character) & 0xC000 != 0 {
            return None;
        }
        let atd = crate::character2::body_atd(character);
        let own_m = self.work_own_m(SPLAYER_SLOT)?;
        Some(crate::esp2::Target {
            pos: own_m.t,
            turn: own_m.m,
            ofs_y: atd.ofs_y,
            at_h: atd.at_h,
            life: words.life,
            damage_cnt: character.work.damage_cnt,
            be_flg: character.be_flg,
            ..Default::default()
        })
    }

    /// What an effect's hit left of the partner: her life, which comes off
    /// `saved_splayer_health` too, her poison (`BYTE_0098ee7b`'s bit 0), and
    /// `Routine_0` 2, or 3 below 0.
    fn take_partner_target(&mut self, target: crate::esp2::Target) {
        let Some(routine) = target.routine else {
            return;
        };
        let Some(character) = self
            .characters
            .0
            .get_mut(SPLAYER_SLOT)
            .and_then(Option::as_deref_mut)
        else {
            return;
        };
        let Some(words) = character.partner.as_deref_mut() else {
            return;
        };
        let down = words.life.wrapping_sub(target.life);
        words.life = target.life;
        self.partner_life = self.partner_life.wrapping_sub(down);
        self.partner_poisoned |= target.poisoned;
        character.work.routine = [routine, 0, 0, 0];
    }

    /// `Esp_move`: the effects move, only the kinds that move while stopped
    /// under `fg_stop`'s effects bit.
    fn tick_esp_move(
        &mut self,
        sca: Option<&crate::state::Sca>,
        player: Option<([i32; 3], u16, &mut i16)>,
    ) {
        // The last pass's kill by an effect, which `Game_loop` has seen
        // since, as it looks before `Esp_move`.
        self.player.die_start |= std::mem::take(&mut self.player.die_after_effects);
        let atd = self.player.atd;
        // `FUN_004d8260` tests a body in play (`Be_flg`'s bit 0) that isn't
        // held (`Type`'s `0xC000`).
        let in_play = self.player.be_flg & 1 != 0 && self.player.kind & 0xC000 == 0;
        let tested = player.as_ref().filter(|_| in_play);
        let ofs_y = atd.map_or(
            -(crate::character2::player_height(self.pl_id) as i16),
            |atd| atd.ofs_y,
        );
        // `Esp_42` reads the player's work itself, in play or held.
        if let Some((pos, ..)) = &player {
            self.effects.player_y = (pos[1], ofs_y);
        }
        let turn = self.player.drawn_turn;
        self.effects.target = tested.map(|(pos, angle, life)| crate::esp2::Target {
            pos: *pos,
            turn: turn.unwrap_or_else(|| crate::player2::rot_matrix([0, *angle as i16, 0])),
            ofs_y,
            at_h: atd.map_or(crate::character2::player_height(self.pl_id), |atd| atd.at_h),
            life: **life,
            near_death: self.player.near_death,
            damage_cnt: self.player.damage_cnt,
            difficulty: self.difficulty(),
            be_flg: self.player.be_flg,
            ..Default::default()
        });
        self.effects.partner = self.partner_target();
        self.effects.bodies = crate::character2::targets_of(self);
        // `Oba_ck_esp`'s bodies: the player's box (once the player's routine
        // has set it), then the slots in play.
        self.effects.oba = self
            .player
            .atd
            .zip(player.as_ref())
            .map(|(atd, (pos, ..))| crate::zombie2::Oba {
                slot: crate::zombie2::PLAYER_BODY,
                be_flg: self.player.be_flg,
                atd,
                pos: *pos,
            })
            .into_iter()
            .chain(crate::character2::re2_slot_bodies(self))
            .collect();
        self.effects.steam_off = self.flag(COMMON_BANK, 0x76);
        self.effects.spark_target = self.player.spark_target;
        if let Some((pos, angle, _)) = &player {
            crate::player2::move_parts(&mut self.player, *pos, *angle);
        }
        self.effects.anchors = self.anchor_matrices(player.as_ref().map(|(pos, ..)| *pos));
        if std::mem::take(&mut self.player.flame_light) {
            self.effects.gun_light.raise();
        }
        if self.flag(STOP_BANK, STOP_EFFECTS) {
            self.effects.tick_stopped(&mut self.rnd, sca);
        } else {
            self.effects.tick(&mut self.rnd, sca);
        }
        self.effects.bodies.clear();
        self.effects.oba.clear();
        for blast in std::mem::take(&mut self.effects.blasts) {
            let slot = match blast {
                crate::weapon2::BlastEffect::Tested(slot) => slot,
                crate::weapon2::BlastEffect::Hit(hit) => hit.slot,
            };
            let Some(character) = self.characters.0.get_mut(slot).and_then(Option::as_mut) else {
                continue;
            };
            if let Some(mut zombie) = character.zombie.take() {
                crate::zombie2::take_blast(character, &mut zombie, &blast);
                character.zombie = Some(zombie);
            }
        }
        if let (Some(target), Some((.., life))) = (self.effects.target.take(), player) {
            *life = target.life;
            self.player.near_death = target.near_death;
            self.player.damage_cnt = target.damage_cnt;
            self.player.die_after_effects |= target.died;
            if let Some(routine) = target.routine {
                self.player.routine = [routine, 0, 0, 0];
            }
            if target.poisoned {
                self.player.poisoned = true;
                self.player.poison_timer = 0x1E;
            }
        }
        if let Some(target) = self.effects.partner.take() {
            self.take_partner_target(target);
        }
        for (id, pos) in std::mem::take(&mut self.effects.sounds) {
            if let Some(id) = crate::se2::SoundId::decode(id) {
                let pos = pos.map(i32::from);
                self.effect_sounds.push(SoundRequest::new(id, pos));
            }
        }
    }

    /// The bank `Em_dead_flg_on` raises a dead enemy's flag in, the one
    /// `sce_em_set` checks: by the stage and `fg_status`.
    pub fn enemy_flag_bank(&self, stage: u8) -> u8 {
        if stage.saturating_sub(1) < CAMPAIGN_ENEMY_STAGES
            && !self.flag(STATUS_BANK, STATUS_ENEMY_FLAGS)
        {
            ENEMY_BANK
        } else {
            ENEMY_BANK + 1
        }
    }

    /// `player_work`'s table of necks, by `plc_neck`'s number.
    /// Who `Pl_neck` can look at: the second player, then the enemy slots.
    pub fn neck_targets(&self) -> Vec<crate::player2::NeckTarget> {
        if self.enemies == 0 && !self.partner_bit() {
            return Vec::new();
        }
        let slots = std::iter::once(SPLAYER_SLOT).chain(0..SPLAYER_SLOT);
        slots
            .filter_map(|slot| {
                let character = self.characters.0.get(slot)?.as_deref()?;
                (character.be_flg & 1 != 0).then(|| crate::player2::NeckTarget {
                    index: if slot == SPLAYER_SLOT { 1 } else { slot + 2 },
                    // A zombie's changes as it falls.
                    kind: if character.zombie.is_some() {
                        character.work.kind
                    } else {
                        character.kind
                    },
                    pos: character.body.pos,
                    neck: character.neck_place().unwrap_or(character.body.pos),
                    distance: character.distance,
                    // A script character's `Life` is -1: Kendo's is, in room 101,
                    // so the back walk's look (`Lim_dir_ck`) passes him by.
                    // The partner's is hers (`Spl_in45`).
                    life: match (&character.zombie, &character.partner) {
                        (Some(zombie), _) => zombie.life,
                        (None, Some(partner)) => partner.life,
                        (None, None) => -1,
                    },
                    angle: character.body.angle,
                })
            })
            .collect()
    }

    pub fn necks(&self) -> crate::player2::Necks {
        let character = |slot: usize| self.characters.0.get(slot)?.as_deref()?.neck_place();
        std::array::from_fn(|index| match index {
            0 => self.player.neck.position,
            1 => character(SPLAYER_SLOT),
            n => character(n - 2),
        })
    }

    /// `Sce_work_clr_set` (`0x4E3E50`): every room starts with all of its mask
    /// groups on, with `fg_room`'s first word (`0x98EB6C`) clear, so a room's
    /// scripts never see the last room's bits, nor those of an earlier pass of
    /// their own load, with script variables 33 and 34 (`0x98EB26`,
    /// `0x98EB28`) at `0xFFFF`, with no colour change (`0x9813EA`) and no
    /// cell of water to divide (`Mizu_div_max`). `se_vol`'s part of it is
    /// [`SeVol::enter_room`].
    pub fn reset_mask_groups(&mut self) {
        self.colour_changes.clear();
        self.colour_palettes.clear();
        self.water_div = WaterDiv::default();
        self.banks[MASK_BANK..MASK_BANK + MASK_BANKS].fill([u32::MAX; 8]);
        self.banks[usize::from(ROOM_BANK)][0] = 0;
        self.vars[ROOM_VARS[0]] = 0xFFFF;
        self.vars[ROOM_VARS[1]] = 0xFFFF;
    }

    /// An authored write of script variable `index` (a setup's
    /// `set_re2_var`): the variable, and the authoring log's note of it, so
    /// a rerun keeps it even where the boot's first pass wrote the same.
    pub fn author_var(&mut self, index: u8, value: u16) {
        self.vars[usize::from(index)] = value;
        if let Some(log) = self.authored_flags.as_deref_mut() {
            log.vars[usize::from(index)] = true;
        }
    }

    /// `Set_door`'s `scd_var_last_rdt`, as it places the player: the room
    /// the door leaves, `room`, its 1-based stage times 0x100 plus its room.
    pub fn leave_room(&mut self, room: crate::state::RoomId) {
        self.vars[VAR_LAST_RDT] = u16::from(room.re2_stage()) << 8 | u16::from(room.room);
    }

    /// The room's script set-up (`0x4E3F12`, from the room load's
    /// `0x4E42D0`) puts the voice channel back to `xa_vol`'s default.
    pub fn reset_xa_volume(&mut self) {
        self.xa_volume = XA_VOLUME;
    }

    /// `Psp_trans`'s `Flg_ck`: which of a camera's mask groups a script has
    /// left on, as bits for [`crate::mask::group_active`].
    pub fn mask_groups(&self, cut: usize) -> u32 {
        if cut >= MASK_BANKS {
            return u32::MAX;
        }
        (1..=32u8).fold(0, |bits, group| {
            if self.flag((MASK_BANK + cut) as u8, group) {
                bits | 1 << (group - 1)
            } else {
                bits
            }
        })
    }

    /// `fg_status`'s `0x10000000`: the partner is with the player.
    pub fn partner_bit(&self) -> bool {
        self.flag(STATUS_BANK, PARTNER_BIT)
    }

    pub fn set_partner_bit(&mut self, on: bool) {
        self.set_flag(STATUS_BANK, PARTNER_BIT, u8::from(on));
    }

    /// `fg_status`'s `0x2000`: last tick's `Om_move` pushed an object, which
    /// `pl_br_01` turns into the push routine.
    pub fn pushing(&self) -> bool {
        self.flag(STATUS_BANK, PUSH_BIT)
    }

    pub fn set_pushing(&mut self, on: bool) {
        self.set_flag(STATUS_BANK, PUSH_BIT, u8::from(on));
    }

    /// `fg_stop`'s `0x8000000`, which stops `Om_move`. A door the scripts
    /// opened this tick has raised it before the objects' pass
    /// ([`Self::script_door`]).
    pub fn objects_stopped(&self) -> bool {
        self.objects_key_stop
            || self.script_door_stops(OBJECTS_STOP_BIT)
            || self.flag(STOP_BANK, OBJECTS_STOP_BIT)
    }

    pub fn flag(&self, bank: u8, index: u8) -> bool {
        let bit = 0x8000_0000 >> (index & 31);
        if bank == KEY_BANK {
            return self.door_locks[key_word(index)] & bit != 0;
        }
        let Some(words) = self.banks.get(usize::from(bank)) else {
            return false;
        };
        words[usize::from(index >> 5) & 7] & bit != 0
    }

    pub fn set_flag(&mut self, bank: u8, index: u8, op: u8) {
        let word = if bank == KEY_BANK {
            &mut self.door_locks[key_word(index)]
        } else {
            let Some(words) = self.banks.get_mut(usize::from(bank)) else {
                return;
            };
            &mut words[usize::from(index >> 5) & 7]
        };
        let bit = 0x8000_0000 >> (index & 31);
        match op {
            0 => *word &= !bit,
            1 => *word |= bit,
            7 => *word ^= bit,
            _ => {}
        }
        let on = *word & bit != 0;
        if bank == STOP_BANK && index < 32 {
            self.door_stops_lowered &= !bit;
            self.door_stops_lowered |= if on { 0 } else { bit };
        }
        if let Some(log) = self.authored_flags.as_deref_mut() {
            let (written, values) = if bank == KEY_BANK {
                let at = key_word(index);
                (&mut log.written.1[at], &mut log.values.1[at])
            } else {
                let at = usize::from(index >> 5) & 7;
                let bank = usize::from(bank);
                (&mut log.written.0[bank][at], &mut log.values.0[bank][at])
            };
            *written |= bit;
            *values = if on { *values | bit } else { *values & !bit };
        }
    }

    /// The tick a door hands back on, if this is it: `fg_stop`'s `0xEF000000`
    /// is up through it, for `Om_move`, and into the next tick's `Pad_set`,
    /// and `Set_door`'s last step has just run.
    pub fn door_hand_back(&mut self) -> bool {
        if !std::mem::take(&mut self.door_settling) {
            return false;
        }
        self.door_key_stop = true;
        self.objects_key_stop = true;
        self.door_end_status();
        true
    }

    /// `Set_door`'s last step (`0x4C0840`, case 0xB), the tick after the
    /// door's animation ended: `fg_status`'s `0x400000`, which the room's load
    /// pass raised (`set(1, 9, 1)` ahead of a film: room 505's train leaving,
    /// room 108's arrival from 107 in scenario B), is taken. The original also
    /// turns the room's picture off for that tick (`Bg_set_mode(2, 0)`), under
    /// the black the arrival is still drawn in, so the port doesn't.
    pub fn door_end_status(&mut self) {
        self.set_flag(STATUS_BANK, DOOR_END_NO_PICTURE, 0);
    }

    /// The run's own effects volume in percent: 100 where the game was given
    /// none, as `Init_system` sets it.
    fn run_sfx_vol(&self) -> u8 {
        self.volumes.map_or(100, |[_, effects]| effects)
    }

    /// `Sfx_vol` (`0x693C48`) in percent: the run's effects volume as the
    /// scripts' `se_vol` has lowered it. `SsSetVol` scales every effect's
    /// level by it, and `Snd_se_on`, `Snd_se_enem` and `Snd_se_walk` play
    /// nothing while it is 0.
    pub fn sfx_vol(&self) -> u8 {
        (u32::from(self.run_sfx_vol()) * u32::from(self.se_vol.now) / 100) as u8
    }

    /// What `SsSetVol` (`0x434AB0`) makes of an effect's level `volume`
    /// under [`Self::sfx_vol`], up to 0x7F, ahead of the curve. The level is
    /// scaled before it is held to 0x7F, so one from a stray tone
    /// ([`crate::se2::unplaced_level`]) stays at full.
    pub fn se_vol_level(&self, volume: u16) -> u8 {
        scaled_level(volume, self.sfx_vol())
    }

    /// Whether `room` (stage and room) is one of [`LAB_LIGHT_ROOMS`] with the
    /// green light on: `fg_status`'s `0x80000`, or a picture lit before.
    pub fn lab_lit(&self, room: RoomId) -> bool {
        room.re2_stage() == 6
            && LAB_LIGHT_ROOMS.contains(&room.room)
            && (self.lab_light || self.flag(STATUS_BANK, STATUS_LAB_LIGHT))
    }

    /// What `Bg_load` (`0x4C4700`) and `Psp_set` (`0x4DD120`) add to each
    /// channel of `room`'s picture and masks. They add 0x20 to every one in
    /// room 60D when `FUN_00442e40` reads `Marni`'s 0x6000, which it doesn't
    /// under the recordings' renderer (`fade_adjust_held`).
    pub fn picture_light(&self, room: RoomId) -> [u8; 3] {
        if self.lab_lit(room) && !self.unlit_view {
            [0, 0x10, 0]
        } else {
            [0; 3]
        }
    }

    /// `Get_rgb2` (`0x5033F0`): a character's part or an object of colour
    /// `rgb` (`0x00BBGGRR`) under the lab's green light.
    pub fn lab_rgb(&self, room: RoomId, rgb: u32) -> u32 {
        if !self.lab_lit(room) {
            return rgb;
        }
        let less = |shift: u32| (rgb >> shift & 0xFF).saturating_sub(0x10) << shift;
        less(16) | rgb & 0xFF00 | less(0)
    }

    /// [`Re2State::lab_rgb`] of a body's parts, by part. `ko_joint_trans2`
    /// asks for it, so the part in `skin` (a bit for each) keeps its colour:
    /// `Jh_sort` (`0x4B4E70`) and `Aida_Jh_sort` (`0x4B4DC0`) draw it.
    pub fn lab_parts(&self, room: RoomId, rgb: [u32; 32], skin: u32) -> [u32; 32] {
        std::array::from_fn(|part| match skin >> part & 1 {
            0 => self.lab_rgb(room, rgb[part]),
            _ => rgb[part],
        })
    }

    /// `Swap_Cbuff`'s part in the lab's light, once a tick with `cut` on
    /// screen and whether it was just loaded: whether the light has the
    /// picture loaded again, as `Swap_Cbuff` does for room 60A's camera 0.
    pub fn step_lab_light(&mut self, room: RoomId, cut: usize, loaded: bool) -> bool {
        if !self.lab_lit(room) {
            self.unlit_view = true;
            return false;
        }
        let again = !loaded
            && self.unlit_view
            && room.room == 0x0A
            && cut == 0
            && self.flag(STATUS_BANK, STATUS_LAB_LIGHT);
        self.unlit_view &= !loaded && !again;
        self.lab_light |= !self.unlit_view;
        again
    }

    /// `Set_room`'s case 0 (`0x4DE931`), on every room load, ahead of the
    /// clear: `fg_status &= 0xFFF04000`, `fg_rbj_set = 0`, the background's
    /// scroll (`0x98E78C`) at 0, and the player off any object (`pOn_om`,
    /// `+0x1E4`, and `Status_flg`'s `0x0600`). Only word 0 of each bank is
    /// the global.
    pub fn enter_room_status(&mut self) {
        self.unlit_view = false;
        self.banks[usize::from(STATUS_BANK)][0] &= SET_ROOM_STATUS_KEEP;
        self.banks[usize::from(RBJ_BANK)][0] = 0;
        self.rbj_dropped = None;
        self.scroll = 0;
        self.player.on_object = None;
        self.player.leave_object();
    }
}

/// `Flg_addr[31]` is `fg_key` (`0x98ED2C`): the doors' lock bits, the
/// words [`Re2State::door_locks`] holds, so a script's `ck 31:n` and `set
/// 31:n` read and raise the bits a door's lock byte names.
/// The flag banks, then `fg_key` (bank 31).
pub type FlagWords = ([[u32; 8]; BANKS], [u32; 2]);

/// The scripts' hold on the effects volume, each part in percent of the run's
/// own, which the player may change meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeVol {
    /// `Sfx_vol` now.
    now: u8,
    /// `Se_tmp0`'s byte: the volume the next `se_vol` puts back, `None` while
    /// it is free (0xFF).
    kept: Option<u8>,
    /// [`Self::now`] as the room's load found it, for a load whose init runs
    /// a second time.
    entered: u8,
}

impl Default for SeVol {
    fn default() -> Self {
        Self {
            now: 100,
            kept: None,
            entered: 100,
        }
    }
}

impl SeVol {
    /// `Se_vol` (`0x4E84E0`), the script's `se_vol(percent)`: a toggle. With
    /// `Se_tmp0`'s byte free it keeps the volume there and makes it `percent`
    /// of itself; the next call puts the kept volume back and frees the
    /// byte, whatever its operand. So a script's `se_vol(0); se_vol(0);`
    /// restores and then silences.
    pub fn toggle(&mut self, percent: u8) {
        match self.kept.take() {
            Some(kept) => self.now = kept,
            None => {
                self.kept = Some(self.now);
                self.now = (u32::from(percent) * u32::from(self.now) / 100).min(0xFF) as u8;
            }
        }
    }

    /// A room's load frees the byte (`Sce_work_clr_set`, `0x4E3EAD`) and
    /// leaves the volume as it is: one lowered stays lowered, and the next
    /// room's first `se_vol` lowers it again. `again` is the same load's
    /// second pass, which starts from what the first found.
    pub fn enter_room(&mut self, again: bool) {
        self.kept = None;
        if again {
            self.now = self.entered;
        } else {
            self.entered = self.now;
        }
    }
}

/// The flag bits an authored setup wrote ([`Re2State::authored_flags`]) and
/// the value each was left at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredFlags {
    pub written: FlagWords,
    pub values: FlagWords,
    /// The script variables the setup wrote ([`Re2State::author_var`]),
    /// whatever their value: the rerun keeps them over the boot's.
    pub vars: [bool; 256],
}

impl Default for AuthoredFlags {
    fn default() -> Self {
        Self {
            written: ([[0; 8]; BANKS], [0; 2]),
            values: ([[0; 8]; BANKS], [0; 2]),
            vars: [false; 256],
        }
    }
}

impl AuthoredFlags {
    /// `flags` with each written bit at the value the setup left it at.
    pub fn apply(&self, flags: FlagWords) -> FlagWords {
        let over = |flag: u32, written: u32, value: u32| flag & !written | value & written;
        (
            std::array::from_fn(|bank| {
                std::array::from_fn(|at| {
                    over(
                        flags.0[bank][at],
                        self.written.0[bank][at],
                        self.values.0[bank][at],
                    )
                })
            }),
            std::array::from_fn(|at| over(flags.1[at], self.written.1[at], self.values.1[at])),
        )
    }

    /// `fg_room`'s first word with the setup's bits back over what the
    /// room's script set-up (`Sce_work_clr_set`, [`Re2State::reset_mask_groups`])
    /// cleared: a setup's bits there stand for the play since the room's load.
    pub fn restore_room_word(&self, banks: &mut [[u32; 8]; BANKS]) {
        let bank = usize::from(ROOM_BANK);
        let written = self.written.0[bank][0];
        banks[bank][0] = banks[bank][0] & !written | self.values.0[bank][0] & written;
    }
}

pub const KEY_BANK: u8 = 31;

/// The `door_locks` word of `fg_key` bit `index`. The original's two words
/// are followed by `Item_work`, which an index of 64 or more would reach; no
/// script does, so such an index is logged and wraps onto the two words.
fn key_word(index: u8) -> usize {
    if index >= 64 {
        crate::logging::write(&format!(
            "warning: fg_key bit {index} is past the lock words"
        ));
    }
    usize::from(index >> 5) & 1
}

/// The gate on one interaction area, on top of its [`RoomAction`] box.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ActionGate {
    /// The four corners of a `*_4p` area, which replace the box.
    pub quad: Option<[[i16; 2]; 4]>,
    /// The floor the area is on; `None` for every floor.
    pub floor: Option<u8>,
    /// The area's `Super` byte when its top bit is set: the area moves with
    /// a work (`0x40`, an index into `0x98A10C`: the player, the second
    /// player, then the enemy slots) or a room object, by that one's `x` and
    /// `z` (`Sce_at_check`, `0x4E9227`).
    pub parent: Option<u8>,
    /// The area's `Sat` byte as the script wrote it: the callers in its low
    /// nibble, `0x10` the action key, `0x20` the point ahead and `0x40` the
    /// body (`Sce_at_check`). `None` for an area put in the table by hand,
    /// whose [`RoomAction::flags`] stand in for it ([`Self::sat`]).
    pub sat: Option<u8>,
}

impl ActionGate {
    /// A gate from an area's `Sat`, floor and `Super` bytes.
    pub fn new(quad: Option<[[i16; 2]; 4]>, sat: u8, floor: u8, parent: u8) -> Self {
        Self {
            quad,
            floor: (floor < 0x80).then_some(floor),
            parent: (parent & 0x80 != 0).then_some(parent),
            sat: Some(sat),
        }
    }

    /// The area's `Sat` byte, or one rebuilt from `flags`
    /// (`probe_flags`'s reading) for an area with none: its callers, the
    /// action key from `0x80`, and the body (`0x40`) or else the point ahead.
    pub fn sat(&self, flags: u8) -> u8 {
        self.sat.unwrap_or_else(|| {
            let probe = if flags & 0x40 != 0 { 0x40 } else { 0x20 };
            let action = if flags & 0x80 != 0 { 0x10 } else { 0 };
            (flags & 0x0F) | action | probe
        })
    }

    /// The gate and box moved by `origin`, as `Sce_at_check` adds its
    /// parent's `x` and `z` to each corner (16-bit sums).
    pub fn shifted(&self, zone: [i16; 4], [dx, dz]: [i16; 2]) -> (Self, [i16; 4]) {
        let quad = self
            .quad
            .map(|corners| corners.map(|[x, z]| [x.wrapping_add(dx), z.wrapping_add(dz)]));
        let [x, z, width, depth] = zone;
        (
            Self { quad, ..*self },
            [x.wrapping_add(dx), z.wrapping_add(dz), width, depth],
        )
    }

    /// Whether `(x, z)` on `floor` is in the area whose box is `zone`, with
    /// RE2's signed coordinates (`Sce_at_check`).
    pub fn contains(&self, zone: [i16; 4], x: i32, z: i32, floor: u8) -> bool {
        if self.floor.is_some_and(|gate| gate != floor) {
            return false;
        }
        match self.quad {
            Some(corners) => Zone {
                corners,
                ..Zone::default()
            }
            .contains_signed(x, z),
            None => {
                // `Hit_ck_box` (`0x4C4FB0`): an unsigned test, so the far
                // edge is in and a point short of the near one wraps out.
                let [left, near, width, depth] = zone;
                (x.wrapping_sub(i32::from(left)) as u32) <= u32::from(width as u16)
                    && (z.wrapping_sub(i32::from(near)) as u32) <= u32::from(depth as u16)
            }
        }
    }
}

/// The RE2 half of a door record.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Re2Door {
    /// The destination's RoomId stage, already 1-based.
    pub stage: u8,
    pub room: u8,
    /// The camera the player arrives under.
    pub cut: u8,
    /// The `nFloor` the player arrives on (`Set_door` takes it from the
    /// door's data, not from the height).
    pub floor: u8,
}

/// The probe flags an RE2 `sat` byte means to [`GameState`]'s area scan: its
/// bit `0x10` is the action key, `0x20` probes the reach point, and the low
/// nibble selects who can trigger it.
fn probe_flags(sat: u8) -> u8 {
    let mut flags = sat & 0x0F;
    if sat & 0x10 != 0 {
        flags = 0x81;
    }
    if sat & 0x20 == 0 {
        flags |= 0x40;
    }
    flags
}

pub use crate::esp2::EsprCall;

/// A `Sce_espr_on` that waits for [`crate::character2::run_esprs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PendingEspr {
    pub call: EsprCall,
    /// `None` for the world's matrix.
    pub matrix: Option<EsprMatrix>,
    /// A body's `M` or an object's `Work_m` as the opcode found it.
    pub root: Option<crate::player2::Matrix>,
    /// How many calls were waiting when a kill later in the pass took it.
    pub killed_at: Option<usize>,
}

/// `Get_matrix`: whose, and which of its parts, or the work's own `M`, or a
/// room object's `Work_m`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EsprMatrix {
    /// `None` for the player, else the slot in `Characters`.
    pub slot: Option<usize>,
    pub part: Option<usize>,
    /// Case 4: room object `n`'s `Work_m` (`+0x54`); `slot` and `part` are
    /// then unused.
    pub object: Option<u8>,
}

impl EsprMatrix {
    /// The matrix as `Esp_kill` matches it.
    fn key(self) -> crate::esp2::MatrixKey {
        match self.object {
            Some(object) => crate::esp2::MatrixKey::Object(object),
            None => crate::esp2::MatrixKey::Work(crate::esp2::WorkMatrix {
                slot: self.slot,
                part: self.part,
            }),
        }
    }

    /// `None` for `GsIdMatrix`.
    fn of(matrix: i8, id: u8) -> Option<Self> {
        if matrix == 4 {
            return Some(Self {
                slot: None,
                part: None,
                object: Some(id),
            });
        }
        let slot = |who| match who {
            0 => Some(None),
            1 => Some(Some(SPLAYER_SLOT)),
            2 => Some(Some(usize::from(id))),
            _ => None,
        };
        if matrix < 0 {
            let part = Some((matrix & 0x1F) as usize);
            return Some(Self {
                slot: slot((matrix >> 5) & 3)?,
                part,
                object: None,
            });
        }
        match matrix {
            1..=3 => Some(Self {
                slot: slot(matrix - 1)?,
                part: None,
                object: None,
            }),
            _ => None,
        }
    }
}

/// `work_set`'s kind byte for the player (`WK_PLAYER`).
const WK_PLAYER: i64 = 1;
const WK_SPLAYER: i64 = 2;
const WK_ENEMY: i64 = 3;
const WK_OBJECT: i64 = 4;

/// The work members holding the position (`Member_set_branch`).
const MEMBER_POS_X: usize = 0x0B;
/// The member that reads and writes `cdir.y`.
const MEMBER_ANGLE: u8 = 0x0F;
/// `Cdir_x` and `Cdir_z`, the words either side of it.
const MEMBER_CDIR_X: u8 = 0x0E;
const MEMBER_CDIR_Z: u8 = 0x10;
/// `nFloor` (`+0x106`).
const MEMBER_FLOOR: u8 = 0x11;
/// `Sca_old_x` (`+0x118`): where `Sca_ck_em` takes the body to have come from.
const MEMBER_SCA_OLD_X: u8 = 0x27;
/// `Sca_old_z` (`+0x11a`).
const MEMBER_SCA_OLD_Z: u8 = 0x28;
/// `Id`.
const MEMBER_ID: u8 = 6;
/// `+0xB`, the enemy's last area ([`Character::area`]).
const MEMBER_AREA: u8 = 9;
/// [`Character::area`] before the enemy has been in an area: `sce_em_set`'s.
pub const NO_AREA: u8 = 0xFF;
/// `Type`.
const MEMBER_TYPE: u8 = 7;
/// The word at `+0x21a`, which on a zombie is [`crate::zombie2::Zombie::flags`].
const MEMBER_ZOMBIE_FLAGS: u8 = 0x2A;
/// The room's flag bank, which `plc_dest` raises its arrival flag in.
const ROOM_BANK: u8 = 5;

/// `Member_cmp`'s comparison.
fn compare_member(op: u8, value: i32, operand: i32) -> bool {
    match op {
        0 => value == operand,
        1 => operand < value,
        2 => operand <= value,
        3 => value < operand,
        4 => value <= operand,
        5 => value != operand,
        6 => value & operand != 0,
        _ => false,
    }
}

/// An area operand block's box and, for a `*_4p` area, its corners.
fn area_shape(ops: &[i64], four_points: bool) -> ([i16; 4], Option<[[i16; 2]; 4]>) {
    let at = |index: usize| ops.get(index).copied().unwrap_or(0);
    if four_points {
        let corner = |index: usize| [at(5 + index * 2) as i16, at(6 + index * 2) as i16];
        ([0; 4], Some([corner(0), corner(1), corner(2), corner(3)]))
    } else {
        (
            [at(5) as i16, at(6) as i16, at(7) as i16, at(8) as i16],
            None,
        )
    }
}

/// An interaction area's table entry. Every kind but `SCE_AUTO` records the
/// probe's hit in the script variables, so the others stay live even with
/// nothing to do.
fn area_action(slot: u8, sce: u8, sat: u8, zone: [i16; 4], params: [u8; 8]) -> RoomAction {
    let kind = match sce {
        SCE_DOOR => RoomActionKind::Door,
        SCE_ITEM => RoomActionKind::Item,
        SCE_MESSAGE => RoomActionKind::Message,
        SCE_EVENT => RoomActionKind::Event,
        SCE_SAVE => RoomActionKind::Typewriter,
        SCE_ITEMBOX => RoomActionKind::ItemBox,
        _ => RoomActionKind::Other,
    };
    RoomAction {
        slot,
        kind,
        zone,
        sce,
        handler: u8::from(sce != SCE_AUTO),
        flags: probe_flags(sat),
        params,
        item_data: None,
        room_items_flag: 0xFF,
        reach_animation: false,
    }
}

/// The script variables a setup gives the enemy about to be put in `slot`,
/// taken out of the list: each is used once, and a second one for the same
/// variable waits for the slot's next enemy.
pub(crate) fn take_enemy_vars(
    given: &mut Vec<(u16, usize, usize, i32)>,
    room: u16,
    slot: usize,
) -> Vec<(usize, i32)> {
    let mut vars: Vec<(usize, i32)> = Vec::new();
    given.retain(|&(r, s, index, value)| {
        let ours = (r, s) == (room, slot) && !vars.iter().any(|&(taken, _)| taken == index);
        if ours {
            vars.push((index, value));
        }
        !ours
    });
    vars
}

/// Note a script instruction with no game side yet, once per run.
pub(crate) fn log_unmodelled(mnemonic: &'static str) {
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    static SEEN: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    if SEEN.lock().is_ok_and(|mut seen| seen.insert(mnemonic)) {
        crate::logging::write(&format!("RE2 script: {mnemonic} is not modelled"));
    }
}

/// Run one script instruction on `game`, for the tests outside this module.
#[cfg(test)]
pub(crate) fn run_op_for_test(game: &mut GameState, mnemonic: &str, operands: &[i64]) {
    let op = crate::scd2::opcode::by_mnemonic(mnemonic).unwrap();
    GameHost { game }.exec(0, op, operands);
}

/// The script host over the game state.
pub struct GameHost<'a> {
    pub game: &'a mut GameState,
}

impl GameHost<'_> {
    /// `Movie_on` (0x4E8C40): `Init_movie_work(id)` (0x4CAEC0), then
    /// `Movie_set(2)`. The script goes on in the same tick.
    ///
    /// `Init_movie_work` clears `fg_system`'s `0x8000`, raises `0x200` and
    /// closes the sound (`SsClose`). With the films on it leaves the film to
    /// `WinMain`, which plays it before the next `Psx_main`; with them off
    /// (as the oracle runs) it opens the sound again at once (`SsInit2`) and
    /// drops `0x200`, so no tick's end sees it. The gallery's registry flags
    /// aren't kept, and neither is `BYTE_0098F07B = 0`, which cancels a cut
    /// change's background load in the same tick: no room changes the cut and
    /// calls `movie_on` with no wait between them.
    fn movie_on(&mut self, id: u8) {
        let re2 = &mut self.game.re2;
        re2.set_flag(0, FG_SYSTEM_8000, 0);
        re2.set_flag(0, FG_SYSTEM_MOVIE, 1);
        re2.sound_close = Some(re2.sounds.len());
        if re2.films {
            re2.film = Some(id);
        } else {
            re2.sound_init = true;
            re2.set_flag(0, FG_SYSTEM_MOVIE, 0);
        }
        re2.movie_set = Some(2);
    }

    /// `aot_set` and `aot_set_4p`: an interaction area with no door record.
    fn set_area(&mut self, ops: &[i64], four_points: bool) {
        let at = |index: usize| ops.get(index).copied().unwrap_or(0);
        let rest = if four_points { 13 } else { 9 };
        let (zone, quad) = area_shape(ops, four_points);
        let data: [u8; 6] = std::array::from_fn(|index| at(rest + index) as u8);
        let mut params = [0; 8];
        params[..6].copy_from_slice(&data);
        self.write_area(
            at(0) as usize,
            at(1) as u8,
            [at(2) as u8, at(3) as u8, at(4) as u8],
            zone,
            quad,
            params,
        );
    }

    /// `item_aot_set` and `item_aot_set_4p`. A collected item's area is inert
    /// (`Sce` zero), as its collected flag says.
    fn set_item_area(&mut self, ops: &[i64], four_points: bool) {
        let at = |index: usize| ops.get(index).copied().unwrap_or(0);
        let rest = if four_points { 13 } else { 9 };
        let (zone, quad) = area_shape(ops, four_points);
        let (item, amount, flag, model, action) = (
            at(rest) as u8,
            at(rest + 1) as u8,
            at(rest + 2) as u8,
            at(rest + 3) as u8,
            at(rest + 4) as u8,
        );
        let bank = item_bank(self.game.id.re2_stage());
        let sce = if self.game.re2.flag(bank, flag) {
            SCE_AUTO
        } else {
            at(1) as u8
        };
        // `Item_aot_set`: the object of an item that's been taken stays away,
        // whatever `Obj_model_set` asks of it.
        let taken = self.game.re2.flag(bank, flag);
        if model < 0x20
            && let Some(record) = self.game.objects.record_mut(usize::from(model))
        {
            record.item_flags = if taken { 0 } else { action };
            if taken || action & 2 != 0 {
                record.be_flg = 0x8000_0000;
                record.flag = 0;
            }
        }
        let mut params = [item, amount, flag, model, action, 0, 0, 0];
        // An area set as another kind keeps the item's object and action
        // where a later `Aot_reset` to an item looks for them
        // ([`Self::reset_area`]): room 610's Base Vaccine starts as none.
        if sce != SCE_ITEM {
            params[6..].copy_from_slice(&[model, action]);
        }
        self.write_area(
            at(0) as usize,
            sce,
            [at(2) as u8, at(3) as u8, at(4) as u8],
            zone,
            quad,
            params,
        );
    }

    /// `Sce_8d` (`0x4E53B0`), Extreme Battle's item that may not be there:
    /// on the room's first visit (its `fg_map` bit down) a draw of `Rnd`
    /// against the record's chance (`+0x16`, which the script's `work_copy`
    /// sets by the level) raises the item's flag in the bank beside the
    /// taken one's ([`item_chance_bank`]) when it is under the chance, else
    /// in the taken bank itself, which leaves the item out as one picked up
    /// is. The rest is `Item_aot_set`'s, on a record that packs the area's
    /// kind and `Sat`, and its floor and `Super`, a word each.
    fn sce_8d(&mut self, ops: &[i64]) {
        let at = |index: usize| ops.get(index).copied().unwrap_or(0);
        let stage = self.game.id.re2_stage();
        let flag = at(9) as u8;
        if !self.game.re2_room_visited() {
            let draw = self.game.re2.rnd.draw();
            let chance = u32::from(at(12) as u8);
            let bank = if (u32::from(draw) * 100) >> 8 < chance {
                item_chance_bank(stage)
            } else {
                item_bank(stage)
            };
            self.game.re2.set_flag(bank, flag, 1);
        }
        let [sce, sat] = (at(1) as u16).to_le_bytes().map(i64::from);
        let [floor, parent] = (at(2) as u16).to_le_bytes().map(i64::from);
        let item = [
            at(0),
            sce,
            sat,
            floor,
            parent,
            at(3),
            at(4),
            at(5),
            at(6),
            at(7),
            at(8),
            at(9),
            at(10),
            at(11),
        ];
        self.set_item_area(&item, false);
    }

    /// Put an area in its slot; `[sat, floor, parent]` are its `Sat`,
    /// `nFloor` and `Super` bytes.
    fn write_area(
        &mut self,
        slot: usize,
        sce: u8,
        [sat, floor, parent]: [u8; 3],
        zone: [i16; 4],
        quad: Option<[[i16; 2]; 4]>,
        params: [u8; 8],
    ) {
        if slot >= ROOM_ACTION_SLOTS {
            crate::warning!("warning: RE2 area {slot} is past the action slots");
            return;
        }
        self.game.re2.gates[slot] = ActionGate::new(quad, sat, floor, parent);
        self.game.doors[slot] = None;
        self.game.room_actions[slot] = Some(area_action(slot as u8, sce, sat, zone, params));
    }

    /// `Aot_reset` (`0x4E5600`): an existing area's kind, trigger and first
    /// three data words change; its floor, `Super`, box and the rest of its
    /// data stay. An item's data is `[item, count, flag]` as words, then the
    /// model and action bytes, which it keeps: room 103's key turns from
    /// Brad's enemy-only area into the player's when he dies, and stays a
    /// crouching pick-up.
    fn reset_area(&mut self, ops: &[i64]) {
        let at = |index: usize| ops.get(index).copied().unwrap_or(0);
        let slot = at(0) as usize;
        let Some(Some(old)) = self.game.room_actions.get(slot).copied() else {
            return;
        };
        let data: [u8; 6] = std::array::from_fn(|index| at(3 + index) as u8);
        // `aot_table` points into `Door_aot_set`'s own bytes, where the
        // three words follow the area as the door's `Next_pos_x`, `y` and
        // `z`: room 403's `main_12` moves where its lift sets Leon down in 404.
        if let Some(door) = self.game.doors.get_mut(slot).and_then(Option::as_mut) {
            door.next_pos = std::array::from_fn(|axis| {
                i32::from(i16::from_le_bytes([data[axis * 2], data[axis * 2 + 1]]))
            });
        }
        let mut params = [0; 8];
        if at(1) as u8 == SCE_ITEM {
            let [model, action] = if old.kind == RoomActionKind::Item {
                [old.params[3], old.params[4]]
            } else {
                [old.params[6], old.params[7]]
            };
            params[..5].copy_from_slice(&[data[0], data[2], data[4], model, action]);
        } else {
            params[..6].copy_from_slice(&data);
            // `Aot_reset` writes only the area's first three data words: an
            // item's object and action bytes stay for a later reset to an
            // item (room 101's shotgun, off at the load and back on Kendo's
            // second check, is still picked up crouching).
            let kept = if old.kind == RoomActionKind::Item {
                [old.params[3], old.params[4]]
            } else {
                [old.params[6], old.params[7]]
            };
            params[6..].copy_from_slice(&kept);
        }
        // `Sat = old & 0x80 | new`: the area's 0x80 bit survives the reset.
        let kept_sat = self.game.re2.gates[slot].sat.unwrap_or(0) & 0x80;
        self.game.re2.gates[slot].sat = Some(kept_sat | at(2) as u8);
        self.game.room_actions[slot] = Some(area_action(
            slot as u8,
            at(1) as u8,
            at(2) as u8,
            old.zone,
            params,
        ));
    }

    /// Queue a light's change, on `cut` or the camera in use (`scd_var_cut`).
    fn light_edit(&mut self, cut: Option<i64>, index: i64, change: LightChange) {
        let cut = cut.map_or(self.game.re2.scd_var_cut(), |cut| cut as u8);
        let index = index as u8;
        self.game
            .re2
            .pending_cuts
            .push(CutEdit::Light { cut, index, change });
    }

    /// `cut_chg`: a scripted camera, which stays until a `cut_auto` or
    /// `cut_old`. `FUN_004e5020` raises the pending load; `Cut_chg` drops
    /// it again when the operand's bit 7 is set.
    fn change_cut(&mut self, cut: u8) {
        // `FUN_004e5020` sets `scd_var_cut` at once, so every sound the
        // tick plays after it is placed from the new cut.
        // `cut_old` keeps the `scd_var_cut` it replaces.
        self.game.re2.cut_old = self.game.re2.scd_var_cut();
        self.game.re2.var_cut = Some(cut & 0x7F);
        self.lock_cut(true);
        self.game.set_camera_cut(usize::from(cut & 0x7F));
        self.game.re2.bg_load = cut & 0x80 == 0;
        self.game.re2.cut_no_load = cut & 0x80 != 0;
        self.game.re2.set_flag(STATUS_BANK, STATUS_CUT_CHANGED, 1);
    }

    /// `fg_status`'s `0x100`, which `Cut_check` obeys.
    fn lock_cut(&mut self, on: bool) {
        self.game.camera.locked = on;
        self.game
            .re2
            .set_flag(STATUS_BANK, STATUS_CUT_LOCK, u8::from(on));
    }

    fn character_mut(&mut self, slot: u8) -> Option<&mut Character> {
        self.game
            .re2
            .characters
            .0
            .get_mut(usize::from(slot))?
            .as_deref_mut()
    }

    /// The character `task` is working on.
    fn task_character(&mut self, task: usize) -> Option<&mut Character> {
        match self.game.re2.work.get(task) {
            Some(&Work::Character(slot)) => self.character_mut(slot),
            _ => None,
        }
    }

    /// `Sce_em_set2` (`0x4E7CB0`): on the room's first visit (its `fg_map`
    /// bit down) a draw of `Rnd` against the record's chance (`+0x16`,
    /// which a script's `work_copy` sets) puts the enemy's flag in the
    /// bank beside the placement's ([`ENEMY_CHANCE_BANK`]) when it is
    /// under the chance, else in the placement's own, which then leaves it
    /// out; the rest is `Sce_em_set`'s.
    fn sce_em_set2(&mut self, at: impl Fn(usize) -> i64) {
        if !self.game.re2_room_visited() {
            let checked = self
                .game
                .re2
                .enemy_flag_bank(self.game.origin().re2_stage());
            let draw = self.game.re2.rnd.draw();
            let chance = at(15) as u32;
            let bank = if (u32::from(draw) * 100) >> 8 < chance {
                checked - ENEMY_BANK + ENEMY_CHANCE_BANK
            } else {
                checked
            };
            self.game.re2.set_flag(bank, at(8) as u8, 1);
        }
        self.sce_em_set(at);
    }

    /// `Sce_em_set`, for the characters `_Spl` runs.
    fn sce_em_set(&mut self, at: impl Fn(usize) -> i64) {
        let id = at(2) as u8;
        let slot = match at(1) {
            SPLAYER_OPERAND => SPLAYER_SLOT,
            slot => slot as usize,
        };
        if slot >= CHARACTER_SLOTS {
            return;
        }
        // Someone already dead stays so.
        let dead = at(8) as u8;
        let bank = self
            .game
            .re2
            .enemy_flag_bank(self.game.origin().re2_stage());
        if dead != NO_ENEMY_FLAG && self.game.re2.flag(bank, dead) {
            return;
        }
        // The work goes at `Mem_top`, and its memory holds what it held.
        let files = self.game.re2_heap_files.clone();
        let file = crate::heap2::model_file(id, |flag| self.game.re2.flag(ZAPPING_BANK, flag));
        let held = self.game.re2_heap.em_set(
            &files,
            slot,
            id,
            file,
            at(7) as u8,
            self.game.id.player_flag & 1,
            self.game.re2.flag(STATUS_BANK, MIRROR_STATUS),
            self.game.re2.room_loading,
        );
        if id == crate::zombie2::VINE_ID && at(3) as u8 == 0 {
            self.game.re2_heap.vine_joints(slot);
        }
        if matches!(id, 0x41 | 0x43) && at(3) as u8 & 0x80 != 0 {
            self.game.re2_heap.no_joints(slot);
        }
        if slot != SPLAYER_SLOT {
            self.game.re2.enemies = self.game.re2.enemies.wrapping_add(1);
        }
        let sound_type = at(6) as u8;
        let types = &mut self.game.re2.sound_types;
        if types[0] == 0 {
            types[0] = sound_type;
        } else if types[0] != sound_type {
            types[1] = sound_type;
        }
        let licker = matches!(id, 0x22 | 0x24);
        let zombie = (0x10..=0x21).contains(&id)
            || licker
            || id == crate::zombie2::MRX_ID
            || id == crate::zombie2::TYRANT_ID
            || id == crate::zombie2::ALLIGATOR_ID
            || id == crate::zombie2::G1_ID
            || id == crate::zombie2::G2_ID
            || id == crate::zombie2::G3_ID
            || id == crate::zombie2::G4_ID
            || id == crate::zombie2::G5_ID
            || id == crate::zombie2::G5_ARM_ID
            || id == crate::zombie2::SPIDER_ID
            || id == crate::zombie2::YOUNG_ID
            || id == crate::zombie2::EM2C_ID
            || id == crate::zombie2::EM2D_ID
            || id == crate::zombie2::EM3E_ID
            || id == crate::zombie2::EM3F_ID
            || id == crate::zombie2::MOTH_ID
            || id == crate::zombie2::LARVA_ID
            || id == crate::zombie2::ROACH_ID
            || id == crate::zombie2::EMBRYO_ID
            || id == crate::zombie2::ADULT_ID
            || crate::zombie2::is_plant(id);
        // Any other enemy takes the slot, and isn't modelled yet.
        if !zombie && !(0x40..0x5C).contains(&id) {
            if let Some(character) = self.game.re2.characters.0.get_mut(slot) {
                *character = None;
            }
            return;
        }
        let mut body = crate::player::spawn(self.game.id, &Default::default());
        body.pos = [at(9) as i32, at(10) as i32, at(11) as i32];
        body.angle = at(12) as u16;
        body.collision_mirror = [body.pos[0], body.pos[2]];
        body.radius = if zombie {
            0x1C2
        } else {
            i32::from(CHARACTER_SIZES[usize::from(id - 0x40)])
        };
        let mut work = crate::player2::Work::default();
        work.routine = [0; 4];
        // `nFloor`'s height, until the first draw.
        work.ground = (i32::from(at(5) as u8) * -crate::sca::FLOOR_HEIGHT) as i16;
        if !zombie {
            // `nFloor` (`+0x106`), which the partner's climb and jump keep.
            work.floor = at(5) as u8;
            // `Root_ck`'s turn starts at the work's number plus 2, in 0 to 7.
            work.root_turn = ((at(1) + 2) & 7) as u8;
            let zapping = |flag| self.game.re2.flag(ZAPPING_BANK, flag);
            work.neck.rates = crate::player2::character_neck_rates(id, zapping);
        }
        let kind = (at(3) as u16) | (at(4) as u16) << 8;
        // `Dest` is the memory's for anyone: `Spl_Init` doesn't set it
        // either, so a partner's shows what was there until her first move
        // (room 501's, held while the cable car arrives).
        if let Some(dest) = held.dest {
            work.dest = dest;
        }
        let room = u16::from(self.game.id.stage) << 8 | u16::from(self.game.id.room);
        let given = &mut self.game.re2_enemy_dest;
        if let Some(index) = given.iter().position(|&(r, s, _)| {
            r == room && (s == slot || s == SPLAYER_OPERAND as usize && slot == SPLAYER_SLOT)
        }) {
            work.dest = given.remove(index).2;
        }
        if !zombie {
            // `Type` is one word: `Game_loop` doesn't move a scene character
            // placed with its `0x8000` either.
            work.kind = kind & crate::player2::KIND_NOT_MOVED;
            // `Spl_Init` sets neither `Spd` nor `D_life_u` (`init` clears the
            // second for the ids whose own init does).
            work.spd = held.speed_over(work.spd);
            if let Some(life) = held.d_life_u {
                work.d_life_u = life;
            }
        }
        if zombie {
            work.kind = kind;
            // An init that doesn't set `Spd` leaves the memory's, which
            // shows where a routine reads it before the first move sets it:
            // above 10 a zombie (`Em10_Init`) makes ripples as it lies in
            // water and the G adult (0x28) turns further on its first walk,
            // above 20 G5 (0x36) shakes the room. A licker (0x22, 0x24), a
            // giant spider (0x25) and a cockroach (0x29) keep it as well,
            // and an embryo (0x27) `Spd_y` and `Spd_z`: its script sets the
            // other. Of the ids left out here some inits leave it too, but
            // nothing of theirs reads it first.
            let kept = matches!(id, 0x10..=0x1F | 0x22 | 0x24 | 0x25 | 0x27..=0x29 | 0x36);
            if kept {
                work.spd = held.speed_over(work.spd);
            }
            let given = &mut self.game.re2_enemy_speed;
            if let Some(index) = given.iter().position(|&(r, s, _)| (r, s) == (room, slot)) {
                work.spd = given.remove(index).2;
            }
        }
        if !zombie {
            let given = &mut self.game.re2_enemy_life_u;
            if let Some(index) = given.iter().position(|&(r, s, _)| {
                r == room && (s == slot || s == SPLAYER_OPERAND as usize && slot == SPLAYER_SLOT)
            }) {
                work.d_life_u = given.remove(index).2;
            }
        }
        let mut vars = Vec::new();
        if id == crate::zombie2::G4_ID {
            // `FUN_0049b920` sets neither of its counts nor the spurt's
            // step: the second form's first choice reads one of the counts,
            // and the first tick the step.
            vars.extend(crate::zombie2::g4_held_vars(held.g4_counts, held.g4_spurt));
        }
        if id == crate::zombie2::G5_ID {
            vars.extend(crate::zombie2::g5_held_vars(held.g5));
        }
        vars.extend(crate::zombie2::prop_held_vars(id, held.life, held.motion));
        if zombie {
            vars.extend(crate::zombie2::held_vars(id, &held));
            vars.extend(take_enemy_vars(&mut self.game.re2_enemy_vars, room, slot));
        }
        if id == crate::zombie2::DOG_ID {
            // `Em20_Init` sets no clip for some kinds (5, the eating dog's):
            // they play clip 0 from here.
            work.move_no = 0;
            [work.move_cnt, work.hokan] = held.motion.unwrap_or_default();
            let [count, hokan] = crate::zombie2::DOG_HELD_MOTION;
            for &(index, value) in &vars {
                if index == count {
                    work.move_cnt = value as u8;
                } else if index == hokan {
                    work.hokan = value as u8;
                }
            }
        }
        let characters = &mut self.game.re2.characters.0;
        characters.resize_with(CHARACTER_SLOTS, || None);
        characters[slot] = Some(Box::new(Character {
            id,
            model: id,
            em_set: (at(5) as u8, held.model_type, dead),
            arms: Arms::default(),
            be_flg: 1,
            work,
            body,
            kind,
            start: (at(13) as u16, at(14) as u16),
            sound_type,
            distance: 0,
            area: NO_AREA,
            with_room: self.game.re2.room_loading,
            held_bank: None,
            kage: None,
            l_spl: 0,
            dir_spl: 0,
            partner: (slot == SPLAYER_SLOT && !zombie).then(|| {
                Box::new(crate::partner2::Partner::placed(
                    at(13) as i16,
                    at(14) as i16,
                    held.follow.unwrap_or_default(),
                ))
            }),
            zombie: zombie.then(|| {
                let mut zombie = crate::zombie2::spawned(slot as u8, at(5) as u8, held.model_type);
                zombie.dead_flag = dead;
                if licker {
                    // `Sce_em_set` sets `Sca_old_x` and `Sca_old_z` to where it puts the work,
                    // which the licker's first `Sca_ck_em` starts from.
                    zombie.licker = Some(Box::new(crate::zombie2::licker::Licker::placed([
                        at(9) as i16,
                        at(11) as i16,
                    ])));
                }
                for (index, value) in vars {
                    zombie.set_var(index, value);
                }
                // `Sce_em_set` writes `Old_x` to `Old_z` with the place too.
                zombie.old_drawn = Some([9, 10, 11].map(|arg| i32::from(at(arg) as i16)));
                zombie
            }),
        }));
    }

    /// Set the player's position or facing for `pos_set` and `dir_set`.
    /// A script's write to a fade: fade 0 is the session's, for the door's own
    /// to share.
    fn fade_write(&mut self, fade: u8, write: FadeWrite) {
        match fade {
            0 => self.game.re2.screen_fades.push(write),
            _ => {
                if let Some(fade) = self.game.re2.fades.get_mut(usize::from(fade) - 1) {
                    write.apply(fade);
                }
            }
        }
    }

    /// `Sce_se_on`: its position is its offset from the body it names.
    fn se_on(&mut self, at: impl Fn(usize) -> i64) {
        let (slot, positional) = (at(1) as u16 & 0xff, at(1) as u16 >> 8);
        let work = at(2) as u16;
        let id = (at(0) as u32 & 0xff) << 24 | u32::from(slot) << 16 | u32::from(positional);
        let Some(id) = crate::se2::SoundId::decode(id) else {
            return;
        };
        // The original's `Pos`, as this pass has written it (112's landing
        // sounds at the height `add_speed` took the player to).
        let player = self
            .game
            .re2
            .pending_player
            .pos
            .unwrap_or(self.game.entities[0].pos);
        let character = |slot: usize| {
            self.game
                .re2
                .characters
                .0
                .get(slot)?
                .as_deref()
                .map(|character| character.body.pos)
        };
        let origin = match work & 0xff {
            0 => [0; 3],
            1 => player,
            2 => character(SPLAYER_SLOT).unwrap_or(player),
            3 => character(usize::from(work >> 8)).unwrap_or(player),
            // `pOm[n]`'s position, as `Sce_se_on` reads it.
            4 => self
                .game
                .objects
                .record(usize::from(work >> 8))
                .map_or(player, |object| object.pos),
            _ => player,
        };
        let offset = [at(3) as i32, at(4) as i32, at(5) as i32];
        let tone = (id.kind == crate::se2::Kind::Room)
            .then(|| self.game.read_room_tone(id))
            .flatten();
        self.game.re2.sounds.push(SoundRequest {
            id,
            pos: std::array::from_fn(|axis| origin[axis] + offset[axis]),
            cut: self.game.re2.var_cut,
            enemy: false,
            tone,
            effects: Some(self.game.re2.sfx_vol()),
        });
    }

    /// `Super_on` (`0x4E5BC0`): the task's work goes to the point its
    /// operands give on a parent's matrix (`Super_set`'s parents), at that
    /// matrix as it is now, and turns to face along the composed x axis:
    /// `Cdir` is no roll, the axis's yaw and its pitch plus 0x400. Nothing is
    /// hung: the work stays where it is put.
    fn super_on(&mut self, task: usize, operands: &[i64]) {
        let at = |index: usize| operands.get(index).copied().unwrap_or(0);
        let parent = crate::objects::SuperParent::decode(at(1) as u8, at(2) as u8);
        // The root matrix's translation is `Pos` itself, as this pass has
        // written it; its turn is the last one `Pl_mat` built.
        let pos = self
            .game
            .re2
            .pending_player
            .pos
            .unwrap_or(self.game.entities[0].pos);
        let player = (pos, self.game.entities[0].angle);
        let parent = self.game.super_matrix_pc(parent, player);
        // `RotMatrix`, then `CompMatrix`, whose sums floor.
        let world = parent.comp(&crate::player2::Matrix {
            m: crate::player2::rot_matrix([6, 7, 8].map(|index| at(index) as i16)),
            t: [at(3), at(4), at(5)].map(|v| i32::from(v as i16)),
        });
        // `ApplyMatrixSV` of (1000, 0, 0): the rotation alone, to shorts.
        let axis: [i16; 3] =
            std::array::from_fn(|row| ((i32::from(world.m[row][0]) * 1000) >> 12) as i16);
        let [_, yaw, pitch] = crate::bow2::angles_of(axis);
        let rotation = [0, yaw, pitch.wrapping_add(0x400)];
        if let Some(object) = self.task_object(task) {
            object.pos = world.t;
            object.rotation = rotation;
        } else if let Some(character) = self.task_character(task) {
            character.body.pos = world.t;
            set_character_cdir(character, rotation.map(|word| word as u16));
        } else if self.work_is_player(task) {
            self.game.re2.pending_player.pos = Some(world.t);
            self.set_player_cdir(rotation);
        }
    }

    /// Write the player's `Cdir`: `Cdir_y` is the engine's, from the end of
    /// the pass.
    fn set_player_cdir(&mut self, [x, y, z]: [i16; 3]) {
        self.game.re2.pending_player.angle = Some(y as u16);
        self.game.re2.player.tilt = [x, z];
    }

    fn work_is_player(&self, task: usize) -> bool {
        self.game.re2.work.get(task) == Some(&Work::Player)
    }

    /// `Load_member_branch` for what the engine models: the player.
    fn member(&mut self, task: usize, member: u8) -> Option<i32> {
        if let Some(character) = self.task_character(task) {
            return character_member(character, member);
        }
        if let Some(object) = self.task_object(task) {
            return object_member(object, member);
        }
        if !self.work_is_player(task) {
            return None;
        }
        // The original's `Pos` and `Cdir_y`, which a script's `add_speed`,
        // `member_set` and `pos_set` write at once: what this pass queued.
        let pending = &self.game.re2.pending_player;
        if let Some(axis) = usize::from(member)
            .checked_sub(MEMBER_POS_X)
            .filter(|axis| *axis < 3)
        {
            return pending
                .pos
                .unwrap_or(self.game.entities[0].pos)
                .get(axis)
                .copied();
        }
        match member {
            // `Cdir_y` as the signed word it is: nothing masks it on the
            // way in or out, so a script that turns the player past 4096
            // reads 4100, not 4.
            MEMBER_ANGLE => Some(i32::from(
                pending.angle.unwrap_or(self.game.entities[0].angle) as i16,
            )),
            MEMBER_AREA => Some(i32::from(self.game.re2.player.at_sce)),
            MEMBER_SCA_OLD_X | MEMBER_SCA_OLD_Z => {
                let axis = usize::from(member == MEMBER_SCA_OLD_Z);
                Some(match pending.sca_old[axis] {
                    Some(set) => i32::from(set),
                    None => i32::from(self.game.re2.player_sca_old[axis] as i16),
                })
            }
            // `pPl.Id`: who the player is. Room 405's `main_00` asks whether
            // it is Ada (14) for her way through the vent and Leon's scene.
            MEMBER_ID => Some(i32::from(self.game.re2.pl_id)),
            // `Type`'s low bits are the weapon in hand, which the engine keeps
            // with the inventory.
            MEMBER_TYPE => Some(i32::from(
                self.game.re2.player.kind & !0x0FFF | u16::from(self.game.equipped_weapon_id),
            )),
            _ => crate::player2::member(&self.game.re2.player, member),
        }
    }

    /// `Member_set_branch` on the player.
    fn set_player_member(&mut self, member: u8, value: i32) {
        if let Some(axis) = usize::from(member)
            .checked_sub(MEMBER_POS_X)
            .filter(|axis| *axis < 3)
        {
            let mut pos = self
                .game
                .re2
                .pending_player
                .pos
                .unwrap_or(self.game.entities[0].pos);
            pos[axis] = value;
            self.game.re2.pending_player.pos = Some(pos);
        } else if member == MEMBER_ANGLE {
            // `Member_set_branch`'s case 0xF stores the word as it is.
            self.game.re2.pending_player.angle = Some(value as u16);
        } else if matches!(member, MEMBER_SCA_OLD_X | MEMBER_SCA_OLD_Z) {
            // Room 702's `main_12` puts them back with the player's place.
            self.game.re2.pending_player.sca_old[usize::from(member - MEMBER_SCA_OLD_X)] =
                Some(value as i16);
        } else {
            crate::player2::set_member(&mut self.game.re2.player, member, value);
        }
    }

    /// `Member_set_branch` on whichever work `task` has, if it's modelled.
    fn set_member(&mut self, task: usize, member: u8, value: i32) {
        let slot = match self.game.re2.work.get(task) {
            Some(Work::Character(slot)) => *slot,
            _ => 0,
        };
        if let Some(character) = self.task_character(task) {
            set_character_member(character, member, value);
            if member == MEMBER_ID {
                become_zombie(character, slot);
            }
        } else if let Some(object) = self.task_object(task) {
            set_object_member(object, member, value);
        } else if self.work_is_player(task) {
            self.set_player_member(member, value);
        }
    }

    /// The object `task`'s work is, if it is one.
    fn task_object(&mut self, task: usize) -> Option<&mut crate::objects::ObjectRecord> {
        match self.game.re2.work.get(task) {
            Some(Work::Object(slot)) => self.game.objects.record_mut(usize::from(*slot)),
            _ => None,
        }
    }

    /// `Add_speed`: the task's speeds, onto its work's position and rotation.
    fn add_speed(&mut self, task: usize) {
        let Some(speeds) = self.game.re2.speeds.get(task).copied() else {
            return;
        };
        if let Some(object) = self.task_object(task) {
            for axis in 0..3 {
                object.pos[axis] = object.pos[axis].wrapping_add(i32::from(speeds[axis]));
                object.rotation[axis] = object.rotation[axis].wrapping_add(speeds[axis + 3]);
            }
        } else if let Some(character) = self.task_character(task) {
            for (pos, speed) in character.body.pos.iter_mut().zip(speeds) {
                *pos = pos.wrapping_add(i32::from(speed));
            }
            let [x, y, z] = character_cdir(character);
            let turned = [
                x.wrapping_add(speeds[3] as u16),
                y.wrapping_add(speeds[4] as u16),
                z.wrapping_add(speeds[5] as u16),
            ];
            set_character_cdir(character, turned);
        } else if self.work_is_player(task) {
            let mut pos = self
                .game
                .re2
                .pending_player
                .pos
                .unwrap_or(self.game.entities[0].pos);
            for (pos, speed) in pos.iter_mut().zip(speeds) {
                *pos = pos.wrapping_add(i32::from(speed));
            }
            self.game.re2.pending_player.pos = Some(pos);
            let [x, z] = self.game.re2.player.tilt;
            self.game.re2.player.tilt = [x.wrapping_add(speeds[3]), z.wrapping_add(speeds[5])];
            if speeds[4] != 0 {
                let angle = self
                    .game
                    .re2
                    .pending_player
                    .angle
                    .unwrap_or(self.game.entities[0].angle);
                // `Add_speed` adds the word with no mask.
                self.game.re2.pending_player.angle = Some(angle.wrapping_add(speeds[4] as u16));
            }
        }
    }

    /// `Obj_model_set`: a second call on a slot in use takes it away.
    fn obj_model_set(&mut self, at: impl Fn(usize) -> i64) {
        let slot = at(0) as usize;
        let origin = self.game.origin();
        let stage_room = (origin.re2_stage(), origin.room);
        let attr = at(8) as u16;
        // `Om_trans` draws a water object (`Id` 1) with `Mizu_trans`
        // (0x4C7DE0), which blends all of it as Marni's `0x700000`
        // (0x43DAE0) whatever its attribute; the others with `Om_disp`
        // (0x43D5D0), which blends one with attribute 2 as `0x100000`, but
        // as `0x700000` in rooms 302 and 30A and, by the mode
        // `ObjTexture_set_tmd` (0x43D190) gives every object of room 60D, as
        // `0x300000` there, which adds a quarter. Objects 0 and 1 of 40B and
        // 216 are drawn again without their STP texels. The attribute's bits 2 and
        // 3, the PlayStation's blend rate, aren't read.
        let water = at(1) == i64::from(crate::objects::WATER_OBJECT);
        if water || attr & 2 != 0 {
            let mix = if water || matches!(stage_room, (3, 0x02 | 0x0A)) {
                crate::model::PacketMix::SourceColour
            } else if stage_room == (6, 0x0D) {
                crate::model::PacketMix::AddQuarter
            } else if slot < 2 && matches!(stage_room, (4, 0x0B) | (2, 0x16)) {
                crate::model::PacketMix::KnockOut
            } else {
                crate::model::PacketMix::Weighted
            };
            self.game.re2.pending_cuts.push(CutEdit::BlendObject {
                slot: slot as u8,
                mix,
            });
        }
        // Its third byte asks for a colour change (`0x80`) or a texture
        // change (`0x40`) by the two bytes after it: a `Cc_work`, one more
        // each time the instruction runs.
        if at(2) & 0xC0 != 0 {
            self.game
                .re2
                .colour_changes
                .push(crate::col_chg2::ColourChange::new(
                    slot as u8,
                    at(2) as u8,
                    at(3) as u8,
                    at(4) as u8,
                ));
        }
        let no_model = slot < 32 && self.game.objects.no_model & 1 << slot != 0;
        let Some(record) = self.game.objects.record_mut(slot) else {
            return;
        };
        let item_flags = record.item_flags;
        // Nor does it write `Old`, `Old2` (+0x44..+0x4E), `Push_cnt` (+0x144),
        // `At_obj_no` or `At_sce_no`: they outlast a re-set. `Om_init` clears
        // the routines.
        let kept = *record;
        let mut be_flg = if record.be_flg == 0 {
            (at(7) as i16 as i32 | 1) as u32
        } else {
            0
        };
        if attr & 0x20 != 0 {
            be_flg &= !1;
        }
        // A slot whose model table entry has no MD1 (its offset 0 relocates
        // to `rdt` itself) only shares a texture (`ObjTexture_43D580`) and
        // stays out of play: room 206's desk objects 2 to 4.
        if no_model {
            be_flg = 0;
        }
        let selector = (at(5) as u16 >> 8) as u8;
        let parent = crate::objects::SuperParent::decode(selector, 0);
        let mut x = at(9) as i32;
        // Room 303 (`Obj_model_set` tests `(scd_var_stage + 1) << 8 | room ==
        // 0x303`, and `RoomId::stage` is that 1-based stage): its first four
        // objects 0x28 to -x (`Pos_x`, +0x38).
        if stage_room == (3, 3) && slot < 4 {
            x -= 0x28;
        }
        *record = crate::objects::ObjectRecord {
            flag: if be_flg & 1 != 0 {
                crate::objects::OBJECT_FLAG_ACTIVE
            } else {
                0
            },
            model: slot as u8,
            pos: [x, at(10) as i32, at(11) as i32],
            rotation: [at(12) as i16, at(13) as i16, at(14) as i16],
            asset: Some(slot as u8),
            be_flg,
            attr,
            draw_lift: if at(1) == 2 { 900 } else { 0 },
            id: at(1) as u8,
            // `Obj_model_set`'s bytes 6 and 8: the floor and `Type`.
            floor: (at(5) & 0xFF) as u8,
            kind: (at(6) & 0xFF) as u16,
            item_flags,
            // The format reads `At_h` and `At_d` as byte pairs.
            atd2: crate::objects::ObjectAtd {
                ofs: [at(15) as i16, at(16) as i16, at(17) as i16],
                at_w: at(18) as u16,
                at_h: (at(19) | at(20) << 8) as u16,
                at_d: (at(21) | at(22) << 8) as u16,
            },
            old: kept.old,
            old2: kept.old2,
            push_cnt: kept.push_cnt,
            at_sce_no: kept.at_sce_no,
            at_obj_no: kept.at_obj_no,
            // `Obj_model_set` doesn't write `Sca_old_x`/`_z` (`+0x118`).
            sca_old: record.sca_old,
            ..crate::objects::ObjectRecord::default()
        };
        record.set_super_parent(parent);
        record.set_ofs();
        let player = (self.game.entities[0].pos, self.game.entities[0].angle);
        self.game.compose_object_world(slot, player);
    }

    /// `door_aot_set` and `door_aot_set_4p`: the area and its door record.
    fn set_door(&mut self, ops: &[i64], four_points: bool) {
        let at = |index: usize| ops.get(index).copied().unwrap_or(0);
        let slot = at(0) as usize;
        if slot >= ROOM_ACTION_SLOTS {
            crate::warning!("warning: RE2 door area {slot} is past the action slots");
            return;
        }
        let sat = at(2) as u8;
        let floor = at(3) as u8;
        let (zone, quad, rest) = if four_points {
            let corner = |index: usize| [at(5 + index * 2) as i16, at(6 + index * 2) as i16];
            (
                [0; 4],
                Some([corner(0), corner(1), corner(2), corner(3)]),
                13,
            )
        } else {
            (
                [at(5) as i16, at(6) as i16, at(7) as i16, at(8) as i16],
                None,
                9,
            )
        };
        let next = |index: usize| at(rest + index);
        let flags = probe_flags(sat);
        self.game.re2.gates[slot] = ActionGate::new(quad, sat, floor, at(4) as u8);
        self.game.room_actions[slot] = Some(RoomAction {
            slot: slot as u8,
            kind: RoomActionKind::Door,
            zone,
            sce: at(1) as u8,
            handler: 1,
            flags,
            params: [0; 8],
            item_data: None,
            room_items_flag: 0xFF,
            reach_animation: false,
        });
        self.game.doors[slot] = Some(Door {
            slot: slot as u8,
            zone,
            // The door type, which `Door_load` hands the DO2 script.
            direction: next(9) as u8,
            sfx: next(10) as u8,
            // The DO2 file.
            door_type: next(8) as u8,
            camera: next(6) as u8 & 0x3F,
            lock: next(11) as u8,
            next_room: next(5) as u8,
            next_pos: [next(0) as i32, next(1) as i32, next(2) as i32],
            next_angle: next(3) as i16,
            key: next(12) as u8,
            sub_type: flags,
            re2: Some(Re2Door {
                stage: next(4) as u8 + 1,
                room: next(5) as u8,
                cut: next(6) as u8,
                floor: next(7) as u8,
            }),
            target: None,
        });
    }
}

impl Host for GameHost<'_> {
    fn flag(&self, bank: u8, index: u8) -> bool {
        // A status task's bit is its screen's own state, not the bank's: a
        // scene that gives an item waits on it (room 60C's `aot_on`, then
        // `ck(1, 16, 1)`).
        if bank == STATUS_BANK && index == STATUS_WINDOW {
            return self.game.re2_status_task_up();
        }
        self.game.re2_flag(bank, index)
    }

    fn set_flag(&mut self, bank: u8, index: u8, op: u8) {
        // A script that raises the status task's bit itself asks for the
        // status screen: `Game_loop` tests the bit where it tests START's
        // press, after the scripts (room 111, once the crank is gone). The
        // bank never holds the bit.
        if bank == STATUS_BANK && index == STATUS_WINDOW {
            // `Set`'s 7 turns the bit over.
            let raise = match op {
                0 => false,
                1 => true,
                7 => !self.game.re2_status_task_up(),
                _ => return,
            };
            // `Sce_Status` raised the bit and nothing else of a status
            // task's, so a `Set` after it in the same pass takes it back:
            // game mode 1 finds the bit down and loads the pass's door.
            if !raise && self.game.re2_script_map.is_none() {
                self.game.re2_status_request = false;
            }
            // A status task with a screen of its own keeps its bit.
            self.game.re2_status_raised = raise && !self.game.re2_status_task_owned();
            return;
        }
        self.game.set_re2_flag(bank, index, op);
    }

    fn var(&self, index: u8) -> u16 {
        match index {
            VAR_CUT => u16::from(self.game.re2.scd_var_cut()),
            // The scripts' stage and room are the origin's, as RE1's `B_STAGE`.
            VAR_STAGE => u16::from(self.game.origin().re2_stage().saturating_sub(1)),
            VAR_ROOM => u16::from(self.game.origin().room),
            _ => self.game.re2.vars[usize::from(index)],
        }
    }

    fn set_var(&mut self, index: u8, value: u16) {
        self.game.re2.vars[usize::from(index)] = value;
    }

    fn waiting(&self) -> bool {
        self.game.message.active || self.game.re2.flag(STATUS_BANK, STATUS_VOICE)
    }

    fn random(&mut self) -> u16 {
        self.game.re2.sce_rnd_set();
        self.game.re2.vars[usize::from(crate::scd2::vm::RANDOM_VAR)]
    }

    fn take_events(&mut self) -> Vec<(u8, u8)> {
        std::mem::take(&mut self.game.re2.pending_events)
    }

    fn exec(&mut self, task: usize, op: &'static Op, operands: &[i64]) -> Step {
        let at = |index: usize| operands.get(index).copied().unwrap_or(0);
        match op.mnemonic {
            "door_aot_set" => self.set_door(operands, false),
            "door_aot_set_4p" => self.set_door(operands, true),
            "aot_set" => self.set_area(operands, false),
            "aot_set_4p" => self.set_area(operands, true),
            "item_aot_set" => self.set_item_area(operands, false),
            "item_aot_set_4p" => self.set_item_area(operands, true),
            "sce_8d" => self.sce_8d(operands),
            "aot_reset" => self.reset_area(operands),
            "aot_on" => {
                if let Some(Some(action)) = self.game.room_actions.get(at(0) as usize).copied() {
                    self.game.fire_re2_area(action);
                    // The scripts run after `Player_move`, and a crouching
                    // pick-up's `Sce_Item` sets the routine there and then.
                    if self.game.re2_crouch_start {
                        self.game.tick_re2_crouch();
                    }
                }
            }
            "message_on" => {
                let up = self.game.message.menu_choice_id() & 0x80 != 0;
                self.game.show_re2_message(at(1) as u8);
                // Its last two bytes, a word, are the `fg_stop` bits the
                // message holds up while it shows: `0xFFFF` on a check in
                // play, none in a scene. `Message_on` (`0x4E5170`) raises
                // them itself after `Mess_set`, so they hold the rest of the
                // tick's moves. `Mess_set` raises `fg_status`'s `0x40` with
                // a message it takes ([`GameState::set_re2_message_stop`]).
                let stop = u16::from_le_bytes([at(3) as u8, at(4) as u8]);
                if !up && self.game.message.active {
                    self.game.set_re2_message_stop(stop);
                }
                // Even when `Mess_set` refused it, a message being up.
                *self.game.re2.fg_stop_mut() |= u32::from(stop) << 16;
            }
            "cut_chg" => self.change_cut(at(0) as u8),
            "cut_old" => {
                let cut = self.game.re2.cut_old;
                // `Cut_old_0` goes through `FUN_004e5020` too, which keeps
                // the cut it replaces and raises the load.
                self.game.re2.cut_old = self.game.re2.scd_var_cut();
                self.game.re2.var_cut = Some(cut);
                self.lock_cut(false);
                self.game.set_camera_cut(usize::from(cut));
                self.game.re2.bg_load = true;
                self.game.re2.cut_no_load = false;
                self.game.re2.set_flag(STATUS_BANK, STATUS_CUT_CHANGED, 1);
            }
            "cut_auto" => self.lock_cut(at(0) != 1),
            // `sce_line_start` and `sce_line_end` only step over themselves.
            "sce_line_start" | "sce_line_end" => {}
            "sce_line_main" => self.game.re2.can_draw = at(0) as u8,
            "sce_scr_move" => self.game.re2.scroll = at(1) as i16,
            // `Col_chg_set` (`0x4E8F40`): the first colour change of the
            // object the task has (`work_set`), if it has one.
            "col_chg_set" => {
                if let Some(Work::Object(slot)) = self.game.re2.work.get(task).copied()
                    && let Some(change) = (self.game.re2.colour_changes.iter_mut())
                        .find(|change| change.object == slot)
                {
                    change.set(at(0) as u8, at(1) as u8, at(2) as u8, at(3) as u8);
                }
            }
            // `Mirror_set` (0x4E8DB0).
            "mirror_set" => {
                self.game.re2.set_flag(STATUS_BANK, MIRROR_STATUS, 1);
                self.game.re2.mirror = Mirror {
                    axis: at(0) as u8,
                    at: at(1) as i16,
                    from: at(2) as i16,
                    to: at(3) as i16,
                };
            }
            // `Weapon_chg`, and its `Pl_weapon_ch`.
            "weapon_chg" => {
                self.game
                    .set_equipped(Some(at(0) as u8).filter(|&id| id != 0));
                self.game.re2.player.weapon_ch();
            }
            "light_pos_set" => self.light_edit(None, at(1), light_pos(at(2), at(3))),
            "light_kido_set" => self.light_edit(None, at(0), LightChange::Radius(at(1) as u16)),
            "light_color_set" => self.light_edit(
                None,
                at(0),
                LightChange::Color(light_rgb(at(1), at(2), at(3))),
            ),
            "light_pos_set2" => self.light_edit(Some(at(0)), at(1), light_pos(at(2), at(3))),
            "light_kido_set2" => {
                self.light_edit(Some(at(1)), at(2), LightChange::Radius(at(3) as u16))
            }
            "light_color_set2" => self.light_edit(
                Some(at(0)),
                at(1),
                LightChange::Color(light_rgb(at(2), at(3), at(4))),
            ),
            "cut_be_set" => self.game.re2.pending_cuts.push(CutEdit::SetGate {
                cut: at(0) as u8,
                index: at(1) as u8,
                value: at(2) as u8,
            }),
            "cut_replace" => self.game.re2.pending_cuts.push(CutEdit::Replace {
                a: at(0) as u8,
                b: at(1) as u8,
                changes: self.game.re2.cut_changes,
            }),
            "sca_id_set" => self.game.re2.pending_sca.push((at(0) as u8, at(1) as u16)),
            "flr_set" => self.game.re2.pending_flr.push((at(0) as u8, at(1) as u8)),
            "work_set" => {
                // `Work_set` (`0x4e5e90`) indexes `enemy_work` with a signed
                // byte, and the words before it are `splayer_work` and
                // `player_work`: 501's `work_set(3, 255)` is the partner.
                let enemy = at(1) as i8;
                let work = if at(0) == WK_PLAYER || (at(0) == WK_ENEMY && enemy == -2) {
                    Work::Player
                } else if (at(0) == WK_SPLAYER || (at(0) == WK_ENEMY && enemy == -1))
                    && self.character_mut(SPLAYER_SLOT as u8).is_some()
                {
                    Work::Character(SPLAYER_SLOT as u8)
                } else if at(0) == WK_ENEMY
                    && enemy >= 0
                    && self.character_mut(at(1) as u8).is_some()
                {
                    Work::Character(at(1) as u8)
                } else if at(0) == WK_OBJECT && self.game.objects.record(at(1) as usize).is_some() {
                    Work::Object(at(1) as u8)
                } else {
                    Work::Other
                };
                if let Some(slot) = self.game.re2.work.get_mut(task) {
                    *slot = work;
                }
                if let Some(speeds) = self.game.re2.speeds.get_mut(task) {
                    *speeds = [0; 12];
                }
            }
            "sce_em_set" => self.sce_em_set(at),
            // `Replace_rdt` drops the banks `fg_rbj_set` names, for the load's
            // `Rbj_set` to choose from what is left. Its compaction is
            // followed on the RDT's own bytes for the room bank's sound
            // pointers, which it leaves off the sound sections
            // (`crate::rdt2::replace`), and its loop shifts `fg_rbj_set` left
            // once for each bank. The works' memory follows it too
            // (`crate::heap2`).
            "rbj_reset" => {
                let flags = self.game.re2.banks[usize::from(RBJ_BANK)][0];
                self.game.re2_heap.rbj_reset(flags);
                self.game.re2.rbj_dropped = Some(flags);
                let replaced = match self.game.re2.room_sound.take() {
                    Some(sound) => std::sync::Arc::unwrap_or_clone(sound).replace_again(flags),
                    None => self
                        .game
                        .re2_heap_files
                        .read(&crate::heap2::rdt_entry(&self.game.id.code()))
                        .and_then(|rdt| crate::se2::RoomSound::replace(&rdt, flags)),
                };
                if let Some((sound, flags)) = replaced {
                    self.game.re2.room_sound = Some(std::sync::Arc::new(sound));
                    self.game.re2.banks[usize::from(RBJ_BANK)][0] = flags;
                }
            }
            "sce_em_set2" => self.sce_em_set2(at),
            "obj_model_set" => self.obj_model_set(at),
            "speed_set" => {
                if let Some(speed) = self
                    .game
                    .re2
                    .speeds
                    .get_mut(task)
                    .and_then(|speeds| speeds.get_mut(at(0) as usize))
                {
                    *speed = at(1) as i16;
                }
            }
            "add_aspeed" => {
                if let Some(speeds) = self.game.re2.speeds.get_mut(task) {
                    for index in 0..6 {
                        speeds[index] = speeds[index].wrapping_add(speeds[index + 6]);
                    }
                }
            }
            "add_speed" => self.add_speed(task),
            // The game only ever gives this to enemies (kind 3).
            "kage_set" if at(0) == 3 => {
                if let Some(character) = self.character_mut(at(1) as u8) {
                    let kage = Kage {
                        color: at(2) as u32 | (at(3) as u32) << 8 | (at(4) as u32) << 16,
                        half: (at(5) as i32, at(6) as i32),
                        off: (at(7) as i32, at(8) as i32),
                    };
                    character.kage = Some(kage);
                    // `Sce_Kage_set` writes the one `KAGE_WORK` the body's own
                    // routine writes: its colour, sizes and offset stand until
                    // the body writes them again, and `pPos` stays. So does
                    // its `Be_flg`: a shadow the body has switched off stays
                    // off.
                    if let Some(zombie) = character.zombie.as_mut() {
                        // What a pool has grown by so far is in the sizes it
                        // writes over, and what it grows by next isn't.
                        let dead = character.work.routine[0] == 7;
                        let pool = if dead { i32::from(zombie.pool) } else { 0 };
                        let licker = zombie.licker.as_mut();
                        let grown =
                            pool + licker.map_or(0, |licker| licker.shadow_written(kage.color));
                        zombie.shadow_half = Some(kage.half.0 - grown);
                        zombie.shadow_half_z = Some(kage.half.1 - grown);
                        zombie.shadow_color = None;
                        if let Some(place) = zombie.shadow_place.as_mut() {
                            (place.1, place.2) = (kage.off.0 as i16, kage.off.1 as i16);
                        }
                    }
                }
            }
            "pos_set" if self.task_object(task).is_some() => {
                // `Pos_set` (0x4E6150) moves room 303's first four objects
                // 0x28 toward -x too, as `Obj_model_set` places them, unless
                // the new `Pos_x` is 0.
                let origin = self.game.origin();
                let first_four =
                    matches!(self.game.re2.work.get(task), Some(Work::Object(slot)) if *slot < 4);
                let mut x = at(1) as i32;
                if (origin.re2_stage(), origin.room) == (3, 3) && first_four && x != 0 {
                    x -= 0x28;
                }
                if let Some(object) = self.task_object(task) {
                    object.pos = [x, at(2) as i32, at(3) as i32];
                }
            }
            // `Super_set` (`0x4E59E0`): the object hangs on a parent, and its
            // position and rotation become offsets on it. `Om_trans` composes
            // and draws it there each frame.
            "super_set" if self.task_object(task).is_some() => {
                let parent = crate::objects::SuperParent::decode(at(1) as u8, at(2) as u8);
                if let Some(object) = self.task_object(task) {
                    object.set_super_parent(parent);
                    object.pos = [at(3), at(4), at(5)].map(|v| i32::from(v as i16));
                    object.rotation = [at(6) as i16, at(7) as i16, at(8) as i16];
                }
            }
            // `Super_reset` (`0x4E5E30`): back on the identity matrix, at the
            // world position `Obj_model_set` or `Om_trans` last composed
            // (`+0x68..+0x70`), with the rotation from its operands. Five of
            // the scripts move the object on from there with `add_speed`.
            "super_reset" if self.task_object(task).is_some() => {
                if let Some(object) = self.task_object(task) {
                    object.set_super_parent(crate::objects::SuperParent::World);
                    object.pos = object.work_m.t;
                    object.rotation = [at(1), at(2), at(3)].map(|v| v as i16);
                }
            }
            "super_on" => self.super_on(task, operands),
            "dir_set" if self.task_object(task).is_some() => {
                if let Some(object) = self.task_object(task) {
                    object.rotation = [at(1) as i16, at(2) as i16, at(3) as i16];
                }
            }
            "xa_on" => {
                // `scd_var_stage` + 1: a letter stage's room reads its
                // stage's bank.
                let stage = if at(0) == 0 {
                    self.game.origin().re2_stage()
                } else {
                    0
                };
                self.game.re2.xa_play(stage, at(1) as u8);
            }
            "pos_set" if self.task_character(task).is_some() => {
                let pos = [at(1) as i32, at(2) as i32, at(3) as i32];
                if let Some(character) = self.task_character(task) {
                    character.body.pos = pos;
                }
            }
            // `Dir_set` (`0x4E61E0`) writes `Cdir_x`, `Cdir_y` and `Cdir_z`.
            "dir_set" if self.task_character(task).is_some() => {
                let [x, angle, z] = [at(1) as u16, at(2) as u16, at(3) as u16];
                if let Some(character) = self.task_character(task) {
                    set_character_cdir(character, [x, angle, z]);
                }
            }
            "plc_motion" if self.task_character(task).is_some() => {
                if let Some(character) = self.task_character(task) {
                    crate::player2::plc_motion(
                        &mut character.work,
                        at(0) as u8,
                        at(1) as u8,
                        at(2) as u8,
                    );
                }
            }
            "plc_dest" if self.task_character(task).is_some() => {
                if let Some(character) = self.task_character(task) {
                    crate::player2::plc_dest(
                        &mut character.work,
                        character.id,
                        at(1) as u8,
                        at(2) as u8,
                        at(3) as i16,
                        at(4) as i16,
                    );
                }
            }
            "plc_stop" if self.task_character(task).is_some() => {
                if let Some(character) = self.task_character(task) {
                    crate::player2::plc_stop(&mut character.work);
                }
            }
            "plc_cnt" if self.task_character(task).is_some() => {
                if let Some(character) = self.task_character(task) {
                    character.work.move_cnt = at(0) as u8;
                }
            }
            "pos_set" if self.work_is_player(task) => {
                self.game.re2.pending_player.pos = Some([at(1) as i32, at(2) as i32, at(3) as i32]);
            }
            "dir_set" if self.work_is_player(task) => {
                self.set_player_cdir([at(1) as i16, at(2) as i16, at(3) as i16]);
            }
            // `Sce_espr_on`, on the world's matrix: the id's low byte is the
            // type and its high byte the row. `Sce_espr_on2` takes a group for
            // `Sce_espr_kill2` first, and the 3D ones a turn before the
            // direction.
            "sce_espr_on" | "sce_espr_on2" | "sce_espr3d_on" | "sce_espr3d_on2" => {
                let [kind, row] = (at(1) as u16).to_le_bytes();
                let is_3d = op.mnemonic.starts_with("sce_espr3d");
                let call = EsprCall {
                    kind,
                    row,
                    size: at(3) as u16,
                    dir: at(if is_3d { 10 } else { 7 }) as i16,
                    at: [at(4) as i16, at(5) as i16, at(6) as i16],
                    rotation: if is_3d {
                        [at(7) as i16, at(8) as i16, at(9) as i16]
                    } else {
                        [0; 3]
                    },
                    group: if op.mnemonic.ends_with('2') {
                        at(0) as u8
                    } else {
                        0
                    },
                };
                // A character's matrix waits for its pose (`run_esprs`); an
                // object's `Work_m` and the world's are there now.
                // Behind a waiting call the others wait too, so the pool's
                // slots go out in the calls' order.
                let [matrix, id] = (at(2) as u16).to_le_bytes();
                let matrix = EsprMatrix::of(matrix as i8, id);
                let waiting = !self.game.re2.pending_esprs.is_empty();
                match matrix {
                    Some(EsprMatrix {
                        object: Some(object),
                        ..
                    }) => {
                        let worlds = crate::character2::object_worlds(self.game);
                        if let Some(&world) = worlds.get(usize::from(object)) {
                            let re2 = &mut self.game.re2;
                            if waiting {
                                re2.pending_esprs.push(PendingEspr {
                                    call,
                                    matrix,
                                    root: Some(world),
                                    killed_at: None,
                                });
                            } else {
                                re2.effects.call_placed_on_object(call, object, world);
                            }
                        }
                    }
                    Some(on) => {
                        let root = match (on.slot, on.part) {
                            (None, None) => {
                                let player = &self.game.entities[0];
                                Some(crate::player2::Matrix {
                                    // As the last draw's `Joint_trans2` left it: a
                                    // turn this pass is in `Cdir` alone.
                                    m: (self.game.re2.player.drawn_turn).unwrap_or_else(|| {
                                        self.game.re2.player.body_rotation(player.angle)
                                    }),
                                    t: self.game.re2.pending_player.pos.unwrap_or(player.pos),
                                })
                            }
                            (Some(slot), None) => {
                                let body = self.game.re2.characters.0.get(slot);
                                body.and_then(Option::as_deref)
                                    .map(crate::character2::own_matrix)
                            }
                            (_, Some(_)) => None,
                        };
                        self.game.re2.pending_esprs.push(PendingEspr {
                            call,
                            matrix,
                            root,
                            killed_at: None,
                        });
                    }
                    None if waiting => {
                        self.game.re2.pending_esprs.push(PendingEspr {
                            call,
                            matrix: None,
                            root: None,
                            killed_at: None,
                        });
                    }
                    None => {
                        self.game.re2.effects.call_placed(call);
                    }
                }
            }
            "sce_espr_kill2" => {
                let group = at(0) as u8;
                let re2 = &mut self.game.re2;
                re2.kill_pending_esprs(|call, _| call.group == group);
                re2.effects.kill_group(group);
            }
            // `Sce_82` (`0x4E7160`): 6 kills every effect (room 613's
            // terminal, before it puts the screen's glow back). Any other
            // kills every one on `Get_matrix(a, b)`'s matrix (room 617's
            // `sce_82(0, 0)` before its glow), those this pass asked for
            // included.
            "sce_82" => {
                let re2 = &mut self.game.re2;
                if at(0) == 6 {
                    re2.kill_pending_esprs(|_, _| true);
                    re2.effects.kill_all();
                } else {
                    let matrix = EsprMatrix::of(at(0) as i8, at(1) as u8);
                    let key = matrix.map_or(crate::esp2::MatrixKey::Identity, EsprMatrix::key);
                    re2.kill_pending_esprs(|_, pending| pending == matrix);
                    re2.effects.kill_matrix(key);
                }
            }
            // `Sce_shake_on`: `SetGeomOffset`, for this frame only (the next tick's
            // `roll_screen_shake` is `WinMain`'s `ResetGeom`).
            "sce_shake_on" => {
                let shake = [-(at(0) as i8 as i32), -(at(1) as i8 as i32)];
                self.game.screen_shake = shake;
            }
            "sce_fade_set" => self.fade_write(
                at(0) as u8,
                FadeWrite::Set {
                    kind: at(1) as u8,
                    mask: at(2) as u8,
                    add: at(3) as i16,
                },
            ),
            // `Sce_fade_adjust` (`0x4E83C0`): stage 6's lit rooms hold the
            // fade while `fg_status`'s 0x80000 is up.
            "sce_fade_adjust" => {
                let origin = self.game.origin();
                if !fade_adjust_held(origin.re2_stage(), origin.room, self.game.re2.flag(1, 12)) {
                    self.fade_write(at(0) as u8, FadeWrite::Adjust(at(1) as i16));
                }
            }
            // `Sce_parts_bomb` (`0x4E8E10`): the part's colour and `Be_flg |=
            // 0x4a`, by which the draw's `Parts_bomb` has it from then on.
            "sce_parts_bomb" => {
                let part = at(1) as u8;
                if let Some(character) = self.task_character(task) {
                    let rgb =
                        at(2) as u8 as u32 | (at(3) as u8 as u32) << 8 | (at(4) as u8 as u32) << 16;
                    if let Some(slot) = character.work.part_rgb.get_mut(usize::from(part)) {
                        *slot = rgb;
                    }
                    if let Some(zombie) = character.zombie.as_mut() {
                        zombie.script_drops.push(crate::zombie2::ScriptThrow::Bomb(
                            crate::zombie2::ScriptBomb {
                                part,
                                dir: at(5) as i16,
                                speed: at(6) as i16,
                                gain: at(7) as i16,
                                up: at(8) as i16,
                                gravity: at(9) as i16,
                            },
                        ));
                    } else {
                        // Only an enemy's parts fly here; anyone else's is gone.
                        crate::player2::set_part_flags(&mut character.work, part, 0);
                    }
                }
            }
            "sce_parts_down" => {
                if let Some(zombie) = self
                    .task_character(task)
                    .and_then(|character| character.zombie.as_mut())
                {
                    zombie.script_drops.push(crate::zombie2::ScriptThrow::Down(
                        crate::zombie2::ScriptDrop {
                            part: at(0) as u8,
                            angle: at(1) as i16,
                            along: at(2) as i16,
                            up: at(3) as i16,
                            gravity: at(4) as u8,
                            rest: [at(6) as i16, at(7) as i16, at(8) as i16],
                        },
                    ));
                }
            }
            // `Esp_kill` on `Get_matrix`'s matrix: only the effects started on
            // it, those this pass asked for on a character's included.
            "sce_espr_kill" => {
                let (kind, row) = (at(0) as u8, at(1) as u8);
                let matrix = EsprMatrix::of(at(2) as i8, at(3) as u8);
                let key = matrix.map_or(crate::esp2::MatrixKey::Identity, EsprMatrix::key);
                let re2 = &mut self.game.re2;
                re2.kill_pending_esprs(|call, pending| {
                    (call.kind, call.row, pending) == (kind, row, matrix)
                });
                re2.effects.kill_on(kind, row, key);
            }
            "sce_bgm_control" => {
                let place = self.game.re2_music_place();
                self.game.re2.music.control(
                    [
                        at(0) as u8,
                        at(1) as u8,
                        at(2) as u8,
                        at(3) as u8,
                        at(4) as u8,
                    ],
                    place,
                );
            }
            "se_on" => self.se_on(at),
            "sce_bgmtbl_set" => {
                self.game
                    .re2
                    .bgm
                    .set(at(1) as u8, at(2) as u8, at(3) as u16, at(4) as u16);
            }
            "plc_motion" if self.work_is_player(task) => {
                crate::player2::plc_motion(
                    &mut self.game.re2.player,
                    at(0) as u8,
                    at(1) as u8,
                    at(2) as u8,
                );
            }
            "plc_dest" if self.work_is_player(task) => {
                let id = self.game.re2.pl_id;
                crate::player2::plc_dest(
                    &mut self.game.re2.player,
                    id,
                    at(1) as u8,
                    at(2) as u8,
                    at(3) as i16,
                    at(4) as i16,
                );
            }
            // A character that isn't modelled is there as soon as it's told
            // to go: the destination's flag goes up for the next pass, whose
            // `edwhile` on it would miss one that this pass's end clears.
            "plc_dest" => {
                let flag = at(2) as u8;
                if flag != 0 {
                    self.game.re2.unmodelled_arrivals.push(flag);
                }
            }
            // `Parts_set` writes the task's work's part: an object's, or no
            // work's, isn't modelled and does nothing.
            "parts_set" => {
                let (part, case, value) = (at(1) as u8 as i8, at(2) as u8, at(3) as i16);
                let room_702 = self.game.origin().re2_room_code() == 0x702;
                if let Some(character) = self.task_character(task) {
                    crate::player2::parts_set(&mut character.work, part, case, value, room_702);
                } else if self.work_is_player(task) {
                    crate::player2::parts_set(
                        &mut self.game.re2.player,
                        part,
                        case,
                        value,
                        room_702,
                    );
                }
            }
            "plc_neck" if self.task_character(task).is_some() => {
                let words = [at(1) as i16, at(2) as i16, at(3) as i16];
                let rates = [at(4) as u8, at(5) as u8];
                if let Some(character) = self.task_character(task) {
                    crate::player2::plc_neck(&mut character.work, at(0) as u8, words, rates);
                }
            }
            "plc_neck" if self.work_is_player(task) => {
                crate::player2::plc_neck(
                    &mut self.game.re2.player,
                    at(0) as u8,
                    [at(1) as i16, at(2) as i16, at(3) as i16],
                    [at(4) as u8, at(5) as u8],
                );
            }
            "plc_ret" if self.work_is_player(task) => {
                crate::player2::plc_ret(&mut self.game.re2.player);
                // `Plc_ret` clears the player's `Type` high nibble too (its
                // Id is under 0x10), `KIND_NOT_MOVED` among it.
                self.game.re2.player.kind = plc_ret_kind(0, self.game.re2.player.kind);
            }
            "plc_stop" if self.work_is_player(task) => {
                crate::player2::plc_stop(&mut self.game.re2.player);
            }
            "plc_rot" if self.task_character(task).is_some() => {
                let by = at(1) as i16;
                let which = at(0);
                if let Some(character) = self.task_character(task) {
                    match which {
                        0 => character.work.sce_free[0] = by,
                        1 => character.work.sce_free[1] = by,
                        _ => {}
                    }
                }
            }
            "plc_flg" if self.task_character(task).is_some() => {
                let value = at(1) as u16;
                let how = at(0);
                if let Some(character) = self.task_character(task) {
                    let work = &mut character.work;
                    match how {
                        0 => work.sce_flg |= value,
                        1 => work.sce_flg = value,
                        2 => work.sce_flg ^= value,
                        _ => {}
                    }
                }
            }
            "plc_ret" if self.task_character(task).is_some() => {
                if let Some(character) = self.task_character(task) {
                    crate::player2::plc_ret(&mut character.work);
                    // A partner's live `Type` is `kind`, an enemy's is
                    // `work.kind` (`sce_em_set`): `Plc_ret` clears +0x10f.
                    character.kind = plc_ret_kind(character.id, character.kind);
                    character.work.kind = plc_ret_kind(character.id, character.work.kind);
                }
            }
            // Both write `fg_status` whether or not a partner is in play.
            "splc_sce" => {
                if let Some(character) = self.task_character(task) {
                    splc_sce(character);
                }
                self.game.re2.set_partner_bit(false);
            }
            "splc_ret" => {
                let life = self.game.re2.partner_life;
                if let Some(character) = self.task_character(task) {
                    splc_ret(character, life);
                }
                self.game.re2.set_partner_bit(true);
            }
            // `Sce_heal` (opcode 0x83, `0x4E8FB0`): the player's life back to
            // `Max_life`, and the poison and its timer gone (room 410's scene
            // as Ada takes over).
            "sce_heal" => {
                let max = self.game.max_health;
                if let Some(player) = self.game.entities.first_mut() {
                    player.health = max;
                }
                self.game.set_health_copy(max);
                self.game.re2.player.poisoned = false;
                self.game.re2.player.poison_timer = 0;
            }
            // `Sce_poison_ck` (opcode 0x86, `0x4E90C0`): whether
            // `poison_status` is set (the blue herbs growing at rooms 408 and
            // 60A, and in the extra modes' B00, B16, D01, D08, F07 and F08).
            "poison_ck" => {
                if !self.game.re2.player.poisoned {
                    return Step::False;
                }
            }
            "poison_clr" => crate::player2::poison_clr(&mut self.game.re2.player),
            // `Sce_81` (opcode 0x81, `0x4E8660`): the count of the slot in
            // hand against a byte, 0 with nothing in hand. Room 60A asks it
            // of the weapon fired at the plant: `sce_81(1, 0)`, any left.
            "sce_81" => {
                let count = self
                    .game
                    .equipped_slot
                    .and_then(|slot| self.game.inventory.get(slot))
                    .map_or(0, |slot| slot.quantity);
                let value = at(1) as u8;
                let passes = match at(0) as u8 {
                    0 => count == value,
                    1 => count > value,
                    2 => count >= value,
                    3 => count < value,
                    4 => count <= value,
                    5 => count != value,
                    6 => count & value != 0,
                    _ => true,
                };
                if !passes {
                    return Step::False;
                }
            }
            // `Mizu_div_set` (`0x4E85F0`) fails for 0, and keeps the 0.
            "mizu_div_set" => {
                self.game.re2.water_div.max = at(0) as u8;
                if self.game.re2.water_div.max == 0 {
                    return Step::False;
                }
            }
            "heal_partner" => self.game.re2.heal_partner(),
            // `Sce_84` (`0x4E8FE0`): the status screen opens on the map.
            "sce_84" => self.game.request_re2_script_map(at(0) as u8),
            "plc_rot" if self.work_is_player(task) => {
                let by = at(1) as i16;
                match at(0) {
                    0 => self.game.re2.player.sce_free[0] = by,
                    1 => self.game.re2.player.sce_free[1] = by,
                    _ => {}
                }
            }
            "plc_flg" if self.work_is_player(task) => {
                let work = &mut self.game.re2.player;
                let value = at(1) as u16;
                match at(0) {
                    0 => work.sce_flg |= value,
                    1 => work.sce_flg = value,
                    2 => work.sce_flg ^= value,
                    _ => {}
                }
            }
            "plc_cnt" if self.work_is_player(task) => {
                self.game.re2.player.move_cnt = at(0) as u8;
            }
            // `Dir_ck`: a target within `range` of the way the work faces.
            "dir_ck" => {
                let member = |host: &mut Self, member| host.member(task, member);
                if let (Some(x), Some(z), Some(angle)) = (
                    member(self, MEMBER_POS_X as u8),
                    member(self, MEMBER_POS_X as u8 + 2),
                    member(self, MEMBER_ANGLE),
                ) {
                    let to = crate::player2::direction_ck(x, z, at(1) as i32, at(2) as i32);
                    let range = at(3) as i32;
                    let off = (i32::from(to) - angle + range) & 0xFFF;
                    if off >= range * 2 {
                        return Step::False;
                    }
                }
            }
            // `Sce_85` (`0x4E9030`): no record of the mask stands between the
            // two bodies, named by their places in `player_work`. An empty
            // slot is a dummy work in the original (`0x98E544`), whose place
            // isn't known here: the condition passes, which no room meets.
            "sce_85" => {
                let body = |index| crate::character2::body_of(self.game, at(index) as i16);
                if let (Some(from), Some(to)) = (body(0), body(1)) {
                    let (sca, mask) = (&self.game.re2.sca, at(3) as u16);
                    let blocked = if at(2) == 0 {
                        crate::zombie2::sca_ck_line_plan(sca, from, to, mask)
                    } else {
                        crate::zombie2::sca_ck_line(sca, from, to, mask)
                    };
                    if blocked {
                        return Step::False;
                    }
                }
            }
            "member_copy" => {
                let value = self.member(task, at(1) as u8).unwrap_or(0);
                self.set_var(at(0) as u8, value as u16);
            }
            // A member with no state behind it ends the loops waiting on it, as
            // a cutscene's moving object has already arrived.
            "member_cmp" => {
                let Some(value) = self.member(task, at(1) as u8) else {
                    return Step::False;
                };
                if !compare_member(at(2) as u8, value, at(3) as i32) {
                    return Step::False;
                }
            }
            "member_set" => self.set_member(task, at(0) as u8, at(1) as i32),
            // `Member_set2` reads the variable as a signed word (`MOVSX`).
            "member_set2" => {
                let value = i32::from(self.var(at(1) as u8) as i16);
                self.set_member(task, at(0) as u8, value);
            }
            "sce_key_ck" | "sce_trg_ck" => {
                let keys = if op.mnemonic == "sce_key_ck" {
                    self.game.re2.key
                } else {
                    self.game.re2.key_trg
                };
                if (keys & at(1) as u16 != 0) != (at(0) != 0) {
                    return Step::False;
                }
            }
            "keep_item_ck" => {
                if !self.game.has_item(at(0) as u8) {
                    return Step::False;
                }
            }
            // `Sce_Item_get` (`0x4E8830`): `Set_item`, which joins no stack.
            "sce_item_get" => self.game.set_re2_item(at(0) as u8, at(1) as u8),
            // The PC executable has no rumble: both handlers (`0x4E9110`) only
            // step over their operands.
            "vib_set0" | "vib_set1" => {}
            "se_vol" => self.game.re2.se_vol.toggle(at(0) as u8),
            // `0x4E84B0` keeps a level below 0x80 for the next line's start.
            "xa_vol" => {
                if let Ok(level) = u8::try_from(at(0))
                    && level < 0x80
                {
                    self.game.re2.xa_volume = level;
                }
            }
            "sce_item_lost" => self.game.lose_re2_item(at(0) as u8),
            "sce_item_ck_lost" => self.game.spend_re2_item(at(0) as u8, at(1) as u8),
            "movie_on" => self.movie_on(at(0) as u8),
            _ => log_unmodelled(op.mnemonic),
        }
        Step::Next
    }
}

/// A `light_pos_set`'s axis is the member number: `0x0B` x, `0x0C` y, `0x0D` z.
fn light_pos(member: i64, value: i64) -> LightChange {
    LightChange::Pos {
        axis: (member as u8).wrapping_sub(0x0B),
        value: value as i16,
    }
}

fn light_rgb(red: i64, green: i64, blue: i64) -> [u8; 3] {
    [red as u8, green as u8, blue as u8]
}

/// `Load_member_branch` on a character.
/// `Load_member_branch` on an object: `Be_flg`, its position and its rotation.
fn object_member(object: &crate::objects::ObjectRecord, member: u8) -> Option<i32> {
    match member {
        0 => Some(i32::from(object.be_flg as u16)),
        1 => Some(i32::from((object.be_flg >> 16) as u16)),
        2..=5 => Some(i32::from(object.routine[usize::from(member) - 2])),
        MEMBER_ID => Some(i32::from(object.id)),
        MEMBER_TYPE => Some(i32::from(object.kind)),
        8 => Some(i32::from(object.at_obj_no)),
        MEMBER_AREA => Some(i32::from(object.at_sce_no)),
        // `Attribute`, an int of which `Obj_model_set` writes the low word.
        10 => Some(i32::from(object.attr as i16)),
        0x11 => Some(i32::from(object.floor)),
        0x0B..=0x0D => Some(object.pos[usize::from(member) - 0x0B]),
        0x0E..=0x10 => Some(i32::from(object.rotation[usize::from(member) - 0x0E])),
        // `Atd[0]`'s `Ofs_x`, `Ofs_y` and `Ofs_z`, then `At_w`, `At_h` and
        // `At_d`, which are read unsigned.
        0x20..=0x22 => Some(i32::from(object.atd2.ofs[usize::from(member) - 0x20])),
        0x23 => Some(i32::from(object.atd2.at_w)),
        0x24 => Some(i32::from(object.atd2.at_h)),
        0x25 => Some(i32::from(object.atd2.at_d)),
        _ => None,
    }
}

/// `Member_set_branch` on an object. `Be_flg`'s bit 19 is `Om_trans`' not drawn.
fn set_object_member(object: &mut crate::objects::ObjectRecord, member: u8, value: i32) {
    match member {
        0 => object.be_flg = object.be_flg & 0xFFFF_0000 | u32::from(value as u16),
        1 => object.be_flg = object.be_flg & 0xFFFF | u32::from(value as u16) << 16,
        2..=5 => object.routine[usize::from(member) - 2] = value as u8,
        MEMBER_ID => object.id = value as u8,
        MEMBER_TYPE => object.kind = value as u16,
        8 => object.at_obj_no = value as u8,
        MEMBER_AREA => object.at_sce_no = value as u8,
        10 => object.attr = value as u16,
        0x11 => object.floor = value as u8,
        0x0B..=0x0D => object.pos[usize::from(member) - 0x0B] = value,
        0x0E..=0x10 => object.rotation[usize::from(member) - 0x0E] = value as i16,
        // Room 112's shelves put their box over all of their way as they
        // start to slide, and take it in again as they go.
        0x20..=0x22 => object.atd2.ofs[usize::from(member) - 0x20] = value as i16,
        0x23 => object.atd2.at_w = value as u16,
        0x24 => object.atd2.at_h = value as u16,
        0x25 => object.atd2.at_d = value as u16,
        _ => return,
    }
    object.sync_active_from_be_flg();
}

fn character_member(character: &Character, member: u8) -> Option<i32> {
    if let Some(axis) = usize::from(member)
        .checked_sub(MEMBER_POS_X)
        .filter(|axis| *axis < 3)
    {
        return Some(character.body.pos[axis]);
    }
    match member {
        // `Be_flg`'s low and high words, as `Load_member_branch` reads them.
        0 => Some(i32::from(character.be_flg as u16)),
        1 => Some(i32::from((character.be_flg >> 16) as u16)),
        MEMBER_ID => Some(i32::from(character.id)),
        MEMBER_AREA => Some(i32::from(character.area)),
        MEMBER_ANGLE => Some(i32::from(character.body.angle as i16)),
        MEMBER_SCA_OLD_X | MEMBER_SCA_OLD_Z => Some(i32::from(
            character.body.collision_mirror[usize::from(member - MEMBER_SCA_OLD_X)] as i16,
        )),
        MEMBER_ZOMBIE_FLAGS => character
            .zombie
            .as_ref()
            .map(|zombie| i32::from(zombie.flags)),
        MEMBER_FLOOR if character.zombie.is_some() => character
            .zombie
            .as_ref()
            .map(|zombie| i32::from(zombie.floor)),
        // An enemy's `Cdir_x` and `Cdir_z` are the pair its routine turns
        // and its matrix takes.
        MEMBER_CDIR_X | MEMBER_CDIR_Z if character.zombie.is_some() => character
            .zombie
            .as_ref()
            .map(|zombie| i32::from(zombie.tilt[usize::from(member - MEMBER_CDIR_X) / 2] as i16)),
        MEMBER_TYPE => Some(i32::from(character_kind(character))),
        _ => crate::player2::member(&character.work, member),
    }
}

/// A character's `Type` as the original's one word holds it. A zombie's is
/// the work's; a scene character's or the partner's live word is `kind`
/// (`sce_em_set`'s, then `Spl_Init`'s and the scenes' bits), and the work's
/// keeps what stops it being moved.
pub(crate) fn character_kind(character: &Character) -> u16 {
    if character.zombie.is_some() {
        character.work.kind
    } else {
        character.kind | character.work.kind & crate::player2::KIND_NOT_MOVED
    }
}

/// `Member_set_branch` on a character.
/// A character whose `Id` a script has made a zombie's. `Em_move` now gives it
/// to `Em_Zombie`, whose init runs in the body and with the animations it has:
/// the room loaded nothing new for it. Room 202 turns Marvin so.
pub(crate) fn become_zombie(character: &mut Character, slot: u8) {
    let id = character.id;
    if !(0x10..=0x21).contains(&id) || character.zombie.is_some() {
        return;
    }
    // The same work: `nFloor` is `sce_em_set`'s or what a script set since.
    let (_, model_type, dead) = character.em_set;
    let mut zombie = crate::zombie2::spawned(slot, character.work.floor, model_type);
    zombie.dead_flag = dead;
    // The work is the scene character's, so `Root_ck` goes on from its turn.
    zombie.set_sight_turn(character.work.root_turn);
    // And its `Cdir_x` and `Cdir_z` are what a script left there.
    zombie.tilt = character.work.tilt.map(|axis| axis as u16);
    // Its init leaves `M` and the parts' `Workm` as the last draw had them.
    let own = crate::character2::own_matrix(character);
    zombie.take_draw(&character.work.parts, own.m, own.t);
    character.zombie = Some(zombie);
    character.body.radius = 0x1C2;
}

/// The three words of a character's `Cdir`: an enemy's outer pair is its
/// routine's, a scene character's the work's.
fn character_cdir(character: &Character) -> [u16; 3] {
    let [x, z] = match &character.zombie {
        Some(zombie) => zombie.tilt,
        None => character.work.tilt.map(|axis| axis as u16),
    };
    [x, character.body.angle, z]
}

fn set_character_cdir(character: &mut Character, [x, y, z]: [u16; 3]) {
    character.body.angle = y;
    character.work.tilt = [x as i16, z as i16];
    if let Some(zombie) = character.zombie.as_mut() {
        zombie.tilt = [x, z];
    }
}

fn set_character_member(character: &mut Character, member: u8, value: i32) {
    if let Some(axis) = usize::from(member)
        .checked_sub(MEMBER_POS_X)
        .filter(|axis| *axis < 3)
    {
        character.body.pos[axis] = value;
        return;
    }
    match member {
        // `Member_set_branch` writes a word of `Be_flg`, and leaves the other.
        0 => character.be_flg = character.be_flg & 0xFFFF_0000 | u32::from(value as u16),
        1 => character.be_flg = character.be_flg & 0xFFFF | u32::from(value as u16) << 16,
        MEMBER_ID => character.id = value as u8,
        MEMBER_AREA => character.area = value as u8,
        MEMBER_ANGLE => character.body.angle = value as u16,
        // `Sca_old_x` and `Sca_old_z`, where `Sca_ck_em` takes the body to
        // have come from: a script that moves a body with `pos_set` writes
        // them too, so the next check doesn't sweep the room between.
        MEMBER_SCA_OLD_X | MEMBER_SCA_OLD_Z => {
            character.body.collision_mirror[usize::from(member - MEMBER_SCA_OLD_X)] =
                i32::from(value as i16);
        }
        // `nFloor`, which a zombie's `Sca_ck_em` takes its floor's bit from:
        // room 112's window zombies get 10 (`main_27`, `main_2C`), which no
        // wall by the windows has.
        MEMBER_FLOOR if character.zombie.is_some() => {
            if let Some(zombie) = character.zombie.as_mut() {
                zombie.floor = value as u8;
            }
            crate::player2::set_member(&mut character.work, member, value);
        }
        MEMBER_CDIR_X | MEMBER_CDIR_Z if character.zombie.is_some() => {
            if let Some(zombie) = character.zombie.as_mut() {
                zombie.tilt[usize::from(member - MEMBER_CDIR_X) / 2] = value as u16;
            }
            crate::player2::set_member(&mut character.work, member, value);
        }
        MEMBER_ZOMBIE_FLAGS => {
            if let Some(zombie) = character.zombie.as_mut() {
                zombie.flags = value as u16;
            }
        }
        // The one word: a script that adds `0x8000` to a partner's `Type` and
        // takes it off again (room 501's cable car) leaves her other bits,
        // and one that clears a bit `sce_em_set` gave clears it for her code.
        MEMBER_TYPE if character.zombie.is_none() => {
            character.kind = value as u16;
            character.work.kind = value as u16;
        }
        _ => {
            crate::player2::set_member(&mut character.work, member, value);
        }
    }
}

#[cfg(test)]
mod tests {
    /// `Bg_load`'s, `Swap_Cbuff`'s and `Get_rgb2`'s tests of the lab's light.
    #[test]
    fn the_labs_green_light_waits_for_a_pictures_load_and_then_stays() {
        use super::{Re2State, STATUS_BANK, STATUS_LAB_LIGHT};
        let room = |id: &str| crate::state::RoomId::parse(id).unwrap();
        let (green, none) = ([0, 0x10, 0], [0; 3]);
        let mut re2 = Re2State::default();
        // Room 60F with the light off: nothing changes.
        assert!(!re2.step_lab_light(room("60F0"), 1, true));
        assert_eq!(re2.picture_light(room("60F0")), none);
        assert_eq!(re2.lab_rgb(room("60F0"), 0x0080_8080), 0x0080_8080);
        // It comes on: the parts at once, the picture at its next load.
        re2.set_flag(STATUS_BANK, STATUS_LAB_LIGHT, 1);
        assert!(!re2.step_lab_light(room("60F0"), 1, false));
        assert_eq!(re2.picture_light(room("60F0")), none);
        assert!(!re2.lab_light, "no picture has been lit");
        assert_eq!(re2.lab_rgb(room("60F0"), 0x0080_8080), 0x0070_8070);
        assert_eq!(re2.lab_rgb(room("60F0"), 0x0008_7F20), 0x0000_7F10);
        assert!(!re2.step_lab_light(room("60F0"), 2, true));
        assert_eq!(re2.picture_light(room("60F0")), green);
        assert!(re2.lab_light);
        // The next room's load clears the bit; the light stays, in its rooms,
        // on the first picture too when the last room wasn't one of them.
        assert!(!re2.step_lab_light(room("6080"), 0, true));
        assert!(re2.unlit_view);
        re2.enter_room_status();
        re2.set_flag(STATUS_BANK, STATUS_LAB_LIGHT, 0);
        for id in [
            "6090", "60A1", "60B0", "60C0", "60E0", "60F0", "6100", "6160",
        ] {
            assert_eq!(re2.picture_light(room(id)), green, "{id}");
        }
        for id in ["6080", "60D0", "6110", "6150", "5090"] {
            assert_eq!(re2.picture_light(room(id)), none, "{id}");
            assert_eq!(re2.lab_rgb(room(id), 0x0080_8080), 0x0080_8080, "{id}");
        }
    }

    /// `ko_joint_trans2` draws a body's parts under the light, and the skin's
    /// own function its part as it is.
    #[test]
    fn the_labs_light_leaves_a_skins_part_alone() {
        let room = crate::state::RoomId::parse("60A0").unwrap();
        let mut re2 = super::Re2State::default();
        let rgb = std::array::from_fn(|part| 0x0080_8080 + part as u32);
        assert_eq!(re2.lab_parts(room, rgb, 0b100), rgb);
        re2.lab_light = true;
        let lit = re2.lab_parts(room, rgb, 0b100);
        assert_eq!(lit[2], rgb[2]);
        assert_eq!((lit[0], lit[31]), (0x0070_8070, 0x0070_808F));
    }

    /// `Swap_Cbuff` (`0x4C4460`) loads room 60A's camera 0 again when the
    /// light comes on over it, and no other picture.
    #[test]
    fn the_labs_light_coming_on_loads_60as_first_camera_again() {
        use super::{Re2State, STATUS_BANK, STATUS_LAB_LIGHT};
        for (id, cut, again) in [("60A0", 0, true), ("60A0", 1, false), ("60B0", 0, false)] {
            let room = crate::state::RoomId::parse(id).unwrap();
            let mut re2 = Re2State::default();
            assert!(!re2.step_lab_light(room, cut, true));
            re2.set_flag(STATUS_BANK, STATUS_LAB_LIGHT, 1);
            assert_eq!(re2.step_lab_light(room, cut, false), again, "{id} {cut}");
            assert_eq!(re2.picture_light(room) != [0; 3], again, "{id} {cut}");
            assert!(!re2.step_lab_light(room, cut, false), "once");
        }
    }

    #[test]
    fn set_room_status_keep_drops_the_scene_and_voice_bits() {
        use super::{SET_ROOM_STATUS_KEEP, STATUS_SCENE, STATUS_VOICE};
        assert_eq!(SET_ROOM_STATUS_KEEP & (0x8000_0000 >> STATUS_SCENE), 0);
        assert_eq!(SET_ROOM_STATUS_KEEP & (0x8000_0000 >> STATUS_VOICE), 0);
    }

    use super::*;

    fn exec(game: &mut GameState, mnemonic: &str, operands: &[i64]) {
        let op = crate::scd2::opcode::by_mnemonic(mnemonic).unwrap();
        GameHost { game }.exec(0, op, operands);
    }

    /// `sce_line_main`'s first byte goes into `Can_draw`, the script's other
    /// two line instructions leave it, and `Cut_change` clears it.
    #[test]
    fn sce_line_main_sets_the_line_and_a_cut_change_clears_it() {
        let mut game = GameState::default();
        exec(&mut game, "sce_line_start", &[1, 1]);
        assert_eq!(game.re2.can_draw, 0);
        exec(&mut game, "sce_line_main", &[74, -1, 0]);
        exec(&mut game, "sce_line_end", &[]);
        assert_eq!(game.re2.can_draw, 74);
        exec(&mut game, "cut_chg", &[0]);
        assert_eq!(game.re2.can_draw, 0);
        // `Cut_check`'s zone does the same.
        game.re2.can_draw = 74;
        game.set_camera_cut(1);
        assert_eq!(game.re2.can_draw, 0);
    }

    /// Room 101's `sce_parts_bomb(0, 12, 64, 16, 16, 851, 100, 10, 0, 20)`:
    /// the zombie's arm turns dark red and flies off the way the shot goes,
    /// faster by 10 a tick and falling by 20 more, for 30 draws.
    #[test]
    fn a_scripts_bombed_part_flies_off_and_is_gone_after_thirty_draws() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1010").unwrap();
        let zombie = [0, 4, 0x1F, 0, 0, 0, 7, 0, 54, 0, 0, 0, 0, 0, 0];
        exec(&mut game, "sce_em_set", &zombie);
        exec(&mut game, "work_set", &[WK_ENEMY, 4]);
        let bomb = [0, 12, 64, 16, 16, 851, 100, 10, 0, 20];
        exec(&mut game, "sce_parts_bomb", &bomb);
        let character = game.re2.characters.0[4].as_deref_mut().unwrap();
        assert_eq!(character.work.part_rgb[12], 0x10_1040);
        assert_eq!(character.work.hidden_parts & 1 << 12, 0, "still drawn");
        let at = crate::player2::Matrix {
            m: crate::player2::rot_matrix([0; 3]),
            t: [-15000, -2300, -16000],
        };
        let zombie = character.zombie.as_mut().unwrap();
        zombie.take_script_drops(&[], 0, |_| Some(at));
        let (mut speed, mut fall, mut t) = (100, 0, at.t);
        for draw in 1..30 {
            game.re2.tick_parts_down(None);
            (speed, fall) = (speed + 10, fall + 20);
            let (x, z) = crate::player2::rotate(851, speed, 0);
            t = [t[0] + x, t[1] + fall, t[2] + z];
            let character = game.re2.characters.0[4].as_deref().unwrap();
            assert_eq!(character.work.hidden_parts & 1 << 12, 0, "draw {draw}");
            let zombie = character.zombie.as_ref().unwrap();
            assert_eq!(zombie.thrown[0].matrix.t, t, "draw {draw}");
        }
        game.re2.tick_parts_down(None);
        let character = game.re2.characters.0[4].as_deref().unwrap();
        assert_ne!(character.work.hidden_parts & 1 << 12, 0, "gone");
        assert_eq!(character.zombie.as_ref().unwrap().thrown, []);
        // Nothing here flies the part of a character that isn't an enemy.
        game.re2.characters.0[4].as_deref_mut().unwrap().zombie = None;
        exec(&mut game, "sce_parts_bomb", &[0, 9, 1, 2, 3, 0, 0, 0, 0, 0]);
        let work = &game.re2.characters.0[4].as_deref().unwrap().work;
        assert_eq!(work.part_rgb[9], 0x03_0201);
        assert_ne!(work.hidden_parts & 1 << 9, 0, "gone at once");
    }

    /// Room 20E's window (`mirror_set(0, -19800, -25000, -19000)`): the flag
    /// is up until the next load's `Set_room` mask, and the plane stays.
    #[test]
    fn mirror_set_raises_fg_status_0x10000_and_keeps_the_plane() {
        let mut game = GameState::default();
        exec(&mut game, "mirror_set", &[0, 45736, 40536, 46536]);
        assert_eq!(game.re2.banks[usize::from(STATUS_BANK)][0], 0x10000);
        let plane = Mirror {
            axis: 0,
            at: -19800,
            from: -25000,
            to: -19000,
        };
        assert_eq!(game.re2.mirror, plane);
        game.re2.enter_room_status();
        assert!(!game.re2.flag(STATUS_BANK, MIRROR_STATUS));
        assert_eq!(game.re2.mirror, plane);
    }

    #[test]
    fn movie_on_with_the_films_off_leaves_0x200_down_and_asks_for_two_held_frames() {
        let mut game = GameState::default();
        game.re2.set_flag(0, FG_SYSTEM_8000, 1);
        game.re2.sounds.push(SoundRequest::new(
            crate::se2::SoundId::decode(0x0200_0001).unwrap(),
            [0; 3],
        ));
        exec(&mut game, "movie_on", &[10]);
        assert!(!game.re2.flag(0, FG_SYSTEM_MOVIE));
        assert!(!game.re2.flag(0, FG_SYSTEM_8000));
        assert_eq!(game.re2.film, None);
        assert_eq!(game.re2.movie_set, Some(2));
        assert_eq!(game.re2.sound_close, Some(1));
        assert!(game.re2.sound_init);
    }

    #[test]
    fn movie_on_with_the_films_on_raises_0x200_and_queues_the_film() {
        let mut game = GameState::default();
        game.re2.films = true;
        exec(&mut game, "movie_on", &[10]);
        assert!(game.re2.flag(0, FG_SYSTEM_MOVIE));
        assert_eq!(game.re2.film, Some(10));
        assert_eq!(game.re2.sound_close, Some(0));
        assert!(!game.re2.sound_init);
    }

    #[test]
    fn room_200s_wait_loop_runs_once_with_the_films_off_and_holds_while_0x200_is_up() {
        let scripts = crate::scd2::akscr::compile(
            "#version 1\n#game re2\nproc main_00\n{\n    movie_on(5);\n    nop();\n    do\n    {\n        \
             evt_next();\n        nop();\n    }\n    while (ck(0, 22, 1));\n    set(4, 99, 1);\n    \
             evt_end(0);\n}\n",
        )
        .unwrap();
        for films in [false, true] {
            let mut game = GameState::default();
            game.re2.films = films;
            let mut vm = crate::scd2::vm::Vm::new(&scripts);
            vm.start_main();
            let mut tick = |game: &mut GameState| {
                vm.tick(&mut GameHost { game });
                game.re2.flag(4, 99)
            };
            assert!(!tick(&mut game), "the first tick waits at evt_next");
            if films {
                for _ in 0..4 {
                    assert!(!tick(&mut game), "the loop waits while the film plays");
                }
                game.re2.set_flag(0, FG_SYSTEM_MOVIE, 0);
            }
            assert!(tick(&mut game), "films {films}");
        }
    }

    /// `sce_em_set` of id `id` in slot 0, and `work_set` on it.
    fn spawn_character(game: &mut GameState, id: i64, flag: i64) {
        exec(
            game,
            "sce_em_set",
            &[0, 0, id, 0, 0, 0, 0, 0, flag, -100, 0, -200, 3950, 266, 4],
        );
        exec(game, "work_set", &[WK_ENEMY, 0]);
    }

    /// `Sce_em_set` clears `Model_type`'s 0x80 for an enemy whose kind isn't
    /// the last one's, and leaves it for the next of the same id: room 202's
    /// five zombies 0x1F, all 0x83, of whom the first draws his skin.
    #[test]
    fn the_first_of_a_kind_loses_model_types_top_bit() {
        let mut game = GameState::default();
        let model_types = |game: &GameState| -> Vec<u8> {
            let characters = game.re2.characters.0.iter().flatten();
            characters
                .map(|character| {
                    let zombie = character.zombie.as_ref().unwrap();
                    assert_eq!(zombie.model_type, character.em_set.1);
                    zombie.model_type
                })
                .collect()
        };
        let mut set = |slot: i64, id: i64, model_type: i64| {
            exec(
                &mut game,
                "sce_em_set",
                &[0, slot, id, 0, 0, 0, 0, model_type, 255, 0, 0, 0, 0, 0, 0],
            );
            model_types(&game)
        };
        set(0, 0x1F, 0x83);
        assert_eq!(set(1, 0x1F, 0x83), [3, 0x83]);
        // 0x10 is a kind of its own, and every other id shares one.
        set(2, 0x10, 0x81);
        set(3, 0x1E, 0x81);
        assert_eq!(set(4, 0x1F, 0x83), [3, 0x83, 1, 1, 0x83]);
        // The next room starts over.
        game.re2.characters = Default::default();
        let files = game.re2_heap_files.clone();
        game.re2_heap.enter_room(&files, "2020", 0xFFFF, false);
        exec(
            &mut game,
            "sce_em_set",
            &[0, 0, 0x1F, 0, 0, 0, 0, 0x83, 255, 0, 0, 0, 0, 0, 0],
        );
        assert_eq!(model_types(&game), [3]);
    }

    /// `Sce_em_set` places a scene character with its head's rates, by the
    /// clothes `fg_zapping` has then, before anything runs it.
    #[test]
    fn a_scene_character_is_placed_with_its_necks_rates() {
        let mut game = GameState::default();
        let rates = |game: &mut GameState| {
            spawn_character(game, 0x50, 255);
            let leon = game.re2.characters.0[0].take().unwrap();
            leon.work.neck.rates
        };
        assert_eq!(rates(&mut game), [0x68, 0xEC]);
        game.re2.set_flag(ZAPPING_BANK, 5, 1);
        assert_eq!(rates(&mut game), [0x10, 0xA9]);
    }

    /// Room 206's event 2: `cut_chg(11)` then `se_on(2, 267, 1, ...)`. The
    /// sound is placed from cut 11, which `Cut_chg` made `scd_var_cut`.
    #[test]
    fn a_sound_after_a_scripts_cut_change_is_placed_from_the_new_cut() {
        let mut game = GameState::default();
        exec(&mut game, "se_on", &[2, 267, 1, 0, 0, 0]);
        exec(&mut game, "cut_chg", &[11]);
        exec(&mut game, "se_on", &[2, 267, 1, 0, 0, 0]);
        let cuts: Vec<_> = game.re2.sounds.iter().map(|sound| sound.cut).collect();
        assert_eq!(cuts, [None, Some(11)]);
    }

    /// `Snd_se_3D` places every sound from `scd_var_cut`, whoever plays it:
    /// an enemy's or a footstep after the scripts' `cut_chg` is placed from
    /// the new cut, and a script's `se_on` before it from the tick's.
    #[test]
    fn every_sound_after_a_scripts_cut_change_is_placed_from_the_new_cut() {
        let mut game = GameState::default();
        game.re2.var_cut = Some(3);
        exec(&mut game, "se_on", &[2, 267, 1, 0, 0, 0]);
        exec(&mut game, "cut_chg", &[11]);
        let id = game.re2.sounds[0].id;
        game.re2.sounds.push(SoundRequest::new(id, [0; 3]));
        let cuts: Vec<_> = game
            .re2
            .sounds
            .iter()
            .map(|sound| game.re2.placement_cut(sound.cut))
            .collect();
        assert_eq!(cuts, [Some(3), Some(11)], "the script's, then the enemy's");
        assert_eq!(game.re2.placement_cut(None), Some(11), "a footstep");
    }

    #[test]
    fn each_status_start_sets_the_status_screens_repeat() {
        use crate::game::pad_repeat::{STATUS_SETTING, TITLE_SETTING};
        let mut game = GameState::default();
        game.is_re2_room = true;
        assert_eq!(
            (game.pad_repeat.mask, game.pad_repeat.delays),
            TITLE_SETTING
        );
        // The status screen and the item box (`init_re2_status`).
        game.init_re2_status();
        assert_eq!(
            (game.pad_repeat.mask, game.pad_repeat.delays),
            STATUS_SETTING
        );
        // A get-item window, on its sixth tick, for an item or a file.
        game.pad_repeat.set(TITLE_SETTING);
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        for _ in 0..5 {
            game.tick_re2_item_get(crate::game::status2::Input::default());
            assert_eq!(game.pad_repeat.mask, TITLE_SETTING.0);
        }
        game.tick_re2_item_get(crate::game::status2::Input::default());
        assert_eq!(
            (game.pad_repeat.mask, game.pad_repeat.delays),
            STATUS_SETTING
        );
    }

    /// `Obj_model_set` moves room 303's first four objects 0x28 toward -x
    /// (and those of Extreme Battle's C03, which is 303 to `scd_var_stage`),
    /// and no other room's.
    #[test]
    fn obj_model_set_shifts_room_303s_first_four_objects() {
        for ((stage, room), shifted) in [
            ((3, 3), true),
            ((12, 3), true),
            ((2, 3), false),
            ((3, 4), false),
        ] {
            let mut game = GameState::default();
            game.id.stage = stage;
            game.id.room = room;
            game.objects = crate::objects::ObjectTable::new(6);
            for slot in [3, 4] {
                let call = [
                    slot, 0, 0, 0, 0, 0, 0, 0x10, 0, 1000, 0, 2000, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                ];
                exec(&mut game, "obj_model_set", &call);
            }
            let x = |slot: usize| game.objects.record(slot).unwrap().pos[0];
            assert_eq!(
                x(3),
                if shifted { 1000 - 0x28 } else { 1000 },
                "{stage}:{room}"
            );
            assert_eq!(x(4), 1000, "{stage}:{room}");
        }
    }

    /// `Pos_set` moves room 303's first four objects 0x28 toward -x as
    /// `Obj_model_set` does, but not to an x of 0, nor another room's.
    #[test]
    fn pos_set_shifts_room_303s_first_four_objects() {
        for ((stage, room), shifted) in [
            ((3, 3), true),
            ((12, 3), true),
            ((2, 3), false),
            ((3, 4), false),
        ] {
            let mut game = GameState::default();
            game.id.stage = stage;
            game.id.room = room;
            game.objects.records = vec![crate::objects::ObjectRecord::default(); 6];
            let place = |game: &mut GameState, slot: i64, x: i64| {
                exec(game, "work_set", &[WK_OBJECT, slot]);
                exec(game, "pos_set", &[0, x, -7970, -12532]);
                game.objects.record(slot as usize).unwrap().pos
            };
            let want = if shifted { -23153 - 0x28 } else { -23153 };
            assert_eq!(
                place(&mut game, 2, -23153),
                [want, -7970, -12532],
                "{stage}:{room}"
            );
            assert_eq!(place(&mut game, 3, 0)[0], 0, "{stage}:{room}");
            assert_eq!(place(&mut game, 4, -23153)[0], -23153, "{stage}:{room}");
        }
    }

    /// `Super_on` puts the work at the point on its parent and turns it
    /// along the parent's x axis; nothing is hung.
    #[test]
    fn super_on_places_the_work_on_its_parent() {
        use crate::objects::SuperParent;
        let mut game = GameState::default();
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 3];
        game.entities[0].pos = [1000, 0, 2000];
        game.entities[0].angle = 0;
        exec(&mut game, "work_set", &[WK_OBJECT, 2]);
        // Rooms 601 and 700's: the player's own matrix, 353 ahead.
        exec(&mut game, "super_on", &[0, 64, 0, 353, 0, 39, 0, 0, 0]);
        let object = game.objects.record(2).unwrap();
        assert_eq!(object.pos, [1353, 0, 2039]);
        assert_eq!(object.super_parent, SuperParent::World, "not hung");
        // Facing along +x: no yaw, a level pitch.
        assert_eq!(object.rotation, [0, 0, 0x1000]);
        // A quarter turn about y (`Cdir_y` 1024) takes +x to -z, whose
        // `FUN_004d7de0` angle is 0x400.
        game.entities[0].angle = 1024;
        exec(&mut game, "super_on", &[0, 64, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(game.objects.record(2).unwrap().rotation[1], 0x400);
        // Room 505's hurt Ada in Leon's arms: `CompMatrix` floors each sum of
        // three products, not each product, and the yaw is the axis's.
        game.entities[0].pos = [-14224, 0, -25295];
        game.entities[0].angle = 968;
        exec(&mut game, "super_on", &[0, 64, 0, 297, 0, 39, 0, 0, 0]);
        let object = game.objects.record(2).unwrap();
        assert_eq!(object.pos, [-14160, 0, -25588]);
        assert_eq!(object.rotation[1], 969);
        // On another object's world matrix.
        game.objects.records[1].work_m = crate::player2::Matrix {
            m: crate::player2::rot_matrix([0; 3]),
            t: [5000, -100, 7000],
        };
        exec(&mut game, "super_on", &[0, 0xC1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(game.objects.record(2).unwrap().pos, [5000, -100, 7000]);
        // On the player where this pass's `pos_set` put him.
        game.entities[0].angle = 0;
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        exec(&mut game, "pos_set", &[0, 3000, -50, 4000]);
        exec(&mut game, "work_set", &[WK_OBJECT, 2]);
        exec(&mut game, "super_on", &[0, 64, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(game.objects.record(2).unwrap().pos, [3000, -50, 4000]);
    }

    /// `Dir_set`, `Super_on` and `Add_speed` write all three words of a
    /// work's `Cdir`, the player's, an enemy's and a scene character's alike
    /// (#1208).
    #[test]
    fn the_scripts_turns_write_all_of_cdir() {
        let mut game = GameState::default();
        let marvin = [0, 4, 0x50, 0, 0x40, 2, 0, 1, 255, 32000, 0, 29000, 0, 0, 0];
        let zombie = [0, 3, 0x1F, 0, 0x40, 0, 0, 1, 255, 32000, 0, 29000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &marvin);
        exec(&mut game, "sce_em_set", &zombie);
        let cdir = |game: &GameState, work: [i64; 2]| {
            if work[0] == WK_PLAYER {
                let [x, z] = game.re2.player.tilt;
                let y = game.re2.pending_player.angle.expect("turned");
                return [x, y as i16, z];
            }
            let slot = work[1] as usize;
            let character = game.re2.characters.0[slot].as_ref().unwrap();
            character_cdir(character).map(|word| word as i16)
        };
        for work in [[WK_PLAYER, 0], [WK_ENEMY, 4], [WK_ENEMY, 3]] {
            exec(&mut game, "work_set", &work);
            exec(&mut game, "dir_set", &[0, -0x10, 0x1234, 0x20]);
            assert_eq!(cdir(&game, work), [-0x10, 0x1234, 0x20], "{work:?}");
            for (kind, speed) in [(3, 0x40), (4, -0x2000), (5, -0x60)] {
                exec(&mut game, "speed_set", &[kind, speed]);
            }
            exec(&mut game, "add_speed", &[]);
            assert_eq!(cdir(&game, work), [0x30, -0xDCC, -0x40], "{work:?}");
            // On the world, a quarter turn about `z`: the x axis goes down,
            // whose yaw `FUN_004d7de0` gives as 0x400 and pitch as 0.
            exec(&mut game, "super_on", &[0, 0, 0, 0, 0, 0, 0, 0, 0x400]);
            assert_eq!(cdir(&game, work), [0, 0x400, 0x400], "{work:?}");
        }
    }

    /// `Get_matrix` gives an effect the player's `M` as the last draw's
    /// `Joint_trans2` left it: none of the words the same pass turns are in
    /// it yet.
    #[test]
    fn an_effect_on_the_players_m_starts_on_the_drawn_turn() {
        let mut game = GameState::default();
        let drawn = crate::player2::rot_matrix([0, 0x200, 0]);
        game.entities[0].angle = 0x200;
        game.re2.player.drawn_turn = Some(drawn);
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        exec(&mut game, "dir_set", &[0, 0x100, 0x800, 0x300]);
        exec(
            &mut game,
            "sce_espr_on",
            &[0, 24, 1, 8192, -800, -200, 800, 0],
        );
        let root = game.re2.pending_esprs[0].root.unwrap();
        assert_eq!(root.m, drawn);
    }

    /// Room 21B's character 0x40, 90 along object 0, which is turned half
    /// round: the object's `Work_m` has 0x1000 for 1, so nothing
    /// is lost to `rotation_matrix`'s 4095.
    #[test]
    fn super_on_an_object_uses_the_matrix_the_original_composed() {
        let mut game = GameState::default();
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 3];
        game.objects.records[0].pos = [-21900, -180, -21801];
        game.objects.records[0].rotation = [0, 2048, 0];
        game.compose_object_world(0, ([0; 3], 0));
        exec(&mut game, "work_set", &[WK_OBJECT, 2]);
        exec(&mut game, "super_on", &[0, 0xC0, 0, 90, 0, 0, 0, 0, 0]);
        let object = game.objects.record(2).unwrap();
        assert_eq!(object.pos, [-21990, -180, -21801]);
        assert_eq!(object.rotation[1], 2048);
        // Turned earlier in the same pass, the object has its `Work_m` of
        // the last draw until the next one.
        game.objects.records[0].rotation = [0, 1024, 0];
        exec(&mut game, "super_on", &[0, 0xC0, 0, 90, 0, 0, 0, 0, 0]);
        assert_eq!(game.objects.record(2).unwrap().pos, [-21990, -180, -21801]);
    }

    /// Room 409's object 10 is thrown from the player's hand, from where the last draw's
    /// `Joint_trans2` had it, and an enemy's or a character's part likewise.
    #[test]
    fn super_on_a_part_uses_the_last_draws_workm() {
        let hand = |t| {
            Some(crate::player2::Matrix {
                m: crate::player2::rot_matrix([0, 1024, 0]),
                t,
            })
        };
        let mut game = GameState::default();
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 3];
        game.joint_worlds[0] = vec![crate::anim::entity_matrix([9, 9, 9], 0); 15];
        game.re2.player.parts = vec![None; 15];
        game.re2.player.parts[11] = hand([1000, -2000, 3000]);
        exec(&mut game, "work_set", &[WK_OBJECT, 2]);
        exec(&mut game, "super_on", &[0, 64, 139, 20, 270, -10, 0, 0, 0]);
        // A quarter turn takes +x to -z, and +z to +x.
        assert_eq!(game.objects.record(2).unwrap().pos, [990, -1730, 2980]);
        // Work 2 is enemy slot 0.
        let ada = [0, 0, 0x41, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0];
        exec(&mut game, "sce_em_set", &ada);
        let character = game.re2.characters.0[0].as_deref_mut().unwrap();
        character.work.parts = vec![None, hand([-500, -100, 700])];
        exec(&mut game, "work_set", &[WK_OBJECT, 2]);
        exec(&mut game, "super_on", &[0, 0x82, 0x81, 20, 0, 0, 0, 0, 0]);
        assert_eq!(game.objects.record(2).unwrap().pos, [-500, -100, 680]);
        // The script then lets go of it with `super_reset`, which puts it
        // where the last `Om_trans` drew it, on the hand.
        exec(&mut game, "super_set", &[0, 64, 139, 20, 270, -10, 0, 0, 0]);
        game.compose_object_world(2, ([0; 3], 0));
        exec(&mut game, "super_reset", &[0, 0, 401, 4973]);
        assert_eq!(game.objects.record(2).unwrap().pos, [990, -1730, 2980]);
    }

    #[test]
    fn super_set_writes_the_parent_and_the_offsets() {
        use crate::objects::SuperParent;
        let mut game = GameState::default();
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 10];
        exec(&mut game, "work_set", &[WK_OBJECT, 9]);
        let parent = |game: &GameState| game.objects.record(9).unwrap().super_parent;
        // Room 115's `main_1B`: the player's joint 1.
        exec(
            &mut game,
            "super_set",
            &[0, 64, 129, 161, 293, 349, 1024, -2752, 0],
        );
        let object = game.objects.record(9).unwrap();
        assert_eq!(object.super_parent, SuperParent::PlayerJoint(1));
        assert_eq!(object.pos, [161, 293, 349]);
        assert_eq!(object.rotation, [1024, -2752, 0]);
        // No joint: the player's own matrix.
        exec(&mut game, "super_set", &[0, 64, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parent(&game), SuperParent::Player);
        // `main_18`'s second: enemy slot 0 (work 2), joint 14.
        exec(
            &mut game,
            "super_set",
            &[0, 130, 142, -1, 365, -40, 832, -2048, 60],
        );
        assert_eq!(parent(&game), SuperParent::WorkJoint(2, 14));
        assert_eq!(game.objects.record(9).unwrap().pos, [-1, 365, -40]);
        exec(&mut game, "super_set", &[0, 128, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parent(&game), SuperParent::Work(0));
        exec(&mut game, "super_set", &[0, 0xC3, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parent(&game), SuperParent::Object(3));
        exec(&mut game, "super_set", &[0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parent(&game), SuperParent::World);
    }

    #[test]
    fn a_set_item_flag_drops_the_area_and_hides_the_object() {
        // Room 115's diary and medal with 8:20 and 8:104 up (`Item_aot_set`):
        // the area is inert, the object hidden, and `aot_on` does nothing.
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 10];
        game.re2.set_flag(ITEM_BANK, 104, 1);
        let ops = [2, 2, 49, 0, 0, -100, -100, 200, 200, 0x47, 1, 104, 3, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        assert_eq!(game.room_actions[2].unwrap().sce, SCE_AUTO);
        let object = game.objects.record(3).unwrap();
        assert_eq!((object.be_flg, object.flag), (0x8000_0000, 0));
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x47).unwrap(), &[2]);
        assert!(game.re2_item_get.is_none());
        assert!(!game.message.active);
    }

    #[test]
    fn cut_chg_raises_the_pending_load_unless_bit_7_is_set() {
        let mut game = GameState::default();
        exec(&mut game, "cut_chg", &[0]);
        assert!(game.re2.bg_load, "the cut already on screen loads again");
        assert!(!game.re2.cut_no_load);
        exec(&mut game, "cut_chg", &[0x81]);
        assert_eq!(game.camera.current_cut, 1);
        assert!(!game.re2.bg_load, "bit 7 drops the pending load");
        assert!(game.re2.cut_no_load);
        game.re2.bg_load = false;
        exec(&mut game, "cut_old", &[]);
        assert!(game.re2.bg_load, "`Cut_old_0` loads through `FUN_004e5020`");
    }

    /// Room 405's vent: the message's close opens door 2 (`aot_on`), and the
    /// poisoned player's timer stands from that tick, as `Sce_Door` stops
    /// `Player_move` before the scripts' next pass.
    #[test]
    fn a_door_the_scripts_opened_stops_the_players_move() {
        let mut game = GameState::default();
        assert!(!game.re2.player_move_stopped());
        game.re2.script_door = true;
        assert!(game.re2.player_move_stopped());
        game.re2.script_door = false;
        game.re2.set_flag(STOP_BANK, 0, 1);
        assert!(game.re2.player_move_stopped());
    }

    /// `Game_loop`'s draw finds the `Ground` of every work in play by the
    /// records its `Sc_id` takes, and only of those: the giant spider's is an
    /// enemy's like any other (its init's 8 at `+0x221` is no `Sc_id`), and a
    /// scene character's the player's.
    #[test]
    fn the_draw_finds_the_ground_of_every_body_in_play() {
        let record = |id| crate::state::ScaRect {
            x: 0,
            z: 0,
            width: 2000,
            depth: 2000,
            id,
            kind: 3 << 6 | 0x3F,
            floor: 1 << 3,
        };
        let sca = |id| crate::state::Sca {
            records: vec![record(id)],
            ..Default::default()
        };
        let enemies = sca(0x400);
        for (id, on_it) in [(0x20, true), (0x25, true), (0x40, false)] {
            let mut body = crate::character2::tests::ada(0);
            body.id = id;
            body.body.pos = [1000, -5400, 1000];
            body.work.kage_at = body.body.pos;
            body.zombie = (id < 0x40).then(crate::zombie2::Zombie::default);
            // Held by its `Type`, it is drawn all the same.
            body.work.kind = crate::player2::KIND_NOT_MOVED;
            let mut re2 = Re2State::default();
            re2.characters.0 = vec![Some(Box::new(body))];
            re2.draw_works(Some(&enemies), None);
            let ground = |re2: &Re2State| re2.characters.0[0].as_ref().unwrap().work.ground;
            assert_eq!(ground(&re2) == -5400, on_it, "{id:#x}");
            let body = re2.characters.0[0].as_mut().unwrap();
            (body.be_flg, body.work.ground) = (0, 77);
            re2.draw_works(Some(&enemies), None);
            assert_eq!(ground(&re2), 77, "{id:#x} out of play");
        }
    }

    /// The player's `Ground` is found on every pass that draws them, START's
    /// too, under part 0 as the draw before left it: one step behind the
    /// parts, which go where the scripts have put them. Hidden, it stays.
    #[test]
    fn the_players_ground_is_a_draw_behind_and_waits_while_they_are_hidden() {
        let step = crate::state::Sca {
            records: vec![crate::state::ScaRect {
                x: 0,
                z: 0,
                width: 2000,
                depth: 2000,
                id: crate::sca::PLAYER_MASK,
                kind: 3 << 6 | 0x3F,
                floor: 1 << 3,
            }],
            ..Default::default()
        };
        let mut re2 = Re2State::default();
        let (on, off) = ([1000, -5400, 1000], [5000, -5400, 1000]);
        re2.player.parts = vec![Some(crate::player2::Matrix {
            m: crate::player2::rot_matrix([0; 3]),
            t: off,
        })];
        re2.player.parts_at = Some(off);
        re2.player.kind |= crate::player2::KIND_NOT_MOVED;
        let mut draw = |be_flg, pos| {
            re2.player.be_flg = be_flg;
            re2.draw_works(Some(&step), Some((pos, 0)));
            re2.player.ground
        };
        draw(1, off);
        assert_ne!(draw(1, on), -5400);
        assert_eq!(draw(1, off), -5400);
        assert_eq!(draw(0, off), -5400);
        assert_ne!(draw(1, off), -5400);
    }

    /// `Cut_chg`, with or without bit 7, and `Cut_old_0` raise `fg_status`'s
    /// `0x100000`, which room 409's `main_06` waits on for the next cut.
    #[test]
    fn a_cut_change_raises_the_cut_changed_flag() {
        for (op, ops) in [
            ("cut_chg", &[3][..]),
            ("cut_chg", &[0x83]),
            ("cut_old", &[]),
        ] {
            let mut game = GameState::default();
            exec(&mut game, op, ops);
            assert!(
                game.re2.flag(STATUS_BANK, STATUS_CUT_CHANGED),
                "{op} {ops:?}"
            );
            // `Cut_chg` locks the camera (`0x100`); `Cut_old_0` lets it go.
            let lock = if op == "cut_chg" { 0x100 } else { 0 };
            assert_eq!(game.re2.banks[1][0], 0x0010_0000 | lock, "{op} {ops:?}");
        }
    }

    /// `Cut_auto` clears `fg_status`'s `0x100` for operand 1 and sets it for
    /// anything else, as room 501's `main_04` does with `cut_auto(0)`.
    #[test]
    fn cut_auto_writes_the_camera_lock_into_fg_status() {
        let mut game = GameState::default();
        for (op, lock) in [(0, true), (1, false), (2, true), (1, false)] {
            exec(&mut game, "cut_auto", &[op]);
            assert_eq!(game.re2.flag(STATUS_BANK, STATUS_CUT_LOCK), lock, "{op}");
            assert_eq!(game.camera.locked, lock, "{op}");
        }
        exec(&mut game, "cut_chg", &[3]);
        game.re2.enter_room_status();
        assert!(!game.re2.flag(STATUS_BANK, STATUS_CUT_LOCK));
    }

    /// `Esp_move` reads a following effect's matrix through its pointer each
    /// tick: the player's part `Workm`, or an enemy's, as this tick's draw
    /// left them.
    /// The draw composes a pulled arm under the player's part 0 where the
    /// pushes left the body (`move_parts` first), not where the move did.
    #[test]
    fn a_pulled_arm_is_drawn_under_the_pushed_part_0() {
        use crate::player2::Matrix;
        let at = |t: [i32; 3]| Matrix {
            m: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t,
        };
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        let zombie = [
            0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &zombie);
        let state = &mut game.re2;
        let local = at([300, -900, 100]);
        let character = state.characters.0[2].as_deref_mut().unwrap();
        character.zombie.as_mut().unwrap().test_pull(0xC, local);
        state.player.root = Some(at([0, 0, 0]));
        state.player.parts = vec![Some(at([1000, -800, 2000]))];
        state.player.parts_at = Some([1000, 0, 2000]);
        let mut life = 200;
        // A push of 50 in x after the move.
        state.tick_effects(None, Some(([1050, 0, 2000], 0, &mut life)));
        let zombie = state.characters.0[2]
            .as_deref()
            .unwrap()
            .zombie
            .as_ref()
            .unwrap();
        let world = at([1350, -1700, 2100]);
        assert_eq!(zombie.test_pulled_world(), Some(world));
        assert_eq!(state.player.root, Some(at([1050, -800, 2000])));
    }

    /// An effect's kill asks for `Die` on the next `Esp_move` pass, after
    /// that pass's `Game_loop` would have looked.
    #[test]
    fn an_effects_kill_asks_for_die_from_the_next_pass() {
        let mut game = GameState::default();
        let state = &mut game.re2;
        state.player.die_after_effects = true;
        assert!(!state.player.die_start);
        state.tick_effects(None, None);
        assert!(state.player.die_start);
        assert!(!state.player.die_after_effects);
    }

    /// `Esp_42` reads the player's `Pos_y` and `Atd[0].Ofs_y` off the work
    /// whatever its state: the pool has them for a held player (`Type`'s
    /// `0xC000`) too, whom nothing thrown is tested against.
    #[test]
    fn the_effects_know_a_held_players_height() {
        let mut game = GameState::default();
        let state = &mut game.re2;
        state.player.be_flg = 1;
        state.player.kind = 0x4000;
        state.player.atd = Some(crate::zombie2::Atd {
            ofs_y: -1530,
            at_h: 1530,
            ..Default::default()
        });
        let mut life = 200;
        state.tick_effects(None, Some(([-24000, -18000, -23000], 0, &mut life)));
        assert_eq!(state.effects.player_y, (-18000, -1530));
        // With no box yet, the character's height.
        state.player.atd = None;
        state.tick_effects(None, Some(([0, -5400, 0], 0, &mut life)));
        let height = crate::character2::player_height(state.pl_id) as i16;
        assert_eq!(state.effects.player_y, (-5400, -height));
    }

    /// A part with no drawn matrix keeps the one the slot last took.
    #[test]
    fn an_effect_on_a_part_follows_the_bodys_drawn_matrix() {
        use crate::esp2::{Anchor, Body};
        use crate::player2::Matrix;
        let at = |t: [i32; 3]| Matrix {
            m: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t,
        };
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        let zombie = [
            0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &zombie);
        let state = &mut game.re2;
        state.effects.enter_room(crate::esp2::test_following_bank());
        let player = Anchor {
            body: Body::Player,
            part: 11,
        };
        let enemy = Anchor {
            body: Body::Enemy(2),
            part: 0,
        };
        let start = at([100, -1000, 200]);
        let hand = state
            .effects
            .call_on_part(7, 0, 0xe00, 0, player, start, [0; 3])
            .unwrap();
        let head = state
            .effects
            .call_on_part(7, 0, 0xe00, 0, enemy, start, [0; 3])
            .unwrap();
        let unmoved = state
            .effects
            .call_on_part(7, 0, 0xe00, 0, Anchor { part: 5, ..player }, start, [0; 3])
            .unwrap();
        // One on the enemy's own `M` goes with its `Pos`.
        let root = Anchor {
            body: Body::Enemy(2),
            part: crate::esp2::OWN_M,
        };
        let body = state
            .effects
            .call_on_part(7, 0, 0xe00, 0, root, start, [0; 3])
            .unwrap();
        // The tick after the call places them on the matrix the call took;
        // from the next, each takes its part's again.
        state.tick_esp_move(None, None);
        state.player.parts = vec![None; 12];
        state.player.parts[11] = Some(at([1100, -1000, 200]));
        let character = state.characters.0[2].as_deref_mut().unwrap();
        character.zombie.as_mut().unwrap().drawn = vec![Some(at([100, -1000, 2200]))];
        character.body.pos = [400, -1000, 200];
        state.tick_esp_move(None, None);
        let pos = |slot: usize| state.effects.test_pos(slot);
        let [x, y, z] = pos(unmoved);
        assert_eq!(pos(hand), [x + 1000, y, z]);
        assert_eq!(pos(head), [x, y, z + 2000]);
        assert_eq!(pos(body), [x + 300, y, z]);
    }

    /// The flamethrower raises the shot's light before the bodies are drawn,
    /// so they have it on the same tick.
    #[test]
    fn a_flame_lights_its_own_ticks_draw() {
        let mut game = GameState::default();
        let state = &mut game.re2;
        state.player.flame_light = true;
        let drawn = [(); 3].map(|()| {
            state.tick_esp_move(None, None);
            state.effects.gun_light.drawn
        });
        assert_eq!(drawn, [Some(0), Some(1), None]);
    }

    /// `Game_loop`'s draw pass ends a body's turn with `Old_x` to `Old_z`:
    /// a script's `pos_set` on the next tick leaves them where it was drawn,
    /// which `Oba_ck_hit` then reads as where the body came from.
    #[test]
    fn the_draw_pass_keeps_where_an_enemy_was_for_the_next_push() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        let zombie = [
            0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &zombie);
        let old = |game: &GameState, began| {
            let character = game.re2.characters.0[2].as_deref().unwrap();
            character.zombie.as_ref().unwrap().oba_old(began)
        };
        assert_eq!(old(&game, [1, 2, 3]), [20000; 3], "`Sce_em_set`'s");
        let character = game.re2.characters.0[2].as_deref_mut().unwrap();
        character.body.pos = [70000, 0, -500];
        game.re2.tick_parts_down(None);
        assert_eq!(old(&game, [1, 2, 3]), [4464, 0, -500], "as words");
        let character = game.re2.characters.0[2].as_deref_mut().unwrap();
        character.body.pos = [300, 0, -500];
        game.re2.tick_parts_down(None);
        let drawn = game.re2.characters.0[2].as_deref().unwrap().body.pos;
        exec(&mut game, "work_set", &[WK_ENEMY, 2]);
        exec(&mut game, "pos_set", &[0, -10214, 0, -15119]);
        let character = game.re2.characters.0[2].as_deref().unwrap();
        assert_eq!(character.body.pos, [-10214, 0, -15119]);
        assert_eq!(old(&game, character.body.pos), drawn);
    }

    /// `Pl_neck` and `Root_ck` read a zombie's neck from its head's `Workm`:
    /// the draw leaves it where the head lies, not on the body.
    #[test]
    fn a_zombies_neck_stays_with_a_head_that_left_the_body() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        let zombie = [
            0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &zombie);
        let mut drawn = |hidden: u32| {
            let character = game.re2.characters.0[2].as_deref_mut().unwrap();
            character.work.neck.position = Some([300, -1500, 0]);
            character.work.hidden_parts = hidden;
            let zombie = character.zombie.as_mut().unwrap();
            zombie.drawn = vec![None; 9];
            zombie.drawn[8] = Some(crate::player2::Matrix {
                m: crate::player2::rot_matrix([0; 3]),
                t: [-2884, -200, -281],
            });
            zombie.pose_tree = crate::player2::PoseTree::chain(9);
            game.re2.tick_parts_down(None);
            let necks = game.re2.neck_targets();
            necks.iter().find(|neck| neck.index == 4).unwrap().neck
        };
        assert_eq!(drawn(0), [20000; 3], "on the body where the draw has it");
        assert_eq!(drawn(1 << 8), [-2884, -200, -281]);
    }

    /// An enemy no draw has had yet is looked at where a shot at it looks:
    /// the parts' setup leaves 0 in every `Workm`.
    #[test]
    fn an_undrawn_enemys_head_is_where_the_parts_setup_leaves_it() {
        let mut game = GameState::default();
        spawn_character(&mut game, 0x1F, 255);
        let character = game.re2.characters.0[0].as_deref_mut().unwrap();
        character.work.neck.position = Some([700, -1500, 300]);
        assert!(character.zombie.as_ref().unwrap().drawn.is_empty());
        assert_eq!(game.re2.necks()[2], Some([0; 3]));
        assert_eq!(game.re2.neck_targets()[0].neck, [0; 3]);
    }

    /// `Player_move` comes before the draw, so a scene character's head is
    /// where the last draw left it, not on the body its routine has just moved.
    /// `Op_PartsSort05` has composed a Claire's this tick, before the pushes.
    #[test]
    fn a_scene_characters_head_is_the_last_draws() {
        for (id, seen) in [(0x48, 1000), (0x51, 3000)] {
            let mut game = GameState::default();
            spawn_character(&mut game, id, 255);
            let head = |game: &mut GameState, x: i32| {
                let character = game.re2.characters.0[0].as_deref_mut().unwrap();
                character.be_flg |= 1;
                character.body.pos = [x, 0, 0];
                character.work.neck.position = Some([x, -1500, 0]);
            };
            head(&mut game, 1000);
            game.re2.tick_parts_down(None);
            head(&mut game, 3000);
            let mut character = game.re2.characters.0[0].take().unwrap();
            crate::character2::spl_oba_ck_em(&game, &mut character, [3000, 0, 0]);
            game.re2.characters.0[0] = Some(character);
            assert_eq!(game.re2.necks()[2], Some([seen, -1500, 0]), "{id:#x}");
            assert_eq!(game.re2.neck_targets()[0].neck, [seen, -1500, 0]);
            game.re2.tick_parts_down(None);
            assert_eq!(game.re2.necks()[2], Some([3000, -1500, 0]), "{id:#x}");
            // A stopped draw takes the parts to where a script has put the body.
            let character = game.re2.characters.0[0].as_deref_mut().unwrap();
            let part = crate::player2::Matrix {
                m: crate::player2::rot_matrix([0; 3]),
                t: [5000, -1500, 0],
            };
            character.work.parts = vec![Some(part); 9];
            game.re2.tick_parts_down(None);
            assert_eq!(game.re2.necks()[2], Some([5000, -1500, 0]), "{id:#x}");
        }
    }

    /// A character a script makes a zombie's (room 202's Marvin) is the same
    /// work: its head is where the last draw had it until the next.
    #[test]
    fn a_character_made_a_zombie_keeps_its_drawn_head() {
        let mut game = GameState::default();
        spawn_character(&mut game, 0x4A, 255);
        let character = game.re2.characters.0[0].as_deref_mut().unwrap();
        character.work.parts = vec![
            Some(crate::player2::Matrix {
                m: crate::player2::rot_matrix([0; 3]),
                t: [1000, -1500, 0],
            });
            9
        ];
        let turn = crate::player2::rot_matrix([0, 0x400, 0]);
        character.work.drawn_turn = Some(turn);
        character.id = 0x1F;
        become_zombie(character, 0);
        assert_eq!(crate::character2::own_matrix(character).m, turn);
        assert_eq!(game.re2.necks()[2], Some([1000, -1500, 0]));
    }

    /// `Joint_trans2` calls `Set_light` on part 0's `Workm.t` before it
    /// composes the part: a body is lit from where the draw before left it,
    /// and from 0 on its first.
    #[test]
    fn a_body_is_lit_from_where_the_last_draw_left_its_first_part() {
        let part = |x| {
            Some(crate::player2::Matrix {
                m: crate::player2::rot_matrix([0; 3]),
                t: [x, -1500, 0],
            })
        };
        let mut game = GameState::default();
        spawn_character(&mut game, 0x1F, 255);
        game.re2.player.be_flg = 1;
        let mut lit = |x: i32| {
            game.re2.player.parts = vec![part(x)];
            let zombie = game.re2.characters.0[0].as_deref_mut().unwrap();
            zombie.be_flg |= 1;
            zombie.zombie.as_mut().unwrap().drawn = vec![part(x + 1)];
            game.re2.draw_works(None, Some(([x, 0, 0], 0)));
            let zombie = game.re2.characters.0[0].as_deref().unwrap();
            [game.re2.player.lit_at, zombie.work.lit_at].map(|at| at.unwrap()[0])
        };
        assert_eq!(lit(100), [0, 0]);
        assert_eq!(lit(200), [100, 101]);
        assert_eq!(lit(300), [200, 201]);
    }

    /// The player's head turns to part `Neck_no` of any enemy (its init's:
    /// a vine's 0, G's second form's 3) as the last draw left it, not as its
    /// move of this tick has it: with none kept for them the head aimed at
    /// nothing, as at room 60E's vines and room 500's G.
    #[test]
    fn a_head_is_looked_for_on_the_part_its_init_names() {
        use crate::zombie2::{ALLIGATOR_ID, G2_ID, VINE_ID};
        for (id, part) in [(0x1F, 8), (VINE_ID, 0), (G2_ID, 3), (ALLIGATOR_ID, 6)] {
            let mut game = GameState::default();
            spawn_character(&mut game, 0x1F, 255);
            let character = game.re2.characters.0[0].as_deref_mut().unwrap();
            character.id = id;
            let zombie = character.zombie.as_mut().unwrap();
            zombie.drawn = (0..9)
                .map(|part| {
                    Some(crate::player2::Matrix {
                        m: crate::player2::rot_matrix([0; 3]),
                        t: [part * 100, -1500, 0],
                    })
                })
                .collect();
            zombie.keep_draw();
            // This tick's run has moved it on.
            zombie.drawn = vec![None; 9];
            let at = [part * 100, -1500, 0];
            assert_eq!(game.re2.necks()[2], Some(at), "id {id:#x}");
            assert_eq!(game.re2.neck_targets()[0].neck, at, "id {id:#x}");
        }
    }

    /// The draw composes a body's parts where a script has just put it, run
    /// or not, for the effects on them (the Super Tyrant's fires in the end
    /// scene); one on a part of the player's stays where that has it.
    #[test]
    fn the_draw_pass_places_an_enemys_parts_where_a_script_put_it() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        let zombie = [
            0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &zombie);
        let character = game.re2.characters.0[2].as_deref_mut().unwrap();
        character.zombie.as_mut().unwrap().pose_tree = crate::player2::PoseTree::chain(2);
        let mut drawn = |pos, angle, be_flg| {
            let character = game.re2.characters.0[2].as_deref_mut().unwrap();
            character.body.pos = pos;
            character.body.angle = angle;
            character.be_flg |= be_flg;
            game.re2.tick_parts_down(None);
            let character = game.re2.characters.0[2].as_deref().unwrap();
            character.zombie.as_ref().unwrap().drawn_part(1).unwrap()
        };
        let on = drawn([-8000, 0, -25000], 0x400, 0);
        assert_eq!(on.t, [-8000, 0, -25000]);
        assert_eq!(on.m, crate::player2::rot_matrix([0, 0x400, 0]));
        assert_eq!(drawn([1, 2, 3], 0, 0x300_0000), on);
        // The body's next run poses its parts anew, but until the next draw
        // the player's bolts still find them where this one left them.
        let character = game.re2.characters.0[2].as_deref_mut().unwrap();
        let zombie = character.zombie.as_mut().unwrap();
        zombie.drawn[1].as_mut().unwrap().t = [900, 0, 0];
        assert_eq!(zombie.last_draw(1), Some(on));
        zombie.keep_draw();
        assert_eq!(zombie.last_draw(1).unwrap().t, [900, 0, 0]);
    }

    /// An effect on a part of a body whose work is taken again goes with the
    /// work, which the draw has at rest until the new body has run.
    #[test]
    fn an_effect_follows_its_part_into_the_work_taken_again() {
        use crate::esp2::{Anchor, Body};
        let mut body = crate::character2::tests::drawn_body(
            crate::zombie2::YOUNG_ID,
            0,
            crate::player2::Matrix::default(),
        );
        body.be_flg = 1;
        body.body.pos = [100, -70, 200];
        body.body.angle = 0x400;
        let zombie = body.zombie.as_mut().unwrap();
        zombie.rest_on(&crate::model::Skeleton {
            relative: vec![[0, -20, 0], [300, 0, 0]],
            children: vec![vec![1], Vec::new()],
        });
        zombie.start_parts_again();
        let mut game = GameState::default();
        game.re2.characters.0 = vec![Some(Box::new(body))];
        let anchor = Anchor {
            body: Body::Enemy(0),
            part: 1,
        };
        let at = crate::player2::Matrix::default();
        let effects = &mut game.re2.effects;
        effects.enter_room(crate::esp2::test_following_bank_of(7));
        effects.call_on_part(7, 0, 0xe00, 0, anchor, at, [0; 3]);
        assert_eq!(effects.anchors_in_use(), [anchor]);
        game.re2.tick_parts_down(None);
        let on = crate::player2::Matrix {
            m: crate::player2::rot_matrix([0, 0x400, 0]),
            t: [100, -90, 200 - 300],
        };
        assert_eq!(game.re2.anchor_matrices(None), [(anchor, on)]);
        // One on its head stays where it was, not at the body's feet.
        let head = Anchor { part: 8, ..anchor };
        let effects = &mut game.re2.effects;
        effects.call_on_part(7, 0, 0xe00, 0, head, at, [0; 3]);
        assert!(effects.anchors_in_use().contains(&head));
        assert_eq!(game.re2.anchor_matrices(None), [(anchor, on)]);
    }

    /// `Joint_trans2` asks whether a body is in the view of the cut on screen,
    /// which on the tick a zone switches the cut is still the old one's: a
    /// head blown off in it is pushed apart, and one out of it isn't.
    #[test]
    fn a_blown_part_bursts_in_the_view_of_the_cut_on_screen() {
        use crate::state::Zone;
        let zone = |cam_from, far| Zone {
            cam_to: 0,
            cam_from,
            corners: [[0, 0], [0, far], [far, far], [far, 0]],
        };
        let pushes = |shown: u8, view: Option<usize>, live: usize, be_flg: u32| {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("1020").unwrap();
            let zombie = [
                0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
            ];
            exec(&mut game, "sce_em_set", &zombie);
            let character = game.re2.characters.0[2].as_deref_mut().unwrap();
            character.body.pos = [50, 0, 50];
            character.be_flg |= be_flg;
            character.zombie.as_mut().unwrap().test_blow(8);
            let room = crate::state::RoomState {
                zones: vec![zone(1, 10), zone(2, 100)],
                current_cut: live,
                ..Default::default()
            };
            let re2 = &mut game.re2;
            re2.shown_cut = shown;
            re2.view_cut = view;
            re2.set_shown_view(&room);
            re2.tick_parts_down(None);
            let zombie = re2.characters.0[2].as_deref().unwrap().zombie.as_ref();
            let (_, burst) = zombie.unwrap().bursting_parts().next().unwrap();
            burst.pushes
        };
        assert_eq!(pushes(2, None, 1, 0), 1, "the old cut's view");
        assert_eq!(pushes(1, None, 2, 0), 0, "not yet the new cut's");
        assert_eq!(pushes(1, Some(2), 1, 0), 1, "the cut left on screen");
        assert_eq!(pushes(2, None, 2, 0x80000), 0, "a body not drawn");
    }

    /// `Mirror_trans` runs the `Joint_trans2` of a body in the room's mirror
    /// again: its parts off the skeleton move twice in the tick.
    #[test]
    fn a_body_in_the_mirror_has_its_parts_moved_twice() {
        let burst = |axis: u8, to: i16, be_flg: u32, on: bool| {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("1020").unwrap();
            let zombie = [
                0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
            ];
            exec(&mut game, "sce_em_set", &zombie);
            let character = game.re2.characters.0[2].as_deref_mut().unwrap();
            character.body.pos = [500, 0, 1500];
            character.be_flg = character.be_flg & !1 | be_flg;
            character.zombie.as_mut().unwrap().test_blow(8);
            let room = crate::state::RoomState {
                cuts: vec![Default::default()],
                ..Default::default()
            };
            let re2 = &mut game.re2;
            re2.var_cut = Some(0);
            re2.set_flag(STATUS_BANK, MIRROR_STATUS, u8::from(on));
            re2.mirror = Mirror {
                axis,
                at: 3000,
                from: -1000,
                to,
            };
            re2.set_shown_view(&room);
            let mut pushes = || {
                re2.tick_parts_down(None);
                let zombie = re2.characters.0[2].as_deref().unwrap().zombie.as_ref();
                let (_, burst) = zombie.unwrap().bursting_parts().next().unwrap();
                burst.pushes
            };
            [pushes(), pushes()]
        };
        let (twice, once) = ([0b11, 0b1111], [0b1, 0b11]);
        assert_eq!(burst(0, 1000, 1, true), twice);
        assert_eq!(burst(0, 100, 1, true), once, "beside the glass");
        assert_eq!(burst(2, 1000, 1, true), twice);
        assert_eq!(
            burst(2, 100, 1, true),
            twice,
            "a mirror across y has no span"
        );
        assert_eq!(burst(0, 1000, 0, true), once, "not drawn, so not again");
        assert_eq!(burst(0, 1000, 1, false), once, "no mirror");
    }

    #[test]
    fn a_setup_scripts_dest_starts_the_next_zombie_in_its_slot_and_room() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        game.re2_enemy_dest = vec![(0x102, 2, [224, 28708]), (0x118, 2, [5, 6])];
        let zombie = [
            0, 2, 0x1F, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
        ];
        let dest = |game: &GameState| game.re2.characters.0[2].as_ref().unwrap().work.dest;
        exec(&mut game, "sce_em_set", &zombie);
        assert_eq!(dest(&game), [224, 28708]);
        assert_eq!(game.re2_enemy_dest, [(0x118, 2, [5, 6])], "used once");
        exec(&mut game, "sce_em_set", &zombie);
        assert_eq!(dest(&game), [0, 0], "the room's next load starts it at 0");
        // The partner's work is one more at `Mem_top`: slot 255, as the scripts name it.
        game.re2_enemy_dest = vec![(0x102, 255, [3902, -3011])];
        exec(
            &mut game,
            "sce_em_set",
            &[
                0, 255, 65, 0, 4, 0, 31, 0, 255, 13140, 0, -20310, 3072, 0, 0,
            ],
        );
        let partner = game.re2.characters.0[SPLAYER_SLOT].as_ref().unwrap();
        assert_eq!(partner.work.dest, [3902, -3011]);
        assert!(game.re2_enemy_dest.is_empty());
    }

    #[test]
    fn a_setup_scripts_life_u_starts_the_next_character_in_its_slot_and_room() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("3010").unwrap();
        game.re2_enemy_life_u = vec![(0x301, 0, 234), (0x301, 1, 7), (0x309, 0, 9)];
        // Slot 0 holds character 0x46, slot 1 a zombie, which the byte isn't for.
        let character = [
            0, 0, 0x46, 0, 0, 0, 0, 0, 255, -17950, 0, -24000, 1024, 0, 0,
        ];
        let zombie = [0, 1, 0x1F, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0];
        exec(&mut game, "sce_em_set", &character);
        exec(&mut game, "sce_em_set", &zombie);
        let life_u = |game: &GameState, slot: usize| {
            game.re2.characters.0[slot].as_ref().unwrap().work.d_life_u
        };
        assert_eq!(life_u(&game, 0), 234);
        assert_eq!(
            game.re2.character_trace(0).unwrap()[12],
            234,
            "the `em` row's"
        );
        assert_eq!(life_u(&game, 1), 0);
        assert_eq!(
            game.re2_enemy_life_u,
            [(0x301, 1, 7), (0x309, 0, 9)],
            "used once"
        );
        exec(&mut game, "sce_em_set", &character);
        assert_eq!(life_u(&game, 0), 0, "the room's next load starts it at 0");
    }

    #[test]
    fn a_setup_scripts_speed_and_vars_start_the_next_zombie_in_its_slot_and_room() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("3030").unwrap();
        game.re2_enemy_speed = vec![(0x303, 3, [0, 8491, 9547]), (0x309, 3, [1, 2, 3])];
        game.re2_enemy_vars = vec![
            (0x303, 3, 1, 3335),
            (0x303, 3, 2, 264),
            (0x303, 2, 1, 7),
            (0x303, 3, 1, 12),
        ];
        let embryo = [
            0, 3, 0x27, 3, 0, 3, 20, 0, 130, -23237, -5400, -23988, 1509, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &embryo);
        let character = game.re2.characters.0[3].as_ref().unwrap();
        assert_eq!(character.work.spd, [0, 8491, 9547]);
        let vars = character.zombie.as_ref().unwrap().vars();
        assert_eq!(vars[1..3], [3335, 264]);
        assert_eq!(game.re2_enemy_speed, [(0x309, 3, [1, 2, 3])], "used once");
        assert_eq!(
            game.re2_enemy_vars,
            [(0x303, 2, 1, 7), (0x303, 3, 1, 12)],
            "only the slot's, and one of each for a placing"
        );
        exec(&mut game, "sce_em_set", &embryo);
        let character = game.re2.characters.0[3].as_ref().unwrap();
        assert_eq!(character.zombie.as_ref().unwrap().vars()[1], 12);
        assert_eq!(game.re2_enemy_vars, [(0x303, 2, 1, 7)]);
    }

    /// `rbj_reset` runs `Replace_rdt` on the room's RDT: the room bank's
    /// sound pointers are left on the dropped bank's bytes, and
    /// `fg_rbj_set` is shifted left once for each bank. Without the RDT's
    /// bytes neither is followed.
    #[test]
    fn rbj_reset_leaves_the_room_bank_on_the_dropped_banks_bytes() {
        struct Room(std::sync::Arc<[u8]>);
        impl crate::heap2::Source for Room {
            fn read(&self, entry: &str) -> Option<std::sync::Arc<[u8]>> {
                (entry == crate::heap2::rdt_entry("4040")).then(|| self.0.clone())
            }
        }
        let (rdt, _) = crate::se2::tests::dropped_bank_room();
        let reset = |files: crate::heap2::Files| {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("4040").unwrap();
            game.re2_heap_files = files.clone();
            game.re2_heap.enter_room(&files, "4040", 0xFFFF, false);
            // The room's second bank of two.
            game.re2.set_flag(RBJ_BANK, 1, 1);
            exec(&mut game, "rbj_reset", &[]);
            assert_eq!(game.re2.rbj_dropped, Some(0x4000_0000));
            game
        };
        let game = reset(crate::heap2::Files(Some(std::sync::Arc::new(Room(
            rdt.into(),
        )))));
        assert_eq!(game.re2.banks[usize::from(RBJ_BANK)][0], 0);
        // The heap drops the same bank.
        let heap = |flags: u32| {
            let mut heap = crate::heap2::Heap::default();
            heap.enter_room(&game.re2_heap_files, "4040", 0xFFFF, false);
            heap.rbj_reset(flags);
            (0..crate::heap2::CAP)
                .map(|at| heap.byte(at))
                .collect::<Vec<_>>()
        };
        let held: Vec<_> = (0..crate::heap2::CAP)
            .map(|at| game.re2_heap.byte(at))
            .collect();
        assert!(held == heap(0x4000_0000) && held != heap(0));
        let sound = game.re2.room_sound.as_deref().expect("the bank's view");
        assert!(sound.plays(0) && !sound.plays(1));
        assert_eq!(sound.volume(0), Some(0xDB));
        let game = reset(Default::default());
        assert_eq!(game.re2.banks[usize::from(RBJ_BANK)][0], 0x4000_0000);
        assert_eq!(game.re2.room_sound, None);
    }

    /// The work of an id whose model `Emd_load` picks by a zapping flag is
    /// followed by the model it picked.
    #[test]
    fn a_work_in_the_heap_takes_the_model_its_zapping_flag_picks() {
        let end = |flags: &[u8]| {
            let mut game = GameState::default();
            for &flag in flags {
                game.re2.set_flag(ZAPPING_BANK, flag, 1);
            }
            game.re2_heap_files = crate::heap2::tests::models_room();
            let files = game.re2_heap_files.clone();
            game.re2_heap.enter_room(&files, "1000", 0xFFFF, false);
            let em = [0, 0, 0x50, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0];
            exec(&mut game, "sce_em_set", &em);
            crate::heap2::tests::top(&game.re2_heap).unwrap()
        };
        let work = 0x100 + 0x248;
        assert_eq!(end(&[]), work + 0x3800 + 2 * 0xAC);
        assert_eq!(end(&[5]), work + 0x300 + 3 * 0xAC);
        assert_eq!(end(&[6]), work + 0x3800 + 2 * 0xAC, "an odd id's");
    }

    /// Room 617's G4 is put on its RDT's bytes, and its init sets neither
    /// `+0x236` nor `+0x23b`, nor the spurt's `+0x220` to `+0x223`: its script starts with what was there, unless
    /// a setup script says otherwise.
    #[test]
    fn g4_starts_with_the_counts_and_the_spurt_its_memory_held() {
        struct Room(std::sync::Arc<[u8]>);
        impl crate::heap2::Source for Room {
            fn read(&self, entry: &str) -> Option<std::sync::Arc<[u8]>> {
                (entry == crate::heap2::rdt_entry("6170")).then(|| self.0.clone())
            }
        }
        let mut rdt = vec![0u8; 0x1000];
        rdt[16..20].copy_from_slice(&0x100u32.to_le_bytes());
        rdt[0x100 + 0x236] = 35;
        rdt[0x100 + 0x23B] = 16;
        rdt[0x100 + 0x220..0x100 + 0x224].copy_from_slice(&[2, 0xF0, 0x34, 0xF2]);
        let g4 = [
            0, 0, 52, 0, 0, 0, 38, 0, 255, -13676, -10800, -7598, 1024, 0, 0,
        ];
        let placed = |given: Vec<(u16, usize, usize, i32)>| {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("6170").unwrap();
            game.re2_heap_files =
                crate::heap2::Files(Some(std::sync::Arc::new(Room(rdt.clone().into()))));
            let files = game.re2_heap_files.clone();
            game.re2_heap.enter_room(&files, "6170", 0xFFFF, false);
            game.re2_heap.after_load();
            game.re2_enemy_vars = given;
            exec(&mut game, "sce_em_set", &g4);
            let character = game.re2.characters.0[0].as_ref().unwrap();
            let vars = character.zombie.as_ref().unwrap().vars();
            assert_eq!((vars[3], vars[4], vars[5]), (2, -16, -0xDCC));
            (vars[37], vars[39])
        };
        assert_eq!(placed(Vec::new()), (35, 16 << 8));
        assert_eq!(placed(vec![(0x617, 0, 39, 0)]), (35, 0), "a setup's stands");
    }

    /// The inits of room 603's arm, of room 60D's and of the power unit leave
    /// `Life`, the first's its frame and blend as well, and `Em36_Init` five
    /// fields of G5's: their scripts start with what was there, unless a setup
    /// script says otherwise.
    #[test]
    fn props_and_g5_start_with_what_their_inits_leave() {
        struct Room(std::sync::Arc<[u8]>);
        impl crate::heap2::Source for Room {
            fn read(&self, entry: &str) -> Option<std::sync::Arc<[u8]>> {
                (entry == crate::heap2::rdt_entry("6030")).then(|| self.0.clone())
            }
        }
        let mut rdt = vec![0u8; 0x1000];
        rdt[16..20].copy_from_slice(&0x100u32.to_le_bytes());
        let mut at = |offset: usize, bytes: &[u8]| {
            rdt[0x100 + offset..][..bytes.len()].copy_from_slice(bytes);
        };
        at(0x14C, &[9, 3, 174]);
        at(0x156, &(-7172i16).to_le_bytes());
        at(0x21E, &[0xFE, 0xFF, 0x81, 0x12, 0xF3, 1, 2, 3, 0x12, 0xF2]);
        let known = crate::heap2::Files(Some(std::sync::Arc::new(Room(rdt.into()))));
        let vars = |files: &crate::heap2::Files, id: i64, given: Vec<(u16, usize, usize, i32)>| {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("6030").unwrap();
            game.re2_heap_files = files.clone();
            game.re2_heap.enter_room(files, "6030", 0xFFFF, false);
            game.re2_enemy_vars = given;
            let em = [0, 0, id, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0];
            exec(&mut game, "sce_em_set", &em);
            let character = game.re2.characters.0[0].as_ref().unwrap();
            let vars = character.zombie.as_ref().unwrap().vars();
            [0, 1, 2, 4, 5, 6, 16, 24].map(|index| vars[index])
        };
        assert_eq!(
            vars(&known, 0x2C, Vec::new()),
            [-7172, 3, 174, 0, 0, 0, 0, 0]
        );
        let given = vec![(0x603, 0, 2, 173)];
        assert_eq!(
            vars(&known, 0x2C, given),
            [-7172, 3, 173, 0, 0, 0, 0, 0],
            "a setup's stands"
        );
        for id in [0x3E, 0x3F] {
            assert_eq!(vars(&known, id, Vec::new()), [-7172, 0, 0, 0, 0, 0, 0, 0]);
        }
        assert_eq!(
            vars(&known, 0x36, Vec::new()),
            [0, 0, 0, -2, 0x12, 0xF3, 0x81, 0xF212]
        );
        assert_eq!(vars(&known, 0x2D, Vec::new()), [0; 8], "another's");
        for id in [0x2C, 0x36] {
            assert_eq!(vars(&Default::default(), id, Vec::new()), [0; 8]);
        }
    }

    /// `Sce_em_set` clears a work's `Move_no` (`+0x14C`) and neither
    /// `Move_cnt` nor `Hokan_flg` after it, so a dog starts with what the
    /// memory there held (here an RDT's), unless a setup script says
    /// otherwise.
    #[test]
    fn a_dog_starts_with_the_frame_its_memory_held() {
        struct Room(std::sync::Arc<[u8]>);
        impl crate::heap2::Source for Room {
            fn read(&self, entry: &str) -> Option<std::sync::Arc<[u8]>> {
                (entry == crate::heap2::rdt_entry("2190")).then(|| self.0.clone())
            }
        }
        let mut rdt = vec![0u8; 0x1000];
        rdt[16..20].copy_from_slice(&0x100u32.to_le_bytes());
        rdt[0x100 + 0x14C..0x100 + 0x14F].copy_from_slice(&[9, 127, 2]);
        let known = crate::heap2::Files(Some(std::sync::Arc::new(Room(rdt.into()))));
        let placed = |files: &crate::heap2::Files, id, given: Vec<(u16, usize, usize, i32)>| {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("2190").unwrap();
            game.re2_heap_files = files.clone();
            game.re2_heap.enter_room(files, "2190", 0xFFFF, false);
            game.re2_enemy_vars = given;
            let em = [0, 3, id, 5, 0, 0, 0, 0, 255, -3183, 0, -21760, 3848, 0, 0];
            exec(&mut game, "sce_em_set", &em);
            let character = game.re2.characters.0[3].as_ref().unwrap();
            let work = &character.work;
            (work.move_no, work.move_cnt, work.hokan)
        };
        assert_eq!(placed(&known, 0x20, Vec::new()), (0, 127, 2));
        let given = vec![(0x219, 3, 25, 13)];
        assert_eq!(placed(&known, 0x20, given), (0, 13, 2), "a setup's stands");
        let untouched = crate::player2::Work::default();
        let untouched = (untouched.move_no, untouched.move_cnt, untouched.hokan);
        assert_eq!(placed(&known, 0x10, Vec::new()), untouched, "another's");
        // A room whose memory isn't known.
        assert_eq!(placed(&Default::default(), 0x20, Vec::new()), (0, 0, 0));
    }

    /// Room 301's Ben: `Spl_Init` sets neither `Spd` nor `D_life_u`, so they
    /// start as the memory under his work held them, unless a setup script
    /// says otherwise. `Em10_Init` leaves a zombie's `Spd` too (room 405's on
    /// the way back to 407, whose slot 2 has 409's RDT under it), but a dog's
    /// `Em20_Init` sets it.
    #[test]
    fn a_character_starts_with_the_speed_its_memory_held() {
        struct Room(std::sync::Arc<[u8]>);
        impl crate::heap2::Source for Room {
            fn read(&self, entry: &str) -> Option<std::sync::Arc<[u8]>> {
                (entry == crate::heap2::rdt_entry("3010")).then(|| self.0.clone())
            }
        }
        let mut rdt = vec![0u8; 0x1000];
        rdt[16..20].copy_from_slice(&0x100u32.to_le_bytes());
        for (i, word) in [-2258i16, 129, -451].into_iter().enumerate() {
            let at = 0x100 + crate::heap2::SPD + 2 * i;
            rdt[at..at + 2].copy_from_slice(&word.to_le_bytes());
        }
        rdt[0x100 + crate::heap2::D_LIFE_U] = 234;
        let known = crate::heap2::Files(Some(std::sync::Arc::new(Room(rdt.into()))));
        let start = |files: &crate::heap2::Files, id: i64, given: Vec<(u16, usize, u8)>| {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("3010").unwrap();
            game.re2_heap_files = files.clone();
            let files = game.re2_heap_files.clone();
            game.re2_heap.enter_room(&files, "3010", 0xFFFF, false);
            game.re2_enemy_life_u = given;
            let em = [0, 0, id, 0, 0, 0, 0, 0, 255, -17950, 0, -24000, 1024, 0, 0];
            exec(&mut game, "sce_em_set", &em);
            let work = &game.re2.characters.0[0].as_ref().unwrap().work;
            (work.d_life_u, work.spd)
        };
        let placed = |id, given| start(&known, id, given);
        assert_eq!(placed(0x46, Vec::new()), (234, [-2258, 129, -451]));
        assert_eq!(placed(0x46, vec![(0x301, 0, 7)]).0, 7, "a setup's stands");
        for id in [0x10, 0x18, 0x1F, 0x22, 0x24, 0x25, 0x27, 0x28, 0x29, 0x36] {
            assert_eq!(placed(id, Vec::new()), (0, [-2258, 129, -451]), "{id:#x}");
        }
        assert_eq!(placed(0x20, Vec::new()), (0, [0, 0, 0]));
        // A room whose memory isn't known.
        assert_eq!(start(&Default::default(), 0x10, Vec::new()).1, [0, 0, 0]);
    }

    /// Room 603's slot 0 in scenario B: an `Em_2C` with `zombie` data and the
    /// room's `Type` 0x4000, which keeps every shot off it, and the vars a
    /// setup hands its script.
    #[test]
    fn sce_em_set_places_an_em2c_that_no_shot_finds() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("6030").unwrap();
        game.re2_enemy_vars = vec![(0x603, 0, 0, -7172), (0x603, 0, 2, 174)];
        let em2c = [0, 0, 44, 0, 64, 0, 0, 0, 255, 17288, 0, 17275, 4875, 0, 0];
        exec(&mut game, "sce_em_set", &em2c);
        let character = game.re2.characters.0[0].as_ref().unwrap();
        assert_eq!(character.id, crate::zombie2::EM2C_ID);
        assert_eq!(character.work.kind, 0x4000);
        assert_eq!(character.body.pos, [17288, 0, 17275]);
        assert_eq!(character.body.angle & 0xFFF, 779);
        let vars = character.zombie.as_ref().unwrap().vars();
        assert_eq!(vars[..3], [-7172, 0, 174]);
        assert_eq!(
            game.re2.enemies, 1,
            "it counts as one of the room's enemies"
        );
        // A handgun fired at it from 1500 off finds nothing; the same body
        // as a zombie without the bit is hit.
        let targets = crate::character2::targets(&game);
        assert_eq!(targets.len(), 1);
        let shooter = crate::weapon2::Shooter {
            pos: [17288 - 1500, 0, 17275],
            neck: [17288 - 1500, -1500, 17275],
            turn: crate::player2::rot_matrix([0; 3]),
            weapon: 2,
            level: 1,
        };
        assert_eq!(crate::weapon2::weapon_at_ck(&shooter, &targets, &[]), None);
        // The work's own box and neck are its init's and the draw's: here a
        // zombie's, where it stands.
        let mut zombie = targets[0];
        zombie.id = 0x1F;
        zombie.life = 50;
        zombie.at = [17288, 17275];
        zombie.at_w = 500;
        zombie.neck_y = -1500;
        zombie.be_flg |= crate::zombie2::BE_LOW | crate::zombie2::BE_HIGH;
        assert_eq!(
            crate::weapon2::weapon_at_ck(&shooter, &[zombie], &[]),
            None,
            "`Type`'s 0x4000 alone keeps the shot off"
        );
        zombie.kind = 0;
        let hit = crate::weapon2::weapon_at_ck(&shooter, &[zombie], &[]);
        assert_eq!(hit.map(|hit| hit.slot), Some(0));
    }

    /// `zo` lists where the parts of an `Em_3F` in play hang from their
    /// parents, from part 1 on; another id's parts aren't listed, nor a
    /// work that isn't in play.
    #[test]
    fn the_trace_lists_where_an_em3fs_parts_hang() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("6080").unwrap();
        let em3f = [0, 0, 63, 0, 0, 0, 0, 0, 255, -9059, -300, -9005, 1024, 0, 0];
        let em2c = [0, 1, 44, 0, 64, 0, 0, 0, 255, 17288, 0, 17275, 4875, 0, 0];
        exec(&mut game, "sce_em_set", &em3f);
        exec(&mut game, "sce_em_set", &em2c);
        assert_eq!(
            game.re2.zombie_offsets_trace(),
            "-",
            "before its first tick"
        );
        let places = vec![[0, -300, 0], [5, 94, 6], [0, -103, 0]];
        for character in game.re2.characters.0.iter_mut().take(2) {
            let zombie = character.as_mut().unwrap().zombie.as_mut().unwrap();
            zombie.part_places = places.clone();
        }
        assert_eq!(game.re2.zombie_offsets_trace(), "0:5,94,6,0,-103,0");
        game.re2.characters.0[0].as_mut().unwrap().be_flg &= !1;
        assert_eq!(game.re2.zombie_offsets_trace(), "-");
    }

    /// Room 205's slot 0: an `Em_2D` with `zombie` data, which `main_00`
    /// freezes through member 7 (`calc`'s 5 and 6 on the copy) and `main_03`
    /// lets go.
    #[test]
    fn sce_em_set_places_an_em2d_and_member_7_holds_it() {
        let mut game = GameState::default();
        let em2d = [
            0, 0, 45, 16, 0, 0, 17, 0, 255, -27150, -2580, -12350, 0, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &em2d);
        exec(&mut game, "work_set", &[WK_ENEMY, 0]);
        exec(&mut game, "member_copy", &[16, 7]);
        let mut host = GameHost { game: &mut game };
        assert_eq!(host.var(16), 0x10);
        host.set_var(16, host.var(16) | 0x8000);
        exec(&mut game, "member_set2", &[7, 16]);
        let character = game.re2.characters.0[0].as_ref().unwrap();
        assert_eq!(character.id, crate::zombie2::EM2D_ID);
        assert!(character.zombie.is_some());
        assert_eq!(character.work.kind, 0x8010);
        assert_eq!(character.body.pos, [-27150, -2580, -12350]);
        let mut host = GameHost { game: &mut game };
        host.set_var(16, host.var(16) & 0x7FFF);
        exec(&mut game, "member_set2", &[7, 16]);
        let character = game.re2.characters.0[0].as_ref().unwrap();
        assert_eq!(character.work.kind, 0x0010);
        // Its hits are ported, so a shot reaches it, and a zombie beside it too.
        let targets = crate::character2::targets(&game);
        assert_eq!(targets.iter().map(|t| t.slot).collect::<Vec<_>>(), [0]);
        let zombie = [0, 1, 0x10, 0, 0, 0, 7, 0, 255, 0, 0, 0, 0, 0, 0];
        exec(&mut game, "sce_em_set", &zombie);
        let targets = crate::character2::targets(&game);
        assert_eq!(targets.iter().map(|t| t.slot).collect::<Vec<_>>(), [0, 1]);
    }

    /// Room 207's `init_00` (scenario A): its four zombies, as the RDT's
    /// `sce_em_set` operands give them (slot, id, `Type`, floor, sound type,
    /// `Model_type`, dead flag, x, y, z, dir).
    const ROOM_207: [[i64; 15]; 4] = [
        [0, 0, 0x13, 6, 0, 0, 44, 0, 71, -25621, 0, -20311, 213, 0, 0],
        [
            0, 1, 0x1F, 0, 0, 0, 42, 1, 72, -21898, 0, -12962, 3049, 0, 0,
        ],
        [
            0, 2, 0x1F, 6, 0, 0, 42, 1, 115, -17938, 0, -10646, 1597, 0, 0,
        ],
        [
            0, 3, 0x1F, 6, 0, 0, 42, 1, 116, -25817, 0, -12071, 4491, 0, 0,
        ],
    ];

    /// Room 207's sound types are 44 then 42. (42, 44) is bank 0x38 in
    /// `Sce_se_set`'s table, so the pair is swapped, and slot 0 (type 44,
    /// `Se_tmp0`'s low byte) plays the bank's second half. `Sce_em_set`
    /// keeps slot 3's dir as given, past 4095, and counts four enemies.
    #[test]
    fn room_207s_zombies_pick_the_swapped_44_42_bank() {
        let mut game = GameState::default();
        for zombie in ROOM_207 {
            exec(&mut game, "sce_em_set", &zombie);
        }
        game.re2.sce_se_set();
        assert_eq!(game.re2.enemy_bank, Some(0x38));
        assert_eq!(game.re2.enemies, 4);
        let characters = &game.re2.characters.0;
        let second_half: Vec<bool> = (0..4)
            .map(|slot| characters[slot].as_ref().unwrap().be_flg & 0x2000 != 0)
            .collect();
        assert_eq!(second_half, [true, false, false, false]);
        assert_eq!(characters[3].as_ref().unwrap().body.angle, 4491);
    }

    /// The `zd` field: each zombie's slot and `Dest`, which `Sce_em_set`
    /// doesn't write.
    #[test]
    fn zd_prints_each_zombies_dest() {
        let mut game = GameState::default();
        assert_eq!(game.re2.zombie_dest_trace(), "-");
        for zombie in &ROOM_207[..2] {
            exec(&mut game, "sce_em_set", zombie);
        }
        game.re2.characters.0[0].as_mut().unwrap().work.dest = [100, -200];
        assert_eq!(game.re2.zombie_dest_trace(), "0:100,-200;1:0,0");
    }

    /// Room 204's `main_02` puts the scene's licker off the stage with
    /// `Type` 0x4510, and `main_09`, on the tick after its `movie_on`, moves
    /// it over the window and gives it the word (`Pos_set` writes only the
    /// place; member 23 is `Sce_free0`).
    #[test]
    fn room_204s_scene_moves_the_offstage_licker_and_gives_it_the_word() {
        let mut game = GameState::default();
        let licker = [
            0, 1, 0x22, 16, 69, 0, 14, 0, 61, 32000, -5700, 32000, 1024, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &licker);
        let character = game.re2.characters.0[1].as_ref().unwrap();
        assert_eq!(character.work.kind, 0x4510);
        let angle = character.body.angle;
        exec(&mut game, "work_set", &[WK_ENEMY, 1]);
        exec(&mut game, "pos_set", &[0, -14869, -5700, -3479]);
        exec(&mut game, "member_set", &[23, 1]);
        let character = game.re2.characters.0[1].as_ref().unwrap();
        assert_eq!(character.body.pos, [-14869, -5700, -3479]);
        assert_eq!(character.work.sce_free[0], 1);
        assert_eq!(character.body.angle, angle);
    }

    /// Room 702's fight scene (`main_07`) drops the Super Tyrant in with
    /// `pos_set` and writes `Sca_old_x` and `Sca_old_z` (members 39 and 40)
    /// to match, so its next `Sca_ck_em` doesn't sweep the room between; and
    /// `main_0B` reads the words the tyrant leaves in `Sce_free2` and
    /// `Sce_free3` (members 25 and 26), which aren't its `Dest`.
    #[test]
    fn room_702s_scene_places_the_tyrant_and_reads_its_words() {
        let mut game = GameState::default();
        let tyrant = [0, 0, 43, 0, 0, 0, 26, 0, 40, -8000, 9000, -25000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &tyrant);
        exec(&mut game, "work_set", &[WK_ENEMY, 0]);
        exec(&mut game, "pos_set", &[0, -19800, 0, -19600]);
        exec(&mut game, "member_set", &[39, -19800]);
        exec(&mut game, "member_set", &[40, -19600]);
        exec(&mut game, "member_set", &[23, 1]);
        let character = game.re2.characters.0[0].as_mut().unwrap();
        assert_eq!(character.body.pos, [-19800, 0, -19600]);
        assert_eq!(character.body.collision_mirror, [-19800, -19600]);
        assert_eq!(character.work.sce_free, [1, 0, 0, 0]);
        character.work.dest = [7, 8];
        character.work.sce_free[2] = 1;
        character.work.sce_free[3] = 2;
        assert_eq!(character_member(character, 25), Some(1));
        assert_eq!(character_member(character, 26), Some(2));
        assert_eq!(character_member(character, 0x14), Some(7));
        assert_eq!(character_member(character, 39), Some(-19800));
        assert_eq!(character_member(character, 40), Some(-19600));
        exec(&mut game, "member_set", &[26, 5]);
        let character = game.re2.characters.0[0].as_ref().unwrap();
        assert_eq!(character.work.sce_free[3], 5);
        assert_eq!(character.work.dest, [7, 8]);
    }

    /// Members 0x20 to 0x25 of an object are its box, `Atd[0]`: `Ofs_x`,
    /// `Ofs_y` and `Ofs_z` signed, `At_w`, `At_h` and `At_d` unsigned. The
    /// first tick of room 112's `main_08`, on its second shelf: `Ofs_x` back
    /// by 450 and `At_w` up by as much.
    #[test]
    fn members_20_to_25_are_an_objects_box() {
        let mut game = GameState::default();
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 2];
        game.objects.records[1].atd2 = crate::objects::ObjectAtd {
            ofs: [-440, -1800, -2700],
            at_w: 700,
            at_h: 1800,
            at_d: 0x9000,
        };
        let read = |game: &GameState| {
            let object = game.objects.record(1).unwrap();
            [0x20, 0x21, 0x22, 0x23, 0x24, 0x25].map(|member| object_member(object, member))
        };
        let box_of = |values: [i32; 6]| values.map(Some);
        assert_eq!(read(&game), box_of([-440, -1800, -2700, 700, 1800, 0x9000]));
        exec(&mut game, "work_set", &[WK_OBJECT, 1]);
        for (member, by) in [(0x20, -450_i16), (0x23, 450)] {
            exec(&mut game, "member_copy", &[16, member]);
            let mut host = GameHost { game: &mut game };
            host.set_var(16, host.var(16).wrapping_add_signed(by));
            exec(&mut game, "member_set2", &[member, 16]);
        }
        assert_eq!(
            read(&game),
            box_of([-890, -1800, -2700, 1150, 1800, 0x9000])
        );
        for (member, value) in [(0x21, 5), (0x22, -6), (0x24, 7), (0x25, 8)] {
            exec(&mut game, "member_set", &[member, value]);
        }
        assert_eq!(read(&game), box_of([-890, 5, -6, 1150, 7, 8]));
        // The sizes read unsigned, the offsets signed.
        for member in 0x20..=0x25 {
            exec(&mut game, "member_set", &[member, -2]);
        }
        assert_eq!(read(&game), box_of([-2, -2, -2, 0xFFFE, 0xFFFE, 0xFFFE]));
    }

    /// Members 0x27 and 0x28 of the player are `Sca_old_x` and `Sca_old_z`,
    /// queued with their place, and 0x2B `Damage_cnt`.
    #[test]
    fn members_27_28_and_2b_are_the_players_last_place_and_damage_count() {
        let mut game = GameState::default();
        game.re2.player_sca_old = [-16053, -4487];
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        let read = |game: &mut GameState, member| {
            exec(game, "member_copy", &[16, member]);
            GameHost { game }.var(16) as i16
        };
        assert_eq!([0x27, 0x28].map(|m| read(&mut game, m)), [-16053, -4487]);
        exec(&mut game, "member_set", &[0x27, -18000]);
        assert_eq!([0x27, 0x28].map(|m| read(&mut game, m)), [-18000, -4487]);
        assert_eq!(
            game.re2.pending_player.sca_old,
            [Some(-18000), None],
            "each on its own"
        );
        exec(&mut game, "member_set", &[0x28, -17000]);
        assert_eq!(
            game.re2.pending_player.sca_old,
            [Some(-18000), Some(-17000)]
        );
        exec(&mut game, "member_set", &[0x2B, 0x80]);
        assert_eq!(game.re2.player.damage_cnt, 0x80);
        assert_eq!(crate::player2::member(&game.re2.player, 0x2B), Some(0x80));
        exec(&mut game, "member_set", &[0x2B, 0]);
        assert_eq!(game.re2.player.damage_cnt, 0);
    }

    /// `Member_set_branch` (`0x4E62A0`) and `Load_member_branch`
    /// (`0x4E6700`) write and read `Cdir_x` and `Cdir_z` (members 0x0E and
    /// 0x10) as signed words on any work. An enemy's are the pair its matrix
    /// takes; a scene character's are the work's, which it keeps when a
    /// script makes it a zombie (#1105).
    #[test]
    fn members_0e_and_10_are_a_characters_cdir_x_and_z() {
        let mut game = GameState::default();
        let zombie = [0, 3, 0x1F, 0, 0x40, 0, 0, 1, 255, 32000, 0, 29000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &zombie);
        exec(&mut game, "work_set", &[WK_ENEMY, 3]);
        exec(&mut game, "member_set", &[i64::from(MEMBER_CDIR_X), -0x100]);
        exec(&mut game, "member_set", &[i64::from(MEMBER_CDIR_Z), 0x1234]);
        let character = game.re2.characters.0[3].as_mut().unwrap();
        assert_eq!(character.zombie.as_ref().unwrap().tilt, [0xFF00, 0x1234]);
        assert_eq!(character_member(character, MEMBER_CDIR_X), Some(-0x100));
        assert_eq!(character_member(character, MEMBER_CDIR_Z), Some(0x1234));
        // What its routine turned since is what a script reads.
        character.zombie.as_mut().unwrap().tilt = [0x40, 0xFFC0];
        assert_eq!(character_member(character, MEMBER_CDIR_X), Some(0x40));
        assert_eq!(character_member(character, MEMBER_CDIR_Z), Some(-0x40));

        let marvin = [0, 4, 0x50, 0, 0x40, 2, 0, 1, 255, 32000, 0, 29000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &marvin);
        exec(&mut game, "work_set", &[WK_ENEMY, 4]);
        exec(&mut game, "member_set", &[i64::from(MEMBER_CDIR_X), 0x80]);
        exec(&mut game, "member_set", &[i64::from(MEMBER_CDIR_Z), -0x80]);
        exec(&mut game, "member_set", &[i64::from(MEMBER_ID), 0x10]);
        let character = game.re2.characters.0[4].as_mut().unwrap();
        assert_eq!(character.work.tilt, [0x80, -0x80]);
        assert_eq!(character_member(character, MEMBER_CDIR_Z), Some(-0x80));
        become_zombie(character, 4);
        assert_eq!(character.zombie.as_ref().unwrap().tilt, [0x80, 0xFF80]);
        // `Dir_set` (`0x4E61E0`) writes all three words: room 301's scene
        // rolls a body a quarter turn with `dir_set(0, 0, 352, 1024)`.
        exec(&mut game, "work_set", &[WK_ENEMY, 4]);
        exec(&mut game, "dir_set", &[0, 0, 352, 1024]);
        let character = game.re2.characters.0[4].as_ref().unwrap();
        assert_eq!(character.body.angle, 352);
        assert_eq!(character.work.tilt, [0, 1024]);
        assert_eq!(character.zombie.as_ref().unwrap().tilt, [0, 1024]);
    }

    /// Room 112's window scene (`main_27`, `main_2C`) gives each zombie
    /// `nFloor` 10 with `member_set(17, 10)`: its `Sca_ck_em` then takes floor
    /// 10's bit, which no wall by the windows has.
    #[test]
    fn member_17_sets_a_zombies_floor() {
        let mut game = GameState::default();
        let zombie = [0, 3, 0x1F, 10, 0x40, 0, 0, 1, 255, 32000, 0, 29000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &zombie);
        exec(&mut game, "work_set", &[WK_ENEMY, 3]);
        exec(&mut game, "member_set", &[17, 10]);
        let character = game.re2.characters.0[3].as_mut().unwrap();
        assert_eq!(character.zombie.as_ref().unwrap().floor, 10);
        character.work.floor = 3;
        assert_eq!(character_member(character, MEMBER_FLOOR), Some(10));
    }

    /// A scene character's `nFloor` (`+0x106`) is `Sce_em_set`'s floor
    /// operand until a script writes member 17, whatever height it stands
    /// at: its walls and its areas go by it (#920).
    #[test]
    fn a_scene_characters_floor_is_sce_em_sets_or_member_17s() {
        let mut game = GameState::default();
        let marvin = [0, 3, 0x50, 0, 0x40, 2, 0, 1, 255, 32000, 0, 29000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &marvin);
        let character = game.re2.characters.0[3].as_ref().unwrap();
        assert!(character.zombie.is_none() && character.partner.is_none());
        assert_eq!(character.body.pos[1], 0, "at floor 0's height");
        assert_eq!(character.work.floor, 2);
        exec(&mut game, "work_set", &[WK_ENEMY, 3]);
        exec(&mut game, "member_set", &[17, 10]);
        let character = game.re2.characters.0[3].as_ref().unwrap();
        assert_eq!(character.work.floor, 10);
        assert_eq!(character_member(character, MEMBER_FLOOR), Some(10));
    }

    /// A scene character a script makes a zombie (room 202's Marvin) is
    /// the same work: its `nFloor` is the one a script set before.
    #[test]
    fn a_scene_character_made_a_zombie_keeps_its_floor() {
        let mut game = GameState::default();
        let marvin = [0, 3, 0x50, 0, 0x40, 2, 0, 1, 255, 32000, 0, 29000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &marvin);
        exec(&mut game, "work_set", &[WK_ENEMY, 3]);
        exec(&mut game, "member_set", &[17, 10]);
        // Its parts too are where the last draw left them, for the player's
        // aim and for the ground's search.
        let part0 = crate::player2::Matrix {
            m: crate::player2::rot_matrix([0; 3]),
            t: [32000, -900, 29000],
        };
        game.re2.characters.0[3].as_mut().unwrap().work.parts = vec![Some(part0)];
        exec(&mut game, "member_set", &[i64::from(MEMBER_ID), 0x10]);
        let character = game.re2.characters.0[3].as_ref().unwrap();
        let zombie = character.zombie.as_ref().unwrap();
        assert_eq!(zombie.floor, 10);
        assert_eq!(zombie.aimed_part(0), Some(part0));
        assert_eq!(zombie.ground_place(Some(0), [0; 3]), part0.t);
    }

    /// Room 20E's licker from door 2 (`Type` 0x4013): `Sce_em_set` leaves
    /// `Sca_old` at its place, which its first `Sca_ck_em` starts from.
    #[test]
    fn a_new_licker_starts_its_sca_old_where_it_is_put() {
        let mut game = GameState::default();
        let licker = [
            0, 0, 0x22, 0x13, 0x40, 0, 14, 0, 108, -21478, -800, -27503, 3072, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &licker);
        let character = game.re2.characters.0[0].as_ref().unwrap();
        let licker = character.zombie.as_ref().unwrap().licker.as_ref().unwrap();
        assert_eq!(licker.sca_old, [-21478, -27503]);
    }

    /// `main_02`'s other branch, once 4:86 is set: a plain ceiling licker.
    #[test]
    fn room_204s_revisit_licker_is_a_plain_ceiling_licker() {
        let mut game = GameState::default();
        let licker = [
            0, 1, 0x22, 18, 5, 0, 14, 0, 61, -16169, -5400, -6579, 1024, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &licker);
        let character = game.re2.characters.0[1].as_ref().unwrap();
        assert_eq!(character.work.kind, 0x0512);
    }

    /// Room 40B's `init_00` sets 24 cockroaches (id 0x29) at the top of its
    /// pipe: each keeps its slot as an enemy with a script, and each is a
    /// head the player can turn to.
    #[test]
    fn room_40bs_cockroaches_keep_their_slots() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("40B0").unwrap();
        for slot in 0..24 {
            exec(
                &mut game,
                "sce_em_set",
                &[
                    0, slot, 0x29, 0, 0, 0, 15, 0, 255, -15372, -3600, -25133, 1024, 0, 0,
                ],
            );
        }
        for (slot, character) in game.re2.characters.0[..24].iter().enumerate() {
            let roach = character.as_ref().unwrap();
            assert_eq!(roach.id, crate::zombie2::ROACH_ID);
            assert!(roach.zombie.is_some(), "slot {slot}");
        }
        assert!(game.re2.characters.0[24].is_none());
        assert_eq!(game.re2.enemies, 24);
        let targets = game.re2.neck_targets();
        assert_eq!(targets.len(), 24);
        let last = targets.iter().map(|t| t.index).max().unwrap();
        assert_eq!(last, 25);
        assert!(last < crate::player2::NECK_WORKS);
    }

    #[test]
    fn neck_targets_give_a_script_character_no_life_and_each_its_facing() {
        let mut game = GameState::default();
        spawn_character(&mut game, 0x48, 255);
        exec(
            &mut game,
            "sce_em_set",
            &[0, 1, 0x1F, 64, 0, 0, 5, 1, 62, 1000, 0, 2000, 1240, 0, 0],
        );
        let targets = game.re2.neck_targets();
        let kendo = targets.iter().find(|target| target.index == 2).unwrap();
        assert_eq!((kendo.life, kendo.angle), (-1, 3950));
        let zombie = targets.iter().find(|target| target.index == 3).unwrap();
        let life = game.re2.characters.0[1]
            .as_ref()
            .unwrap()
            .zombie
            .as_ref()
            .unwrap()
            .life;
        assert_eq!((zombie.life, zombie.angle), (life, 1240));
        assert!(life >= 0);
    }

    fn licker_work(game: &GameState) -> &crate::player2::Work {
        &game.re2.characters.0[0].as_ref().unwrap().work
    }

    #[test]
    fn parts_set_writes_a_parts_colour() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("2010").unwrap();
        spawn_character(&mut game, 0x22, 24);
        exec(&mut game, "parts_set", &[0, 3, 0, 0x7070]);
        assert_eq!(
            licker_work(&game).part_rgb[3],
            0x0080_7070,
            "case 0 keeps blue"
        );
        exec(&mut game, "parts_set", &[0, 3, 1, 0x70]);
        let work = licker_work(&game);
        assert_eq!(work.part_rgb[3], 0x0070_7070);
        assert!(
            work.part_rgb
                .iter()
                .enumerate()
                .all(|(part, &rgb)| part == 3 || rgb == crate::player2::DEFAULT_PART_RGB)
        );
    }

    #[test]
    fn parts_set_in_room_702_writes_its_own_colour() {
        for room in ["7020", "g020"] {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse(room).unwrap();
            spawn_character(&mut game, 0x22, 24);
            exec(&mut game, "parts_set", &[0, 1, 0, 0x7070]);
            exec(&mut game, "parts_set", &[0, 1, 1, 0x70]);
            assert_eq!(licker_work(&game).part_rgb[1], 0x0005_0505, "{room}");
        }
    }

    #[test]
    fn parts_set_ignores_parts_out_of_range_and_cases_3_to_6() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("2010").unwrap();
        spawn_character(&mut game, 0x22, 24);
        let before = licker_work(&game).clone();
        exec(&mut game, "parts_set", &[0, 0xFF, 2, 0]);
        exec(&mut game, "parts_set", &[0, 40, 0, 0]);
        for case in 3..=6 {
            exec(&mut game, "parts_set", &[0, 2, case, 0]);
        }
        let work = licker_work(&game);
        assert_eq!(work.hidden_parts, before.hidden_parts);
        assert_eq!(work.part_rgb, before.part_rgb);
        exec(&mut game, "parts_set", &[0, 2, 2, 0]);
        assert_eq!(licker_work(&game).hidden_parts, 1 << 2);
    }

    #[test]
    fn obj_model_set_places_an_object_and_a_second_call_clears_it() {
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(5);
        let call = [
            4, 2, 0, 0, 0, 0x4000, 0, 0x10, 0, 100, -200, 300, 1, 2, 3, 0, 0, 0, 0, 0, 0,
        ];
        exec(&mut game, "obj_model_set", &call);
        let object = game.objects.record_mut(4).unwrap();
        assert_eq!(object.be_flg, 0x11);
        assert_eq!(object.attr, 0);
        assert!(game.re2.pending_cuts.is_empty());
        assert_eq!(object.pos, [100, -200, 300]);
        assert_eq!(object.rotation, [1, 2, 3]);
        assert_eq!(object.parent, 0xFE, "0x40 follows the player");
        assert_eq!(object.draw_lift, 900, "Id 2 draws higher");
        assert_ne!(object.flag, 0);

        exec(&mut game, "obj_model_set", &call);
        let object = game.objects.record_mut(4).unwrap();
        assert_eq!(object.be_flg, 0);
        assert_eq!(object.flag, 0);
    }

    #[test]
    fn obj_model_set_keeps_what_the_original_leaves() {
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(5);
        let call = [
            1, 0, 0, 0, 0, 0x0002, 0, 0x85, 0, 100, -3600, 300, 0, 0, 0, 0, -900, 0, 432, 132, 3,
            176, 1,
        ];
        exec(&mut game, "obj_model_set", &call);
        let object = game.objects.record_mut(1).unwrap();
        assert_eq!(object.floor, 2, "nFloor, from the word's low byte");
        assert_eq!(object.at, [100, -4500, 300], "Oma_set_ofs");
        object.old = [1, 2, 3];
        object.old2 = [4, 5, 6];
        object.push_cnt = 7;
        object.at_sce_no = 3;
        object.be_flg = 0;
        exec(&mut game, "obj_model_set", &call);
        let object = game.objects.record_mut(1).unwrap();
        assert_eq!(object.be_flg, 0x85);
        assert_eq!(object.old, [1, 2, 3]);
        assert_eq!(object.old2, [4, 5, 6]);
        assert_eq!(object.push_cnt, 7);
        assert_eq!(object.at_sce_no, 3);
    }

    /// `Obj_model_set` makes a `Cc_work` for an instruction whose third byte
    /// asks for one, and `Col_chg_set` writes over the first of the object the
    /// task has in hand: room 615's machine.
    #[test]
    fn col_chg_set_sets_the_colour_change_of_the_object_in_hand() {
        use crate::col_chg2::ColourChange;
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(8);
        let place = |slot, mode, speed, steps| {
            let mut call = [0; 23];
            (call[0], call[2], call[3], call[4]) = (slot, mode, speed, steps);
            call
        };
        exec(&mut game, "obj_model_set", &place(5, 0, 9, 9));
        assert!(game.re2.colour_changes.is_empty());
        exec(&mut game, "obj_model_set", &place(6, 0x80, 20, 0));
        exec(&mut game, "obj_model_set", &place(7, 0x82, 4, 7));
        let machine = ColourChange::new(6, 0x80, 20, 0);
        let water = ColourChange::new(7, 0x82, 4, 7);
        assert_eq!(game.re2.colour_changes, [machine, water]);

        // Nothing in hand, then an object without one.
        exec(&mut game, "col_chg_set", &[1, 0, 20, 7]);
        exec(&mut game, "work_set", &[4, 5]);
        exec(&mut game, "col_chg_set", &[1, 0, 20, 7]);
        assert_eq!(game.re2.colour_changes, [machine, water]);
        exec(&mut game, "work_set", &[4, 6]);
        exec(&mut game, "col_chg_set", &[1, 3, 20, 7]);
        let changed = game.re2.colour_changes[0];
        let [mode, count] = [changed.mode, changed.count];
        assert_eq!(
            [mode, count, changed.speed, changed.steps],
            [0x81, 3, 20, 7]
        );
        assert_eq!(game.re2.colour_changes[1], water);

        // The next room has none of them.
        game.re2.reset_mask_groups();
        assert!(game.re2.colour_changes.is_empty());
    }

    /// The draw pass divides as many of the water's cells as `mizu_div_set`
    /// says between two passes of the scripts, the player's first and then
    /// the partner's, a box's and the enemies': once `fg_stop` holds the
    /// scripts, what was left goes and then none.
    #[test]
    fn the_waters_cells_under_the_bodies_are_divided_up_to_the_rooms_count() {
        let mut room = crate::state::RoomState {
            zones: vec![crate::state::Zone {
                cam_to: 0,
                cam_from: 0,
                corners: [[0, 0], [0, 10_000], [3600, 10_000], [3600, 0]],
            }],
            ..Default::default()
        };
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(8);
        for (slot, id, pos) in [(0, 1, [0, -900, 0]), (3, 2, [2000, 0, 3000])] {
            let object = game.objects.record_mut(slot).unwrap();
            (object.id, object.kind, object.pos) = (id, 3, pos);
            object.be_flg = 1;
            object.flag = crate::objects::OBJECT_FLAG_ACTIVE;
            object.asset = Some(slot as u8);
        }
        game.entities[0].pos = [900, 0, 900];
        let slots = &mut game.re2.characters.0;
        slots.resize_with(CHARACTER_SLOTS, || None);
        // An enemy with the player, one alone, one out of play, one past the
        // water and one where the view ends, and the partner.
        let enemies = [
            (0, 1, [1, 0, 1]),
            (1, 1, [900, 0, 2700]),
            (2, 0, [900, 0, 4500]),
            (3, 1, [9000, 0, 900]),
            (SPLAYER_SLOT, 1, [2700, 0, 900]),
        ];
        for (slot, be_flg, pos) in enemies {
            let mut character = crate::character2::tests::sherry(0);
            character.be_flg = be_flg;
            character.body.pos = pos;
            slots[slot] = Some(Box::new(character));
        }
        let divided = |game: &GameState, room: &crate::state::RoomState| {
            let left = game.re2.water_div.left;
            let in_view = |at: [i32; 3]| room.in_view_of_cut(0, at[0], at[2]).unwrap();
            let shows = |_: &_| true;
            let cells = game.re2_water_cells((3, 4), 0, left, &in_view, &shows);
            assert_eq!(cells.len(), 1, "a surface has no pieces but its own");
            cells[0].divided.clone()
        };
        game.draw_re2_water(&room);
        assert!(divided(&game, &room).is_empty(), "before the room asks");

        let set = crate::scd2::opcode::by_mnemonic("mizu_div_set").unwrap();
        let ask = |game: &mut GameState, most| GameHost { game }.exec(0, set, &[most]);
        assert!(ask(&mut game, 6) == Step::Next);
        game.draw_re2_water(&room);
        assert_eq!(divided(&game, &room), [0, 1, 3, 2]);
        // Room 40A's overhead cut draws cells 3, 4 and 10 as flat quads.
        let in_40a = |cut| {
            game.re2_water_cells((4, 0x0A), cut, 6, &|_| true, &|_| true)[0]
                .divided
                .clone()
        };
        assert_eq!((in_40a(9), in_40a(10)), (vec![0, 1, 3, 2], vec![0, 1, 2]));
        // No pass of the scripts since: two are left, then none.
        game.draw_re2_water(&room);
        assert_eq!(divided(&game, &room), [0, 1]);
        game.draw_re2_water(&room);
        assert!(divided(&game, &room).is_empty());
        game.re2.sce_work_clr();
        game.draw_re2_water(&room);
        assert_eq!(divided(&game, &room).len(), 4);
        // Out of the view, a cell isn't drawn either way.
        room.zones[0].corners[2][0] = 1800;
        room.zones[0].corners[3][0] = 1800;
        game.re2.sce_work_clr();
        game.draw_re2_water(&room);
        assert_eq!(divided(&game, &room), [0, 2]);

        assert!(ask(&mut game, 0) == Step::False);
        assert_eq!(game.re2.water_div.max, 0);
        ask(&mut game, 2);
        game.re2.reset_mask_groups();
        assert_eq!(game.re2.water_div, WaterDiv::default());
    }

    /// Room 206 (`ROOM2060`): object slots 2 to 4 have a TIM but no MD1,
    /// so `Obj_model_set` leaves them out of play where slots with a model go
    /// in, even on a second call.
    #[test]
    fn obj_model_set_leaves_a_slot_with_no_model_out_of_play() {
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(7);
        game.objects.no_model = 0b1_1100;
        let call = |slot| [slot, 0, 0, 0, 0, 0, 0, 10, 16, -22200, -180, -26600];
        for slot in [0, 2, 3, 4] {
            exec(&mut game, "obj_model_set", &call(slot));
        }
        assert_eq!(game.objects.record_mut(0).unwrap().be_flg, 0x0B);
        for slot in 2..=4 {
            let object = game.objects.record_mut(slot).unwrap();
            assert_eq!(object.be_flg, 0, "slot {slot}");
            assert_eq!(object.flag, 0, "slot {slot}");
        }
        exec(&mut game, "obj_model_set", &call(2));
        assert_eq!(game.objects.record_mut(2).unwrap().be_flg, 0);
    }

    /// Room 10C's east plate: area 3, objects only (`sat` 0x44), on floor 2,
    /// with a statue placed by `obj_model_set` at `pos` on `floor`.
    fn plate_hall(pos: [i64; 3], floor: i64) -> GameState {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.objects = crate::objects::ObjectTable::new(3);
        let statue = [
            1, 0, 0, 0, 0, floor, 0, 0x85, 0, pos[0], pos[1], pos[2], 0, 0, 0, 0, -900, 0, 432,
            132, 3, 176, 1,
        ];
        exec(&mut game, "obj_model_set", &statue);
        let plate = [
            3,
            i64::from(SCE_WATER),
            0x44,
            2,
            0,
            -17250,
            -12700,
            600,
            400,
        ];
        exec(&mut game, "aot_set", &plate);
        game.objects.record_mut(1).unwrap().at_sce_no = NO_AREA;
        game
    }

    /// `member_cmp(0, 9, 0, 3)` on object 1.
    fn on_plate_3(game: &mut GameState) -> bool {
        exec(game, "work_set", &[WK_OBJECT, 1]);
        let op = crate::scd2::opcode::by_mnemonic("member_cmp").unwrap();
        GameHost { game }.exec(0, op, &[0, 9, 0, 3]) != Step::False
    }

    #[test]
    fn the_object_pass_uses_the_objects_floor() {
        // The player stands on floor 0, far from the plate.
        let mut game = plate_hall([-17000, -3600, -12500], 2);
        game.interact([0, 0, 0], 0, false);
        assert_eq!(game.objects.record(1).unwrap().at_sce_no, 3);
        assert_eq!(game.re2.vars[VAR_BODY_AREA], 3);

        // A statue on floor 0 at the same place misses a floor-2 plate, with
        // the player on floor 2.
        let mut game = plate_hall([-17000, -3600, -12500], 0);
        game.interact([-20000, -3600, -10000], 0, false);
        assert_eq!(game.objects.record(1).unwrap().at_sce_no, NO_AREA);
    }

    #[test]
    fn member_9_of_an_object_is_its_last_area() {
        let mut game = plate_hall([-17000, -3600, -12500], 2);
        assert!(!on_plate_3(&mut game));
        game.interact([0, 0, 0], 0, false);
        assert!(on_plate_3(&mut game));
        // Off the plate, it keeps the area until another hit.
        game.objects.record_mut(1).unwrap().pos = [-19000, -3600, -12500];
        game.interact([0, 0, 0], 0, false);
        assert!(on_plate_3(&mut game));
    }

    /// `Sce_at_check` writes `At_sce_no` before it calls the handler, and
    /// `SCE_AUTO`'s (`Nothing`, `0x4E9440`) only puts the area variables
    /// back: a plate built from a kind-0 area still holds its statue, and an
    /// enemy in a kind-0 area still has it as member 9.
    #[test]
    fn a_kind_0_area_is_its_callers_member_9_and_leaves_the_variables() {
        let mut game = plate_hall([-17000, -3600, -12500], 2);
        let plate = [3, i64::from(SCE_AUTO), 0x44, 2, 0, -17250, -12700, 600, 400];
        exec(&mut game, "aot_set", &plate);
        // An enemy-only kind-0 area on every floor round an enemy.
        let licker = [
            0, 1, 0x22, 16, 69, 0, 14, 0, 61, 32000, -5700, 32000, 1024, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &licker);
        let area = [
            6,
            i64::from(SCE_AUTO),
            0x42,
            255,
            0,
            31000,
            31000,
            2000,
            2000,
        ];
        exec(&mut game, "aot_set", &area);
        game.re2.vars[VAR_BODY_AREA] = 0x1234;
        game.interact([0, 0, 0], 0, false);
        assert_eq!(game.objects.record(1).unwrap().at_sce_no, 3);
        assert_eq!(game.re2.characters.0[1].as_deref().unwrap().area, 6);
        assert_eq!(
            game.re2.vars[VAR_BODY_AREA], 0x1234,
            "`Nothing` puts it back"
        );
    }

    /// `Hit_ck_box` (`0x4C4FB0`) compares `x - left` with the width unsigned:
    /// the far edge is in, a point short of the near edge wraps out.
    #[test]
    fn an_areas_box_holds_its_far_edge() {
        let gate = ActionGate::default();
        let zone = [100, 200, 50, 60];
        assert!(gate.contains(zone, 100, 200, 0));
        assert!(gate.contains(zone, 150, 260, 0), "the far corner");
        assert!(!gate.contains(zone, 151, 230, 0));
        assert!(!gate.contains(zone, 120, 261, 0));
        assert!(!gate.contains(zone, 99, 230, 0));
        assert!(!gate.contains(zone, 120, 199, 0));
        // An object pushed exactly to a plate's far edge is on it.
        let mut game = plate_hall([-16650, -3600, -12300], 2);
        game.interact([0, 0, 0], 0, false);
        assert_eq!(game.objects.record(1).unwrap().at_sce_no, 3);
    }

    /// `Sce_at`'s last pass, `Sce_at_check(splayer_work, 8, 0)`, runs the
    /// partner's areas' handlers, and `Sce_work_clr_at` walks only
    /// `enemy_work`, which starts past `splayer_work`: the partner keeps its
    /// last area from pass to pass.
    #[test]
    fn the_partners_area_runs_and_outlasts_the_scripts_pass() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        place_sherry(&mut game, 0x50);
        // A partner-only flag change round her (`Sce_Flg_chg`, 5:8 on).
        let area = [
            7,
            i64::from(SCE_FLAG_CHANGE),
            0x48,
            255,
            0,
            -17000,
            -24000,
            1000,
            1000,
            5,
            0,
            8,
            0,
            1,
            0,
        ];
        exec(&mut game, "aot_set", &area);
        game.interact([0, 0, 0], 0, false);
        assert!(game.re2.flag(5, 8), "the handler ran");
        assert_eq!(splayer(&game).area, 7);
        game.re2.sce_work_clr_at();
        assert_eq!(splayer(&game).area, 7, "not in `enemy_work`");
        assert_eq!(game.re2.player.at_sce, NO_AREA);
    }

    /// `Sce_at_check`: with `Sat & 0x40` the body is tested, and on a miss
    /// the point ahead with `Sat & 0x20`; an area with neither bit is never
    /// hit, and one with only 0x20 never tests the body.
    #[test]
    fn a_missed_body_falls_through_to_the_point_ahead() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let (dx, dz) = crate::player::reach_offset_re2(1024);
        let ahead = [5000 + dx, 0, 5000 + dz];
        let flag_area = |slot: i64, sat: i64, centre: [i32; 3], bit: i64| {
            [
                slot,
                i64::from(SCE_FLAG_CHANGE),
                sat,
                255,
                0,
                i64::from(centre[0]) - 100,
                i64::from(centre[2]) - 100,
                200,
                200,
                5,
                0,
                bit,
                0,
                1,
                0,
            ]
        };
        let mut host = GameHost { game: &mut game };
        let aot_set = crate::scd2::opcode::by_mnemonic("aot_set").unwrap();
        // Body and ahead, round the point ahead: the body misses, the point hits.
        host.exec(0, aot_set, &flag_area(1, 0x61, ahead, 8));
        // Neither bit, round the body.
        host.exec(0, aot_set, &flag_area(2, 0x01, [5000, 0, 5000], 9));
        // Ahead only, round the body.
        host.exec(0, aot_set, &flag_area(3, 0x21, [5000, 0, 5000], 10));
        game.interact([5000, 0, 5000], 1024, false);
        assert!(game.re2.flag(5, 8), "the fall-through");
        assert_eq!(game.re2.vars[VAR_FORWARD_AREA], 1);
        assert!(!game.re2.flag(5, 9), "no probe bit");
        assert!(!game.re2.flag(5, 10), "no body bit");
        assert_eq!(game.re2.player.at_sce, 1);
    }

    /// `Sce_at` runs only while the player's `Life` (`0x98A046`) is not
    /// below 0: a dead player's areas, and everyone else's, stay as they
    /// were, `Water` included.
    #[test]
    fn a_dead_players_tick_runs_no_area_pass() {
        let mut game = plate_hall([-17000, -3600, -12500], 2);
        game.re2.player.water = -180;
        game.entities[0].health = -1;
        game.interact([0, 0, 0], 0, false);
        assert_eq!(game.objects.record(1).unwrap().at_sce_no, NO_AREA);
        assert_eq!(game.re2.player.water, -180);
        game.entities[0].health = 0;
        game.interact([0, 0, 0], 0, false);
        assert_eq!(game.objects.record(1).unwrap().at_sce_no, 3);
        assert_eq!(game.re2.player.water, 0);
    }

    /// Room 10C's hall, cut down from `pl0-ROOM10C0`: the statues, the
    /// plates (areas 3 and 4, objects only, events 4 and 5) and their
    /// messages (7 and 8), the jewel's area (5, off until both are down), and
    /// the events and the jewel scene as the room has them.
    const PLATES_10C: &str = "#version 1\n#game re2\n\
        proc main_00\n{\n\
        obj_model_set(0, 0, 0, 0, 0, 2, 0, 10, 18, -21294, -7560, -12600, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);\n\
        obj_model_set(1, 0, 0, 0, 0, 2, 0, 132, 0, -22900, -3600, -13000, 0, 2048, 0, 0, -900, 0, 432, 132, 3, 176, 1);\n\
        obj_model_set(2, 0, 0, 0, 0, 2, 0, 132, 0, -20100, -3600, -13000, 0, 0, 0, 0, -900, 0, 432, 132, 3, 176, 1);\n\
        aot_set(3, 5, 68, 2, 0, -17250, -12700, 600, 400, 255, 0, 24, 4, 0, 0);\n\
        aot_set(7, 4, 49, 2, 0, -17450, -13000, 1200, 800, 2, 0, 0, 0, 255, 255);\n\
        aot_set(4, 5, 68, 2, 0, -26400, -12850, 600, 400, 255, 0, 24, 5, 0, 0);\n\
        aot_set(8, 4, 49, 2, 0, -27170, -12950, 1600, 800, 2, 0, 0, 0, 255, 255);\n\
        item_aot_set(5, 2, 49, 2, 0, -22000, -12800, 1000, 1000, 51, 1, 32, 0, 224);\n\
        aot_reset(5, 0, 0, 0, 0, 0, 0, 0, 0);\n\
        evt_end(0);\n}\n\
        proc main_01\n{\n    evt_end(0);\n}\n\
        proc main_02\n{\n    evt_end(0);\n}\n\
        proc main_03\n{\n    evt_end(0);\n}\n\
        proc main_04\n{\n    work_set(4, 1);\n    nop();\n    if (member_cmp(0, 9, 0, 3))\n    {\n\
        aot_reset(3, 0, 0, 0, 0, 0, 0, 0, 0);\n        aot_reset(7, 0, 0, 0, 0, 0, 0, 0, 0);\n\
        set(4, 38, 1);\n        se_on(2, 10, 0, 0, -3600, 0);\n        vib_set1(100, 1, 0);\n\
        vib_set1(180, 5, 1);\n        work_set(4, 1);\n        nop();\n        member_copy(16, 0);\n\
        nop();\n        calc(0, 6, 16, -129);\n        member_set2(0, 16);\n        nop();\n\
        if (ck(4, 39, 1))\n        {\n            gosub(6);\n\
        aot_reset(5, 2, 49, 51, 0, 1, 0, 32, 0);\n        }\n    }\n    evt_end(0);\n}\n\
        proc main_05\n{\n    work_set(4, 2);\n    nop();\n    if (member_cmp(0, 9, 0, 4))\n    {\n\
        aot_reset(4, 0, 0, 0, 0, 0, 0, 0, 0);\n        aot_reset(8, 0, 0, 0, 0, 0, 0, 0, 0);\n\
        set(4, 39, 1);\n        se_on(2, 10, 0, 0, -3600, 0);\n        vib_set1(100, 1, 0);\n\
        vib_set1(180, 5, 1);\n        work_set(4, 2);\n        nop();\n        member_copy(16, 0);\n\
        nop();\n        calc(0, 6, 16, -129);\n        member_set2(0, 16);\n        nop();\n\
        if (ck(4, 38, 1))\n        {\n            gosub(6);\n\
        aot_reset(5, 2, 49, 51, 0, 1, 0, 32, 0);\n        }\n    }\n    evt_end(0);\n}\n\
        proc main_06\n{\n    set(2, 7, 1);\n    set(1, 27, 1);\n    sleep(10, 20);\n    cut_chg(9);\n\
        sleep(10, 30);\n    gosub(7);\n    sleep(10, 30);\n    cut_old();\n    nop();\n\
        sleep(10, 10);\n    gosub(8);\n    evt_end(0);\n}\n\
        proc main_07\n{\n    work_set(4, 0);\n    nop();\n    speed_set(2, 0);\n    speed_set(7, 20);\n\
        speed_set(3, 0);\n    speed_set(9, -21);\n    while (member_cmp(0, 12, 3, -5600))\n    {\n\
        evt_next();\n        add_speed();\n        add_aspeed();\n        nop();\n    }\n\
        se_on(2, 267, 4, 0, 0, 0);\n    pos_set(0, -21550, -5600, -12500);\n    member_set(14, 0);\n\
        member_set(15, 0);\n    member_set(16, 0);\n    evt_end(0);\n}\n\
        proc main_08\n{\n    work_set(1, 0);\n    plc_ret();\n    set(2, 7, 0);\n    set(1, 27, 0);\n\
        cut_auto(1);\n    evt_end(0);\n}\n";

    /// One tick of [`PLATES_10C`] as `Game_loop` runs it: the events the
    /// last `Sce_at` raised start, the scheduler's pass and its clears, then
    /// `Sce_at` with the player away on floor 0.
    fn plates_10c_tick(game: &mut GameState, vm: &mut crate::scd2::vm::Vm) {
        for (task, event) in std::mem::take(&mut game.re2.pending_events) {
            vm.exec_event(usize::from(task), usize::from(event));
        }
        vm.tick(&mut GameHost { game: &mut *game });
        game.re2.sce_work_clr();
        game.re2.sce_work_clr_at();
        for record in &mut game.objects.records {
            if record.be_flg & 1 != 0 {
                record.at_sce_no = NO_AREA;
            }
        }
        game.interact([0, 0, 0], 0, false);
    }

    fn plates_10c() -> (GameState, crate::scd2::vm::Vm) {
        let scripts = crate::scd2::akscr::compile(PLATES_10C).unwrap();
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.objects = crate::objects::ObjectTable::new(3);
        let mut vm = crate::scd2::vm::Vm::new(&scripts);
        vm.start_main();
        plates_10c_tick(&mut game, &mut vm);
        (game, vm)
    }

    fn sounded(game: &GameState, slot: u8) -> bool {
        game.re2.sounds.iter().any(|sound| sound.id.slot == slot)
    }

    #[test]
    fn a_statue_on_its_plate_sets_the_flag_and_locks() {
        let (mut game, mut vm) = plates_10c();
        assert_eq!(game.objects.record(1).unwrap().be_flg & 0x81, 0x81);
        assert_eq!(game.room_actions[3].unwrap().sce, SCE_EVENT);
        game.objects.record_mut(1).unwrap().pos = [-17000, -3600, -12500];
        game.re2.sounds.clear();
        plates_10c_tick(&mut game, &mut vm);
        assert!(!game.re2.flag(4, 38), "the event starts on the next pass");
        plates_10c_tick(&mut game, &mut vm);
        assert!(game.re2.flag(4, 38));
        assert!(sounded(&game, 0x0A), "snd 2:a");
        let statue = game.objects.record(1).unwrap();
        assert_eq!(statue.be_flg & 0x80, 0, "no longer pushed");
        assert_eq!(statue.be_flg & 1, 1);
        for slot in [3, 7] {
            assert_eq!(
                game.room_actions[slot].unwrap().sce,
                SCE_AUTO,
                "area {slot}"
            );
        }
        // The other plate and the jewel are as they were.
        assert!(!game.re2.flag(4, 39));
        assert_eq!(game.room_actions[4].unwrap().sce, SCE_EVENT);
        assert_eq!(game.room_actions[5].unwrap().sce, SCE_AUTO);
        // `aot_reset` cleared the plate's `Sat` too, so it holds no one now.
        assert_eq!(game.re2.gates[3].sat, Some(0));
        assert_eq!(game.objects.record(1).unwrap().at_sce_no, NO_AREA);
    }

    #[test]
    fn both_plates_run_the_jewel_scene() {
        let (mut game, mut vm) = plates_10c();
        game.objects.record_mut(1).unwrap().pos = [-17000, -3600, -12500];
        for _ in 0..3 {
            plates_10c_tick(&mut game, &mut vm);
        }
        assert!(game.re2.flag(4, 38) && !game.re2.flag(4, 39));
        game.objects.record_mut(2).unwrap().pos = [-26000, -3600, -12500];
        game.re2.sounds.clear();
        let mut ticks = 0;
        while game.room_actions[5].unwrap().sce != SCE_ITEM {
            plates_10c_tick(&mut game, &mut vm);
            ticks += 1;
            assert!(ticks < 1000, "the jewel scene never ended");
        }
        assert!(game.re2.flag(4, 39));
        assert_eq!(game.objects.record(2).unwrap().be_flg & 0x80, 0);
        assert_eq!(game.objects.record(0).unwrap().pos, [-21550, -5600, -12500]);
        assert!(sounded(&game, 0x0B), "snd 2:b, the jewel's fall");
        let jewel = game.room_actions[5].unwrap();
        assert_eq!(jewel.kind, RoomActionKind::Item);
        assert_eq!(jewel.params[0], 0x33, "the Red Jewel");
    }

    /// Room 112's weak floor (`main_11`) drops the player with `add_speed` in
    /// `while (member_cmp(0, 12, 4, 0))`: the test reads the `Pos_y` this
    /// pass wrote, so the loop ends on the tick the drop passes the floor.
    #[test]
    fn a_player_member_reads_what_the_pass_wrote() {
        let mut game = GameState::default();
        game.entities[0].pos = [-21427, -200, -12613];
        game.entities[0].angle = 1952;
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        exec(&mut game, "speed_set", &[1, 580]);
        exec(&mut game, "add_speed", &[]);
        let mut host = GameHost { game: &mut game };
        assert_eq!(host.member(0, MEMBER_POS_X as u8 + 1), Some(380));
        assert_eq!(host.member(0, MEMBER_POS_X as u8), Some(-21427));
        exec(&mut game, "dir_set", &[0, 0, 2048, 0]);
        let mut host = GameHost { game: &mut game };
        assert_eq!(host.member(0, MEMBER_ANGLE), Some(2048));
    }

    /// Room 405's `main_00` reads the player's `Id` (member 6) to tell Ada
    /// from Leon: Ada (0xE) raises 4:32, which leaves the vent's area its
    /// event (`main_09`) rather than a message.
    #[test]
    fn the_players_member_6_is_who_the_player_is() {
        let mut game = GameState::default();
        game.re2.pl_id = crate::game::pl_change2::ADA;
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        let mut host = GameHost { game: &mut game };
        assert_eq!(host.member(0, MEMBER_ID), Some(14));
        let op = crate::scd2::opcode::by_mnemonic("member_cmp").unwrap();
        assert!(!matches!(host.exec(0, op, &[0, 6, 0, 14]), Step::False));
        game.re2.pl_id = 0;
        let mut host = GameHost { game: &mut game };
        assert!(matches!(host.exec(0, op, &[0, 6, 0, 14]), Step::False));
    }

    /// Room 704's `main_06` turns the player 150 a pass with `add_speed`
    /// and leaves once `member_cmp` sees `Cdir_y` past 4096: the word is
    /// signed and nothing masks it, so the loop ends at 4100.
    #[test]
    fn the_players_cdir_y_is_a_signed_word_a_script_reads_unmasked() {
        let mut game = GameState::default();
        game.entities[0].angle = 3950;
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        exec(&mut game, "speed_set", &[4, 150]);
        exec(&mut game, "add_speed", &[]);
        let mut host = GameHost { game: &mut game };
        assert_eq!(host.member(0, MEMBER_ANGLE), Some(4100));
        exec(&mut game, "member_set", &[i64::from(MEMBER_ANGLE), 0xF000]);
        let mut host = GameHost { game: &mut game };
        assert_eq!(host.member(0, MEMBER_ANGLE), Some(-4096));
        assert_eq!(game.re2.pending_player.angle, Some(0xF000));
        // The pass ends and the player takes the word; the next pass reads
        // it back as it was.
        game.is_re2_room = true;
        let mut player = crate::player::spawn(
            crate::state::RoomId::parse("2000").unwrap(),
            &crate::state::RoomState::default(),
        );
        player.angle = game.re2.pending_player.angle.take().unwrap();
        game.sync_entity_from_player(&player);
        let mut host = GameHost { game: &mut game };
        assert_eq!(host.member(0, MEMBER_ANGLE), Some(-4096));
    }

    /// Room 112's landing: `se_on` on the player after this pass's
    /// `add_speed` sounds where the speed took him, not where he was drawn.
    #[test]
    fn se_on_of_the_player_sounds_where_the_pass_moved_him() {
        let mut game = GameState::default();
        game.entities[0].pos = [-21427, -200, -12613];
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        exec(&mut game, "speed_set", &[1, 580]);
        exec(&mut game, "add_speed", &[]);
        exec(&mut game, "se_on", &[2, 0x10A, 1, 0, 0, 0]);
        let sound = game.re2.sounds.last().unwrap();
        assert_eq!(sound.pos, [-21427, 380, -12613]);
    }

    /// Room 205's `main_00` hangs object 3 on object 2 (`obj_model_set`
    /// selector 0xC2, 1000 below it), and `main_07` gives it back to the
    /// world with `super_reset` and lets it fall with `add_speed`, with no
    /// `pos_set` between: the fall starts where the object was drawn.
    #[test]
    fn super_reset_leaves_the_object_where_it_was_drawn() {
        use crate::objects::SuperParent;
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(8);
        let parent = [
            2, 0, 0, 0, 0, 0, 0, 10, 16, -17300, -3400, -7000, 1024, -256, 1024, 0, 0, 0, 0, 0, 0,
            0, 0,
        ];
        let child = [
            3, 0, 0, 0, 0, 49664, 0, 10, 16, 0, 1000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        exec(&mut game, "obj_model_set", &parent);
        exec(&mut game, "obj_model_set", &child);
        game.om_trans_old(([0; 3], 0));
        // 1000 on the parent's y row, 3784 and 1567 of 4096, floored as
        // `CompM` does.
        let drawn = [-17300 - 924, -3400 + 382, -7000];
        assert_eq!(game.objects.record(3).unwrap().work_m.t, drawn);

        exec(&mut game, "work_set", &[WK_OBJECT, 3]);
        exec(&mut game, "super_reset", &[0, 1024, -256, 1024]);
        exec(&mut game, "speed_set", &[1, 50]);
        exec(&mut game, "add_speed", &[]);
        let object = game.objects.record(3).unwrap();
        assert_eq!(object.super_parent, SuperParent::World);
        assert_eq!(object.parent, 0xFF);
        assert_eq!(object.rotation, [1024, -256, 1024]);
        assert_eq!(object.pos, [drawn[0], drawn[1] + 50, drawn[2]]);
    }

    /// Hung on the player's joint with `super_set` (mode 0x40, joint 0x8A),
    /// an object is drawn on that joint's matrix, and `super_reset` puts it
    /// down there; an `Id` 2 box keeps `Om_trans`' 900 lift.
    #[test]
    fn super_reset_takes_the_position_om_trans_composed_on_a_joint() {
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(5);
        game.re2.player.parts = vec![None; 15];
        game.re2.player.parts[10] = Some(crate::player2::Matrix {
            m: crate::player2::rot_matrix([0, 1024, 0]),
            t: [1000, -900, 2000],
        });
        for (id, lift) in [(0, 0), (2, 900)] {
            let call = [
                4, id, 0, 0, 0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ];
            // A second `obj_model_set` on a slot in play clears it.
            game.objects.record_mut(4).unwrap().be_flg = 0;
            exec(&mut game, "obj_model_set", &call);
            exec(&mut game, "work_set", &[WK_OBJECT, 4]);
            exec(&mut game, "super_set", &[0, 64, 138, 0, 600, -50, 0, 0, 0]);
            // Before a frame is drawn, it is where `Obj_model_set` put it.
            exec(&mut game, "super_reset", &[0, 0, 0, 0]);
            assert_eq!(game.objects.record(4).unwrap().pos, [0, 0, 0]);
            exec(&mut game, "super_set", &[0, 64, 138, 0, 600, -50, 0, 0, 0]);
            game.om_trans_old(([0; 3], 0));
            exec(&mut game, "super_reset", &[0, 5, 6, 7]);
            let object = game.objects.record(4).unwrap();
            // A quarter turn takes +z to +x.
            assert_eq!(object.pos, [950, -300 - lift, 2000], "id {id}");
            assert!(!object.hangs_on_a_character());
            assert_eq!(object.rotation, [5, 6, 7]);
        }
    }

    #[test]
    fn obj_model_set_and_super_set_write_the_one_parent() {
        use crate::objects::SuperParent;
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(5);
        let call = |selector: i64| {
            [
                4,
                2,
                0,
                0,
                0,
                selector << 8,
                0,
                0x10,
                0,
                100,
                -200,
                300,
                1,
                2,
                3,
                0,
                0,
                0,
                0,
                0,
                0,
            ]
        };
        // `Obj_model_set` switches on `selector & 0xC0` too: 0x80 | n is
        // work n (0 the player, 1 the second player, 2 + n an enemy slot).
        for (selector, parent, draw) in [
            (0x00, SuperParent::World, 0xFF),
            (0x40, SuperParent::Player, 0xFE),
            (0x82, SuperParent::Work(2), 0xFF),
            (0xC3, SuperParent::Object(3), 3),
        ] {
            game.objects.record_mut(4).unwrap().be_flg = 0;
            exec(&mut game, "obj_model_set", &call(selector));
            let object = game.objects.record(4).unwrap();
            assert_eq!(object.super_parent, parent, "{selector:#x}");
            assert_eq!(object.parent, draw, "{selector:#x}");
        }
        // `Super_set` writes the same pointer, and the selector with it.
        exec(&mut game, "work_set", &[WK_OBJECT, 4]);
        exec(&mut game, "super_set", &[0, 130, 142, 0, 220, 10, 0, 0, 0]);
        let object = game.objects.record(4).unwrap();
        assert_eq!(object.super_parent, SuperParent::WorkJoint(2, 14));
        assert_eq!(object.parent, 0xFF);
        assert!(object.hangs_on_a_character());
        assert_eq!(object.pos, [0, 220, 10]);
        exec(&mut game, "super_set", &[0, 0, 0, 5, 6, 7, 0, 0, 0]);
        let object = game.objects.record(4).unwrap();
        assert!(!object.hangs_on_a_character());
        assert_eq!(object.parent, 0xFF);
    }

    #[test]
    fn se_on_of_an_object_sounds_at_the_object() {
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(5);
        let call = [
            2, 2, 0, 0, 0, 0x4000, 0, 0x10, 0, 100, -200, 300, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        exec(&mut game, "obj_model_set", &call);
        // Room 102's gate: room slot 0x0a in 3D, at object 2 and 10 units up.
        exec(&mut game, "se_on", &[2, 0x10A, 0x204, 0, -10, 0]);
        let sound = game.re2.sounds.last().unwrap();
        assert_eq!(sound.id, crate::se2::SoundId::decode(0x020A_0001).unwrap());
        assert_eq!(sound.pos, [100, -210, 300]);
    }

    /// A water object (`Type` 1) blends by its own colour in any room, with
    /// or without attribute 2.
    #[test]
    fn a_water_object_blends_by_its_own_colour() {
        use crate::model::PacketMix;
        for attr in [0, 2, 0x10] {
            let mut game = GameState::default();
            game.id.stage = 3;
            game.id.room = 0x06;
            game.objects = crate::objects::ObjectTable::new(5);
            let call = [3, 1, 0, 0, 0, 0, 0, 0, attr, 0, 0, 0, 0, 0, 0];
            exec(&mut game, "obj_model_set", &call);
            assert_eq!(
                game.re2.pending_cuts,
                vec![CutEdit::BlendObject {
                    slot: 3,
                    mix: PacketMix::SourceColour
                }],
                "attribute {attr:#x}"
            );
        }
    }

    #[test]
    fn an_objects_attribute_asks_for_a_blended_model() {
        use crate::model::PacketMix;
        for ((stage, room), mix) in [
            ((1, 0x02), PacketMix::Weighted),
            ((3, 0x02), PacketMix::SourceColour),
            ((3, 0x0A), PacketMix::SourceColour),
            ((3, 0x03), PacketMix::Weighted),
        ] {
            let mut game = GameState::default();
            game.id.stage = stage;
            game.id.room = room;
            game.objects = crate::objects::ObjectTable::new(5);
            let call = [3, 0, 0, 0, 0, 0, 0, 0, 0x12, 0, 0, 0, 0, 0, 0];
            exec(&mut game, "obj_model_set", &call);
            assert_eq!(game.objects.record_mut(3).unwrap().attr, 0x12);
            assert_eq!(
                game.re2.pending_cuts,
                vec![CutEdit::BlendObject { slot: 3, mix }]
            );
        }
    }

    /// Room 60D's mist (attribute 0xE) adds a quarter of itself. 30A's and
    /// its Extreme Battle copy's objects blend by their own colour.
    #[test]
    fn a_blended_object_of_room_60d_adds_a_quarter() {
        use crate::model::PacketMix;
        // By the room, not by the attribute's blend rate.
        for (stage, room, attr, mix) in [
            (6, 0x0D, 0xE, PacketMix::AddQuarter),
            (6, 0x0D, 0x2, PacketMix::AddQuarter),
            (6, 0x0C, 0xE, PacketMix::Weighted),
            (3, 0x0A, 0x2, PacketMix::SourceColour),
            (12, 0x0A, 0x2, PacketMix::SourceColour),
        ] {
            let mut game = GameState::default();
            game.id.stage = stage;
            game.id.room = room;
            game.objects = crate::objects::ObjectTable::new(5);
            let call = [4, 0, 0, 0, 0, 0, 0, 0, attr, 0, 0, 0, 0, 0, 0];
            exec(&mut game, "obj_model_set", &call);
            assert_eq!(
                game.re2.pending_cuts,
                vec![CutEdit::BlendObject { slot: 4, mix }],
                "{stage:X}{room:02X} {attr:X}"
            );
        }
    }

    /// `Om_disp` draws the first two objects of rooms 40B and 216 again
    /// without their STP texels, and no other room's: 703's tunnel walls
    /// (objects 3 to 9) blend whole.
    #[test]
    fn two_objects_of_40b_and_216_keep_their_plain_texels_opaque() {
        use crate::model::PacketMix;
        for (stage, room, slot, mix) in [
            (4, 0x0B, 0, PacketMix::KnockOut),
            (4, 0x0B, 1, PacketMix::KnockOut),
            (4, 0x0B, 2, PacketMix::Weighted),
            (2, 0x16, 1, PacketMix::KnockOut),
            (2, 0x0B, 0, PacketMix::Weighted),
            // Extreme Battle's copies.
            (13, 0x0B, 1, PacketMix::KnockOut),
            (11, 0x16, 0, PacketMix::KnockOut),
            (7, 0x03, 0, PacketMix::Weighted),
            (7, 0x03, 3, PacketMix::Weighted),
        ] {
            let mut game = GameState::default();
            game.id.stage = stage;
            game.id.room = room;
            game.objects = crate::objects::ObjectTable::new(5);
            let call = [slot, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0];
            exec(&mut game, "obj_model_set", &call);
            let slot = slot as u8;
            assert_eq!(
                game.re2.pending_cuts,
                vec![CutEdit::BlendObject { slot, mix }],
                "{stage:X}{room:02X} {slot}"
            );
        }
        // Water has no second draw, and an object without attribute 2 no blend.
        for (id, attr, mix) in [(1, 2, Some(PacketMix::SourceColour)), (0, 0, None)] {
            let mut game = GameState::default();
            (game.id.stage, game.id.room) = (4, 0x0B);
            game.objects = crate::objects::ObjectTable::new(5);
            let call = [0, id, 0, 0, 0, 0, 0, 0, attr, 0, 0, 0, 0, 0, 0];
            exec(&mut game, "obj_model_set", &call);
            let edits: Vec<_> = (mix.into_iter())
                .map(|mix| CutEdit::BlendObject { slot: 0, mix })
                .collect();
            assert_eq!(game.re2.pending_cuts, edits, "{id} {attr}");
        }
    }

    #[test]
    fn a_script_moves_its_object_through_the_work() {
        let mut game = GameState::default();
        game.objects = crate::objects::ObjectTable::new(5);
        let call = [4, 0, 0, 0, 0, 0, 0, 0, 0, 10, 20, 30, 0, 0, 0];
        exec(&mut game, "obj_model_set", &call);
        exec(&mut game, "work_set", &[WK_OBJECT, 4]);
        exec(&mut game, "pos_set", &[0, 5, 6, 7]);
        let object = game.objects.record_mut(4).unwrap();
        assert_eq!(object.pos, [5, 6, 7]);
        assert_eq!(object_member(object, 0x0C), Some(6));
        set_object_member(object, 0x0F, 99);
        assert_eq!(object.rotation[1], 99);
    }

    /// On the tick of a zone's switch `Cut_check` has moved the live cut
    /// before the scripts run, and `scd_var_cut` still has the cut on screen:
    /// variable 26 reads it, and `cut_chg` keeps it for `cut_old`.
    #[test]
    fn the_scripts_read_scd_var_cut_not_the_live_cut() {
        let mut game = GameState::default();
        game.re2.shown_cut = 2;
        game.camera.current_cut = 5;
        assert_eq!(GameHost { game: &mut game }.var(VAR_CUT), 2);
        game.re2.var_cut = Some(1);
        assert_eq!(GameHost { game: &mut game }.var(VAR_CUT), 1);
        exec(&mut game, "cut_chg", &[7]);
        assert_eq!(game.re2.cut_old, 1);
        assert_eq!(GameHost { game: &mut game }.var(VAR_CUT), 7);
        exec(&mut game, "cut_old", &[]);
        assert_eq!(game.camera.current_cut, 1);
        // `cut_old` keeps the cut it replaces as well, so a second goes back.
        assert_eq!(game.re2.cut_old, 7);
        exec(&mut game, "cut_old", &[]);
        assert_eq!(game.camera.current_cut, 7);
        // It loads, even after a `cut_chg` with bit 7 in the same pass.
        exec(&mut game, "cut_chg", &[0x85]);
        exec(&mut game, "cut_old", &[]);
        assert_eq!(game.camera.current_cut, 7);
        assert!(game.re2.bg_load && !game.re2.cut_no_load);
    }

    #[test]
    fn the_light_ops_name_the_camera_in_use_or_their_own() {
        let mut game = GameState::default();
        // `scd_var_cut`, not the live cut a zone just switched to.
        game.re2.var_cut = Some(3);
        game.camera.current_cut = 4;
        exec(&mut game, "light_pos_set", &[0, 1, 0x0C, -900]);
        exec(&mut game, "light_kido_set", &[2, 20000]);
        exec(&mut game, "light_color_set", &[0, 10, 20, 30, 0]);
        exec(&mut game, "light_pos_set2", &[5, 1, 0x0D, 7]);
        exec(&mut game, "light_kido_set2", &[0, 5, 2, 3000]);
        exec(&mut game, "light_color_set2", &[5, 0, 1, 2, 3]);
        let light = |cut, index, change| CutEdit::Light { cut, index, change };
        assert_eq!(
            game.re2.pending_cuts,
            vec![
                light(
                    3,
                    1,
                    LightChange::Pos {
                        axis: 1,
                        value: -900
                    }
                ),
                light(3, 2, LightChange::Radius(20000)),
                light(3, 0, LightChange::Color([10, 20, 30])),
                light(5, 1, LightChange::Pos { axis: 2, value: 7 }),
                light(5, 2, LightChange::Radius(3000)),
                light(5, 0, LightChange::Color([1, 2, 3])),
            ]
        );
    }

    #[test]
    fn kage_set_makes_a_body_s_pool() {
        let mut game = GameState::default();
        spawn_character(&mut game, 31, 255);
        exec(
            &mut game,
            "kage_set",
            &[3, 0, 16, 191, 191, 2000, 1500, 7, 9],
        );
        let character = game.re2.characters.0[0].as_deref().unwrap();
        assert_eq!(
            character.kage,
            Some(Kage {
                color: crate::zombie2::POOL_COLOR,
                half: (2000, 1500),
                off: (7, 9),
            })
        );
    }

    /// `Sce_Kage_set` writes over what the body's init gave its shadow: an
    /// ivy's sizes, colour and offset give way to the script's, and the part
    /// it lies under (`pPos`) stays.
    #[test]
    fn kage_set_writes_over_a_body_s_own_shadow() {
        let mut game = GameState::default();
        spawn_character(&mut game, 0x31, 255);
        let character = game.re2.characters.0[0].as_deref_mut().unwrap();
        let zombie = character.zombie.get_or_insert_default();
        zombie.shadow_half = Some(0x898);
        zombie.shadow_half_z = Some(0x3E8);
        zombie.shadow_color = Some(0x3F3F6F);
        zombie.shadow_place = Some((Some(10), -400, 0));
        exec(
            &mut game,
            "kage_set",
            &[3, 0, 16, 191, 191, 2000, 1500, 7, 9],
        );
        let character = game.re2.characters.0[0].as_deref().unwrap();
        let zombie = character.zombie.as_ref().unwrap();
        assert_eq!(
            (zombie.shadow_half, zombie.shadow_half_z),
            (Some(2000), Some(1500))
        );
        assert_eq!(zombie.shadow_color, None);
        assert_eq!(zombie.shadow_place, Some((Some(10), 7, 9)));
        assert_eq!(character.kage.map(|kage| kage.half), Some((2000, 1500)));
    }

    /// It writes the size a pool has grown to as well, and the pool goes on
    /// from there (`FUN_004880c0` adds to the size itself): a dead body's, and
    /// a dead licker's own.
    #[test]
    fn kage_set_writes_over_what_a_pool_has_grown_to() {
        let sized = |routine: u8, licker: i32| {
            let mut game = GameState::default();
            spawn_character(&mut game, 0x31, 255);
            let character = game.re2.characters.0[0].as_deref_mut().unwrap();
            character.work.routine[0] = routine;
            let zombie = character.zombie.get_or_insert_default();
            zombie.pool = 80;
            if licker != 0 {
                let mut own = crate::zombie2::licker::Licker::default();
                own.shadow_grown = licker;
                zombie.licker = Some(Box::new(own));
            }
            let kage = [3, 0, 16, 191, 191, 2000, 1500, 7, 9];
            exec(&mut game, "kage_set", &kage);
            let character = game.re2.characters.0[0].as_deref().unwrap();
            let zombie = character.zombie.as_ref().unwrap();
            (zombie.shadow_half.unwrap(), zombie.shadow_half_z.unwrap())
        };
        assert_eq!(sized(7, 0), (2000 - 80, 1500 - 80));
        assert_eq!(sized(1, 0), (2000, 1500), "no pool yet");
        assert_eq!(sized(3, 12), (2000 - 12, 1500 - 12));
    }

    /// `Sce_Kage_set` leaves `KAGE_WORK.Be_flg`: a shadow its body switched
    /// off (a crow's in its death, an embryo's) isn't brought back.
    #[test]
    fn kage_set_leaves_a_shadow_that_is_off() {
        let mut game = GameState::default();
        spawn_character(&mut game, 0x31, 255);
        let character = game.re2.characters.0[0].as_deref_mut().unwrap();
        character.zombie.get_or_insert_default().shadow_off = true;
        exec(
            &mut game,
            "kage_set",
            &[3, 0, 16, 191, 191, 2000, 1500, 0, 0],
        );
        let character = game.re2.characters.0[0].as_deref().unwrap();
        let zombie = character.zombie.as_ref().unwrap();
        assert!(zombie.shadow_off);
        assert_eq!(
            (zombie.shadow_half, zombie.shadow_half_z),
            (Some(2000), Some(1500))
        );
    }

    /// Sizes of 0 aren't off: a later `kage_set` is seen.
    #[test]
    fn kage_set_sizes_a_shadow_that_had_no_size() {
        let mut game = GameState::default();
        spawn_character(&mut game, 0x31, 255);
        game.re2.characters.0[0]
            .as_deref_mut()
            .unwrap()
            .zombie
            .get_or_insert_default();
        for (half_x, half_z) in [(0i32, 0i32), (900, 700)] {
            exec(
                &mut game,
                "kage_set",
                &[3, 0, 0, 0, 0, half_x.into(), half_z.into(), 0, 0],
            );
            let character = game.re2.characters.0[0].as_deref().unwrap();
            let zombie = character.zombie.as_ref().unwrap();
            assert_eq!(
                (zombie.shadow_half, zombie.shadow_half_z),
                (Some(half_x), Some(half_z))
            );
            assert!(!zombie.shadow_off);
        }
    }

    #[test]
    fn a_script_s_character_takes_its_slot_and_its_commands() {
        let mut game = GameState::default();
        spawn_character(&mut game, 72, 255);
        let character = game.re2.characters.0[0].as_deref().unwrap();
        assert_eq!(character.id, 72);
        assert_eq!(character.be_flg, 1);
        assert_eq!(character.body.pos, [-100, 0, -200]);
        assert_eq!(character.body.angle, 3950);
        assert_eq!(character.body.radius, 450);
        assert_eq!(character.start, (266, 4));
        assert!(matches!(game.re2.work[0], Work::Character(0)));

        exec(&mut game, "plc_dest", &[0, 4, 33, -15372, -14079]);
        exec(&mut game, "pos_set", &[0, 5, 6, 7]);
        exec(&mut game, "member_set", &[0, 5]);
        let character = game.re2.characters.0[0].as_deref().unwrap();
        assert_eq!(character.work.routine[..2], [4, 4]);
        assert_eq!(character.work.sce_flg_no, 33);
        assert_eq!(character.work.dest, [-15372, -14079]);
        // `Plc_dest` writes the point to `Sce_free2` and `Sce_free3` too,
        // which members 25 and 26 read.
        assert_eq!(character_member(character, 25), Some(-15372));
        assert_eq!(character_member(character, 26), Some(-14079));
        // `Plc_dest` takes the walk's turn from the character's table.
        assert_eq!(character.work.sce_free[0], 48);
        assert_eq!(character.body.pos, [5, 6, 7]);
        assert_eq!(character.be_flg, 5);
        assert!(!game.re2.flag(ROOM_BANK, 33));
    }

    #[test]
    fn the_scripts_random_steps_as_sce_rnd_set_does() {
        let mut state = Re2State::default();
        state.sce_rnd_set();
        let base = 0x1382_01C3u32;
        let expected = ((((base >> 15) + base) ^ (base * 2)) & 0xFFFF) ^ (base * 2);
        assert_eq!(state.random, expected);
        assert_eq!(state.vars[29], expected as u16);
    }

    #[test]
    fn extreme_battles_sce_rnd_set_draws_rnd_and_keeps_the_base() {
        let mut state = Re2State::default();
        state.set_flag(0, FG_SYSTEM_EXTREME, 1);
        state.rnd = crate::zombie2::Rnd(0x6CA4);
        state.sce_rnd_set();
        // `special_ex_leon`'s `Game_loop` first tick: 27812 to 55677.
        assert_eq!(state.rnd.0, 55677);
        assert_eq!(state.vars[29], 125);
        assert_eq!(state.random, 0x1382_01C3);
    }

    #[test]
    fn get_matrix_reads_its_word() {
        let of = |word: u16| {
            let [matrix, id] = word.to_le_bytes();
            EsprMatrix::of(matrix as i8, id)
        };
        assert_eq!(of(0), None);
        assert_eq!(of(0x300), None);
        let enemy = EsprMatrix {
            slot: Some(1),
            part: Some(11),
            object: None,
        };
        assert_eq!(of(459), Some(enemy));
        let splayer = EsprMatrix {
            slot: Some(SPLAYER_SLOT),
            part: Some(11),
            object: None,
        };
        assert_eq!(of(171), Some(splayer));
        let root = EsprMatrix {
            slot: Some(0),
            part: None,
            object: None,
        };
        assert_eq!(of(3), Some(root));
        let object = EsprMatrix {
            slot: None,
            part: None,
            object: Some(2),
        };
        assert_eq!(of(0x204), Some(object));
    }

    /// Room 112's shelf glows (`sce_espr3d_on` on `Get_matrix`'s case 4):
    /// `Esp_call` copies the object's `Work_m` as the opcode runs, so an
    /// `sce_espr_kill` later in the same pass finds the slot. A shelf hung
    /// on a turned object (`Super_set`) has its parent's turn in it.
    #[test]
    fn an_effect_on_an_objects_matrix_starts_on_its_work_m_at_once() {
        use crate::objects::SuperParent;
        let mut game = GameState::default();
        game.re2.effects.test_enter_room_with(7, 0);
        game.objects.records = vec![crate::objects::ObjectRecord::default(); 2];
        game.objects.records[0].rotation = [0, 0x400, 0];
        game.objects.records[0].pos = [1000, 0, 2000];
        game.objects.records[1].set_super_parent(SuperParent::Object(0));
        game.objects.records[1].pos = [100, 0, 0];
        for index in 0..2 {
            game.compose_object_world(index, ([0; 3], 0));
        }
        let glow = |game: &mut GameState| {
            exec(
                game,
                "sce_espr3d_on",
                &[0, 7, 0x104, 0x800, 0, 0, 50, 0, 0, 0, 0],
            );
        };
        glow(&mut game);
        assert!(game.re2.pending_esprs.is_empty());
        // `RotMatrix`'s quarter turn, `CompM`'d: the original's exact place.
        let expected = [1050i16, 0, 1900];
        game.re2.effects.tick(&mut Default::default(), None);
        let trace = game.re2.effects.trace_field();
        let [x, y, z] = expected;
        assert!(
            trace.ends_with(&format!(",{x},{y},{z}")),
            "{trace} at {expected:?}"
        );
        exec(&mut game, "sce_espr_kill", &[7, 0, 4, 0]);
        assert_ne!(
            game.re2.effects.trace_field(),
            "0/-",
            "object 0's is another"
        );
        exec(&mut game, "sce_espr_kill", &[7, 0, 4, 1]);
        assert_eq!(game.re2.effects.trace_field(), "0/-");
        glow(&mut game);
        exec(&mut game, "sce_espr_kill", &[7, 0, 4, 1]);
        assert_eq!(
            game.re2.effects.trace_field(),
            "0/-",
            "killed in the same pass"
        );
        // Room 112's middle shelf, on the world: `RotMatrix`'s whole 4096s.
        game.objects.records[0].rotation = [0, 0xc00, 0];
        game.objects.records[0].pos = [-21500, 0, -22800];
        game.compose_object_world(0, ([0; 3], 0));
        let shelf_glow = [0, 7, 0x004, 0x800, -450, -2250, -80, 0, 0, 0, 0];
        exec(&mut game, "sce_espr3d_on", &shelf_glow);
        game.re2.effects.tick(&mut Default::default(), None);
        let trace = game.re2.effects.trace_field();
        assert!(trace.ends_with(",-21420,-2250,-23250"), "{trace}");
        // `Sce_82(4, 0)`: every effect on object 0's `Work_m`, any kind.
        exec(&mut game, "sce_82", &[4, 1]);
        assert_ne!(
            game.re2.effects.trace_field(),
            "0/-",
            "object 1's is another"
        );
        exec(&mut game, "sce_82", &[4, 0]);
        assert_eq!(game.re2.effects.trace_field(), "0/-");
    }

    /// `Get_matrix(1)` is the player's `M`, whose translation is `Pos`: an
    /// effect on it starts where the pass had put the player at the opcode,
    /// not where a later `pos_set` in the same pass leaves him.
    #[test]
    fn an_effect_on_the_players_root_starts_where_the_opcode_saw_him() {
        let mut game = GameState::default();
        game.re2.effects.test_enter_room_with(7, 0);
        game.entities[0].pos = [100, 0, 200];
        game.entities[0].angle = 0;
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        exec(&mut game, "pos_set", &[0, 3000, -50, 4000]);
        exec(&mut game, "sce_espr_on", &[0, 7, 0x01, 0x800, 0, 0, 10, 0]);
        exec(&mut game, "pos_set", &[0, -9000, 0, -9000]);
        let moved = std::mem::take(&mut game.re2.pending_player);
        game.entities[0].pos = moved.pos.unwrap();
        crate::character2::run_esprs(
            &mut game,
            &crate::state::RoomState::default(),
            &crate::pack::Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap())
                .unwrap(),
            &mut crate::enemy::EntityModelCache::default(),
            &[],
        );
        game.re2.effects.tick(&mut Default::default(), None);
        let trace = game.re2.effects.trace_field();
        assert!(trace.ends_with(",3000,-50,4010"), "{trace}");
    }

    /// A call on a character's matrix waits for its pose, but `sce_espr_kill2`
    /// and `sce_82` later in the same pass take it as the original's would
    /// the slot it had made.
    #[test]
    fn a_kill_takes_the_calls_on_a_character_this_pass_asked_for() {
        let mut game = GameState::default();
        // `sce_espr_on2`: group 3, on the player's part 11.
        let on_hand = [3, 7, 0x8B, 0x800, 0, 0, 0, 0];
        exec(&mut game, "sce_espr_on2", &on_hand);
        exec(&mut game, "sce_espr_kill2", &[2]);
        assert_eq!(game.re2.pending_esprs_left(), 1, "another group");
        exec(&mut game, "sce_espr_kill2", &[3]);
        assert_eq!(game.re2.pending_esprs_left(), 0);
        exec(&mut game, "sce_espr_on2", &on_hand);
        exec(&mut game, "sce_82", &[0, 0]);
        assert_eq!(game.re2.pending_esprs_left(), 1, "the world's is another");
        exec(&mut game, "sce_82", &[0x8B, 0]);
        assert_eq!(game.re2.pending_esprs_left(), 0);
    }

    /// Room 604's scene bleeds Mr. X three times (`sce_espr_on` on his
    /// part) and then flashes the room (`sce_espr3d_on` on the world) in
    /// one pass: the pool gives its slots out from the top in the calls'
    /// order, so the flash, which could start as its opcode runs, waits
    /// behind the blood (`mrx_604_leon`, tick 1002). A kill later in the
    /// pass finds it there.
    #[test]
    fn a_world_effect_after_one_on_a_character_keeps_its_place_in_the_pool() {
        let run = |game: &mut GameState| {
            crate::character2::run_esprs(
                game,
                &crate::state::RoomState::default(),
                &crate::pack::Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap())
                    .unwrap(),
                &mut crate::enemy::EntityModelCache::default(),
                &[],
            );
        };
        let on_hand = [0, 7, 0x8B, 0x800, 0, 0, 0, 0];
        let on_world = [0, 7, 0, 0x800, 100, 0, 0, 0];
        let mut game = GameState::default();
        game.re2.effects.test_enter_room_with(7, 0);
        exec(&mut game, "sce_espr_on", &on_world);
        assert!(game.re2.pending_esprs.is_empty(), "nothing to wait behind");
        exec(&mut game, "sce_espr_on", &on_hand);
        exec(&mut game, "sce_espr_on", &on_world);
        assert_eq!(game.re2.pending_esprs.len(), 2);
        run(&mut game);
        let keys = game.re2.effects.test_matrix_keys();
        let hand = crate::esp2::MatrixKey::Work(crate::esp2::WorkMatrix {
            slot: None,
            part: Some(11),
        });
        let world = crate::esp2::MatrixKey::Identity;
        assert_eq!(keys, [world, hand, world], "in the calls' order");
        // A kill between two waiting calls takes the first, whose slot the
        // second then finds free; one after both leaves the second where
        // its call put it.
        for kill_first in [true, false] {
            let mut game = GameState::default();
            game.re2.effects.test_enter_room_with(7, 0);
            exec(&mut game, "sce_espr_on", &on_hand);
            if kill_first {
                exec(&mut game, "sce_espr_kill", &[7, 0, 0x8B, 0]);
            }
            exec(&mut game, "sce_espr_on", &on_world);
            if !kill_first {
                exec(&mut game, "sce_espr_kill", &[7, 0, 0x8B, 0]);
            }
            assert_eq!(game.re2.pending_esprs_left(), 1, "the hand's is killed");
            let top = game.re2.effects.test_free_top();
            run(&mut game);
            let slots = game.re2.effects.test_matrix_slots();
            let below = if kill_first { 0 } else { 1 };
            assert_eq!(slots, [(top - below, world)], "kill first: {kill_first}");
        }
    }

    /// Room 604's script moves Mr. X (`pos_set`) and bleeds his part 9 in
    /// one pass, and later Ada the same way: `Get_matrix` gives the part's
    /// `Workm`, which is still the last draw's, so the blood starts where
    /// the body stood (`mrx_604_leon`, ticks 1032 and 1349).
    #[test]
    fn an_effect_on_an_enemys_part_starts_where_the_part_was_last_drawn() {
        let drawn = vec![Some(crate::player2::Matrix {
            m: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [100, -1000, 200],
        })];
        // A zombie, and Ada as a scene's character.
        for id in [0x1F, 0x43] {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("1020").unwrap();
            let set = [
                0, 2, id, 70, 128, 0, 7, 0, 54, 20000, 20000, 20000, 4056, 0, 0,
            ];
            exec(&mut game, "sce_em_set", &set);
            game.re2.effects.test_enter_room_with(7, 0);
            let character = game.re2.characters.0[2].as_deref_mut().unwrap();
            assert_eq!(character.zombie.is_some(), id == 0x1F);
            match character.zombie.as_mut() {
                Some(zombie) => zombie.drawn = drawn.clone(),
                None => character.work.parts = drawn.clone(),
            }
            exec(&mut game, "work_set", &[WK_ENEMY, 2]);
            exec(&mut game, "pos_set", &[0, -9000, 0, -9000]);
            // Enemy 2's part 0, 50 along `z`.
            exec(&mut game, "sce_espr_on", &[0, 7, 0x2C0, 0x800, 0, 0, 50, 0]);
            assert_eq!(game.re2.pending_esprs.len(), 1);
            crate::character2::run_esprs(
                &mut game,
                &crate::state::RoomState::default(),
                &crate::pack::Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap())
                    .unwrap(),
                &mut crate::enemy::EntityModelCache::default(),
                &[],
            );
            game.re2.effects.tick(&mut Default::default(), None);
            let trace = game.re2.effects.trace_field();
            assert!(trace.ends_with(",100,-1000,250"), "{id:#x}: {trace}");
        }
    }

    /// Room 219's scene puts Ben where he dies (`pos_set`) and bleeds him on
    /// his `M` (`Get_matrix`'s case 3) in one pass, before his clip moves him
    /// (`g1_ben_219`, tick 555): `Esp_call` copies the `M` as the opcode runs.
    #[test]
    fn an_effect_on_an_enemys_matrix_starts_where_the_script_put_the_body() {
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        let set = [0, 2, 0x44, 0, 0, 0, 0, 0, 255, 20000, 0, 20000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &set);
        game.re2.effects.test_enter_room_with(7, 0);
        let character = game.re2.characters.0[2].as_deref_mut().unwrap();
        character.work.drawn_turn = Some(crate::player2::rot_matrix([0; 3]));
        exec(&mut game, "work_set", &[WK_ENEMY, 2]);
        exec(&mut game, "pos_set", &[0, -9000, 0, -8000]);
        // `M` keeps the turn of the last draw's `RotMatrix`.
        exec(&mut game, "dir_set", &[0, 0, 0x400, 0]);
        // Enemy 2's `M`, 500 along `x` and 1800 up.
        let blood = [0, 7, 0x203, 0x800, 500, -1800, 0, 0];
        exec(&mut game, "sce_espr_on", &blood);
        // The body's own move, which comes after the scripts.
        let character = game.re2.characters.0[2].as_deref_mut().unwrap();
        character.body.pos = [-9020, -20, -8000];
        crate::character2::run_esprs(
            &mut game,
            &crate::state::RoomState::default(),
            &crate::pack::Pack::from_bytes(crate::pack::PackWriter::new().to_bytes().unwrap())
                .unwrap(),
            &mut crate::enemy::EntityModelCache::default(),
            &[],
        );
        game.re2.effects.tick(&mut Default::default(), None);
        let trace = game.re2.effects.trace_field();
        assert!(trace.ends_with(",-8500,-1800,-8000"), "{trace}");
    }

    /// The draw's billboard limit counts the effects in the view of the cut
    /// on screen, not of the one the room has moved on to this tick, and a
    /// mirror's room asks for twice as many.
    #[test]
    fn the_draws_effect_limit_goes_by_the_cut_on_screen() {
        use crate::state::Zone;
        let zone = |cam_from, far| Zone {
            cam_to: 0,
            cam_from,
            corners: [[0, 0], [0, far], [far, far], [far, 0]],
        };
        let left = |shown: u8, view: Option<usize>, live: usize, mirror: bool| {
            let mut game = GameState::default();
            let room = crate::state::RoomState {
                zones: vec![zone(1, 10), zone(2, 100)],
                current_cut: live,
                ..Default::default()
            };
            let re2 = &mut game.re2;
            re2.shown_cut = shown;
            re2.view_cut = view;
            re2.set_flag(STATUS_BANK, MIRROR_STATUS, u8::from(mirror));
            re2.effects.test_crowd(20, 30, [50, 0, 50]);
            re2.draw_effects(&room);
            re2.effects.test_live_count()
        };
        assert_eq!(left(2, None, 1, false), 19, "the old cut's view");
        assert_eq!(left(1, None, 2, false), 30, "not yet the new cut's");
        assert_eq!(left(1, Some(2), 1, false), 19, "the cut left on screen");
        assert_eq!(left(2, None, 2, true), 18);
    }

    /// `Mirror_in_view` in that count: an effect the room's mirror shows from
    /// the camera of the script's cut takes its billboards twice. On the tick
    /// a zone switches the cut that is the old one still.
    #[test]
    fn the_draws_effect_limit_counts_what_the_mirror_shows() {
        use crate::state::{Cut, Zone};
        let left = |script_cut: u8, current_cut: usize, to: i16| {
            let mut game = GameState::default();
            let camera = |z| Cut {
                pos: [0, 0, z],
                ..Default::default()
            };
            let room = crate::state::RoomState {
                zones: vec![Zone {
                    cam_to: 0,
                    cam_from: 0,
                    corners: [[0, 0], [0, 100], [100, 100], [100, 0]],
                }],
                // The second camera is behind the mirror.
                cuts: vec![camera(0), camera(200)],
                current_cut,
                ..Default::default()
            };
            let re2 = &mut game.re2;
            re2.set_flag(STATUS_BANK, MIRROR_STATUS, 1);
            re2.mirror = Mirror {
                axis: 0,
                at: 100,
                from: -100,
                to,
            };
            re2.view_cut = Some(0);
            re2.var_cut = Some(script_cut);
            re2.effects.test_crowd(20, 30, [50, 0, 50]);
            re2.draw_effects(&room);
            re2.effects.test_live_count()
        };
        assert_eq!(left(0, 0, 100), 9, "each and its reflection");
        assert_eq!(left(0, 0, 20), 18, "past the mirror's end");
        assert_eq!(left(1, 1, 100), 18, "from the camera behind it");
        assert_eq!(left(0, 1, 100), 9, "not yet from the new cut's");
        assert_eq!(left(1, 0, 100), 18);
    }

    /// A block with `0x0800` on a body's `M` goes with the body, whose `Pos`
    /// is `M`'s place: Ben's blood on the way up (`g1_ben_219`, tick 557) is
    /// off where he is once his clip has moved him.
    #[test]
    fn an_effect_on_a_bodys_own_matrix_goes_with_the_body() {
        use crate::esp2::{Anchor, Body, OWN_M};
        let mut game = GameState::default();
        game.id = crate::state::RoomId::parse("1020").unwrap();
        let set = [0, 2, 0x44, 0, 0, 0, 0, 0, 255, 20000, 0, 20000, 0, 0, 0];
        exec(&mut game, "sce_em_set", &set);
        let state = &mut game.re2;
        state.effects.enter_room(crate::esp2::test_following_bank());
        let start = crate::character2::root_matrix([-9000, 0, -8000], 0);
        for (body, up) in [(Body::Enemy(2), 0), (Body::Player, -500)] {
            let on = Anchor { body, part: OWN_M };
            state
                .effects
                .call_on_part(7, 0, 0xe00, 0, on, start, [500, up, 0])
                .unwrap();
        }
        state.player.drawn_turn = Some(start.m);
        let mut life = 200;
        // The first tick keeps the call's matrix, as on a part.
        for (body, player) in [(-9000, -9000), (-9020, -9100), (-9040, -9200)] {
            let character = state.characters.0[2].as_deref_mut().unwrap();
            character.body.pos = [body, -20, -8000];
            state.tick_esp_move(None, Some(([player, 0, -8000], 0, &mut life)));
        }
        let trace = state.effects.trace_field();
        assert!(trace.contains(",-8540,-20,-8000"), "{trace}");
        assert!(trace.contains(",-8700,-500,-8000"), "{trace}");
    }

    /// Room 202's scene with Marvin reads the player's `Type & 0xFF` to choose
    /// whether to put the gun away.
    #[test]
    fn the_players_type_holds_the_weapon_in_hand() {
        let mut game = GameState::default();
        game.equipped_weapon_id = 2;
        game.re2.player.kind = crate::player2::KIND_NOT_MOVED;
        let mut host = GameHost { game: &mut game };
        exec(host.game, "work_set", &[WK_PLAYER, 0]);
        assert_eq!(
            host.member(0, MEMBER_TYPE),
            Some(i32::from(crate::player2::KIND_NOT_MOVED) | 2)
        );
    }

    #[test]
    fn dir_ck_asks_whether_the_work_faces_the_point() {
        let mut game = GameState::default();
        spawn_character(&mut game, 72, 0);
        let op = crate::scd2::opcode::by_mnemonic("dir_ck").unwrap();
        let mut host = GameHost { game: &mut game };
        let angle = host.member(0, MEMBER_ANGLE).unwrap();
        let (x, z) = (
            host.member(0, MEMBER_POS_X as u8).unwrap(),
            host.member(0, MEMBER_POS_X as u8 + 2).unwrap(),
        );
        let ahead = (0..0x1000)
            .step_by(16)
            .map(|n| n as f64 * std::f64::consts::TAU / 4096.0)
            .map(|a| (x + (a.cos() * 3000.0) as i32, z + (a.sin() * 3000.0) as i32))
            .min_by_key(|(px, pz)| {
                let to = i32::from(crate::player2::direction_ck(x, z, *px, *pz));
                ((to - angle + 0x800) & 0xFFF).abs_diff(0x800)
            })
            .unwrap();
        let behind = (2 * x - ahead.0, 2 * z - ahead.1);
        let check = |host: &mut GameHost<'_>, point: (i32, i32)| {
            host.exec(0, op, &[0, i64::from(point.0), i64::from(point.1), 350])
        };
        assert!(check(&mut host, ahead) != Step::False);
        assert!(check(&mut host, behind) == Step::False);
    }

    /// `Sce_85` in room 109, where the player hears the licker's music once no
    /// wall (`0x8400`) is between them: body 2 is the enemies' slot 0. With
    /// the third operand the records' heights count too.
    #[test]
    fn sce_85_asks_whether_a_wall_stands_between_two_bodies() {
        let mut game = GameState::default();
        spawn_character(&mut game, 42, 0);
        let slot = game.re2.characters.0[0].as_deref_mut().unwrap();
        slot.body.pos = [4000, 0, 0];
        game.entities[0].pos = [0, 0, 0];
        let op = crate::scd2::opcode::by_mnemonic("sce_85").unwrap();
        let looks = |game: &mut GameState, height: i64, mask: i64| {
            GameHost { game }.exec(0, op, &[0, 2, height, mask]) != Step::False
        };
        let sees = |game: &mut GameState, mask: i64| looks(game, 0, mask);
        assert!(sees(&mut game, 0x8400));
        let mut wall = crate::state::ScaRect {
            x: 1500,
            z: -500,
            width: 500,
            depth: 1000,
            kind: 0x40,
            floor: 1,
            ..Default::default()
        };
        wall.set_id(0x8000);
        game.re2.sca = vec![wall];
        assert!(!sees(&mut game, 0x8400));
        assert!(sees(&mut game, 0x0400));
        // Both above the wall, which is 1,800 tall.
        game.entities[0].pos[1] = -9000;
        game.re2.characters.0[0].as_deref_mut().unwrap().body.pos[1] = -9000;
        assert!(!sees(&mut game, 0x8400));
        assert!(looks(&mut game, 1, 0x8400));
        game.entities[0].pos = [0, 0, 5000];
        game.re2.characters.0[0].as_deref_mut().unwrap().body.pos = [4000, 0, 5000];
        assert!(sees(&mut game, 0x8400));
        // No such body: it passes.
        game.entities[0].pos = [0, 0, 0];
        game.re2.characters.0[0].as_deref_mut().unwrap().body.pos = [4000, 0, 0];
        assert!(!sees(&mut game, 0x8400));
        game.re2.characters.0[0] = None;
        assert!(sees(&mut game, 0x8400));
    }

    /// `Spcl_ret` raises `fg_status`'s partner bit and `Splc_sce` lowers it,
    /// with no partner in the room too (Claire's room 608, `main_13`).
    #[test]
    fn splc_ret_and_splc_sce_write_the_partner_bit_with_no_partner() {
        let mut game = GameState::default();
        exec(&mut game, "work_set", &[3, 255]);
        exec(&mut game, "splc_ret", &[]);
        assert!(game.re2.partner_bit());
        exec(&mut game, "splc_sce", &[]);
        assert!(!game.re2.partner_bit());
    }

    /// `Sce_em_set2` in Extreme Battle's F14 (`init_00`'s zombie in slot 0,
    /// flag 64): on the first visit a draw of `Rnd` against the chance
    /// puts the flag in bank 39 (placed) or in `fg_enemy_1` (left out);
    /// once the room is visited there is no draw.
    #[test]
    fn sce_em_set2_draws_its_chance_on_a_rooms_first_visit() {
        let em = |chance: i64| -> Vec<i64> {
            vec![
                0, 0, 0x1F, 6, 0, 0, 4, 1, 64, -25900, 0, -1199, 571, 0, 0, chance, 0,
            ]
        };
        let fresh = || {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("f140").unwrap();
            game.re2.rnd = crate::zombie2::Rnd(57857);
            game
        };
        let mut next = crate::zombie2::Rnd(57857);
        let draw = u32::from(next.draw());
        // `special_ex_leon_door`'s first draw on F14: (r * 100) >> 8.
        let roll = (draw * 100) >> 8;
        for (chance, placed) in [
            (0, false),
            (100, true),
            (roll as i64, false),
            (roll as i64 + 1, true),
        ] {
            let mut game = fresh();
            exec(&mut game, "sce_em_set2", &em(chance));
            assert_eq!(game.re2.rnd, next, "one draw at {chance}");
            assert_eq!(game.re2.flag(39, 64), placed, "chance {chance}");
            assert_eq!(game.re2.flag(7, 64), !placed, "chance {chance}");
            assert_eq!(game.re2.enemies, u8::from(placed), "chance {chance}");
        }
        // A visited room draws nothing and keeps the flags it has.
        let mut game = fresh();
        let stage = game.id.re2_stage() - 1;
        game.re2.set_flag(
            crate::game::status2::map::VISITED_BANK,
            crate::game::status2::map::visited_index(stage, 0x14),
            1,
        );
        exec(&mut game, "sce_em_set2", &em(100));
        assert_eq!(game.re2.rnd, crate::zombie2::Rnd(57857));
        assert!(!game.re2.flag(39, 64) && !game.re2.flag(7, 64));
        assert_eq!(game.re2.enemies, 1);
    }

    /// `Sce_8d` in Extreme Battle's F0A (`init_00`'s handgun rounds in
    /// area 8, flag 5 of `fg_item_2`): on the first visit a draw of `Rnd`
    /// against the chance leaves the item (the flag in bank 37) or takes it
    /// away (the flag in `fg_item_2`, as a pick-up's), and once the room is
    /// visited there is no draw. The area is an item's, its kind and `Sat`
    /// from the record's packed word.
    #[test]
    fn sce_8d_draws_its_items_chance_on_a_rooms_first_visit() {
        let item = |chance: i64| -> Vec<i64> {
            vec![
                8, 12546, 0, -13590, -17909, 1500, 1300, 20, 15, 5, 0, 0, chance, 0,
            ]
        };
        let fresh = || {
            let mut game = GameState::default();
            game.id = crate::state::RoomId::parse("f0a0").unwrap();
            game.re2.rnd = crate::zombie2::Rnd(6114);
            game
        };
        let mut next = crate::zombie2::Rnd(6114);
        let roll = (u32::from(next.draw()) * 100) >> 8;
        for (chance, placed) in [
            (0, false),
            (100, true),
            (i64::from(roll), false),
            (i64::from(roll) + 1, true),
        ] {
            let mut game = fresh();
            exec(&mut game, "sce_8d", &item(chance));
            assert_eq!(game.re2.rnd, next, "one draw at {chance}");
            assert_eq!(game.re2.flag(37, 5), placed, "chance {chance}");
            assert_eq!(game.re2.flag(ITEM_BANK_2, 5), !placed, "chance {chance}");
            let area = game.room_actions[8].expect("the area is set either way");
            let kind = if placed { SCE_ITEM } else { SCE_AUTO };
            let wanted = area_action(
                8,
                kind,
                0x31,
                [-13590, -17909, 1500, 1300],
                [20, 15, 5, 0, 0, 0, 0, 0],
            );
            assert_eq!(area, wanted, "chance {chance}");
        }
        // A visited room draws nothing and keeps the flags it has.
        let mut game = fresh();
        let stage = game.id.re2_stage() - 1;
        game.re2.set_flag(
            crate::game::status2::map::VISITED_BANK,
            crate::game::status2::map::visited_index(stage, 0x0A),
            1,
        );
        exec(&mut game, "sce_8d", &item(0));
        assert_eq!(game.re2.rnd, crate::zombie2::Rnd(6114));
        assert!(!game.re2.flag(37, 5) && !game.re2.flag(ITEM_BANK_2, 5));
        // Below `scd_var_stage` 4 the banks are `fg_item` and bank 36.
        let mut game = fresh();
        game.id = crate::state::RoomId::parse("c0d0").unwrap();
        exec(&mut game, "sce_8d", &item(100));
        assert!(game.re2.flag(36, 5) && !game.re2.flag(ITEM_BANK, 5));
    }

    #[test]
    fn a_voice_line_holds_wsleep_until_its_bit_clears() {
        let mut game = GameState::default();
        game.id.stage = 1;
        game.re2.set_flag(STATUS_BANK, STATUS_PLAYER, 1);
        exec(&mut game, "xa_on", &[0, 41]);
        assert_eq!(game.re2.voice.request.as_deref(), Some("voice/1/01_29.wav"));
        assert!(GameHost { game: &mut game }.waiting());
        game.re2.set_flag(STATUS_BANK, STATUS_VOICE, 0);
        assert!(!GameHost { game: &mut game }.waiting());
        exec(&mut game, "xa_on", &[1, 6]);
        assert_eq!(game.re2.voice.request.as_deref(), Some("voice/1/00_06.wav"));
        // Extreme Battle's F12 (letter stage `F`) is `scd_var_stage` 5.
        game.id.stage = 15;
        exec(&mut game, "xa_on", &[0, 100]);
        assert_eq!(game.re2.voice.request.as_deref(), Some("voice/1/06_64.wav"));
    }

    /// `se_vol` (`Se_vol`, `0x4E84E0`) is a toggle on `Sfx_vol`: the first
    /// call makes it its operand's percent of itself, and the next puts it
    /// back whatever its operand, as room 604's `se_vol(0); se_vol(0);`
    /// relies on to restore and then silence.
    #[test]
    fn se_vol_lowers_the_effects_volume_until_its_next_call() {
        let mut game = GameState::default();
        assert_eq!(game.re2.sfx_vol(), 100, "`Init_system`'s");
        exec(&mut game, "se_vol", &[20]);
        assert_eq!(game.re2.sfx_vol(), 20);
        assert_eq!(game.re2.se_vol_level(0x7f), 25, "`SsSetVol`'s 20% of 127");
        // Room 604's pair: back to the run's, then to nothing.
        exec(&mut game, "se_vol", &[0]);
        assert_eq!(game.re2.sfx_vol(), 100, "the second call restores");
        assert_eq!(game.re2.se_vol_level(0x7f), 0x7f);
        exec(&mut game, "se_vol", &[0]);
        assert_eq!(game.re2.sfx_vol(), 0);
        exec(&mut game, "se_vol", &[100]);
        assert_eq!(game.re2.sfx_vol(), 100, "restored, not set to 100%");
        // It is a percent of the run's own volume, which stays the run's.
        game.re2.volumes = Some([90, 50]);
        exec(&mut game, "se_vol", &[40]);
        assert_eq!(game.re2.sfx_vol(), 20);
        assert_eq!(game.re2.volumes, Some([90, 50]));
        assert_eq!(game.re2.se_vol_level(100), 20, "40% of the run's 50%");
        // The player's setting moves under it.
        game.re2.volumes = Some([90, 10]);
        assert_eq!(game.re2.sfx_vol(), 4);
        assert_eq!(game.re2.se_vol_level(100), 4);
        game.re2.volumes = Some([90, 50]);
        exec(&mut game, "se_vol", &[40]);
        assert_eq!(game.re2.sfx_vol(), 50);
        // A `se_on` before one keeps the volume it found.
        exec(&mut game, "se_on", &[2, 1, 0, 0, 0, 0]);
        // A level past 0x7F is scaled first, as `SsSetVol` does.
        exec(&mut game, "se_vol", &[20]);
        assert_eq!(game.re2.sounds[0].effects, Some(50));
        assert_eq!(game.re2.se_vol_level(0xFFDB), 0x7f);
        // A room's load loses the kept volume and not the lowered one: the
        // next call lowers again, and the one after puts that back.
        game.re2.volumes = None;
        game.re2.se_vol.enter_room(false);
        assert_eq!(game.re2.sfx_vol(), 20);
        exec(&mut game, "se_vol", &[0]);
        assert_eq!(game.re2.sfx_vol(), 0);
        exec(&mut game, "se_vol", &[0]);
        assert_eq!(game.re2.sfx_vol(), 20);
    }

    #[test]
    fn xa_vol_keeps_a_level_below_0x80_for_the_next_line() {
        let mut game = GameState::default();
        assert_eq!(game.re2.xa_volume, XA_VOLUME);
        exec(&mut game, "xa_vol", &[100]);
        assert_eq!(game.re2.xa_volume, 100);
        exec(&mut game, "xa_vol", &[0x80]);
        assert_eq!(game.re2.xa_volume, 100);
        game.re2.reset_xa_volume();
        assert_eq!(game.re2.xa_volume, 120);
        // `Snd_xa_vol`'s curve: two lines meeting at 0x20, clamped to full.
        assert_eq!(xa_millibels(120), -126);
        assert_eq!(xa_millibels(100), -486);
        assert_eq!(xa_millibels(127), 0);
        assert_eq!(xa_millibels(0x20), -1710);
        assert_eq!(xa_millibels(0x1F), -1971);
        assert_eq!(xa_millibels(0), -10_000);
    }

    #[test]
    fn a_script_changes_the_players_weapon() {
        let mut game = GameState::default();
        exec(&mut game, "weapon_chg", &[7]);
        assert_eq!(game.equipped_weapon_id, 7);
        exec(&mut game, "weapon_chg", &[0]);
        assert_eq!(game.equipped_weapon_id, 0);
    }

    /// `Weapon_chg` calls `Pl_weapon_ch` for the weapon already held too: a
    /// launcher's barrel that hung open is closed.
    #[test]
    fn a_script_sets_the_held_weapon_up_again() {
        let mut game = GameState::default();
        exec(&mut game, "weapon_chg", &[9]);
        game.re2.player.barrel = crate::barrel2::Barrel::of(0, 9);
        game.re2.player.barrel.as_mut().unwrap().open();
        exec(&mut game, "weapon_chg", &[9]);
        assert_eq!(game.re2.player.barrel, None);
    }

    #[test]
    fn the_second_player_has_its_own_slot_and_stop_bit() {
        let mut game = GameState::default();
        exec(
            &mut game,
            "sce_em_set",
            &[
                0, 255, 69, 0, 72, 0, 0, 0, 255, -26700, 0, -22840, 2800, 0, 0,
            ],
        );
        let character = game.re2.characters.0[SPLAYER_SLOT].as_deref().unwrap();
        assert_eq!(character.id, 69);
        assert_eq!(character.kind, 0x4800);
        assert_eq!(character.body.radius, 250);
        exec(&mut game, "work_set", &[WK_SPLAYER, 0]);
        assert!(matches!(
            game.re2.work[0],
            Work::Character(slot) if usize::from(slot) == SPLAYER_SLOT
        ));

        game.re2.set_flag(STOP_BANK, 1, 1);
        assert!(game.re2.character_stopped(SPLAYER_SLOT));
        assert!(!game.re2.character_stopped(0));
        game.re2.set_flag(STOP_BANK, 1, 0);
        game.re2.set_flag(STOP_BANK, 2, 1);
        assert!(!game.re2.character_stopped(SPLAYER_SLOT));
        assert!(game.re2.character_stopped(0));
    }

    /// `FUN_004d8260`'s second body is `splayer_work` while a partner
    /// follows: an effect's hit takes her life, which comes off
    /// `saved_splayer_health` too, and sets `Routine_0` 2, or 3 below 0. Held
    /// by `Type`'s `0x8000`, or with no partner following, she isn't one.
    #[test]
    fn an_effect_hits_the_partner_while_she_follows() {
        let mut game = GameState::default();
        exec(
            &mut game,
            "sce_em_set",
            &[0, 255, 69, 0, 4, 0, 32, 0, 255, -22539, 0, -989, 800, 0, 0],
        );
        fn partner(game: &mut GameState) -> &mut Character {
            game.re2.characters.0[SPLAYER_SLOT].as_deref_mut().unwrap()
        }
        // A blob of vomit falling beside her, for `Esp_move`'s pass.
        fn vomit(game: &mut GameState) {
            crate::esp2::tests::falling_vomit(&mut game.re2.effects, [-22539, -500, -989]);
            game.re2.tick_effects(None, None);
        }
        let left = |game: &mut GameState| {
            let life = partner(game).partner.as_deref().unwrap().life;
            (life, game.re2.partner_life, partner(game).work.routine)
        };
        partner(&mut game).partner.as_deref_mut().unwrap().life = 150;
        game.re2.partner_life = 150;
        assert_eq!(game.re2.partner_target(), None, "no partner follows");
        vomit(&mut game);
        assert_eq!(left(&mut game), (150, 150, [0; 4]));
        game.re2.set_partner_bit(true);
        let target = game.re2.partner_target().unwrap();
        assert_eq!((target.pos, target.life), ([-22539, 0, -989], 150));
        let height = crate::player2::character_height(69);
        assert_eq!((target.ofs_y, target.at_h), (-(height as i16), height));
        vomit(&mut game);
        assert_eq!(left(&mut game), (145, 145, [2, 0, 0, 0]));
        // Held, she isn't tested.
        partner(&mut game).work.routine = [0; 4];
        partner(&mut game).work.kind = crate::player2::KIND_NOT_MOVED;
        assert_eq!(game.re2.partner_target(), None, "held");
        vomit(&mut game);
        assert_eq!(left(&mut game), (145, 145, [0; 4]));
        // Her last life: `Routine_0` 3.
        partner(&mut game).work.kind = 0;
        partner(&mut game).partner.as_deref_mut().unwrap().life = 3;
        vomit(&mut game);
        assert_eq!(left(&mut game), (-2, 140, [3, 0, 0, 0]));
        assert!(!game.re2.partner_poisoned, "vomit doesn't poison");
        let poisoned = crate::esp2::Target {
            life: 100,
            routine: Some(2),
            poisoned: true,
            ..Default::default()
        };
        game.re2.take_partner_target(poisoned);
        assert!(game.re2.partner_poisoned);
    }

    /// `FUN_004d8260` tests the player only in play (`Be_flg`'s bit 0) and
    /// not held (`Type`'s `0xC000`).
    #[test]
    fn an_effect_doesnt_hit_a_player_out_of_play_or_held() {
        let hurt = |be_flg: u32, kind: u16| {
            let mut game = GameState::default();
            game.re2.player.be_flg = be_flg;
            game.re2.player.kind = kind;
            crate::esp2::tests::falling_vomit(&mut game.re2.effects, [0, -500, 0]);
            let mut life = 200;
            game.re2.tick_effects(None, Some(([0, 0, 0], 0, &mut life)));
            (life, game.re2.player.routine)
        };
        let idle = GameState::default().re2.player.routine;
        assert_eq!(hurt(1, 0), (193, [2, 0, 0, 0]));
        assert_eq!(hurt(0, 0), (200, idle));
        assert_eq!(hurt(1, 0x8000), (200, idle));
        assert_eq!(hurt(1, 0x4000), (200, idle));
    }

    /// Room 501's `main_04` holds the partner while the cable car arrives
    /// (`member_copy(16, 7); calc(0, 0, 16, -32768); member_set2(7, 16)`) and
    /// lets her go the same way: her `Type` is one word, so the bits
    /// `sce_em_set` and `Spl_Init` gave are read, kept and traced with it.
    #[test]
    fn a_script_holds_the_partner_by_her_one_type_word() {
        let mut game = GameState::default();
        exec(
            &mut game,
            "sce_em_set",
            &[
                0, 255, 65, 0, 4, 0, 0, 0, 255, -26700, 0, -22840, 2800, 0, 0,
            ],
        );
        fn partner(game: &mut GameState) -> &mut Character {
            game.re2.characters.0[SPLAYER_SLOT].as_deref_mut().unwrap()
        }
        // What `Spl_Init` and her first move leave.
        partner(&mut game).kind = 0x480;
        // `calc` is the machine's own: what it leaves in variable 16.
        fn calc(game: &mut GameState, with: impl Fn(u16) -> u16) {
            let mut host = GameHost { game };
            let value = host.var(16);
            host.set_var(16, with(value));
        }
        fn toggle(game: &mut GameState) {
            exec(game, "work_set", &[WK_SPLAYER, 0]);
            exec(game, "member_copy", &[16, 7]);
            calc(game, |value| value.wrapping_add(-32768i16 as u16));
            exec(game, "member_set2", &[7, 16]);
        }
        assert_eq!(partner(&mut game).work.kind, 0, "placed to move");
        toggle(&mut game);
        assert_eq!(character_kind(partner(&mut game)), 0x8480);
        assert_eq!(partner(&mut game).kind, 0x8480);
        assert_ne!(
            partner(&mut game).work.kind & crate::player2::KIND_NOT_MOVED,
            0,
            "not moved"
        );
        assert!(game.re2.partner_trace().starts_with("8480,"));
        toggle(&mut game);
        assert_eq!(partner(&mut game).kind, 0x480);
        assert_eq!(
            partner(&mut game).work.kind & crate::player2::KIND_NOT_MOVED,
            0,
            "moved again"
        );
        // A bit only the live word has is the script's to clear (room 503's `calc(0, 6, 16, -4097)`).
        partner(&mut game).kind = 0x1480;
        exec(&mut game, "work_set", &[WK_SPLAYER, 0]);
        exec(&mut game, "member_copy", &[16, 7]);
        calc(&mut game, |value| value & -4097i16 as u16);
        exec(&mut game, "member_set2", &[7, 16]);
        assert_eq!(partner(&mut game).kind, 0x480);
        // Placed with the bit, she isn't moved until a script clears it.
        exec(
            &mut game,
            "sce_em_set",
            &[
                0, 255, 65, 0x80, 0x84, 0, 0, 0, 255, -26700, 0, -22840, 2800, 0, 0,
            ],
        );
        assert_eq!(character_kind(partner(&mut game)), 0x8480);
        assert_eq!(
            partner(&mut game).work.kind,
            crate::player2::KIND_NOT_MOVED,
            "placed held"
        );
        toggle(&mut game);
        assert_eq!(character_kind(partner(&mut game)), 0x480);
        assert_eq!(
            partner(&mut game).work.kind & crate::player2::KIND_NOT_MOVED,
            0,
            "moved"
        );
    }

    #[test]
    fn someone_dead_stays_dead_and_an_enemy_is_not_a_character() {
        let mut game = GameState::default();
        game.re2.set_flag(ENEMY_BANK, 28, 1);
        spawn_character(&mut game, 74, 28);
        assert!(game.re2.characters.0.is_empty());
        // An enemy that isn't modelled (`Em_38`).
        spawn_character(&mut game, 0x38, 255);
        assert!(game.re2.characters.0.is_empty());
        assert!(matches!(game.re2.work[0], Work::Other));
        // One that isn't modelled is there as soon as it's told to go.
        exec(&mut game, "plc_dest", &[0, 4, 33, 0, 0]);
        assert!(!game.re2.flag(ROOM_BANK, 33));
        game.re2.sce_work_clr();
        assert!(game.re2.flag(ROOM_BANK, 33));
    }

    #[test]
    fn sce_fade_set_gives_a_fade_its_type_mask_and_step() {
        let mut game = GameState::default();
        exec(&mut game, "sce_fade_set", &[1, 3, 5, 256]);
        exec(&mut game, "sce_fade_adjust", &[1, 32 << 7]);
        let overlay = game.re2.fades[0].overlay().unwrap();
        assert_eq!(overlay.alpha, 32);
        let tile = crate::transition::FadeTile { kind: 3, mask: 5 };
        assert_eq!(overlay.color, crate::transition::FadeColor::Tile(tile));
        game.re2.fades[0].tick();
        assert_eq!(game.re2.fades[0].overlay().unwrap().alpha, 34);
        // Fade 0 waits for the end of the tick.
        exec(&mut game, "sce_fade_set", &[0, 1, 6, -128]);
        let write = FadeWrite::Set {
            kind: 1,
            mask: 6,
            add: -128,
        };
        assert_eq!(game.re2.screen_fades, [write]);
    }

    /// `Sce_fade_adjust`'s holds: the lit rooms of stage 6 under
    /// `fg_status`'s 0x80000 alone, never 60D (`fade_60d`), and no other
    /// stage's rooms.
    #[test]
    fn sce_fade_adjust_holds_in_the_lit_rooms() {
        assert!(!fade_adjust_held(6, 0x0D, false));
        assert!(!fade_adjust_held(6, 0x0D, true));
        assert!(!fade_adjust_held(6, 0x0A, false));
        assert!(fade_adjust_held(6, 0x0A, true));
        assert!(fade_adjust_held(6, 0x16, true));
        assert!(!fade_adjust_held(6, 0x11, true), "611 fades");
        assert!(!fade_adjust_held(6, 0x04, true), "604 fades");
        assert!(!fade_adjust_held(5, 0x0D, true));
        // Extreme Battle's stage F reads as the sixth.
        let f0a = crate::state::RoomId::parse("F0A0").unwrap();
        assert!(fade_adjust_held(f0a.re2_stage(), f0a.room, true));
    }

    #[test]
    fn a_walk_s_end_lasts_one_pass_of_the_scripts() {
        let mut state = Re2State::default();
        state.set_flag(ROOM_BANK, 0, 1);
        state.raise_room_flag(33);
        state.sce_work_clr();
        assert!(!state.flag(ROOM_BANK, 33));
        assert!(state.flag(ROOM_BANK, 0));
    }

    #[test]
    fn a_room_s_set_up_clears_the_room_bank_s_first_word() {
        let mut state = Re2State::default();
        state.set_flag(ROOM_BANK, 2, 1);
        state.set_flag(ROOM_BANK, 31, 1);
        state.set_flag(ROOM_BANK, 40, 1);
        state.reset_mask_groups();
        assert!(!state.flag(ROOM_BANK, 2));
        assert!(!state.flag(ROOM_BANK, 31));
        // The second word is `fg_tick`'s, which only the pass of the scripts clears.
        assert!(state.flag(ROOM_BANK, 40));
        assert_eq!(state.vars[33..35], [0xFFFF, 0xFFFF]);
    }

    #[test]
    fn a_door_keeps_the_room_it_left() {
        let mut state = Re2State::default();
        state.leave_room(crate::state::RoomId::parse("1000").unwrap());
        assert_eq!(state.vars[VAR_LAST_RDT], 0x0100);
        state.leave_room(crate::state::RoomId::parse("20A0").unwrap());
        assert_eq!(state.vars[VAR_LAST_RDT], 0x020A);
    }

    #[test]
    fn a_flag_bit_counts_from_the_top_of_its_word() {
        let mut state = Re2State::default();
        state.set_flag(3, 33, 1);
        assert_eq!(state.banks[3][1], 0x4000_0000);
        assert!(state.flag(3, 33));
        state.set_flag(3, 33, 7);
        assert!(!state.flag(3, 33));
    }

    #[test]
    fn a_stop_leaves_some_keys_and_its_end_raises_none() {
        const CONFIRM: u16 = 0x1000;
        const FORWARD: u16 = 0x0001;
        let mut state = Re2State::default();
        state.set_key(CONFIRM | FORWARD);
        assert_eq!(state.key_trg, CONFIRM | FORWARD);
        state.set_key(CONFIRM | FORWARD);
        assert_eq!(state.key_trg, 0);
        state.set_key(0);

        state.set_flag(STOP_BANK, STOP_INPUT, 1);
        state.set_key(CONFIRM | FORWARD);
        assert_eq!(state.key, CONFIRM);
        assert_eq!(state.key_trg, CONFIRM);
        state.set_flag(STOP_BANK, STOP_INPUT, 0);
        state.set_key(CONFIRM | FORWARD);
        assert_eq!(state.key, CONFIRM | FORWARD);
        assert_eq!(state.key_trg, 0);

        // The map key is one a stop leaves out, so it is no press either on
        // the tick the stop ends; it is on a tick of its own.
        let map = crate::player2::KEY_MAP;
        state.set_key(0);
        state.set_flag(STOP_BANK, STOP_INPUT, 1);
        state.set_key(map);
        assert_eq!((state.key, state.key_trg), (0, 0));
        state.set_flag(STOP_BANK, STOP_INPUT, 0);
        state.set_key(map);
        assert_eq!((state.key, state.key_trg), (map, 0));
        state.set_key(0);
        state.set_key(map);
        assert_eq!(state.key_trg, map);
    }

    #[test]
    fn a_door_the_scripts_open_stops_every_character_and_object_for_the_tick() {
        let mut state = Re2State::default();
        assert!(!state.objects_stopped());
        assert!(!state.character_stopped(0));
        assert!(!state.character_stopped(SPLAYER_SLOT));
        // `Sce_Door` has raised `fg_stop` before the original's characters
        // run on that tick: the enemies and `splayer_work` both sit it out.
        state.script_door = true;
        assert!(state.character_stopped(0));
        assert!(state.character_stopped(5));
        assert!(state.character_stopped(SPLAYER_SLOT));
        assert!(state.objects_stopped());
        // Room 401's scene lowers the partner's bit after the door opens.
        state.set_flag(STOP_BANK, 1, 0);
        assert!(!state.character_stopped(SPLAYER_SLOT));
        assert!(state.character_stopped(0));
        assert!(state.player_move_stopped());
    }

    #[test]
    fn the_tick_after_a_doors_hand_back_masks_the_pad_as_a_stop() {
        const CONFIRM: u16 = 0x1000;
        const FORWARD: u16 = 0x0001;
        const RUN: u16 = 0x0200;
        // The original's `fg_stop` is `0xEF000000` at that tick's `Pad_set`.
        let mut state = Re2State {
            door_key_stop: true,
            ..Default::default()
        };
        assert!(state.input_stopped());
        state.set_key(CONFIRM | FORWARD | RUN);
        assert_eq!(
            state.key, CONFIRM,
            "a run held through the door waits a tick"
        );
        state.door_key_stop = false;
        state.set_key(CONFIRM | FORWARD | RUN);
        assert_eq!(state.key, CONFIRM | FORWARD | RUN);
        assert_eq!(state.key_trg, 0);
    }

    #[test]
    fn a_key_wait_answers_for_its_own_keys() {
        let mut game = GameState::default();
        game.re2.key = 0x20;
        game.re2.key_trg = 0x1000;
        let mut host = GameHost { game: &mut game };
        let key = crate::scd2::opcode::by_mnemonic("sce_key_ck").unwrap();
        let trg = crate::scd2::opcode::by_mnemonic("sce_trg_ck").unwrap();
        assert!(matches!(host.exec(0, key, &[1, 0x20]), Step::Next));
        assert!(matches!(host.exec(0, key, &[1, 0x40]), Step::False));
        assert!(matches!(host.exec(0, key, &[0, 0x40]), Step::Next));
        assert!(matches!(host.exec(0, trg, &[1, 0x20]), Step::False));
        assert!(matches!(host.exec(0, trg, &[0, 0x3000]), Step::False));
        assert!(matches!(host.exec(0, trg, &[1, 0x3000]), Step::Next));
    }

    #[test]
    fn a_question_s_answer_reads_as_the_message_flag() {
        let mut game = GameState::default();
        game.message.set_menu_choice_id(0x81);
        let host = GameHost { game: &mut game };
        assert!(host.flag(MESSAGE_BANK, 31));
        assert!(host.flag(MESSAGE_BANK, 24));
        assert!(!host.flag(MESSAGE_BANK, 30));
    }

    /// The message's flags are its state: one raised is in `fg_message`, and
    /// one taken away doesn't read on.
    #[test]
    fn a_script_s_message_flag_is_the_message_s_state() {
        let mut game = GameState::default();
        game.message.set_menu_choice_id(0x01);
        let mut host = GameHost { game: &mut game };
        host.set_flag(MESSAGE_BANK, 31, 0);
        assert!(!host.flag(MESSAGE_BANK, 31));
        host.set_flag(MESSAGE_BANK, 30, 1);
        host.set_flag(MESSAGE_BANK, 25, 7);
        assert!(host.flag(MESSAGE_BANK, 30) && host.flag(MESSAGE_BANK, 25));
        assert_eq!(game.message.message_state(), 0x42);
    }

    #[test]
    fn a_door_op_builds_its_area_and_record() {
        let mut game = GameState::default();
        let mut host = GameHost { game: &mut game };
        // Room 1000's first door: the action key at the reach point, to room
        // 1010's cut 0 through DO2 file 1, onto `nFloor` 3.
        let ops = [
            0, 1, 49, 0, 0, -22155, -20156, 1770, 2280, -15332, 0, -11799, 1832, 0, 1, 0, 3, 1, 2,
            3, 4, 5, 6,
        ];
        host.exec(0, crate::scd2::opcode::lookup(0x3B).unwrap(), &ops);
        let action = game.room_actions[0].unwrap();
        assert_eq!(action.flags, 0x81);
        assert!(game.re2.gates[0].contains(action.zone, -21000, -19000, 0));
        assert!(!game.re2.gates[0].contains(action.zone, -21000, -19000, 1));
        assert!(!game.re2.gates[0].contains(action.zone, -23000, -19000, 0));
        let door = game.doors[0].unwrap();
        assert_eq!(door.next_pos, [-15332, 0, -11799]);
        assert_eq!(door.door_type, 1);
        assert_eq!(door.direction, 2);
        assert_eq!(door.lock, 4);
        assert_eq!(door.key, 5);
        assert_eq!(
            door.re2,
            Some(Re2Door {
                stage: 1,
                room: 1,
                cut: 0,
                floor: 3,
            })
        );
    }

    #[test]
    fn the_saved_state_round_trips() {
        let mut state = Re2State::default();
        state.set_flag(8, 15, 1);
        state.vars[29] = 0x1234;
        state.door_locks[1] = 7;
        state.bgm.set(1, 1, 0x0102, 0);
        state.scenario_b = true;
        let bytes = state.to_save_bytes();
        let mut restored = Re2State::default();
        restored.load_save_bytes(&bytes).unwrap();
        assert_eq!(restored, state);
        // A length no version of the save has is refused (four bytes fewer
        // is the save from before the extras word, five before the count's
        // high byte, eight before the player's id).
        let longer = [bytes.as_slice(), &[0]].concat();
        assert!(restored.load_save_bytes(&longer).is_none());
        assert!(restored.load_save_bytes(&bytes[3..]).is_none());
    }

    /// Room 103's area 3 (`aot_set 3, 3, 66, 3, ...`, the enemy bit and the
    /// body probe): `Sce_at_check`'s enemy pass puts the area in the zombie's
    /// `+0xB`, which the room's script reads as member 9, and in the script's
    /// body-area variable. The scripts' pass ends with `Sce_work_clr_at`, which
    /// clears it, so once the zombie has left the next probe leaves none.
    #[test]
    fn an_enemy_area_is_the_enemys_member_nine_until_the_scripts_pass() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        exec(
            &mut game,
            "sce_em_set",
            &[
                0, 1, 31, 6, 16, 3, 2, 0, 255, -24137, -5400, -25367, 3061, 0, 0,
            ],
        );
        exec(&mut game, "work_set", &[WK_ENEMY, 1]);
        let area = |game: &mut GameState| GameHost { game }.member(0, MEMBER_AREA);
        assert_eq!(area(&mut game), Some(i32::from(NO_AREA)));
        let ops = [3, 3, 66, 3, 0, -26066, -23500, 2450, 1570, 0, 0, 0, 0, 0, 0];
        GameHost { game: &mut game }.exec(0, crate::scd2::opcode::lookup(0x2C).unwrap(), &ops);
        game.interact([0, 0, 0], 0, false);
        assert_eq!(area(&mut game), Some(i32::from(NO_AREA)));
        game.re2.characters.0[1].as_mut().unwrap().body.pos = [-24330, -5400, -23367];
        game.interact([0, 0, 0], 0, false);
        assert_eq!(area(&mut game), Some(3));
        assert_eq!(game.re2.vars[VAR_BODY_AREA], 3);
        game.re2.sce_work_clr_at();
        assert_eq!(area(&mut game), Some(i32::from(NO_AREA)));
        game.interact([0, 0, 0], 0, false);
        assert_eq!(area(&mut game), Some(3));
        game.re2.sce_work_clr_at();
        game.re2.characters.0[1].as_mut().unwrap().body.pos = [-10000, -5400, -23367];
        game.interact([0, 0, 0], 0, false);
        assert_eq!(area(&mut game), Some(i32::from(NO_AREA)));
    }

    #[test]
    fn sce_work_clr_clears_the_pass_s_script_work() {
        let mut state = Re2State::default();
        state.banks[usize::from(FG_USE_BANK)][..5].fill(0xFFFF_FFFF);
        state.banks[usize::from(ROOM_BANK)][1] = 0xFFFF_FFFF;
        state.vars[..5].fill(7);
        state.sce_work_clr();
        assert_eq!(state.banks[usize::from(FG_USE_BANK)][..4], [0; 4]);
        assert_eq!(state.banks[usize::from(FG_USE_BANK)][4], 0xFFFF_FFFF);
        assert_eq!(state.banks[usize::from(ROOM_BANK)][1], 0);
        assert_eq!(state.vars[..4], [0xFFFF; 4]);
        assert_eq!(state.vars[4], 7);
    }

    /// Room 200's statue: the Unicorn Medal's USE area (13, kind 6, `sat`
    /// 33, data `10, 71, 1`) and, for the gate, a passive event area (3) in
    /// the same box, with the player where `statue_200` stands.
    fn statue_200() -> GameState {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let aot_set = crate::scd2::opcode::lookup(0x2C).unwrap();
        let mut host = GameHost { game: &mut game };
        let use_area = [
            13, 6, 33, 0, 0, -15948, -9485, 4460, 2310, 10, 0, 71, 0, 1, 0,
        ];
        host.exec(0, aot_set, &use_area);
        let event = [3, 5, 33, 0, 0, -15948, -9485, 4460, 2310, 0, 0, 0, 3, 0, 0];
        host.exec(0, aot_set, &event);
        game
    }

    const STATUE_POS: [i32; 3] = [-13700, 0, -9900];
    const STATUE_ANGLE: u16 = 3072;
    const MEDAL: u8 = 71;

    #[test]
    fn the_status_open_s_area_pass_raises_fg_use_and_starts_nothing() {
        let mut game = statue_200();
        game.interact(STATUE_POS, STATUE_ANGLE, false);
        assert!(game.re2.flag(FG_USE_BANK, MEDAL));
        assert_eq!(game.re2.pending_events, [(0, 3)]);
        // START's tick: the scheduler's pass ends in `Sce_work_clr`, and no
        // `Sce_at` follows it.
        game.re2.pending_events.clear();
        game.re2.sce_work_clr();
        assert!(!game.re2.flag(FG_USE_BANK, MEDAL));
        assert_eq!(
            game.re2.vars[VAR_FORWARD_AREA], 0xFFFF,
            "no area until a hit"
        );
        // The open's room ticks: `Sce_at` with the scheduler off.
        game.re2_stopped_area_pass(STATUE_POS, STATUE_ANGLE);
        assert!(game.re2.flag(FG_USE_BANK, MEDAL));
        assert_eq!(game.re2.vars[VAR_FORWARD_AREA], 13, "the last hit");
        assert!(
            game.re2.pending_events.is_empty(),
            "`Sce_Event` gates itself"
        );
        assert!(!game.re2.areas_stopped);
        game.interact(STATUE_POS, STATUE_ANGLE, false);
        assert_eq!(game.re2.pending_events, [(0, 3)], "play's pass starts it");
    }

    /// Room 603's crate comes back in with its area under it: its `At_sce_no`
    /// and the variable have the hit on the hand-back tick, and the event
    /// waits for the next.
    #[test]
    fn an_area_starts_no_event_on_a_doors_hand_back_tick() {
        let mut game = statue_200();
        game.re2.door_settling = true;
        assert!(game.re2.door_hand_back());
        game.interact(STATUE_POS, STATUE_ANGLE, false);
        assert_eq!(game.re2.vars[VAR_FORWARD_AREA], 13, "the hit is recorded");
        assert!(game.re2.pending_events.is_empty());
        // The next tick's `Pad_set` is past, and the stop with it.
        game.re2.objects_key_stop = false;
        // A message's stop word can hold it too.
        *game.re2.fg_stop_mut() = 0x0200_0000;
        game.interact(STATUE_POS, STATUE_ANGLE, false);
        assert!(game.re2.pending_events.is_empty());
        *game.re2.fg_stop_mut() = 0;
        game.interact(STATUE_POS, STATUE_ANGLE, false);
        assert_eq!(game.re2.pending_events, [(0, 3)]);
    }

    /// Only `Sce_Event` tests the scheduler's stop: a `Sce_Windows` area
    /// under the player acts on the status open's room ticks as in play.
    #[test]
    fn the_status_open_s_area_pass_gates_only_the_events() {
        let mut game = statue_200();
        let windows = [
            14, 14, 33, 0, 0, -15948, -9485, 4460, 2310, 0, 0, 15, 0, 0, 0,
        ];
        GameHost { game: &mut game }.exec(0, crate::scd2::opcode::lookup(0x2C).unwrap(), &windows);
        game.re2_stopped_area_pass(STATUE_POS, STATUE_ANGLE);
        assert!(game.re2.pending_events.is_empty());
        assert!(game.re2_computer_request.is_some(), "`Sce_Windows` acts");
    }

    /// The passive pass records a kind-0 area (`Sce_Auto`) in `At_sce_no`
    /// too: `Sce_at_check` writes it before `Nothing` runs.
    #[test]
    fn the_passive_pass_records_a_kind_0_area_in_member_9() {
        let mut game = statue_200();
        let auto = [15, 0, 33, 0, 0, -15948, -9485, 4460, 2310, 0, 0, 0, 0, 0, 0];
        GameHost { game: &mut game }.exec(0, crate::scd2::opcode::lookup(0x2C).unwrap(), &auto);
        game.interact(STATUE_POS, STATUE_ANGLE, false);
        assert_eq!(game.re2.player.at_sce, 15);
        assert_eq!(
            game.re2.vars[VAR_FORWARD_AREA], 13,
            "`Nothing` keeps the variables"
        );
    }

    #[test]
    fn the_players_member_9_is_the_last_area_its_probe_was_in() {
        let mut game = statue_200();
        // Area 10, the statue's press-only event (`sat` 49), in the same box.
        let press = [10, 5, 49, 0, 0, -15948, -9485, 4460, 2310, 0, 0, 0, 7, 0, 0];
        GameHost { game: &mut game }.exec(0, crate::scd2::opcode::lookup(0x2C).unwrap(), &press);
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        let area = |game: &mut GameState| GameHost { game }.member(0, MEMBER_AREA);
        assert_eq!(area(&mut game), Some(i32::from(NO_AREA)));
        // The press pass stops at the statue's event, then the passive pass
        // runs every area the probe is in and the last one wins.
        game.check_action_object(STATUE_POS, STATUE_ANGLE);
        assert_eq!(area(&mut game), Some(10));
        game.interact(STATUE_POS, STATUE_ANGLE, false);
        assert_eq!(area(&mut game), Some(13));
        game.re2.sce_work_clr_at();
        assert_eq!(area(&mut game), Some(i32::from(NO_AREA)));
        // Out of every area, nothing records one.
        game.interact([0, 0, 10000], STATUE_ANGLE, false);
        assert_eq!(area(&mut game), Some(i32::from(NO_AREA)));
        assert!(game.re2.script_work_trace().ends_with(" atsce=ff"));
    }

    #[test]
    fn the_used_item_lasts_the_first_pass_after_the_close() {
        let scripts = crate::scd2::akscr::compile(
            "#version 1\n#game re2\nproc main_00\n{\n    do\n    {\n        evt_next();\n        \
             if (cmp(0, 2, 0, 71))\n        {\n            set(4, 72, 1);\n        }\n    }\n    \
             while (ck(4, 73, 0));\n    evt_end(0);\n}\n",
        )
        .unwrap();
        let mut game = statue_200();
        let mut vm = crate::scd2::vm::Vm::new(&scripts);
        vm.start_main();
        let mut pass = |game: &mut GameState| {
            vm.tick(&mut GameHost { game: &mut *game });
            game.re2.sce_work_clr();
            game.re2.flag(4, 72)
        };
        assert!(!pass(&mut game));
        // USE's step 3, while the status is up and the scheduler off.
        game.re2.vars[VAR_USED_ITEM] = u16::from(MEDAL);
        assert!(pass(&mut game), "the first pass after the close reads it");
        assert_eq!(game.re2.vars[VAR_USED_ITEM], 0xFFFF);
        game.re2.set_flag(4, 72, 0);
        assert!(!pass(&mut game), "and only that pass");
    }

    /// Room 302's water area (`aot_set 2, 7, 79, 0, ...`): `Sce_Water` gives
    /// the player its level while inside, and `Sce_at` clears it outside.
    #[test]
    fn a_water_area_sets_the_players_water_while_inside() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let ops = [
            2, 7, 79, 0, 0, -20592, -20566, 18000, 29370, 76, 255, 0, 0, 0, 0,
        ];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x2C).unwrap(), &ops);
        game.interact([-13500, 0, -8500], 2048, false);
        assert_eq!(game.re2.player.water, -180);
        game.interact([0, 0, 10000], 2048, false);
        assert_eq!(game.re2.player.water, 0);
    }

    /// Room 402's channel (`aot_set 0, 7, 79, ...`, level -700): `Sat`'s 8
    /// is the partner's, so `Sce_at`'s pass for `splayer_work` gives Sherry
    /// the water's level while she is in it and clears it once she is out. An
    /// area without the bit leaves her dry. Her `sce_em_set` floor is her
    /// `nFloor`, which the areas test.
    #[test]
    fn a_water_area_with_the_partners_bit_sets_sherrys_water() {
        let water = |sat: i64, x: i32| {
            let mut game = GameState::default();
            game.is_re2_room = true;
            let sherry = [
                0, 255, 0x45, 0, 4, 1, 32, 0, 255, -26179, -1800, -9642, 249, 0, 0,
            ];
            exec(&mut game, "sce_em_set", &sherry);
            let ops = [
                0, 7, sat, 0, 0, -18245, -27441, 4500, 22600, 68, 253, 0, 0, 0, 0,
            ];
            let mut host = GameHost { game: &mut game };
            host.exec(0, crate::scd2::opcode::lookup(0x2C).unwrap(), &ops);
            // Down in the channel, as her jump leaves her: floor 0.
            let partner = game.re2.characters.0[SPLAYER_SLOT].as_mut().unwrap();
            assert_eq!(partner.work.floor, 1, "`sce_em_set`'s floor");
            partner.body.pos = [x, 0, -20000];
            partner.work.floor = 0;
            game.interact([-26000, -1800, -9000], 2048, false);
            let partner = game.re2.characters.0[SPLAYER_SLOT].as_ref().unwrap();
            partner.work.water
        };
        assert_eq!(water(79, -16000), -700);
        assert_eq!(water(79, -26000), 0);
        assert_eq!(water(79 & !8, -16000), 0);
    }

    #[test]
    fn a_picked_up_item_stays_collected() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 15, 3, 1, 0];
        let mut host = GameHost { game: &mut game };
        let item = crate::scd2::opcode::lookup(0x4E).unwrap();
        host.exec(0, item, &ops);
        let action = game.room_actions[8].unwrap();
        assert_eq!(action.kind, RoomActionKind::Item);
        game.fire_re2_area(action);
        take_through_the_window(&mut game, false);
        assert_eq!(game.item_count(0x14), 15);
        assert!(game.re2.flag(ITEM_BANK, 3));
        assert_eq!(game.room_actions[8].unwrap().handler, 0);
        // The room's next init sees the flag.
        let mut host = GameHost { game: &mut game };
        host.exec(0, item, &ops);
        assert_eq!(game.room_actions[8].unwrap().handler, 0);
    }

    /// `WORD_0098EB22`, script variable 31, is Extreme Battle's level for the
    /// routines that read it (`Pl_life_down`, the zombie's shove-off, G4's
    /// death); no other variable is.
    #[test]
    fn variable_31_is_extreme_battles_level() {
        let mut re2 = Re2State::default();
        for level in 0..=4 {
            re2.vars[VAR_EX_LEVEL] = level;
            assert_eq!(re2.difficulty().level, level as i16);
        }
        re2.vars[VAR_EX_LEVEL] = 0;
        re2.vars[VAR_EX_CHARACTER] = 3;
        assert_eq!(re2.difficulty().level, 0);
    }

    #[test]
    fn the_difficulty_rewrites_the_item_counts() {
        use crate::zombie2::Difficulty;
        let hard = Difficulty {
            hard: true,
            uncensored: false,
            level: 0,
        };
        let uncensored = Difficulty {
            hard: false,
            uncensored: true,
            level: 0,
        };
        assert_eq!(sce_item_count(0x14, 15, hard), 10);
        assert_eq!(sce_item_count(0x14, 30, hard), 20);
        assert_eq!(sce_item_count(0x14, 10, hard), 20);
        assert_eq!(sce_item_count(0x15, 7, hard), 5);
        assert_eq!(sce_item_count(0x16, 8, hard), 6);
        for item in 0x18..=0x1A {
            assert_eq!(sce_item_count(item, 9, hard), 4);
        }
        assert_eq!(sce_item_count(0x1D, 18, hard), 12);
        for item in [0x17, 0x1B, 0x1C, 0x1E, 0x26] {
            assert_eq!(sce_item_count(item, 3, hard), 3);
        }
        assert_eq!(sce_item_count(0x1E, 3, uncensored), 2);
        assert_eq!(sce_item_count(0x14, 15, uncensored), 15);
        for item in 0x14..=0x1F {
            assert_eq!(sce_item_count(item, 15, Difficulty::default()), 15);
            assert_eq!(st_get_item_count(item, 15, Difficulty::default()), 15);
        }
        // The take's pass is the table alone: no ribbons, and 10 becomes 20.
        assert_eq!(st_get_item_count(0x1E, 3, uncensored), 3);
        assert_eq!(st_get_item_count(0x14, 10, hard), 20);
        assert_eq!(st_get_item_count(0x15, 5, hard), 5);
    }

    /// A HARD pick-up of a 15-round area: `Sce_Item` leaves the area at 10
    /// for the check, and the take rewrites it again, to the 20 the
    /// inventory gets.
    #[test]
    fn a_hard_pick_up_rewrites_its_area_twice() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.start_new_game(false, true, false);
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 15, 3, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        assert_eq!(game.room_actions[8].unwrap().params[1], 10);
        take_through_the_window(&mut game, false);
        assert_eq!(game.item_count(0x14), 20);
        assert_eq!(game.room_actions[8].unwrap().params[1], 20);
    }

    /// A refused HARD pick-up leaves the area at the check's count, which
    /// the next check rewrites again: 15, 10, then 20.
    #[test]
    fn a_refused_hard_pick_up_keeps_the_checks_count() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.start_new_game(false, true, false);
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 15, 3, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        game.fire_re2_area(game.room_actions[8].unwrap());
        take_through_the_window(&mut game, true);
        assert_eq!(game.item_count(0x14), 0);
        assert_eq!(game.room_actions[8].unwrap().params[1], 10);
        game.fire_re2_area(game.room_actions[8].unwrap());
        assert_eq!(game.room_actions[8].unwrap().params[1], 20);
        take_through_the_window(&mut game, false);
        assert_eq!(game.item_count(0x14), 20);
    }

    /// The stack the check chose takes the take's count with a byte add:
    /// 240 and HARD's 20 wrap to 4, in the same slot.
    #[test]
    fn a_hard_pick_up_onto_a_full_stack_wraps() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.start_new_game(false, true, true);
        game.inventory = vec![crate::game::InventoryItem {
            id: 0x14,
            quantity: 240,
        }];
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 15, 3, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        game.fire_re2_area(game.room_actions[8].unwrap());
        take_through_the_window(&mut game, false);
        assert_eq!(
            game.inventory,
            [crate::game::InventoryItem {
                id: 0x14,
                quantity: 4
            }]
        );
    }

    /// Run the get-item window to its close, answering its question as the
    /// oracle's room 102 runs do: the window's tick, then the message's.
    /// Returns the tick numbers (from the pick-up's) the take, the window's
    /// cue and the close landed on.
    fn take_through_the_window(
        game: &mut GameState,
        refuse: bool,
    ) -> (Option<u32>, Option<u32>, u32) {
        use crate::game::Re2ItemGetPhase;
        use crate::game::status2::Sound;
        let mut taken = None;
        let mut cue = None;
        for tick in 1..400 {
            let before = game.inventory.clone();
            for sound in game.tick_re2_item_get(crate::game::status2::Input::default()) {
                assert_eq!(sound, Sound::Cancel);
                assert_eq!(cue, None, "one cue");
                cue = Some(tick);
            }
            if game.inventory != before {
                taken = Some(tick);
            }
            let Some(get) = game.re2_item_get else {
                return (taken, cue, tick);
            };
            // The window's message, answered (or closed) the tick it shows.
            if game.message.active
                && matches!(get.phase, Re2ItemGetPhase::Ask | Re2ItemGetPhase::Shown)
            {
                if get.phase == Re2ItemGetPhase::Ask && refuse {
                    game.message.set_menu_choice_id(1);
                } else {
                    game.message.set_menu_choice_id(0);
                }
                game.message.active = false;
            }
        }
        panic!("the window never closed");
    }

    #[test]
    fn the_get_item_window_keeps_the_originals_ticks() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.inventory = vec![crate::game::InventoryItem {
            id: 2,
            quantity: 18,
        }];
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        assert_eq!(
            game.inventory.len(),
            1,
            "the window takes the item, not the area"
        );
        // The question shows on the seventh tick and is answered on it; the
        // take is 20 ticks after the answer, the close ten after the tick
        // that sees the "taken" message gone. The window's cancel cue plays
        // on the tick that sees the message gone.
        let (taken, cue, closed) = take_through_the_window(&mut game, false);
        assert_eq!(taken, Some(7 + 20));
        assert_eq!(cue, Some(7 + 20 + 1));
        assert_eq!(closed, 7 + 20 + 1 + 10);
        assert_eq!(game.item_count(0x14), 30);
        assert!(game.re2.flag(ITEM_BANK, 154));
    }

    #[test]
    fn a_refused_item_stays_and_the_window_counts_out() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        let (taken, cue, closed) = take_through_the_window(&mut game, true);
        assert_eq!(taken, None);
        assert_eq!(cue, Some(7 + 16), "the count out ends in sub 0's cue");
        assert_eq!(closed, 7 + 16 + 10);
        assert!(!game.re2.flag(ITEM_BANK, 154));
        assert_eq!(game.room_actions[8].unwrap().handler, 1);
    }

    #[test]
    fn a_pick_up_merges_only_into_a_stack_with_room_for_all_of_it() {
        use crate::game::InventoryItem;
        let stack = |id, quantity| InventoryItem { id, quantity };
        // The oracle's room 102 with 230 and 220 rounds: the 30 skip the
        // first stack, which can't take them all, and fill the second to 250.
        let inventory = [
            stack(2, 18),
            stack(1, 1),
            stack(0x14, 230),
            stack(0x14, 220),
        ];
        assert_eq!(
            item_get_slot(&inventory, 8, 0x14, 30),
            Ok(ItemGetSlot::Merge(3))
        );
        let full: Vec<_> = (0..8).map(|_| stack(0x14, 240)).collect();
        assert_eq!(item_get_slot(&full, 8, 0x14, 30), Err(MESSAGE_FULL));
        assert_eq!(item_get_slot(&full, 8, 0x14, 10), Ok(ItemGetSlot::Merge(0)));
        // An item that doesn't stack needs a free slot.
        assert_eq!(item_get_slot(&inventory, 4, 0x1F, 1), Err(MESSAGE_FULL));
        assert_eq!(item_get_slot(&inventory, 8, 0x59, 1), Ok(ItemGetSlot::New));
        // A two-slot weapon (0x0E to 0x12) needs two: with one free the
        // window says so, with none that the inventory is full.
        for wide in 0x0E..=0x12 {
            assert_eq!(
                item_get_slot(&inventory, 6, wide, 100),
                Ok(ItemGetSlot::New)
            );
            assert_eq!(
                item_get_slot(&inventory, 5, wide, 100),
                Err(MESSAGE_NO_ROOM_WIDE)
            );
            assert_eq!(item_get_slot(&inventory, 4, wide, 100), Err(MESSAGE_FULL));
        }
        for narrow in [0x0D, 0x13] {
            assert_eq!(
                item_get_slot(&inventory, 5, narrow, 6),
                Ok(ItemGetSlot::New)
            );
        }
        // `Search_item(1)` counts the empty slots wherever they are: EASY's
        // start has one before its bullets.
        let easy = [
            stack(0x02, 18),
            stack(0x01, 1),
            stack(0, 0),
            stack(0x14, 120),
        ];
        assert_eq!(item_get_slot(&easy, 4, 0x59, 1), Ok(ItemGetSlot::New));
        assert_eq!(
            item_get_slot(&easy, 4, 0x0F, 100),
            Err(MESSAGE_NO_ROOM_WIDE)
        );
        assert_eq!(item_get_slot(&easy, 5, 0x0F, 100), Ok(ItemGetSlot::New));
        assert_eq!(item_max(0x14), 250);
        assert_eq!(item_max(0x1D), 240);
        assert_eq!(item_max(0x17), 100);
        assert_eq!(item_max(0x02), 18);
        assert_eq!(item_max(0x59), 1);
    }

    #[test]
    fn a_full_inventory_shows_its_message_and_leaves_the_item() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.inventory = (0..8)
            .map(|_| crate::game::InventoryItem { id: 1, quantity: 1 })
            .collect();
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        let (taken, _, closed) = take_through_the_window(&mut game, false);
        assert_eq!(taken, None);
        assert_eq!(closed, 7 + 1 + 10);
        assert_eq!(game.item_count(0x14), 0);
    }

    #[test]
    fn a_crouching_pick_up_opens_the_window_when_the_crouch_ends() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        // Action bit 0, as room 103's key has.
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 1];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.re2.player.routine = [1, 0, 1, 0];
        game.fire_re2_area(action);
        assert!(game.re2_item_get.is_none(), "the crouch comes first");
        // `Sce_Item` runs after this tick's `Player_move`, so the routine
        // changes after it.
        assert_eq!(game.re2.player.routine, [1, 0, 1, 0]);
        game.tick_re2_crouch();
        assert_eq!(game.re2.player.routine, [1, 6, 0, 0]);
        // A second press while crouching does nothing.
        game.fire_re2_area(action);
        game.tick_re2_crouch();
        assert_eq!(game.re2.player.routine, [1, 6, 0, 0]);
        assert!(game.re2_item_get.is_none());
        // `pl_mv06`'s sub 2 opens the window.
        game.re2.player.routine[2] = 3;
        game.re2.player.item_window = true;
        game.tick_re2_crouch();
        assert!(game.re2_item_get.is_some());
        assert!(game.re2_crouch_item.is_none());
        let (taken, _, _) = take_through_the_window(&mut game, false);
        assert_eq!(taken, Some(7 + 20));
        assert_eq!(game.item_count(0x14), 30);
    }

    #[test]
    fn room_101s_shotgun_is_picked_up_crouching_from_the_scripts() {
        use crate::scd2::opcode::lookup;
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.player.routine = [1, 0, 1, 0];
        let mut host = GameHost { game: &mut game };
        // Room 101's `main_00`: the shotgun's area, put out at once.
        let set = [
            11, 2, 49, 0, 0, -17422, -15899, 2000, 2000, 7, 5, 15, 255, 1,
        ];
        host.exec(0, lookup(0x4E).unwrap(), &set);
        host.exec(0, lookup(0x46).unwrap(), &[11, 0, 0, 0, 0, 0, 0, 0, 0]);
        // `main_1D`, Kendo's second check: its first three words back, with
        // four shells, and the area run.
        host.exec(0, lookup(0x46).unwrap(), &[11, 2, 49, 7, 0, 4, 0, 15, 0]);
        host.exec(0, lookup(0x47).unwrap(), &[11]);
        // The action byte stayed: a crouch, set in the scripts' pass.
        assert!(game.re2_item_get.is_none());
        assert_eq!(game.re2.player.routine, [1, 6, 0, 0]);
        game.re2.player.item_window = true;
        game.tick_re2_crouch();
        let (taken, _, _) = take_through_the_window(&mut game, false);
        assert!(taken.is_some());
        assert_eq!(game.item_count(7), 4);
        // The close holds the next tick's keys, as a door's does.
        assert!(game.re2.door_key_stop);
    }

    #[test]
    fn a_checks_message_holds_fg_stop_until_it_is_dismissed() {
        use crate::scd2::opcode::lookup;
        let mut game = GameState::default();
        game.is_re2_room = true;
        *game.re2.fg_stop_mut() = 0x0100_0000;
        let mut host = GameHost { game: &mut game };
        // A scene's line holds nothing.
        host.exec(0, lookup(0x2B).unwrap(), &[0, 0, 0, 0, 0]);
        assert_eq!(*game.re2.fg_stop_mut(), 0x0100_0000);
        game.cancel_message();
        // Kendo's body: `message_on(0, 18, 0, 255, 255)`.
        let mut host = GameHost { game: &mut game };
        host.exec(0, lookup(0x2B).unwrap(), &[0, 18, 0, 255, 255]);
        assert!(game.message.active);
        assert_eq!(*game.re2.fg_stop_mut(), 0xFFFF_0000);
        assert!(game.re2.player_stopped());
        game.cancel_message();
        assert_eq!(*game.re2.fg_stop_mut(), 0x0100_0000);
    }

    /// `Message_on` ORs its stop word into `fg_stop` after `Mess_set`
    /// returns, whether or not it took the message: a check under a scene's
    /// line still stops the world, and the line's dismissal puts it back.
    #[test]
    fn a_refused_message_on_still_raises_its_stop_word() {
        use crate::scd2::opcode::lookup;
        let mut game = GameState::default();
        game.is_re2_room = true;
        let mut host = GameHost { game: &mut game };
        host.exec(0, lookup(0x2B).unwrap(), &[0, 0, 0, 0, 0]);
        let mut host = GameHost { game: &mut game };
        host.exec(0, lookup(0x2B).unwrap(), &[0, 18, 0, 255, 255]);
        assert_eq!(*game.re2.fg_stop_mut(), 0xFFFF_0000);
        game.cancel_message();
        assert_eq!(*game.re2.fg_stop_mut(), 0);
    }

    /// `Mess_set` raises `fg_status`'s `0x40` with a message it takes,
    /// where a later instruction of the pass can clear it; a request it
    /// refuses (one is up) raises nothing.
    #[test]
    fn a_scripts_message_raises_the_game_hold_with_it() {
        use crate::scd2::opcode::lookup;
        let mut game = GameState::default();
        game.is_re2_room = true;
        let mut host = GameHost { game: &mut game };
        host.exec(0, lookup(0x2B).unwrap(), &[0, 0, 0, 0, 0]);
        assert!(game.re2.flag(STATUS_BANK, STATUS_HOLD));
        // A script's `set(1, 25, 0)` writes the bank.
        game.re2.set_flag(STATUS_BANK, STATUS_HOLD, 0);
        // The message is still up: a second request is refused.
        let mut host = GameHost { game: &mut game };
        host.exec(0, lookup(0x2B).unwrap(), &[0, 0, 0, 0, 0]);
        assert!(!game.re2.flag(STATUS_BANK, STATUS_HOLD));
    }

    #[test]
    fn a_crouch_that_is_cut_short_drops_its_item() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 1];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        game.tick_re2_crouch();
        // A hit takes the player out of `pl_mv06`.
        game.re2.player.routine = [2, 0, 0, 0];
        game.tick_re2_crouch();
        assert!(game.re2_crouch_item.is_none());
        assert!(game.re2_item_get.is_none());
    }

    #[test]
    fn the_get_item_window_clears_the_cut_while_the_room_is_hidden() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        let mut cuts = Vec::new();
        for _ in 0..7 {
            game.tick_re2_item_get(crate::game::status2::Input::default());
            cuts.push(game.re2_item_get_cut(3));
        }
        // `0x501CD9` on the sixth tick; the question shows on the seventh.
        assert_eq!(cuts, [3, 3, 3, 3, 3, 0, 0]);
        assert!(game.message.active);
        game.message.active = false;
        // The yes, the take, the "taken" message.
        while game
            .re2_item_get
            .is_some_and(|get| get.phase != crate::game::Re2ItemGetPhase::Close)
        {
            game.tick_re2_item_get(crate::game::status2::Input::default());
            game.message.active = false;
        }
        let mut cuts = Vec::new();
        while game.re2_item_get.is_some() {
            cuts.push(game.re2_item_get_cut(3));
            game.tick_re2_item_get(crate::game::status2::Input::default());
        }
        // `0x502027` on the close's eighth tick.
        assert_eq!(cuts, [0, 0, 0, 0, 0, 0, 0, 0, 3, 3]);
        assert_eq!(game.re2_item_get_cut(3), 3);
    }

    /// The window is the status screen's, whose page bytes the item box's
    /// page shares: `Status` clears them (the box's cursor goes back to slot
    /// 0), `St_init02` and `St_get_check` set routines 2 and 3, and
    /// `St_get_item`'s subs and `St_main02`'s close step them a tick at a
    /// time, as the original's `claire_a_200_201` (a take), `item_refuse`
    /// and `item_vaccine_615` trace them; the count byte is 1 for an item
    /// that joins a stack.
    #[test]
    fn the_get_item_window_steps_the_item_boxs_page_bytes_as_the_status_screen_does() {
        use crate::game::status2::Input;
        // Each state of routine, sub and count, with how many ticks it
        // holds; `None` for one that waits on the message, or the last.
        type States = Vec<(String, Option<usize>)>;
        let states = |list: &[(&str, Option<usize>)]| -> States {
            list.iter()
                .map(|&(bytes, ticks)| (bytes.to_string(), ticks))
                .collect()
        };
        let take = |count: u8| {
            let c = count;
            states(&[
                (&format!("3,1,{c}"), None),
                (&format!("3,2,{c}"), Some(18)),
                (&format!("3,3,{c}"), Some(1)),
                (&format!("3,0,{c}"), None),
                (&format!("0,0,{c}"), Some(1)),
                (&format!("1,0,{c}"), None),
            ])
        };
        let mut refused = states(&[("3,1,0", None)]);
        refused.extend((4..=18).map(|sub| (format!("3,{sub},0"), Some(1))));
        refused.extend(states(&[("0,18,0", Some(1)), ("1,18,0", None)]));
        let mut personal: States = (0..52)
            .map(|count| (format!("3,19,{count}"), Some(1)))
            .collect();
        personal.extend(states(&[
            ("3,20,52", Some(1)),
            ("3,2,0", Some(18)),
            ("3,3,0", Some(1)),
            ("3,0,0", None),
            ("0,0,0", Some(1)),
            ("1,0,0", None),
        ]));
        let full = states(&[("3,0,0", None), ("0,0,0", Some(1)), ("1,0,0", None)]);
        let spray = [(0x23, 1)];
        let bullets = [(0x14, 15)];
        let capacity = {
            let mut game = GameState::default();
            game.is_re2_room = true;
            game.inventory_capacity()
        };
        let herbs = vec![(0x26, 1); capacity];
        // The item, what is held, whether it is refused, and the states
        // after `St_init02`'s.
        type Case<'a> = (u8, &'a [(u8, u8)], bool, States);
        let cases: [Case; 5] = [
            (0x23, &spray, false, take(0)),
            (0x14, &bullets, false, take(1)),
            (0x14, &spray, true, refused),
            (0x52, &spray, false, personal),
            (0x23, &herbs, false, full),
        ];
        for (item, held, refuse, after) in cases {
            let mut game = GameState::default();
            game.is_re2_room = true;
            game.inventory = stacks(held);
            // As a box visit leaves them.
            game.re2_status_work.routine = 1;
            game.re2_status_work.sub = 5;
            game.re2_status_work.count = 3;
            game.re2_status_work.cursor = 2;
            game.re2_status_work.top = 2;
            let amount = if item == 0x14 { 15 } else { 1 };
            let ops = [
                8,
                2,
                49,
                0,
                0,
                -100,
                -100,
                200,
                200,
                i64::from(item),
                amount,
                154,
                1,
                0,
            ];
            let mut host = GameHost { game: &mut game };
            host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
            let action = game.room_actions[8].unwrap();
            game.fire_re2_area(action);
            let mut seen: Vec<(String, usize)> = Vec::new();
            while game.re2_item_get.is_some() {
                game.tick_re2_item_get(Input::default());
                let trace = game.re2_status_work.box_trace();
                let (bytes, rest) = trace
                    .match_indices(',')
                    .nth(2)
                    .map(|(at, _)| trace.split_at(at))
                    .unwrap();
                match seen.last_mut() {
                    Some((last, ticks)) if last == bytes => *ticks += 1,
                    _ => seen.push((bytes.to_string(), 1)),
                }
                if seen.len() > 1 {
                    assert_eq!(
                        rest, ",0,1,2,0,0",
                        "{item:#x}: the cursor at 0, the gate up"
                    );
                }
                if game.message.active {
                    game.message.set_menu_choice_id(u8::from(refuse));
                    game.message.active = false;
                }
            }
            let mut want = states(&[("1,5,3", Some(5)), ("2,0,0", Some(1))]);
            want.extend(after);
            assert_eq!(seen.len(), want.len(), "{item:#x}: {seen:?}");
            for ((bytes, ticks), (want_bytes, want_ticks)) in seen.iter().zip(&want) {
                assert_eq!(bytes, want_bytes, "{item:#x}: {seen:?}");
                if let Some(want_ticks) = want_ticks {
                    assert_eq!(ticks, want_ticks, "{item:#x}: {bytes}'s ticks");
                }
            }
        }
    }

    /// The window writes the work block the status screen's own trace (`ip`)
    /// reads: the picture's steps left count down through the fly, and
    /// `St_get_file`'s routine, sub and slide count are there from the fade's
    /// end (`file_pickup_201`'s `4,3` from 361) to the take, which leaves sub
    /// 6 behind it.
    #[test]
    fn the_get_item_window_writes_the_status_screens_work() {
        use crate::game::status2::Input;
        let open = |item: i64| {
            let mut game = GameState::default();
            game.is_re2_room = true;
            game.re2_status_work.cursor = 3;
            let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, item, 1, 154, 1, 0];
            let mut host = GameHost { game: &mut game };
            host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
            let action = game.room_actions[8].unwrap();
            game.fire_re2_area(action);
            game
        };
        let run = |game: &mut GameState, input: Input| {
            let mut seen: Vec<(String, usize)> = Vec::new();
            for _ in 0..60 {
                if game.re2_item_get.is_none() {
                    break;
                }
                game.tick_re2_item_get(input);
                let work = game.re2_status_work;
                let bytes = format!("{} {}", work.routine, work.items_trace());
                match seen.last_mut() {
                    Some((last, ticks)) if *last == bytes => *ticks += 1,
                    _ => seen.push((bytes, 1)),
                }
            }
            seen
        };
        let states = |list: &[(&str, usize)]| -> Vec<(String, usize)> {
            list.iter().map(|&(b, n)| (b.to_string(), n)).collect()
        };

        let mut game = open(0x23);
        let mut seen = Vec::new();
        for _ in 0..7 {
            game.tick_re2_item_get(Input::default());
        }
        assert_eq!(game.re2_status_work.items_trace(), "1,0,0,0,0,0,0,0");
        game.message.set_menu_choice_id(0);
        game.message.active = false;
        for _ in 0..20 {
            game.tick_re2_item_get(Input::default());
            let work = game.re2_status_work;
            seen.push((work.sub, work.step));
        }
        // The first slot's fly is 13 steps of the 18 ticks.
        let mut want: Vec<(u8, u8)> = (0..=13).rev().map(|step| (2, step)).collect();
        want.extend([(2, 0); 4]);
        want.extend([(3, 0), (0, 0)]);
        assert_eq!(seen, want);

        let mut game = open(0x6B);
        let mut want = states(&[("0 0,0,0,0,3,0,0,0", 5), ("0 0,0,0,0,0,0,0,0", 5)]);
        want.push(("4 3,0,0,0,0,0,0,0".to_string(), 1));
        want.extend((1..=11).map(|count| (format!("4 3,{count},0,0,0,0,0,0"), 1)));
        want.push(("4 0,0,0,0,0,0,0,0".to_string(), 38));
        assert_eq!(run(&mut game, Input::default()), want);
        let cancel = Input {
            cancel: true,
            ..Input::default()
        };
        game.tick_re2_item_get(cancel);
        assert_eq!(game.re2_status_work.items_trace(), "6,0,0,0,0,0,0,0");
        game.message.active = false;
        assert_eq!(
            run(&mut game, Input::default()),
            states(&[("0 6,0,0,0,0,0,0,0", 1), ("1 6,0,0,0,0,0,0,0", 10)])
        );
    }

    /// The get-item window for the item area `ops` sets, run until its
    /// check has shown the question or a refusal.
    fn item_window(game: &mut GameState, item: i64, amount: i64) {
        let ops = [
            8, 2, 49, 0, 0, -100, -100, 200, 200, item, amount, 154, 1, 0,
        ];
        let mut host = GameHost { game: &mut *game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        for _ in 0..7 {
            game.tick_re2_item_get(crate::game::status2::Input::default());
        }
        assert!(game.message.active);
    }

    fn stacks(slots: &[(u8, u8)]) -> Vec<crate::game::InventoryItem> {
        slots
            .iter()
            .map(|&(id, quantity)| crate::game::InventoryItem { id, quantity })
            .collect()
    }

    /// The get-item window's `fg_status` bit from the first tick of its
    /// close: up through the eighth, down on the ninth, and the window gone
    /// on the tenth. The bank never holds it.
    fn window_bit_through_the_close(game: &mut GameState) {
        use crate::game::status2::Input;
        let window = |game: &mut GameState| GameHost { game }.flag(STATUS_BANK, STATUS_WINDOW);
        let get = game.re2_item_get.unwrap();
        assert_eq!(
            (get.phase, get.ticks),
            (crate::game::Re2ItemGetPhase::Close, 0)
        );
        for _ in 0..8 {
            assert!(window(game));
            game.tick_re2_item_get(Input::default());
        }
        assert!(window(game), "the close's eighth tick");
        game.tick_re2_item_get(Input::default());
        assert!(game.re2_item_get.is_some() && !window(game));
        game.tick_re2_item_get(Input::default());
        assert!(game.re2_item_get.is_none() && !window(game));
        assert!(!game.re2.flag(STATUS_BANK, STATUS_WINDOW));
    }

    /// A script that asks for the status screen or the map reads
    /// `fg_status`'s `0x8000` up in the same pass (`Sce_Status`, `Sce_84`).
    #[test]
    fn a_scripts_status_request_raises_the_status_bit_at_once() {
        let window = |game: &mut GameState| GameHost { game }.flag(STATUS_BANK, STATUS_WINDOW);
        let mut game = GameState::default();
        game.is_re2_room = true;
        assert!(!window(&mut game));
        game.re2_status_request = true;
        assert!(window(&mut game));
        game.re2_status_request = false;
        game.request_re2_script_map(0);
        assert!(window(&mut game));
        // Up while the screen it asked for is: the item page, or the box.
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.open_re2_items();
        assert!(window(&mut game));
        game.re2_items = None;
        assert!(!window(&mut game));

        // A script's own write of the bit stands until `Game_loop` takes
        // it, and leaves the bank alone; lowering it takes it back.
        let mut game = GameState::default();
        game.is_re2_room = true;
        GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, 0);
        assert!(!game.re2_status_raised && !window(&mut game));
        GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, 1);
        assert!(game.re2_status_raised && window(&mut game));
        assert!(!game.re2_status_request && game.re2.sounds.is_empty());
        assert!(!game.re2.flag(STATUS_BANK, STATUS_WINDOW));
        GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, 0);
        assert!(!game.re2_status_raised && !window(&mut game));
        // `Set`'s 7 turns it over: twice leaves it as it was.
        GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, 7);
        assert!(game.re2_status_raised);
        GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, 7);
        assert!(!game.re2_status_raised);
        // The map key's press isn't the bit until `Game_loop` has tested it,
        // after the scripts: a script's write on that tick stands.
        game.request_re2_key_map(false);
        game.re2_status_start = true;
        assert!(!window(&mut game), "the scripts don't see the key");
        GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, 1);
        assert!(game.re2_status_raised);
        // `Sce_Status` raised the bit and no more: nothing is raised under
        // it, and a `Set` after it in the pass takes it back.
        for op in [7, 0] {
            let mut game = GameState::default();
            game.is_re2_room = true;
            game.re2_status_request = true;
            GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, 1);
            assert!(!game.re2_status_raised && window(&mut game));
            GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, op);
            assert!(!game.re2_status_request && !window(&mut game), "op {op}");
        }
        // A status task with a screen of its own keeps the bit: a script's
        // map, or a page that is up.
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.request_re2_script_map(0);
        for op in [1, 7, 0] {
            GameHost { game: &mut game }.set_flag(STATUS_BANK, STATUS_WINDOW, op);
            assert!(!game.re2_status_raised && window(&mut game), "op {op}");
        }
        assert!(game.re2_status_request);
    }

    /// `Status`'s start (`0x501BD0`): the Side Pack's flag makes the
    /// inventory ten slots, and Leon's lighter is back in the personal slot
    /// once scenario flag 0xA2 says the G-Virus is gone. Claire's slot is
    /// left alone.
    #[test]
    fn the_status_tasks_start_restores_the_lighter_and_grows_the_inventory() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.inventory_size = 8;
        game.re2.personal_item = [0x52, 1];
        game.start_re2_status_task();
        assert_eq!(game.re2.personal_item, [0x52, 1]);
        assert_eq!(game.inventory_capacity(), 8);
        game.re2.set_flag(SCENARIO_BANK, 0xA2, 1);
        game.re2.set_flag(ITEM_BANK, 0x3F, 1);
        // The status screen's own start, and the get-item window's.
        game.open_re2_items();
        game.init_re2_status();
        assert_eq!(game.re2.personal_item, [0x2F, 1]);
        assert_eq!(game.inventory_capacity(), 10);
        assert_eq!(game.inventory.len(), 10);

        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.personal_item = [0x52, 1];
        game.re2.set_flag(SCENARIO_BANK, 0xA2, 1);
        item_window(&mut game, 0x14, 15);
        assert_eq!(game.re2.personal_item, [0x2F, 1]);

        let mut claire = GameState::default();
        claire.is_re2_room = true;
        claire.re2.set_flag(STATUS_BANK, STATUS_PLAYER, 1);
        claire.re2.set_flag(SCENARIO_BANK, 0xA2, 1);
        claire.re2.personal_item = [0x4E, 1];
        claire.start_re2_status_task();
        assert_eq!(claire.re2.personal_item, [0x4E, 1]);
    }

    /// `St_get_check`'s sub 0x13 (`item_gvirus_60c`): Leon's G-Virus and
    /// Claire's Vaccine go to the personal slot with no question, after a
    /// count of 52 ticks, and whatever the slots hold.
    #[test]
    fn the_personal_slots_item_is_taken_unasked() {
        use crate::game::Re2ItemGetPhase as Phase;
        use crate::game::status2::{Input, Sound};
        let area = |game: &mut GameState, item: i64| {
            let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, item, 1, 16, 2, 0];
            let mut host = GameHost { game: &mut *game };
            host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
            let action = game.room_actions[8].unwrap();
            game.fire_re2_area(action);
        };
        let mut game = GameState::default();
        game.is_re2_room = true;
        let full = vec![(0x26, 1); game.inventory_capacity()];
        game.inventory = stacks(&full);
        game.re2.personal_item = [0x2F, 1];
        area(&mut game, 0x52);
        assert!(GameHost { game: &mut game }.flag(STATUS_BANK, STATUS_WINDOW));
        for _ in 0..7 {
            assert!(game.tick_re2_item_get(Input::default()).is_empty());
        }
        assert_eq!(game.re2_item_get.unwrap().phase, Phase::Wait);
        assert!(!game.message.active, "no question");
        for _ in 0..52 {
            assert!(game.tick_re2_item_get(Input::default()).is_empty());
            assert_eq!(game.re2_item_get.unwrap().phase, Phase::Wait);
            assert_eq!(game.re2_item_get_fly(), None);
        }
        // Sub 0x14: the decide cue and the fly's start for slot 10.
        assert_eq!(game.tick_re2_item_get(Input::default()), [Sound::Decide]);
        assert_eq!(game.re2_item_get.unwrap().phase, Phase::Fly);
        let fly = game.re2_item_get_fly().unwrap();
        assert_eq!([fly.x, fly.y, fly.w, fly.h], [14, 2, 0x70, 0x48]);
        for _ in 0..18 {
            assert!(game.tick_re2_item_get(Input::default()).is_empty());
            assert_eq!(game.re2.personal_item, [0x2F, 1]);
        }
        assert!(game.tick_re2_item_get(Input::default()).is_empty());
        assert_eq!(game.re2.personal_item, [0x52, 1]);
        assert_eq!(game.inventory, stacks(&full), "no slot is touched");
        assert!(game.re2.flag(item_bank(game.id.stage), 16));
        assert_eq!(game.re2_item_get.unwrap().phase, Phase::Shown);
        assert!(game.message.active, "the taken message");
        game.message.active = false;
        assert_eq!(game.tick_re2_item_get(Input::default()), [Sound::Cancel]);
        assert_eq!(game.re2_item_get.unwrap().phase, Phase::Close);
        // The scene that gave it waits on `fg_status`'s `0x8000`, which is
        // up from the open to the close's ninth tick; the bank never holds
        // it.
        window_bit_through_the_close(&mut game);

        // The other character's is an item like any other: Claire is asked
        // for the G-Virus, and takes the Vaccine unasked.
        let claire = || {
            let mut game = GameState::default();
            game.is_re2_room = true;
            game.re2.set_flag(STATUS_BANK, STATUS_PLAYER, 1);
            game
        };
        let mut game = claire();
        item_window(&mut game, 0x52, 1);
        assert_eq!(game.re2_item_get.unwrap().phase, Phase::Ask);
        // A no's count out lowers the bit on the same tick of its close,
        // and takes nothing.
        game.message.set_menu_choice_id(1);
        game.message.active = false;
        for _ in 0..40 {
            if game.re2_item_get.unwrap().phase == Phase::Close {
                break;
            }
            game.tick_re2_item_get(Input::default());
        }
        window_bit_through_the_close(&mut game);
        assert!(game.inventory.iter().all(|slot| slot.id != 0x52));
        assert_eq!(game.re2.personal_item[0], 0);
        assert!(!game.re2.flag(item_bank(game.id.stage), 154));

        // The Vaccine, in the lab: one in the slot whatever the area
        // counts, and its flag in the later stages' bank.
        let mut game = claire();
        game.id = crate::state::RoomId::parse("6151").unwrap();
        game.re2.personal_item = [0x30, 1];
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x4E, 3, 44, 7, 0];
        GameHost { game: &mut game }.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        for _ in 0..7 {
            game.tick_re2_item_get(Input::default());
        }
        assert_eq!(game.re2_item_get.unwrap().phase, Phase::Wait);
        for _ in 0..53 + 19 {
            game.tick_re2_item_get(Input::default());
        }
        assert_eq!(game.re2.personal_item, [0x4E, 1]);
        assert!(game.inventory.iter().all(|slot| slot.id == 0));
        assert!(game.re2.flag(ITEM_BANK_2, 44) && !game.re2.flag(ITEM_BANK, 44));
        let mut game = GameState::default();
        game.is_re2_room = true;
        item_window(&mut game, 0x4E, 1);
        assert_eq!(game.re2_item_get.unwrap().phase, Phase::Ask);
    }

    /// `Set_item` (`0x502820`) with a two-slot weapon: `0x502720` moves
    /// every item two slots down, the weapon takes slots 0 and 1 with its
    /// count in both, and the equipped slot follows its item.
    #[test]
    fn a_two_slot_weapon_is_taken_into_the_first_two_slots() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.inventory = stacks(&[(0x02, 18), (0x01, 1), (0x14, 30)]);
        game.set_equipped(Some(0x02));
        assert_eq!(game.equipped_slot, Some(0));
        item_window(&mut game, 0x0F, 100);
        assert_eq!(
            game.re2_item_get.unwrap().phase,
            crate::game::Re2ItemGetPhase::Ask
        );
        // The question's default is its yes.
        while game.re2_item_get.is_some() {
            game.message.active = false;
            game.tick_re2_item_get(crate::game::status2::Input::default());
        }
        assert_eq!(
            game.inventory,
            stacks(&[(0x0F, 100), (0x0F, 100), (0x02, 18), (0x01, 1), (0x14, 30)])
        );
        assert_eq!(game.re2_marks(), [1, 2, 0, 0, 0]);
        assert_eq!(game.equipped, Some(0x02));
        assert_eq!(game.equipped_slot, Some(2));
        assert_eq!(game.weapon_slot(0x02), Some(2));
    }

    /// `Sce_Item_get` (`0x4E8830`) is `Set_item`: a two-slot weapon goes
    /// to the first two slots, and rounds join no stack. `Sce_Item_lost`
    /// (`0x4E8700`) clears the first slot that holds the item.
    #[test]
    fn the_scripts_give_through_set_item_and_take_a_whole_slot() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.inventory = stacks(&[(0x02, 18), (0x14, 30)]);
        game.set_equipped(Some(0x02));
        let mut host = GameHost { game: &mut game };
        let get = crate::scd2::opcode::by_mnemonic("sce_item_get").unwrap();
        let lost = crate::scd2::opcode::by_mnemonic("sce_item_lost").unwrap();
        host.exec(0, get, &[0x0F, 100]);
        host.exec(0, get, &[0x14, 20]);
        assert_eq!(
            game.inventory,
            stacks(&[(0x0F, 100), (0x0F, 100), (0x02, 18), (0x14, 30), (0x14, 20)])
        );
        assert_eq!(game.equipped_slot, Some(2));
        let mut host = GameHost { game: &mut game };
        host.exec(0, lost, &[0x14]);
        assert_eq!(
            game.inventory,
            stacks(&[(0x0F, 100), (0x0F, 100), (0x02, 18), (0x14, 20)])
        );
    }

    /// `St_get_check` (`0x4FD5C0`) with one slot free: a two-slot weapon
    /// gets message 4 and no question, and stays in the room; a one-slot
    /// item is asked for.
    #[test]
    fn a_two_slot_weapon_with_one_slot_free_is_refused() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let capacity = game.inventory_capacity();
        let held: Vec<(u8, u8)> = (1..capacity).map(|slot| (0x20 + slot as u8, 1)).collect();
        game.inventory = stacks(&held);
        item_window(&mut game, 0x0F, 100);
        assert_eq!(
            game.re2_item_get.unwrap().phase,
            crate::game::Re2ItemGetPhase::Shown
        );
        assert_eq!(
            game.message.id_word(),
            Some(u16::from(MESSAGE_NO_ROOM_WIDE) | 0x40)
        );
        while game.re2_item_get.is_some() {
            game.message.active = false;
            game.tick_re2_item_get(crate::game::status2::Input::default());
        }
        assert_eq!(game.inventory, stacks(&held));
        assert!(game.room_actions[8].is_some(), "the area stays");
        // The message closed by hand above: its "up" bit goes with it.
        game.message.set_menu_choice_id(0);

        item_window(&mut game, 0x14, 30);
        assert_eq!(
            game.re2_item_get.unwrap().phase,
            crate::game::Re2ItemGetPhase::Ask
        );
        assert_eq!(game.message.id_word(), Some(u16::from(MESSAGE_TAKE) | 0x40));
    }

    /// The get-item window's close ends in `St_exit`, whose
    /// `BYTE_0098f07b` has that tick's `Swap_Cbuff` load the room's view
    /// again: on the close's eighth tick, as `Cut_no` comes back.
    #[test]
    fn the_get_item_windows_close_loads_the_view_as_the_cut_comes_back() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        while game
            .re2_item_get
            .is_some_and(|get| get.phase != crate::game::Re2ItemGetPhase::Close)
        {
            game.tick_re2_item_get(crate::game::status2::Input::default());
            game.message.active = false;
            assert!(
                !std::mem::take(&mut game.re2.bg_load),
                "no load before the close"
            );
        }
        // `St_get_item`'s take wrote the area's first data word, the item,
        // to variable 3.
        assert_eq!(game.re2.vars[VAR_TAKEN_ITEM], 0x14);
        let mut loads = Vec::new();
        while game.re2_item_get.is_some() {
            game.tick_re2_item_get(crate::game::status2::Input::default());
            loads.push((
                std::mem::take(&mut game.re2.bg_load),
                game.re2_item_get_cut(3),
            ));
        }
        let load = loads.iter().position(|&(load, _)| load);
        assert_eq!(load, Some(7), "the close's eighth tick");
        assert_eq!(loads.iter().filter(|&&(load, _)| load).count(), 1);
        assert_eq!(loads[7].1, 3, "the tick the cut comes back");
        assert_eq!(loads[6].1, 0);
    }

    #[test]
    fn the_get_item_windows_game_frames_move_the_effects() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x14, 30, 154, 1, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        let mut frames = Vec::new();
        while game.re2_item_get.is_some() {
            frames.push(game.re2_item_get_effects_frame());
            game.tick_re2_item_get(crate::game::status2::Input::default());
            game.message.active = false;
        }
        // The opening fade's three frames are under `0xFF000000`: only the
        // kinds that carry on through a stop move. The close's last frame is
        // under `0xEF000000`, without `0x10000000`, so every effect moves.
        let shown: Vec<_> = frames.iter().flatten().copied().collect();
        assert_eq!(shown, [true, true, true, false]);
        assert_eq!(frames.first(), Some(&Some(true)));
        assert_eq!(frames.last(), Some(&Some(false)));

        // The pass takes the frame's stop and leaves the bank as it was
        // (`Esp_move`'s kinds under a stop are `esp2`'s own tests).
        for held in [0, 1] {
            let mut state = Re2State::default();
            state.set_flag(STOP_BANK, STOP_EFFECTS, held);
            state.tick_effects_as(held == 0, None, None);
            assert_eq!(state.flag(STOP_BANK, STOP_EFFECTS), held == 1);
        }
    }

    /// A hand-built room with one standing item area in slot 8: `item` with
    /// `flag` and object `model`, the press fired and the window open.
    fn press_item_area(item: u8, flag: u8, model: u8) -> GameState {
        press_item_area_in(item, flag, model, 0, 1)
    }

    /// [`press_item_area`] with the area's action byte, in 1-based `stage`.
    fn press_item_area_in(item: u8, flag: u8, model: u8, action: u8, stage: u8) -> GameState {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.id.stage = stage;
        let (item, flag, model) = (i64::from(item), i64::from(flag), i64::from(model));
        let action = i64::from(action);
        let ops = [
            8, 2, 49, 0, 0, -100, -100, 200, 200, item, 1, flag, model, action,
        ];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        // Ten live objects, to see which one a take clears.
        game.objects.records = vec![
            crate::objects::ObjectRecord {
                flag: 1,
                be_flg: 0x11,
                ..Default::default()
            };
            10
        ];
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        game
    }

    /// The objects whose `Be_flg` a take has cleared.
    fn cleared_objects(game: &GameState) -> Vec<usize> {
        (0..10)
            .filter(|&n| game.objects.record(n).unwrap().be_flg == 0)
            .collect()
    }

    /// Run the file window's ticks until it is in `phase`.
    fn run_to(game: &mut GameState, phase: crate::game::Re2ItemGetPhase) {
        for _ in 0..60 {
            if game.re2_item_get.is_some_and(|get| get.phase == phase) {
                return;
            }
            game.tick_re2_item_get(crate::game::status2::Input::default());
        }
        panic!("the window never reached {phase:?}");
    }

    /// Cancel on the first page, then let message 10 go down; returns the
    /// cues of the ticks after the cancel.
    fn file_it(game: &mut GameState) -> Vec<crate::game::status2::Sound> {
        use crate::game::status2::{Input, Sound};
        run_to(game, crate::game::Re2ItemGetPhase::FileRead);
        for _ in 0..13 {
            game.tick_re2_item_get(Input::default());
        }
        let cancel = Input {
            cancel: true,
            ..Input::default()
        };
        assert_eq!(game.tick_re2_item_get(cancel), [Sound::Cancel]);
        assert!(game.message.active, "message 10 is up");
        game.message.active = false;
        let mut cues = Vec::new();
        while game.re2_item_get.is_some() {
            cues.extend(game.tick_re2_item_get(Input::default()));
        }
        cues
    }

    #[test]
    fn a_file_area_skips_the_question_and_the_inventory() {
        use crate::game::Re2ItemGetPhase;
        let mut game = GameState::default();
        game.is_re2_room = true;
        let capacity = game.inventory_capacity();
        game.inventory = (0..capacity)
            .map(|_| crate::game::InventoryItem { id: 2, quantity: 1 })
            .collect();
        let ops = [8, 2, 49, 0, 0, -100, -100, 200, 200, 0x6B, 1, 94, 2, 0];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let action = game.room_actions[8].unwrap();
        game.fire_re2_area(action);
        let before = game.inventory.clone();
        let mut cuts = Vec::new();
        for _ in 0..6 {
            assert_eq!(game.re2.files[0], 0xFF, "the file goes in on tick 6");
            game.tick_re2_item_get(crate::game::status2::Input::default());
            cuts.push(game.re2_item_get_cut(3));
        }
        assert_eq!(cuts, [3, 3, 3, 3, 3, 0]);
        assert_eq!(game.re2.files[0], 3);
        assert_eq!(
            game.re2_file.blink,
            crate::game::status2::files::Blink::OPEN
        );
        assert_eq!(game.re2_file.x, 0x138);
        assert_eq!(game.re2_item_get.unwrap().phase, Re2ItemGetPhase::FileFade);
        for _ in 0..5 {
            game.tick_re2_item_get(crate::game::status2::Input::default());
            assert!(!game.message.active, "no question");
            assert_eq!(game.re2_item_get_cut(3), 0);
        }
        assert_eq!(game.inventory, before);
    }

    #[test]
    fn closing_the_filed_message_takes_the_area() {
        use crate::game::status2::Sound;
        let mut game = press_item_area(0x6B, 94, 2);
        let cues = file_it(&mut game);
        assert!(cues.contains(&Sound::Cancel));
        assert!(game.re2.flag(crate::scd2::host::ITEM_BANK, 94));
        assert_eq!(cleared_objects(&game), [2], "only the area's object goes");
        assert_eq!(game.objects.record(2).unwrap().flag, 0);
        assert_eq!(game.objects.record(3).unwrap().flag, 1);
        assert_eq!(game.room_actions[8].unwrap().sce, SCE_AUTO);
        assert!(game.inventory.is_empty());
        // The window closed as the item path's does, and a second press
        // finds nothing.
        assert!(game.re2.door_key_stop);
        assert!(game.re2_item_get.is_none());
    }

    #[test]
    fn the_window_names_its_item_to_the_message_a_file_too() {
        // `Sce_Item`: `Mess_item = *area`, which message 10's name tag reads.
        for item in [0x1E, 0x6B, 0x71] {
            let game = press_item_area(item, 94, 2);
            let named = game.state_bytes[usize::from(crate::game::STATE_BYTE_SELECTED_ITEM)];
            assert_eq!(named, item);
        }
    }

    #[test]
    fn the_filed_message_shows_the_files_name() {
        use crate::game::status2::Input;
        use crate::message::MessageInput;
        use crate::pack::{Pack, PackWriter};
        // Message 10 is its name tag and a letter; file 3's name two more.
        let language = "MESSAGE_0A = \"\\x06\\x00\\x1D\"\nITEM_6B_NAME = \"\\x1E\\x1F\"\n";
        let mut writer = PackWriter::new();
        writer
            .add("language/en-US.txt", language.as_bytes().to_vec())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let text = crate::text::Text::load(&pack, None);
        let name = text.decode(&[0x1E, 0x1F]);
        assert_eq!(name.chars().count(), 2);

        let mut game = press_item_area(0x6B, 94, 2);
        run_to(&mut game, crate::game::Re2ItemGetPhase::FileRead);
        for _ in 0..13 {
            game.tick_re2_item_get(Input::default());
        }
        let cancel = Input {
            cancel: true,
            ..Input::default()
        };
        game.tick_re2_item_get(cancel);
        assert!(game.message.active, "message 10 is up");
        let room = crate::state::RoomState::default();
        for _ in 0..40 {
            game.update_message(MessageInput::default(), &room, &text);
        }
        assert!(game.message.active);
        let shown = game.message.page_lines(&text).concat();
        assert!(shown.starts_with(&name), "{shown:?} names {name:?}");
        assert_eq!(shown.chars().count(), 3);
        // The inventory's chosen item is another thing, and stays.
        assert_eq!(game.selected_item, None);
    }

    #[test]
    fn a_file_whose_object_is_0xff_clears_no_object() {
        // `St_get_file` sub 6: `if (object != 0xff) pOm[object * 0x7e] = 0`.
        let mut game = press_item_area(0x71, 25, 0xFF);
        file_it(&mut game);
        assert_eq!(game.re2.files[0], 9);
        assert!(game.re2.flag(crate::scd2::host::ITEM_BANK, 25));
        assert_eq!(cleared_objects(&game), Vec::<usize>::new());
        assert_eq!(game.room_actions[8].unwrap().sce, SCE_AUTO);
    }

    #[test]
    fn a_file_in_stage_5_raises_its_flag_in_fg_item_2() {
        // `St_get_file`: `scd_var_stage < 4` picks `fg_item`, else `fg_item_2`.
        let mut game = press_item_area_in(0x73, 125, 0xFF, 0, 5);
        file_it(&mut game);
        assert!(game.re2.flag(crate::scd2::host::ITEM_BANK_2, 125));
        assert!(!game.re2.flag(crate::scd2::host::ITEM_BANK, 125));
        // The area is gone, and a script's `Item_aot_set` of it finds it taken.
        assert_eq!(game.room_actions[8].unwrap().sce, SCE_AUTO);
        assert_eq!(super::item_bank(4), crate::scd2::host::ITEM_BANK);
        assert_eq!(super::item_bank(5), crate::scd2::host::ITEM_BANK_2);
    }

    #[test]
    fn a_file_kills_its_twinkle_even_with_object_0xff() {
        // `Esp_kill(5, ((action >> 5) & 3) * 8 + 7, object)`: outside the
        // object test, and no `.max(1)`: action 0x80 is row 7.
        let mut game = press_item_area_in(0x71, 25, 3, 0x80, 1);
        game.re2.effects.test_enter_room_with(5, 7);
        let on_3 = game
            .re2
            .effects
            .call_on_object(5, 7, 0, 3, [0, 0, 0])
            .unwrap();
        let on_4 = game
            .re2
            .effects
            .call_on_object(5, 7, 0, 4, [0, 0, 0])
            .unwrap();
        file_it(&mut game);
        assert!(
            !game.re2.effects.test_live(on_3),
            "its object's twinkle goes"
        );
        assert!(game.re2.effects.test_live(on_4), "another object's stays");
    }

    #[test]
    fn a_file_from_aot_on_goes_to_the_file_list() {
        // Room 115's diary: a one-unit area, set on by the script.
        let mut game = press_item_area(0x68, 20, 7);
        file_it(&mut game);
        assert_eq!(game.re2.files[0], 0);
        assert!(game.re2.flag(crate::scd2::host::ITEM_BANK, 20));
        assert!(game.inventory.is_empty());
    }

    /// Room 208's darkroom: the film's event 9 (`main_09`) drops the film and
    /// turns on photo A's area 6, which waits at (20000, 20000) with object
    /// 0xFF and action 0. The photo is file `0x73 - 0x68` = 11, and its
    /// take writes the area's item to variable 3 (`WORD_0098eaea`) and
    /// raises `fg_item` 125, with no object and no inventory slot.
    #[test]
    fn a_developed_photo_goes_to_the_file_list() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.id.stage = 2;
        game.inventory = stacks(&[(0x02, 18), (0x01, 1), (0x44, 1)]);
        game.objects.records = vec![
            crate::objects::ObjectRecord {
                flag: 1,
                be_flg: 0x11,
                ..Default::default()
            };
            10
        ];
        exec(
            &mut game,
            "item_aot_set",
            &[
                6, 2, 49, 0, 0, 20000, 20000, 1000, 1000, 0x73, 1, 125, 0xFF, 0,
            ],
        );
        exec(&mut game, "sce_item_lost", &[0x44]);
        exec(&mut game, "aot_on", &[6]);
        assert!(game.re2_item_get.is_some(), "the window opens at once");
        assert_eq!(game.inventory, stacks(&[(0x02, 18), (0x01, 1)]));
        file_it(&mut game);
        assert_eq!(game.re2.files[0], 11);
        assert_eq!(game.re2.files[1], NO_FILE);
        assert_eq!(game.re2.vars[VAR_TAKEN_ITEM], 0x73);
        assert!(game.re2.flag(crate::scd2::host::ITEM_BANK, 125));
        assert_eq!(cleared_objects(&game), Vec::<usize>::new());
        assert_eq!(game.room_actions[6].unwrap().sce, SCE_AUTO);
        assert_eq!(game.inventory, stacks(&[(0x02, 18), (0x01, 1)]));
    }

    /// `St_init02`'s file case sets the sprites up on the window's sixth tick
    /// and draws nothing; its sub 3 draws through `St_disp_file` from the
    /// next tick, so a tall picture (photo A, file 11, 0x90 rows) is 0x10
    /// rows up on the two ticks after the set-up, one per draw buffer, and
    /// in place from the third (`file_photo_208`'s 470 and 471).
    #[test]
    fn a_tall_pick_up_is_raised_on_the_two_draws_after_its_set_up() {
        use crate::game::status2::files::{PICTURE_Y, PageTexture};
        let mut game = press_item_area(0x73, 125, 0xFF);
        for _ in 0..6 {
            game.tick_re2_item_get(crate::game::status2::Input::default());
        }
        assert_eq!(game.re2.files[0], 11, "the set-up's tick");
        assert_eq!(game.re2_item_get_page(), None);
        let mut ys = Vec::new();
        for _ in 0..3 {
            game.tick_re2_item_get(crate::game::status2::Input::default());
            let page = game.re2_item_get_page().unwrap();
            let picture = page
                .iter()
                .find(|sprite| sprite.texture == PageTexture::Chunk(1))
                .unwrap();
            ys.push(picture.y);
        }
        assert_eq!(ys, [PICTURE_Y - 0x10, PICTURE_Y - 0x10, PICTURE_Y]);
    }

    #[test]
    fn an_item_area_still_asks() {
        let mut game = press_item_area(0x47, 104, 0xFF);
        for _ in 0..7 {
            game.tick_re2_item_get(crate::game::status2::Input::default());
        }
        assert!(game.message.active);
        assert_eq!(
            game.re2_item_get.unwrap().phase,
            crate::game::Re2ItemGetPhase::Ask
        );
        assert_eq!(game.re2.files, [NO_FILE; FILE_SLOTS]);
    }

    #[test]
    fn an_area_on_a_body_moves_with_it() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        // `Super` 0xC0: relative to the player, as room 103's key (0xC2) is
        // to zombie Brad in enemy slot 0.
        let ops = [
            8, 2, 49, 0, 0xC0, -1000, -1000, 2000, 2000, 0x53, 1, 156, 255, 1,
        ];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let zone = game.room_actions[8].unwrap().zone;
        game.entities[0].pos = [5000, 0, 5000];
        let (gate, moved) = game.re2_area_gate(8, zone);
        assert!(gate.contains(moved, 5500, 5500, 0));
        assert!(!gate.contains(moved, 500, 500, 0));
        assert_eq!(gate.parent, Some(0xC0));
        // Without bit 0x80 the area stays where the script put it.
        let ops = [
            9, 2, 49, 0, 0x40, -1000, -1000, 2000, 2000, 0x53, 1, 156, 255, 1,
        ];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let zone = game.room_actions[9].unwrap().zone;
        let (gate, moved) = game.re2_area_gate(9, zone);
        assert_eq!(moved, zone);
        assert!(gate.contains(moved, 500, 500, 0));
    }

    #[test]
    fn aot_reset_gives_an_item_new_operands_and_keeps_its_action() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        // Room 103's key: the enemies' area (0x32) until Brad dies, then the
        // player's (0x31).
        let ops = [
            8, 2, 50, 0, 0xC2, -1000, -1000, 2000, 2000, 0x53, 1, 156, 255, 1,
        ];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x4E).unwrap(), &ops);
        let reset = [8, 2, 49, 83, 0, 1, 0, 156, 0];
        host.exec(0, crate::scd2::opcode::lookup(0x46).unwrap(), &reset);
        let action = game.room_actions[8].unwrap();
        assert_eq!(action.kind, RoomActionKind::Item);
        assert_eq!(action.params[..5], [83, 1, 156, 255, 1]);
        assert_eq!(game.re2.gates[8].parent, Some(0xC2));
    }

    /// Room 610's Base Vaccine: `item_aot_set` with no kind, then `aot_reset`
    /// makes it the item, whose object and action are still the first's, so
    /// the take clears object 2 and not object 0.
    #[test]
    fn an_item_set_with_no_kind_keeps_its_object_for_the_reset() {
        let mut game = GameState::default();
        let mut run = |mnemonic: &str, ops: &[i64]| run_op_for_test(&mut game, mnemonic, ops);
        run(
            "item_aot_set",
            &[
                5, 0, 49, 0, 0, -14924, -18934, 1690, 1170, 81, 1, 17, 2, 160,
            ],
        );
        run("aot_reset", &[5, 0, 0, 0, 0, 0, 0, 0, 0]);
        run("aot_reset", &[5, 2, 49, 81, 0, 1, 0, 17, 0]);
        let area = game.room_actions[5].unwrap();
        assert_eq!(area.kind, RoomActionKind::Item);
        assert_eq!(area.params[..5], [81, 1, 17, 2, 160]);
    }

    #[test]
    fn aot_reset_moves_a_doors_next_position() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        // Room 403's door 1, the lift down to 404, and `main_12`'s reset.
        let ops = [
            1, 1, 81, 4, 0, -27119, -27068, 1700, 1830, -12470, 0, -830, 1024, 3, 4, 2, 0, 40, 5,
            0, 0, 0, 0,
        ];
        let mut host = GameHost { game: &mut game };
        host.exec(0, crate::scd2::opcode::lookup(0x3B).unwrap(), &ops);
        let reset = [1, 1, 65, 26, 208, 0, 0, 184, 251];
        host.exec(0, crate::scd2::opcode::lookup(0x46).unwrap(), &reset);
        let door = game.doors[1].as_ref().unwrap();
        assert_eq!(door.next_pos, [-12262, 0, -1096]);
        assert_eq!(door.next_angle, 1024);
        assert_eq!(door.next_room, 4);
    }

    #[test]
    fn the_banks_reach_every_flg_addr_entry() {
        let mut state = Re2State::default();
        state.set_flag(33, 2, 1);
        state.set_flag(35, 4, 1);
        state.set_flag(39, 0, 1);
        assert!(state.flag(33, 2) && state.flag(35, 4) && state.flag(39, 0));
        assert!(!state.flag(40, 0));
        state.set_flag(40, 0, 1);
        assert!(!state.flag(40, 0));
    }

    #[test]
    fn a_save_keeps_the_map_banks() {
        let mut state = Re2State::default();
        for (bank, index) in [(9, 0x1F), (32, 1), (33, 2), (35, 4), (34, 7), (31, 3)] {
            state.set_flag(bank, index, 1);
        }
        state.vars[5] = 77;
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.banks, state.banks);
        assert_eq!(loaded.vars[5], 77);
        // A save from before them loads with banks 32 to 39 clear.
        let mut old = Re2State::default();
        old.set_flag(33, 5, 1);
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_MAP]).unwrap();
        assert!(
            old.banks[SAVE_BANKS..]
                .iter()
                .flatten()
                .all(|&word| word == 0)
        );
        assert_eq!(old.banks[..SAVE_BANKS], state.banks[..SAVE_BANKS]);
        assert_eq!(old.vars[5], 77);
    }

    /// Sherry in `splayer_work` with `Type` `type_hi << 8`, the task's work.
    fn place_sherry(game: &mut GameState, type_hi: i64) {
        exec(
            game,
            "sce_em_set",
            &[
                0, 255, 69, 0, type_hi, 0, 32, 0, 255, -16641, 0, -23700, 2336, 0, 0,
            ],
        );
        exec(game, "work_set", &[WK_SPLAYER, 0]);
    }

    fn splayer(game: &GameState) -> &Character {
        game.re2.characters.0[SPLAYER_SLOT].as_deref().unwrap()
    }

    /// `Work_set` indexes `enemy_work` with a signed byte: room 501's
    /// `work_set(3, 255)` is `enemy_work[-1]`, `splayer_work`, and `-2` is
    /// `player_work`.
    #[test]
    fn work_set_reaches_the_partner_and_the_player_below_enemy_work() {
        let mut game = GameState::default();
        exec(&mut game, "work_set", &[WK_ENEMY, 255]);
        assert!(matches!(game.re2.work[0], Work::Other), "no partner");
        place_sherry(&mut game, 0);
        exec(&mut game, "work_set", &[WK_ENEMY, 255]);
        assert!(matches!(game.re2.work[0], Work::Character(c) if usize::from(c) == SPLAYER_SLOT));
        exec(&mut game, "work_set", &[WK_ENEMY, 254]);
        assert!(matches!(game.re2.work[0], Work::Player));
        exec(&mut game, "work_set", &[WK_ENEMY, 200]);
        assert!(matches!(game.re2.work[0], Work::Other));
    }

    #[test]
    fn sce_em_set_leaves_its_start_words_in_the_partners_timers() {
        // Room 216's Ada: `Timer0` and `Timer1` hold 777 and 72 in the original.
        let mut game = GameState::default();
        exec(
            &mut game,
            "sce_em_set",
            &[
                0, 255, 65, 0, 8, 0, 31, 0, 255, 20000, 20000, 20000, 3072, 777, 72,
            ],
        );
        let partner = splayer(&game).partner.as_deref().unwrap();
        assert_eq!((partner.timer0, partner.timer1), (777, 72));
    }

    /// Room 30B's `main_00` with Ada playing: Leon as a scene character, em
    /// 0x50 in slot 255 (`EM050`). He isn't the partner (`_Spl` runs
    /// `Spl_Auto` only for Sherry and Ada) and has nothing of his own to run
    /// (`Spl_in` 0x50 is `nullsub_1`).
    #[test]
    fn sce_em_set_places_leon_as_em_0x50() {
        let mut game = GameState::default();
        game.re2.pl_id = crate::game::pl_change2::ADA;
        exec(
            &mut game,
            "sce_em_set",
            &[
                0, 255, 80, 0, 64, 0, 0, 0, 255, -13864, 0, -5649, 1000, 770, 4,
            ],
        );
        let leon = splayer(&game);
        assert_eq!((leon.id, leon.model), (0x50, 0x50));
        assert!(leon.zombie.is_none());
        assert_eq!(leon.body.pos, [-13864, 0, -5649]);
        assert!(!game.re2.partner_bit());
    }

    #[test]
    fn plc_ret_hands_a_scene_sherry_to_spl_auto() {
        let mut game = GameState::default();
        place_sherry(&mut game, 0x50);
        exec(&mut game, "plc_ret", &[]);
        let sherry = splayer(&game);
        assert_eq!(sherry.kind, 0);
        assert_eq!(sherry.work.routine, [1, 0, 0, 0]);
        assert!(sherry.partner.is_some());
        assert_eq!(
            plc_ret_kind(0x01, 0x5C12),
            0x0C12,
            "a player keeps the low nibble"
        );
    }

    /// `Plc_ret` clears `Type`'s 0x4000 and 0x1000 on any work: on an enemy
    /// that is `work.kind`, which `zombie2::kind()` reads (room 204's licker,
    /// placed with 0x4510).
    #[test]
    fn plc_ret_clears_an_enemys_type_too() {
        let mut game = GameState::default();
        let licker = [
            0, 1, 0x22, 16, 69, 0, 14, 0, 61, 32000, -5700, 32000, 1024, 0, 0,
        ];
        exec(&mut game, "sce_em_set", &licker);
        exec(&mut game, "work_set", &[WK_ENEMY, 1]);
        exec(&mut game, "plc_ret", &[]);
        let licker = game.re2.characters.0[1].as_ref().unwrap();
        assert_eq!(licker.work.kind, 0x0510);
        assert_eq!(licker.kind & 0x5000, 0);
        // And the partner's, in both fields.
        place_sherry(&mut game, 0x50);
        exec(&mut game, "plc_ret", &[]);
        let sherry = splayer(&game);
        assert_eq!((sherry.kind, sherry.work.kind & 0x5000), (0, 0));
    }

    /// `Plc_ret` on the player clears `Type`'s high nibble, so a scene that
    /// froze the player with `KIND_NOT_MOVED` hands it back to the pad.
    #[test]
    fn plc_ret_on_the_player_clears_its_type_high_nibble() {
        let mut game = GameState::default();
        game.re2.player.kind = crate::player2::KIND_NOT_MOVED | 0x0C00;
        exec(&mut game, "work_set", &[WK_PLAYER, 0]);
        exec(&mut game, "plc_ret", &[]);
        assert_eq!(game.re2.player.kind, 0x0C00);
    }

    #[test]
    fn splc_sce_and_splc_ret_swap_her_between_script_and_partner() {
        let mut game = GameState::default();
        game.re2.partner_life = 120;
        place_sherry(&mut game, 4);
        game.re2.set_partner_bit(true);
        if let Some(sherry) = game.re2.characters.0[SPLAYER_SLOT].as_deref_mut() {
            sherry.work.routine = [1, 0, 0, 0];
            sherry.partner.as_deref_mut().unwrap().state = crate::partner2::STATE_LOST;
        }
        exec(&mut game, "splc_sce", &[]);
        assert!(!game.re2.partner_bit());
        let sherry = splayer(&game);
        assert_eq!(sherry.work.routine, [4, 6, 0, 0]);
        assert_eq!(sherry.kind, 0x5000);
        assert_eq!(
            (sherry.work.neck.flags, sherry.work.neck.target),
            (0x92, None)
        );
        let partner = sherry.partner.as_deref().unwrap();
        assert_eq!((partner.life, partner.max_life), (-1, -1));
        exec(&mut game, "splc_ret", &[]);
        assert!(game.re2.partner_bit());
        let sherry = splayer(&game);
        assert_eq!(sherry.work.routine, [1, 0, 0, 0]);
        assert_eq!(sherry.kind, 0x0400);
        assert_eq!(
            (sherry.work.neck.flags, sherry.work.neck.target),
            (0, Some(0))
        );
        let partner = sherry.partner.as_deref().unwrap();
        assert_eq!((partner.life, partner.max_life), (120, 200));
        assert_eq!(partner.state & crate::partner2::STATE_LOST, 0, "not lost");
    }

    #[test]
    fn sce_heal_fills_the_players_life_and_ends_the_poison() {
        let mut game = GameState::default();
        game.max_health = 200;
        game.entities[0].health = 111;
        game.re2.player.poisoned = true;
        game.re2.player.poison_timer = 12;
        exec(&mut game, "sce_heal", &[]);
        assert_eq!(game.entities[0].health, 200);
        assert!(!game.re2.player.poisoned);
        assert_eq!(game.re2.player.poison_timer, 0);
    }

    /// Rooms 408 and 60A: `if (poison_ck()) { ...; poison_clr(); }`.
    #[test]
    fn poison_ck_holds_only_while_poisoned_and_poison_clr_cures() {
        let ck = crate::scd2::opcode::by_mnemonic("poison_ck").unwrap();
        let mut game = GameState::default();
        game.entities[0].health = 111;
        assert!(
            GameHost { game: &mut game }.exec(0, ck, &[]) == Step::False,
            "healthy: the condition fails"
        );
        game.re2.player.poisoned = true;
        game.re2.player.poison_timer = 12;
        game.re2.player.routine = [1, 1, 2, 0];
        assert!(GameHost { game: &mut game }.exec(0, ck, &[]) != Step::False);
        exec(&mut game, "poison_clr", &[]);
        assert!(!game.re2.player.poisoned);
        assert_eq!(game.re2.player.poison_timer, 0);
        assert_eq!(game.re2.player.routine, [1, 0, 0, 0]);
        assert_eq!(game.entities[0].health, 111, "the life stays");
        assert!(GameHost { game: &mut game }.exec(0, ck, &[]) == Step::False);
    }

    /// Room 401's `sce_item_ck_lost(31, 1)` and room 601's `(98, 1)`.
    #[test]
    fn sce_item_ck_lost_takes_its_uses_from_the_item() {
        use crate::game::InventoryItem;
        let stack = |id, quantity| InventoryItem { id, quantity };
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.inventory = vec![stack(2, 18), stack(31, 2), stack(98, 1)];
        exec(&mut game, "sce_item_ck_lost", &[31, 1]);
        assert_eq!(game.inventory, [stack(2, 18), stack(31, 1), stack(98, 1)]);
        exec(&mut game, "sce_item_ck_lost", &[31, 1]);
        assert_eq!(game.inventory, [stack(2, 18), stack(98, 1)]);
        exec(&mut game, "sce_item_ck_lost", &[31, 1]);
        assert_eq!(game.inventory, [stack(2, 18), stack(98, 1)], "not held");
    }

    /// Room 60A's `sce_81(1, 0)`: any left in the weapon in hand. Each of the
    /// seven comparisons is the held slot's count against the byte; another
    /// passes, and nothing in hand counts as 0.
    #[test]
    fn sce_81_compares_the_count_of_the_slot_in_hand() {
        use crate::game::InventoryItem;
        let op = crate::scd2::opcode::by_mnemonic("sce_81").unwrap();
        let mut game = GameState::default();
        game.inventory = vec![
            InventoryItem {
                id: 2,
                quantity: 18,
            },
            InventoryItem {
                id: 0x10,
                quantity: 5,
            },
        ];
        game.equipped_slot = Some(1);
        let passes = |game: &mut GameState, mode: i64, value: i64| {
            GameHost { game }.exec(0, op, &[mode, value]) != Step::False
        };
        // The slot in hand holds 5: each comparison below, at, and above it.
        for (mode, expected) in [
            (0, [false, true, false]),
            (1, [true, false, false]),
            (2, [true, true, false]),
            (3, [false, false, true]),
            (4, [false, true, true]),
            (5, [true, false, true]),
            (7, [true, true, true]),
        ] {
            for (value, expected) in [4, 5, 6].into_iter().zip(expected) {
                assert_eq!(passes(&mut game, mode, value), expected, "{mode}, {value}");
            }
        }
        // 6: a bit in common.
        assert!(passes(&mut game, 6, 4));
        assert!(!passes(&mut game, 6, 2));
        // Room 60A's: spent, then nothing in hand.
        assert!(passes(&mut game, 1, 0));
        game.inventory[1].quantity = 0;
        assert!(!passes(&mut game, 1, 0));
        game.inventory[1].quantity = 5;
        game.equipped_slot = None;
        assert!(!passes(&mut game, 1, 0));
        assert!(passes(&mut game, 0, 0));
    }

    #[test]
    fn heal_partner_restores_200() {
        let mut game = GameState::default();
        place_sherry(&mut game, 4);
        game.re2.partner_life = 50;
        game.re2.partner_poisoned = true;
        if let Some(sherry) = game.re2.characters.0[SPLAYER_SLOT].as_deref_mut() {
            sherry.partner.as_deref_mut().unwrap().life = 50;
        }
        exec(&mut game, "heal_partner", &[]);
        assert_eq!(game.re2.partner_life, 200);
        assert!(!game.re2.partner_poisoned);
        let partner = splayer(&game).partner.as_deref().unwrap();
        assert_eq!((partner.life, partner.max_life), (200, 200));
    }

    /// `Save_push` keeps the save place (`0x98E9A7`), so a loaded game has
    /// the typewriter's it was saved at. A save from before it leaves the
    /// place its caller set, a new game's.
    #[test]
    fn the_save_place_survives_a_save() {
        let state = Re2State {
            save_place: 1,
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State {
            save_place: 0x0F,
            ..Default::default()
        };
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.save_place, 1);
        let mut old = Re2State {
            save_place: 0x0F,
            ..Default::default()
        };
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_PLACE]).unwrap();
        assert_eq!(old.save_place, 0x0F);
    }

    /// Extreme Battle's stage times are in the saved work (`0x98EF20`,
    /// which `Card_access` reads back for the records), so a game loaded
    /// after a stage's end still has its time. A save from before them
    /// has none.
    #[test]
    fn the_stage_times_survive_a_save() {
        let state = Re2State {
            ex_times: [61, 125, 7],
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.ex_times, [61, 125, 7]);
        let mut old = Re2State {
            ex_times: [1, 2, 3],
            ..Default::default()
        };
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_EX_TIMES]).unwrap();
        assert_eq!(old.ex_times, [0; 3]);
    }

    /// `Save_push` keeps the player's poison and `Load_pop` brings it back;
    /// a save from before it isn't poisoned.
    #[test]
    fn the_players_poison_survives_a_save() {
        let mut state = Re2State {
            sprays: 3,
            ..Default::default()
        };
        state.player.poisoned = true;
        state.player.poison_timer = 17;
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert!(loaded.player.poisoned);
        assert_eq!(loaded.player.poison_timer, 17);
        loaded
            .load_save_bytes(&bytes[..SAVE_LEN_NO_POISON])
            .unwrap();
        assert!(!loaded.player.poisoned);
        assert_eq!((loaded.player.poison_timer, loaded.sprays), (0, 3));
    }

    /// The save list reads EASY's bit from a save's bytes.
    #[test]
    fn a_saves_bytes_say_whether_its_game_is_easy() {
        let mut state = Re2State::default();
        assert!(!easy_in(&state.to_save_bytes()));
        state.start_new_game(true, false, false);
        assert!(easy_in(&state.to_save_bytes()));
        assert!(!easy_in(&[0; 7]));
    }

    /// The title reads a save's place and `fg_status` from its bytes to
    /// choose the prologue a load runs (`Prologue_load`).
    #[test]
    fn a_saves_start_is_its_place_and_status() {
        let mut state = Re2State {
            save_place: 0x10,
            ..Default::default()
        };
        state.banks[usize::from(STATUS_BANK)][0] = 0xC000_0010;
        let bytes = state.to_save_bytes();
        assert_eq!(start_in(&bytes), Some((0x10, 0xC000_0010)));
        assert_eq!(start_in(&bytes[..SAVE_LEN_NO_PLACE]), None);
        // A length no load takes chooses nothing.
        assert_eq!(start_in(&bytes[..SAVE_LEN - 1]), None);
    }

    /// The kills, the clears and `nExtremeLv` are saved; a save from before
    /// them has none.
    #[test]
    fn the_carried_counts_survive_a_save() {
        let state = Re2State {
            kills: 0x123,
            clears: 2,
            extreme_level: 7,
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(
            (loaded.kills, loaded.clears, loaded.extreme_level),
            (0x123, 2, 7)
        );
        let mut old = Re2State {
            kills: 9,
            ..Default::default()
        };
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_COUNTS]).unwrap();
        assert_eq!((old.kills, old.clears, old.extreme_level), (0, 0, 0));
    }

    #[test]
    fn the_save_counts_high_byte_survives_a_save() {
        let state = Re2State {
            saves_high: 2,
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.saves_high, 2);
        let mut old = Re2State {
            saves_high: 5,
            ..Default::default()
        };
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_SAVES_HIGH])
            .unwrap();
        assert_eq!(old.saves_high, 0);
        assert_eq!(saves_high_in(&bytes), 2);
        assert_eq!(saves_high_in(&bytes[..SAVE_LEN_NO_SAVES_HIGH]), 0);
    }

    #[test]
    fn the_sprays_count_survives_a_save() {
        let state = Re2State {
            sprays: 0x102,
            ex_times: [61, 125, 7],
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.sprays, 0x102);
        // A save from before it keeps the rest, and has used none.
        loaded
            .load_save_bytes(&bytes[..SAVE_LEN_NO_SPRAYS])
            .unwrap();
        assert_eq!((loaded.sprays, loaded.ex_times), (0, [61, 125, 7]));
    }

    #[test]
    fn the_partner_life_survives_a_save() {
        let state = Re2State {
            partner_life: 77,
            partner_poisoned: true,
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!((loaded.partner_life, loaded.partner_poisoned), (77, true));
        // A save from before them: the new game's.
        let mut old = Re2State {
            partner_life: 5,
            ..Default::default()
        };
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_PARTNER]).unwrap();
        assert_eq!((old.partner_life, old.partner_poisoned), (200, false));
    }

    /// `St_ck_konamicode` (`0x502CB0`) and `Status`'s entries: up, up,
    /// down, down, left, right, left, right, aim. The first entry raises the
    /// extras word's `0xFFFFFF00`, the second leaves its 0x1 and the gatling
    /// gun's 0x2000; a press of another key starts over, a tick with none
    /// doesn't.
    #[test]
    fn the_konami_code_toggles_the_extras_word() {
        const CODE: [u16; 9] = [
            0x1000, 0x1000, 0x4000, 0x4000, 0x8000, 0x2000, 0x8000, 0x2000, 0x0008,
        ];
        let mut state = Re2State {
            extras: 1,
            ..Default::default()
        };
        let enter = |state: &mut Re2State| {
            for key in CODE {
                state.step_konami_code(key);
                state.step_konami_code(0);
            }
        };
        enter(&mut state);
        assert_eq!(state.extras, 0xFFFF_FF01);
        assert!(state.infinite(3) && state.infinite(0x13) && !state.infinite(0x18));
        assert_eq!(state.konami_pos, 0);
        enter(&mut state);
        assert_eq!(state.extras, 0x2001);
        assert!(state.infinite(0x12) && !state.infinite(3));
        // A wrong key (the action key) partway through starts it over.
        for key in &CODE[..5] {
            state.step_konami_code(*key);
        }
        assert_eq!(state.konami_pos, 5);
        state.step_konami_code(0x80);
        assert_eq!(state.konami_pos, 0);
        // A press of the next key with another counts: only the next key is
        // tested.
        state.step_konami_code(0x1000 | 0x80);
        assert_eq!(state.konami_pos, 1);
    }

    /// The extras word goes in the save, and a save from before it loads
    /// with none of its bits.
    #[test]
    fn the_extras_word_survives_a_save() {
        let state = Re2State {
            extras: 0xFFFF_FF00,
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        assert_eq!(bytes.len(), SAVE_LEN);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.extras, 0xFFFF_FF00);
        let mut old = Re2State {
            extras: 5,
            ..Default::default()
        };
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_EXTRAS]).unwrap();
        assert_eq!(old.extras, 0);
    }

    #[test]
    fn a_script_reaches_the_map_banks() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let mut host = GameHost { game: &mut game };
        host.set_flag(33, 2, 1);
        assert!(host.flag(33, 2));
        assert!(game.re2.flag(33, 2));
    }

    #[test]
    fn the_personal_item_survives_a_save() {
        let state = Re2State {
            personal_item: [0x2F, 1],
            ..Default::default()
        };
        let bytes = state.to_save_bytes();
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.personal_item, [0x2F, 1]);
        // A save from before the slot loads with it empty.
        let mut old = Re2State::default();
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_PERSONAL]).unwrap();
        assert_eq!(old.personal_item, [0, 0]);
    }

    #[test]
    fn the_item_box_survives_a_save() {
        let mut state = Re2State::default();
        state.item_box[0] = [0x14, 15, 0];
        state.item_box[63] = [0x0E, 7, 3];
        let bytes = state.to_save_bytes();
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.item_box, state.item_box);
        // A save from before the box loads with it empty.
        let mut old = Re2State::default();
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_BOX]).unwrap();
        assert_eq!(old.item_box[0], [0; 3]);
    }

    /// Room 200's area 8 is `Sce_Windows` (kind 14), whose box nothing
    /// reaches: event 6's `aot_on 8` asks for game mode 7 with its first byte
    /// plus its third shifted by 4, mode 0 and cut 15, and nothing else.
    #[test]
    fn aot_on_of_sce_windows_requests_game_mode_7() {
        let mut game = GameState::default();
        exec(
            &mut game,
            "aot_set",
            &[8, 14, 49, 1, 0, 0, 0, 1, 1, 0, 0, 15, 0, 0, 0],
        );
        let flags = game.re2.banks;
        exec(&mut game, "aot_on", &[8]);
        assert!(game.re2_computer_request.is_some(), "`Sce_Windows` acts");
        assert!(game.re2_computer.is_none() && !game.message.active);
        assert_eq!(game.re2.banks, flags);
    }

    /// Room 108's area 4 is `Sce_Status` (kind 12), set by
    /// `2c 04 0c 51 00 00` with an empty box and no data: event 7's closing
    /// `aot_on 4` opens the status screen on the next tick, as START does,
    /// and changes nothing else.
    #[test]
    fn aot_on_of_sce_status_opens_the_status_screen() {
        let mut game = GameState::default();
        exec(
            &mut game,
            "aot_set",
            &[4, 0x0c, 0x51, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        let flags = game.re2.banks;
        exec(&mut game, "aot_on", &[4]);
        assert!(game.re2_status_request, "`Sce_Status` acts");
        assert!(game.re2_computer_request.is_none() && !game.message.active);
        assert_eq!(game.re2.banks, flags);
    }

    /// The computer with the Blue Card Key, driven through the game with
    /// confirm held and the card's question answered yes: the card leaves
    /// its slot and the herb after it moves up, 4:70 is raised, and the cut
    /// comes back to the counter's when it exits.
    #[test]
    fn the_computer_takes_the_card_and_releases_the_doors() {
        use crate::game::InventoryItem;
        let mut game = GameState::default();
        game.inventory = [(2, 18), (1, 1), (0x35, 1), (0x26, 1)]
            .map(|(id, quantity)| InventoryItem { id, quantity })
            .to_vec();
        game.equipped_weapon_id = 2;
        game.set_camera_cut(0);
        game.re2_computer = Some(crate::game::computer2::Computer::new(
            0xF0,
            crate::game::computer2::test_strings(),
        ));
        let mut cuts = Vec::new();
        for _ in 0..2000 {
            if game.re2_computer.is_none() {
                break;
            }
            game.re2.key = 0x1000;
            cuts.extend(game.tick_re2_computer());
            // The question closes with its default, yes.
            game.message.active = false;
        }
        assert!(game.re2_computer.is_none());
        let ids: Vec<u8> = game.inventory.iter().map(|stack| stack.id).collect();
        assert_eq!(ids, [2, 1, 0x26]);
        assert_eq!(game.equipped_weapon_id, 2);
        assert!(game.re2.flag(4, 70));
        assert_eq!(cuts, [15, 9, 2, 15, 0]);
        assert_eq!(game.camera.current_cut, 0);
    }

    /// Bank 31 is `fg_key` (`Flg_addr[31] = 0x98ED2C`), the doors' lock bits:
    /// room 200's `set 31:17` is the bit room 20A's door 0 (lock `0x91`)
    /// unlocks, and a door unlocked from 20A's side is the bit room 200 checks.
    #[test]
    fn bank_31_is_the_door_lock_bits() {
        let mut state = Re2State::default();
        state.set_flag(KEY_BANK, 17, 1);
        assert_eq!(state.door_locks, [0x4000, 0]);
        assert_eq!(state.banks[usize::from(KEY_BANK)], [0; 8]);
        state.door_locks[1] |= 0x8000_0000;
        assert!(state.flag(KEY_BANK, 32) && state.flag(KEY_BANK, 17));
        state.set_flag(KEY_BANK, 17, 0);
        assert_eq!(state.door_locks, [0, 0x8000_0000]);

        // An old save's bank 31 bits merge into the locks.
        let mut old = Re2State::default();
        old.banks[usize::from(KEY_BANK)][0] = 0x4000;
        old.door_locks[0] = 0x1;
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&old.to_save_bytes()).unwrap();
        assert_eq!(loaded.door_locks[0], 0x4001);
        assert_eq!(loaded.banks[usize::from(KEY_BANK)], [0; 8]);
    }

    #[test]
    fn files_ride_in_the_save_and_old_saves_load_none() {
        let mut state = Re2State::default();
        assert_eq!(state.files, [NO_FILE; FILE_SLOTS]);
        state.files[0] = 1;
        state.files[23] = 0x18;
        let bytes = state.to_save_bytes();
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert_eq!(loaded.files, state.files);
        // A save from before the files loads holding none.
        let mut old = Re2State {
            files: [3; FILE_SLOTS],
            ..Default::default()
        };
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_FILES]).unwrap();
        assert_eq!(old.files, [NO_FILE; FILE_SLOTS]);
    }

    #[test]
    fn file_set_fills_the_first_free_slot() {
        let mut state = Re2State::default();
        assert_eq!(state.file_set(4), Some(0));
        state.files[1] = 9;
        assert_eq!(state.file_set(5), Some(2));
        state.files = [0; FILE_SLOTS];
        assert_eq!(state.file_set(6), None);
    }

    #[test]
    fn the_new_game_choice_sets_the_flags_and_survives_a_save() {
        let mut state = Re2State::default();
        state.start_new_game(true, false, true);
        assert_eq!(state.banks[0][0], 0x0008_0060);
        assert_eq!(state.banks[usize::from(STATUS_BANK)][0], 0x0400_0000);
        assert!(state.censorship_off && !state.hard_mode);
        let mut hard = Re2State::default();
        hard.start_new_game(false, true, false);
        assert_eq!(hard.banks[0][0], 0);
        let bytes = state.to_save_bytes();
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&bytes).unwrap();
        assert!(loaded.censorship_off && !loaded.hard_mode);
        assert_eq!(loaded.banks[0][0], 0x0008_0060);
        let mut loaded = Re2State::default();
        loaded.load_save_bytes(&hard.to_save_bytes()).unwrap();
        assert!(loaded.hard_mode && !loaded.censorship_off);
        // A save from before the two bytes loads with both clear.
        let mut old = Re2State::default();
        old.load_save_bytes(&bytes[..SAVE_LEN_NO_CHOICE]).unwrap();
        assert!(!old.censorship_off && !old.hard_mode);
    }

    #[test]
    fn a_locked_door_takes_its_key_then_opens() {
        let mut game = GameState::default();
        game.is_re2_room = true;
        let door = Door {
            lock: 0x85,
            key: 0x31,
            re2: Some(Re2Door::default()),
            ..Door::default()
        };
        assert!(!game.try_re2_door_for_test(&door));
        assert_eq!(game.re2.door_locks, [0, 0]);
        game.message.active = false;
        game.add_item(0x31, 1);
        assert!(!game.try_re2_door_for_test(&door));
        assert_ne!(game.re2.door_locks, [0, 0]);
    }

    #[test]
    fn a_member_with_no_state_ends_the_wait_on_it() {
        let mut game = GameState::default();
        let mut host = GameHost { game: &mut game };
        let work = crate::scd2::opcode::lookup(0x2E).unwrap();
        host.exec(0, work, &[4, 0]);
        let cmp = crate::scd2::opcode::lookup(0x3E).unwrap();
        assert_eq!(host.exec(0, cmp, &[0, 12, 3, -5600]), Step::False);
        host.exec(0, work, &[1, 0]);
        // The player's height is 0, not below -5600.
        assert_eq!(host.exec(0, cmp, &[0, 12, 3, -5600]), Step::False);
        assert_eq!(host.exec(0, cmp, &[0, 12, 4, 0]), Step::Next);
    }

    #[test]
    fn an_auto_area_probes_the_body_and_an_action_area_the_reach_point() {
        assert_eq!(probe_flags(0x31), 0x81);
        assert_eq!(probe_flags(0x11), 0xC1);
        assert_eq!(probe_flags(0x01), 0x41);
        assert_eq!(probe_flags(0x21), 0x01);
    }
}
