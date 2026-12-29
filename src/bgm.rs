//! The three-channel BGM state machine and its mixer handoff.
//!
//! The shipped game selects music from the per-stage/room state table
//! ([`crate::game::GameState::room_bgm`]), one row of 32 rooms per row of
//! the original's per-room tables ([`crate::state::RoomId::table_row`]): a
//! mansion room's second visit has a row of its own. On every room load or transition
//! [`update_room_bgm`] resolves the target state, fades the outgoing banks when
//! the group changes, loads the group's three tracks and starts the channels
//! whose enable bits (`0x08`/`0x10`/`0x20`) are set. A door transition runs
//! this only after its animation finishes, so the outgoing room's track keeps
//! playing under the door. `bgmType` (the top two state bits) selects
//! load-and-start (`0`), load-only (`1`), force-restart (`2`) or nothing (`3`).
//!
//! The script opcodes (`bgm_play`, `bgm_stop`, `bgm_restore`, `bgm_stop_all`)
//! mutate the same game state after the scripts run; [`apply_live`] reconciles
//! the engine's mixer with it, so the host never needs the audio device.

use std::collections::{HashMap, HashSet};

use crate::assets;
use crate::audio::{self, Mixer};
use crate::game::{BGM_CHANNELS, BgmChannelState, GameState};
use crate::music;
use crate::pack::{AssetClass, Pack};
use crate::sfx;
use crate::state::RoomId;

/// The original's per-step volume scale (`g_SndDistSteps` and the ramp
/// direction both use it).
const STEP_SCALE: i32 = 0x4E;

/// Arm a volume ramp on channel `channel` (`bgm_volume_ramp`, 0x43; the
/// original's `FUN_004804a0`).
///
/// Only an enabled channel with a loaded bank is ramped. `frames == 0` would
/// fault the original's divide; the port refuses it (documented hardening).
pub fn start_volume_ramp(game: &mut GameState, channel: u8, delta: i8, frames: u8) {
    let index = usize::from(channel);
    if index >= BGM_CHANNELS || frames == 0 {
        return;
    }
    if game.bgm.state & (8u16 << index) == 0 {
        return;
    }
    if game.bgm.channels[index].track.is_none() {
        return;
    }
    game.bgm.ramp = crate::game::VolumeRamp {
        channel,
        direction: (i32::from(delta) / i32::from(frames)) * STEP_SCALE,
        frames_left: i32::from(frames) * 2,
    };
}

/// The fade type `snd_fade_set` (0x27) passes.
pub const SCRIPT_FADE: u8 = 0x7F;
/// The DIED screen's fade (`BuildSndFadeTbl(0xFD, 0x2B)`): 3 steps of 0x4E
/// millibels down each tick.
pub const DEATH_FADE: (i8, u8) = (-3, 0x2B);

/// Build the fade table (the original's `BuildSndFadeTbl`), for `snd_fade_set`
/// (0x27) and the DIED screen.
///
/// Each loaded channel gets the number of `steps * 0x4E` millibel ticks it
/// needs to reach silence; unloaded channels get zero. `kind` is the fade
/// type, only ever tested for its sign and for zero. `steps == 0` would fault
/// the original's divide; the port refuses it (documented hardening).
pub fn build_snd_fade_tbl(game: &mut GameState, steps: i8, kind: u8) {
    let dist_steps = i32::from(steps) * STEP_SCALE;
    game.bgm.fade.dist_steps = dist_steps;
    game.bgm.fade.kind = i32::from(kind);
    for (index, bank) in game.bgm.channels.iter().enumerate() {
        game.bgm.fade.steps[index] = if bank.track.is_none() || dist_steps == 0 {
            0
        } else {
            ((-10000 - bank.volume) / dist_steps).max(0)
        };
    }
}

/// Advance the scripted fade one tick (`UpdateSoundFadeState`).
///
/// The positive phase steps every channel still carrying a step count down by
/// `dist_steps` millibels; once every count runs out the fade enters the
/// original's negative countdown, which stops the banks and finally destroys
/// them.
///
/// Returns the millibels `UpdateSoundFade` also steps the voice and one-shot
/// banks by this tick ([`Mixer::fade_sound_banks`]): `dist_steps` on every
/// positive tick, ahead of the channels, and the final `-1` nudge.
fn advance_fade(game: &mut GameState) -> Option<i32> {
    if game.bgm.fade.kind == 0 {
        return None;
    }
    if game.bgm.fade.kind < 0 {
        game.bgm.fade.kind += 1;
        match game.bgm.fade.kind {
            // Stop the BGM banks, then the voice line.
            -29 => {
                for bank in &mut game.bgm.channels {
                    bank.stop = true;
                }
            }
            -4 => {
                game.voice.request = None;
                game.voice.stop_requested = true;
                game.clear_voice_playing();
            }
            // Destroy the banks (the original clears every handle).
            -2 => {
                for bank in &mut game.bgm.channels {
                    *bank = BgmChannelState::default();
                }
            }
            // The final `UpdateSoundFade(-1)` nudge and the end of the fade.
            -1 => {
                for bank in &mut game.bgm.channels {
                    if bank.track.is_some() {
                        bank.volume = (bank.volume - 1).clamp(-9999, -1);
                    }
                }
                game.bgm.fade.kind = 0;
                return Some(-1);
            }
            _ => {}
        }
        return None;
    }

    // The scripted fade reaches the channels through the original's global
    // `apply_vol_delta(bank, g_SndDistSteps)`: a negative step count scales the
    // per-tick volume towards silence.
    let dist_steps = game.bgm.fade.dist_steps;
    for (index, bank) in game.bgm.channels.iter_mut().enumerate() {
        if game.bgm.fade.steps[index] <= 0 {
            continue;
        }
        if bank.track.is_some() {
            let mut volume = bank.volume;
            if volume == 2000 {
                volume = -9999;
            }
            bank.volume = (volume + dist_steps).clamp(-9999, -1);
        }
        game.bgm.fade.steps[index] -= 1;
    }
    if game.bgm.fade.steps.iter().all(|steps| *steps < 1) {
        game.bgm.fade.kind = -30;
    }
    Some(dist_steps)
}

/// Hand one tick's fade sweep to the mixer's voice and one-shot banks,
/// after resetting the bank tables the game reloaded. RE2 has neither the
/// fade nor RE1's bank tables: its buffers keep their volume and pan until
/// they are released ([`Mixer::stop_sfx_table`]) or made again.
fn apply_bank_fade(mixer: &mut Mixer, game: &GameState, sweep: Option<i32>) {
    if game.is_re2_room {
        return;
    }
    mixer.sync_sfx_bank_loads(game.sfx_bank_loads);
    if let Some(delta) = sweep {
        mixer.fade_sound_banks(delta);
    }
}

/// Advance the volume ramp one tick (`UpdateSoundDecay`).
///
/// The step is the original's `vol + (400 / (frames_left + 1) * direction) /
/// 100`; once the volume passes -10000 or the frames run out the channel is
/// stopped and its volume reset to -1.
///
/// Returns the channel it stepped.
fn advance_ramp(game: &mut GameState) -> Option<usize> {
    if !game.bgm.ramp.active() {
        return None;
    }
    let index = usize::from(game.bgm.ramp.channel);
    let direction = game.bgm.ramp.direction;
    let Some(bank) = game.bgm.channels.get_mut(index) else {
        game.bgm.ramp = crate::game::VolumeRamp::default();
        return None;
    };
    bank.track?;
    let mut volume = bank.volume;
    if volume == 2000 {
        volume = -9999;
    }
    let frames_left = game.bgm.ramp.frames_left - 1;
    let current = volume + (400 / (frames_left + 1) * direction) / 100;
    bank.volume = current;
    game.bgm.ramp.frames_left = frames_left;
    if current < -10000 || frames_left <= 0 {
        game.bgm.ramp = crate::game::VolumeRamp::default();
        bank.volume = -1;
        bank.stop = true;
    }
    Some(index)
}

/// The three tracks the original loads muted and later fades up with the
/// scripted volume opcodes: `Se_01`, `Se_4d` and `Se_42`.
const MUTED_SEEDS: [crate::music::TrackId; 3] = [0x101, 0x10E, 0x107];

/// Whether `track` is one of the three muted seed tracks.
fn is_muted_seed(track: crate::music::TrackId) -> bool {
    MUTED_SEEDS.contains(&track)
}

/// Decoded BGM wav cache, keyed by pack path.
#[derive(Default)]
pub struct BgmCache {
    wavs: HashMap<String, audio::Wav>,
    missing: HashSet<String>,
}

impl BgmCache {
    /// Load and parse the `bgm/<id:03x>` track for `track`, caching hits and
    /// misses. The entry resolves by *stem*, so a mod may replace it with OGG
    /// Vorbis as well as WAV.
    pub fn load(&mut self, pack: &Pack, track: crate::music::TrackId) -> Option<audio::Wav> {
        let stem = assets::stem(&music::bgm_entry(track)).to_string();
        if let Some(wav) = self.wavs.get(&stem) {
            return Some(wav.clone());
        }
        if self.missing.contains(&stem) {
            return None;
        }
        let Ok(Some(asset)) = pack.read_asset(&stem, AssetClass::Audio) else {
            crate::warning!("warning: missing BGM track {stem}.wav");
            self.missing.insert(stem);
            return None;
        };
        match assets::decode_audio(&asset) {
            Ok(wav) => {
                self.wavs.insert(stem, wav.clone());
                Some(wav)
            }
            Err(err) => {
                crate::warning!("warning: invalid BGM track {}: {err:#}", asset.path());
                self.missing.insert(stem);
                None
            }
        }
    }
}

/// `Snd_bgm_set`: an RE2 room's music comes from the table its scripts wrote.
/// The same main music plays on across a door; another replaces all three
/// channels, of which only the ones [`crate::bgm2::main_audible`] marks start
/// audible. RE2's door doesn't sleep for its music here (its fade runs in
/// [`crate::bgm2`]), so this sleeps no frames.
fn update_re2_room_bgm(game: &mut GameState, id: RoomId) {
    use crate::bgm2;
    let id = game.origins.of(id);
    let main = id
        .re2_stage()
        .checked_sub(1)
        .and_then(|stage| game.re2.bgm.get(stage, id.room))
        .and_then(|music| music.main_id());
    if game.re2.main_music == main {
        return;
    }
    game.re2.main_music = main;
    let mut state = 0;
    for index in 0..BGM_CHANNELS {
        if main.is_some_and(|main| bgm2::main_audible(main, index)) {
            state |= 8 << index;
        }
    }
    game.bgm.state = state;
}

/// Apply the per-room BGM state machine for room `id`, entered from `from`.
///
/// `from` is the room the player came from (the original's
/// `g_AttractMode_RoomCameraId`); `None` for a direct boot, new game or save
/// load, where there is no outgoing room.
///
/// Returns the frames the original's calling task sleeps inside the call:
/// [`FADE_OUT_ALL_FRAMES`] per `bgm_fade_out_all` it runs (a group change
/// runs it twice). `room_transition_load` only returns, and `game_loop` only
/// arms the room-entry fade, once those sleeps are over.
pub fn update_room_bgm(game: &mut GameState, id: RoomId, from: Option<RoomId>) -> u8 {
    if game.is_re2_room {
        update_re2_room_bgm(game, id);
        return 0;
    }
    // A room's music is its origin's: its table entry and music group.
    let id = game.origins.of(id);
    let Some((stage, room)) = id.table_slot() else {
        return 0;
    };
    let Some(&target) = game.room_bgm.get(stage * 32 + room) else {
        return 0;
    };
    let mut slept = 0;
    let mut fade_out = |game: &mut GameState| {
        fade_out_all(game);
        slept += FADE_OUT_ALL_FRAMES;
    };
    let previous = game.bgm.state;

    if target == 0xFF {
        if previous != 0xFF {
            fade_out(game);
        }
        game.bgm.target = 0xFF;
        game.bgm.state = 0xFF;
        return slept;
    }

    let new_group = game.music.group_for(stage, room, target);
    let old_group = from.and_then(|from| {
        game.music.group_for(
            stage,
            usize::from(game.origins.of(from).room),
            previous as u8,
        )
    });

    // A different track is coming and something is playing: tear the old banks
    // down before the switch below.
    if previous != 0xFF && previous & 0x38 != 0 && new_group != old_group {
        fade_out(game);
    }

    // Type 2 consumes bit 7 before every other use.
    let effective = if target >> 6 == 2 {
        target & 0x7F
    } else {
        target
    };
    let mut start_secondary = false;
    match target >> 6 {
        // Load and start. Nothing was playing or the group changed reloads;
        // the same group keeps its banks and only toggles changed channels.
        0 => {
            if previous == 0xFF || new_group != old_group {
                if previous != 0xFF {
                    fade_out(game);
                }
                load_and_start(game, id, effective);
                start_secondary = true;
            } else {
                let changed = u16::from(effective) ^ previous;
                let channels = game.bgm.channels.iter_mut().take(BGM_CHANNELS);
                for (index, channel) in channels.enumerate() {
                    let bit = 8u16 << index;
                    if changed & bit == 0 {
                        continue;
                    }
                    if channel.track.is_none() {
                        continue;
                    }
                    if u16::from(effective) & bit != 0 {
                        channel.restart = true;
                    }
                    // A cleared bit is stopped by `apply_live`; only `bgm_stop`
                    // resets the channel's volume.
                }
            }
        }
        // Always reload, never auto-start.
        1 => {
            fade_out(game);
            load_and_start(game, id, effective);
        }
        // Force restart and auto-start.
        2 => {
            fade_out(game);
            load_and_start(game, id, effective);
            start_secondary = true;
        }
        // Type 3 is unused.
        _ => {}
    }

    if start_secondary {
        start_secondary_slots(game, effective);
    }
    game.bgm.target = effective;
    game.bgm.state = u16::from(effective);
    slept
}

/// The frames [`update_room_bgm`] sleeps the original's task for room `id`
/// right after a stage change's `init_room`, which resets `g_BGM_STATE` to
/// `0xFF` before the destination loads: with nothing "playing" only the
/// always-reload types 1 and 2 run `bgm_fade_out_all`.
///
/// The original's attract demo also forces the room's target to `0xFF` in
/// `init_room` ([`init_room_demo_override`]), which this reads back.
///
/// The port keeps the outgoing state across the load (its BGM handoff tears
/// the old banks down itself), so only the timing follows `init_room` here.
pub fn init_room_sleep(game: &GameState, id: RoomId) -> u8 {
    if game.is_re2_room {
        return 0;
    }
    let Some((stage, room)) = game.origins.of(id).table_slot() else {
        return 0;
    };
    match game.room_bgm.get(stage * 32 + room) {
        Some(&target) if target != 0xFF && matches!(target >> 6, 1 | 2) => FADE_OUT_ALL_FRAMES,
        _ => 0,
    }
}

/// `init_room`'s attract-demo override (0x004099f6): while `MSF2_ATTRACT_DEMO`
/// is set, the destination room's row in the save's BGM table is forced to
/// `0xFF` (no BGM) before `room_set` runs its init script. The write is
/// persistent, like the original's, and a same-stage door's bare `room_set`
/// does not make it.
pub fn init_room_demo_override(game: &mut GameState, id: RoomId) {
    if !game.flags[5].bit(crate::game::MSF2_ATTRACT_DEMO) {
        return;
    }
    let Some((stage, room)) = game.origins.of(id).table_slot() else {
        return;
    };
    if let Some(target) = game.room_bgm.get_mut(stage * 32 + room) {
        *target = 0xFF;
    }
}

/// Load the group's three channel banks for `state` (an already-decoded game
/// state byte, with the type bits still present).
///
/// Every bank is destroyed first; the group's track ids and whole-buffer
/// loop flags come from the loaded music tables, and the three tracks the
/// original loads muted start at `-9999` millibels. The stage-2 room-7
/// special case drops the third channel unless Jill's exact flag combination
/// holds.
///
/// `id` is the room's origin ([`update_room_bgm`] maps it).
fn load_and_start(game: &mut GameState, id: RoomId, state: u8) {
    let mut slot_count = BGM_CHANNELS;
    if id.stage == 3 && id.room == 0x07 && !underground_third_channel(game, id) {
        slot_count = 2;
    }

    let stage = id.table_row();
    let room = usize::from(id.room);
    let Some(group) = game
        .music
        .group_for(stage, room, state)
        .and_then(|group| game.music.group(group))
    else {
        for channel in &mut game.bgm.channels {
            *channel = BgmChannelState::default();
        }
        return;
    };

    for (index, channel) in game.bgm.channels.iter_mut().enumerate() {
        *channel = BgmChannelState::default();
        if index >= slot_count {
            continue;
        }
        let Some(track) = group.tracks[index] else {
            continue;
        };
        *channel = BgmChannelState {
            track: Some(track),
            looping: group.loops[index],
            volume: if is_muted_seed(track) { -9999 } else { -1 },
            pan: 0,
            pan_pair: (0, 0),
            restart: false,
            pending_load: true,
            stop: false,
        };
    }
}

/// Whether the courtyard underground-entry cutscene keeps its third channel:
/// Jill (`(player & 3) == 1`) with scenario-2 flags `0x5C` and `0x48` set and
/// `0x55` clear. Every other combination drops the channel and never loads
/// `V110_00`.
fn underground_third_channel(game: &GameState, id: RoomId) -> bool {
    if id.stage != 3 || id.room != 0x07 {
        return true;
    }
    let flags = &game.flags[1];
    id.player_flag & 3 == 1 && flags.bit(0x5C) && flags.bit(0x48) && !flags.bit(0x55)
}

/// Start every channel whose enable bit is set in `state`.
fn start_secondary_slots(game: &mut GameState, state: u8) {
    if state == 0xFF {
        return;
    }
    for index in 0..BGM_CHANNELS {
        if state & (8 << index) == 0 {
            continue;
        }
        if game.bgm.channels[index].track.is_some() {
            game.bgm.channels[index].restart = true;
        }
        game.bgm.state |= 8 << index;
    }
}

/// Frames `bgm_fade_out_all` sleeps its task: one after muting the secondary
/// banks, four after stopping them and one after destroying the main bank.
pub const FADE_OUT_ALL_FRAMES: u8 = 6;

/// Tear every BGM bank down and stop the voice line, the original's
/// `bgm_fade_out_all` (without its sleep-driven crossfade; the caller owns
/// the [`FADE_OUT_ALL_FRAMES`] its task sleeps).
///
/// The mixer banks are only signalled through the
/// [`crate::game::BgmState::stop_all`] edge: [`apply_live`] consumes it and
/// calls `Mixer::stop_all_bgm`, so the script host can keep running without an
/// audio device.
pub(crate) fn fade_out_all(game: &mut GameState) {
    for channel in &mut game.bgm.channels {
        *channel = BgmChannelState::default();
    }
    game.voice.request = None;
    game.voice.stop_requested = true;
    game.clear_voice_playing();
    game.bgm.stop_all = true;
}

/// Silence the banks a `bgm_fade_out_all` tore down, without loading the
/// replacements yet: the original mutes and stops the old banks at the start
/// of its sleeps and only loads the new group after them, which a held door
/// tail models by calling [`apply_live`] once the sleeps are over.
pub fn apply_stop(mixer: &mut Option<Mixer>, game: &mut GameState) {
    if std::mem::take(&mut game.bgm.stop_all)
        && let Some(mixer) = mixer.as_mut()
    {
        mixer.stop_all_bgm();
    }
}

/// One tick of `main_loop`'s `UpdateSoundFadeState` and `UpdateSoundDecay`
/// (MainLoop.cpp:215, ahead of the task pass): step the scripted fade's
/// channels and sweep the voice and one-shot banks, then step the volume
/// ramp. It runs once per simulation tick, doors included, before anything
/// of the tick plays a sound; the counters advance without an audio device
/// too.
pub fn step_fade(mixer: &mut Option<Mixer>, game: &mut GameState) {
    let fading = game.bgm.fade.active();
    let sweep = advance_fade(game);
    let ramped = advance_ramp(game);
    let Some(mixer) = mixer.as_mut() else {
        return;
    };
    apply_bank_fade(mixer, game, sweep);
    // The teardown's -4 `setSndStop`s the voice bank at once
    // (SoundSystem.cpp:254), whichever task owns the frame.
    if fading && game.bgm.fade.kind == -4 {
        mixer.stop_voice();
    }
    // `UpdateSoundFade`, the teardown's `setSndStop`s and `UpdateSoundDecay`
    // act on the banks directly, so the channels' new volumes and stops
    // reach the mixer on the tick they step, a door's included.
    if game.is_re2_room {
        return;
    }
    for index in 0..BGM_CHANNELS {
        if fading || ramped == Some(index) {
            if std::mem::take(&mut game.bgm.channels[index].stop) {
                mixer.stop_bgm_channel(index);
            }
            apply_channel_levels(mixer, game, index);
        }
    }
}

/// Reconcile the mixer with the game's BGM/voice state.
///
/// Runs after the scripts each tick and after a room load: banks marked
/// `pending_load` are read from the pack and loaded, `restart` edges seek the
/// mixer channel to sample 0, disabled channels stop, and the scripted volume
/// and pan reach the mixer.
pub fn apply_live(
    mixer: &mut Option<Mixer>,
    game: &mut GameState,
    cache: &mut BgmCache,
    pack: &Pack,
) {
    // The fade and the ramp step in [`step_fade`].
    if game.is_re2_room {
        scale_re2_volumes(game);
        game.re2.music.tick_frame(game.re2.frame_steps());
        game.re2.music_stepped = true;
    }
    apply_loaded(mixer, game, cache, pack);
}

/// [`apply_live`] without RE2's `Snd_se_call`, which runs once a frame: what a door's load and its end ask of the music
/// reaches the mixer in a frame whose door tick has counted it already.
pub fn apply_loaded(
    mixer: &mut Option<Mixer>,
    game: &mut GameState,
    cache: &mut BgmCache,
    pack: &Pack,
) {
    if game.is_re2_room {
        scale_re2_volumes(game);
        measure_re2_tracks(game, cache, pack);
    }

    // Consume the fade-out edge even without a device so it cannot leak into a
    // later session.
    let stop_all = std::mem::take(&mut game.bgm.stop_all);

    let Some(mixer) = mixer.as_mut() else {
        return;
    };
    apply_bank_fade(mixer, game, None);
    if stop_all {
        // `bgm_fade_out_all` stopped and destroyed every bank. Without this the
        // channel records are already cleared, so the loop below would leave
        // the old mixer buffers sounding (a 0xFF room would loop forever).
        mixer.stop_all_bgm();
    }
    if game.is_re2_room {
        apply_re2_music(mixer, game, cache, pack);
        return;
    }
    for index in 0..BGM_CHANNELS {
        let enabled = game.bgm.state & (8 << index) != 0;
        let bank = game.bgm.channels[index];
        if bank.pending_load {
            game.bgm.channels[index].pending_load = false;
            if let Some(track) = bank.track
                && let Some(wav) = cache.load(pack, track)
            {
                mixer.play_bgm_channel(index, wav, bank.looping);
                mixer.set_bgm_channel_kind(index, music::track_kind(track));
                mixer.set_bgm_channel_volume(index, sfx::volume_gain(bank.volume));
                mixer.set_bgm_channel_pan(index, sfx::pan_from_raw(bank.pan));
                if !enabled {
                    // Loaded but not enabled: keep the buffer, stay silent
                    // until a `bgm_play` (or the enable bit) restarts it.
                    mixer.stop_bgm_channel(index);
                }
            }
        }
        if game.bgm.channels[index].stop {
            game.bgm.channels[index].stop = false;
            mixer.stop_bgm_channel(index);
        }
        if game.bgm.channels[index].restart {
            game.bgm.channels[index].restart = false;
            if enabled {
                mixer.restart_bgm_channel(index);
            }
        }
        if !enabled && mixer.bgm_channel_playing(index) {
            mixer.stop_bgm_channel(index);
        }
        apply_channel_levels(mixer, game, index);
    }
}

/// Hand every loaded bank's scripted volume and pan to `mixer` and nothing
/// else: a cutscene skip's parked mixer keeps streaming the music while the
/// scene's loads, stops and restarts stay queued for [`apply_live`].
pub fn apply_levels(mixer: &mut Mixer, game: &GameState) {
    if game.is_re2_room {
        apply_re2_levels(mixer, game);
        return;
    }
    for index in 0..BGM_CHANNELS {
        apply_channel_levels(mixer, game, index);
    }
}

/// Give each RE2 music channel a newly named track's length, which [`crate::bgm2::Music`] ends a buffer played once by. It
/// comes from the pack whether or not a mixer plays it, so the music's state
/// is the same with and without an audio device.
fn measure_re2_tracks(game: &mut GameState, cache: &mut BgmCache, pack: &Pack) {
    for channel in &mut game.re2.music.channels {
        if channel.measured == channel.track {
            continue;
        }
        channel.measured = channel.track;
        channel.length = channel
            .track
            .and_then(|track| cache.load(pack, track))
            .and_then(|wav| crate::bgm2::TrackLength::new(wav.frame_count(), wav.sample_rate));
    }
}

/// Catch the mixer up with [`crate::bgm2::Music`]. The main is music, whatever
/// its track's number, and the sub ambience.
fn apply_re2_music(mixer: &mut Mixer, game: &mut GameState, cache: &mut BgmCache, pack: &Pack) {
    mixer.set_own_mono();
    let one_speaker = game.re2.music.one_speaker;
    for (index, channel) in game.re2.music.channels.iter_mut().enumerate() {
        if std::mem::take(&mut channel.load) {
            channel.mono |= one_speaker;
            mixer.stop_bgm_channel(index);
            if let Some(wav) = channel.track.and_then(|track| cache.load(pack, track)) {
                mixer.load_bgm_channel(index, wav, true);
                mixer.set_bgm_channel_summed(index, channel.mono);
                mixer.set_bgm_channel_cut(index, channel.cut);
                mixer.set_bgm_channel_kind(
                    index,
                    if index < BGM_CHANNELS {
                        music::TrackKind::Music
                    } else {
                        music::TrackKind::Ambient
                    },
                );
            }
        }
        if std::mem::take(&mut channel.stop) {
            mixer.stop_bgm_channel(index);
        }
        if let Some(looping) = channel.play.take()
            && channel.track.is_some()
        {
            mixer.set_bgm_channel_looping(index, looping);
            if !mixer.bgm_channel_playing(index) {
                mixer.restart_bgm_channel(index);
            }
        }
    }
    apply_re2_levels(mixer, game);
}

/// Tell the music the percents the mixer scales its volumes by.
pub fn scale_re2_volumes(game: &mut GameState) {
    game.re2.music.scale.percent = crate::audio::music_percents();
}

fn apply_re2_levels(mixer: &mut Mixer, game: &GameState) {
    for (index, channel) in game.re2.music.channels.iter().enumerate() {
        mixer.set_bgm_channel_level(index, channel.volume, 1.0);
        mixer.set_bgm_channel_pan(index, sfx::pan_from_raw(i32::from(channel.pan) * 0x17));
    }
}

fn apply_channel_levels(mixer: &mut Mixer, game: &GameState, index: usize) {
    let bank = game.bgm.channels[index];
    if bank.track.is_some() {
        mixer.set_bgm_channel_volume(index, sfx::volume_gain(bank.volume));
        mixer.set_bgm_channel_pan(index, sfx::pan_from_raw(bank.pan));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::RoomState;

    fn game_for(id: RoomId) -> GameState {
        let mut game = GameState::new(id, &RoomState::default());
        game.music = crate::music::load_builtin(crate::player::Options::default());
        game
    }

    /// Store `value` in the room's BGM row (the `room_bgm_state_set` write).
    fn set_row(game: &mut GameState, id: RoomId, value: u8) {
        game.room_bgm[id.table_row() * 32 + usize::from(id.room)] = value;
    }

    fn names(game: &GameState) -> Vec<Option<crate::music::TrackId>> {
        game.bgm
            .channels
            .iter()
            .map(|channel| channel.track)
            .collect()
    }

    fn mark_loaded(game: &mut GameState, track: crate::music::TrackId) {
        game.bgm.channels[0] = BgmChannelState {
            track: Some(track),
            looping: true,
            volume: 0,
            pan: 0,
            pan_pair: (0, 0),
            restart: false,
            pending_load: false,
            stop: false,
        };
    }

    #[test]
    fn an_re2_door_sleeps_no_frames_for_its_music() {
        // Room 11A's main makes its first channel audible: the state is 8,
        // which a door from room 119 used to sleep as frames.
        let id = RoomId::parse("11A0").unwrap();
        let mut game = game_for(id);
        game.is_re2_room = true;
        game.re2.bgm.set(id.room, id.stage, 0xff01, 0);
        set_row(&mut game, id, 0x48);
        assert_eq!(update_room_bgm(&mut game, id, None), 0);
        assert_eq!(game.re2.main_music, Some(1));
        assert_eq!(init_room_sleep(&game, id), 0);
    }

    #[test]
    fn type_zero_first_load_starts_the_enabled_channel() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        // Group entry 0 of room 1000 is Bgm_13's group 0x0B.
        set_row(&mut game, id, 0x08);
        assert_eq!(
            update_room_bgm(&mut game, id, None),
            0,
            "nothing to fade out"
        );
        assert_eq!(game.bgm.state, 0x08);
        assert_eq!(names(&game)[0], Some(0x013));
        assert!(game.bgm.channels[0].pending_load);
        assert!(game.bgm.channels[0].restart, "bit 3 starts the channel");
        assert!(game.bgm.channels[0].looping);
        assert_eq!(game.bgm.channels[0].volume, -1);
        assert!(game.bgm.channels[1].track.is_none());
    }

    #[test]
    fn type_zero_same_group_toggles_only_changed_channels() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0x10);
        game.bgm.state = 0x08;
        mark_loaded(&mut game, 0x013);
        // `from` is the same room, so the resolved group is unchanged.
        assert_eq!(update_room_bgm(&mut game, id, Some(id)), 0);
        assert_eq!(game.bgm.state, 0x10);
        assert_eq!(game.bgm.channels[0].track, Some(0x013));
        assert!(!game.bgm.channels[0].restart, "channel 0's bit cleared");
        assert!(!game.bgm.channels[0].pending_load, "no reload happened");
        assert!(
            game.bgm.channels[1].track.is_none(),
            "channel 1 was not loaded"
        );
    }

    #[test]
    fn group_change_fades_and_reloads() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        // Room 1060's entry 0 is group 0x00, a different group from 1000's
        // 0x0B; the previous live state had channel 0 running.
        let from = RoomId::parse("1060").unwrap();
        set_row(&mut game, id, 0x08);
        game.bgm.state = 0x08;
        mark_loaded(&mut game, 0x000);
        // The teardown before the switch and the type-0 reload each run
        // `bgm_fade_out_all`, exactly like the original.
        assert_eq!(
            update_room_bgm(&mut game, id, Some(from)),
            2 * FADE_OUT_ALL_FRAMES
        );
        assert_eq!(game.bgm.state, 0x08);
        assert_eq!(
            game.bgm.channels[0].track,
            Some(0x013),
            "the new group's bank replaced the old one"
        );
        assert!(game.bgm.channels[0].pending_load);
        assert!(game.bgm.channels[0].restart);
    }

    #[test]
    fn type_one_loads_without_starting() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0x40);
        update_room_bgm(&mut game, id, None);
        assert_eq!(game.bgm.state, 0x40);
        assert_eq!(names(&game)[0], Some(0x013));
        assert!(game.bgm.channels[0].pending_load);
        assert!(
            !game.bgm.channels[0].restart,
            "type 1 never auto-starts a channel"
        );
    }

    #[test]
    fn type_two_clears_bit_seven_and_starts() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        // 0x88: type 2, channel 0; the low state is 0x08 after bit 7 drops.
        set_row(&mut game, id, 0x88);
        game.bgm.state = 0xFF;
        assert_eq!(update_room_bgm(&mut game, id, None), FADE_OUT_ALL_FRAMES);
        assert_eq!(game.bgm.state, 0x08);
        assert_eq!(names(&game)[0], Some(0x013));
        assert!(game.bgm.channels[0].restart);
    }

    #[test]
    fn type_three_is_inert_but_stores_the_state() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0xC0);
        game.bgm.state = 0xFF;
        update_room_bgm(&mut game, id, None);
        assert_eq!(game.bgm.state, 0xC0);
        assert!(
            game.bgm
                .channels
                .iter()
                .all(|channel| channel.track.is_none())
        );
    }

    #[test]
    fn init_room_sleep_only_counts_the_always_reload_types() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        // After `init_room` nothing is "playing": types 1 and 2 still run
        // `bgm_fade_out_all`, type 0, type 3 and a silent room do not.
        for (target, frames) in [
            (0x08, 0),
            (0x48, FADE_OUT_ALL_FRAMES),
            (0x88, FADE_OUT_ALL_FRAMES),
            (0xC0, 0),
            (0xFF, 0),
        ] {
            set_row(&mut game, id, target);
            // The live state is ignored: `init_room` reset it to `0xFF`.
            game.bgm.state = 0x08;
            assert_eq!(init_room_sleep(&game, id), frames, "target {target:#04x}");
        }
    }

    #[test]
    fn init_room_demo_override_silences_the_row_only_in_the_demo() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0x48);
        init_room_demo_override(&mut game, id);
        assert_eq!(game.room_bgm[usize::from(id.room)], 0x48);
        assert_eq!(init_room_sleep(&game, id), FADE_OUT_ALL_FRAMES);

        game.apply_flag(5, crate::game::MSF2_ATTRACT_DEMO, 0);
        init_room_demo_override(&mut game, id);
        assert_eq!(game.room_bgm[usize::from(id.room)], 0xFF);
        // The forced target drops the type-1 reload's `bgm_fade_out_all`.
        assert_eq!(init_room_sleep(&game, id), 0);
    }

    #[test]
    fn ff_target_fades_and_destroys() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0xFF);
        game.bgm.state = 0x08;
        mark_loaded(&mut game, 0x013);
        assert_eq!(
            update_room_bgm(&mut game, id, Some(id)),
            FADE_OUT_ALL_FRAMES
        );
        assert_eq!(game.bgm.state, 0xFF);
        assert!(
            game.bgm
                .channels
                .iter()
                .all(|channel| channel.track.is_none())
        );
    }

    #[test]
    fn ff_target_when_already_silent_stays_ff() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0xFF);
        game.bgm.state = 0xFF;
        update_room_bgm(&mut game, id, None);
        assert_eq!(game.bgm.state, 0xFF);
    }

    #[test]
    fn load_loops_follow_the_group_table() {
        // Room 1040's entry 1 is group 0x0D: Bgm_10 (non-loop), Bgm_11 (loop),
        // Bgm_12 (non-loop). State 0x09 is type 0 with channel 0.
        let id = RoomId::parse("1040").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0x09);
        update_room_bgm(&mut game, id, None);
        assert_eq!(names(&game), vec![Some(0x010), Some(0x011), Some(0x012)]);
        let loops: Vec<bool> = game
            .bgm
            .channels
            .iter()
            .map(|channel| channel.looping)
            .collect();
        assert_eq!(loops, vec![false, true, false]);
    }

    #[test]
    fn muted_seeds_load_at_minus_9999() {
        // Room 1030's entry 0 is group 0x00: Bgm_00, Se_01, Bgm_05.
        let id = RoomId::parse("1030").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0x08);
        update_room_bgm(&mut game, id, None);
        assert_eq!(names(&game), vec![Some(0x000), Some(0x101), Some(0x005)]);
        assert_eq!(game.bgm.channels[0].volume, -1);
        assert_eq!(game.bgm.channels[1].volume, -9999);
        assert_eq!(game.bgm.channels[2].volume, -1);
    }

    #[test]
    fn muted_seeds_fade_up_on_the_scripted_volume_pair() {
        use crate::game::ScdGameHost;
        use crate::scd::host::ScdHost;
        use crate::scd::ir::Operand;
        use crate::scd::opcode::command_op;

        // Room 1050's shipped state 0x10 starts group 0 on channel 1, whose
        // track is the muted Se_01 seed.
        let id = RoomId::parse("1050").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0x10);
        update_room_bgm(&mut game, id, None);
        assert_eq!(game.bgm.channels[1].track, Some(0x101));
        assert_eq!(game.bgm.channels[1].volume, -9999, "the seed loads muted");

        // The script pairs a `snd_pan_vol_set` set on channel 1; it must replace the
        // seed's -9999 with the pan pair's millibels.
        {
            let mut host = ScdGameHost::new(&mut game);
            let operands: Vec<Operand> = [1i64, 85, 85]
                .iter()
                .map(|&value| Operand {
                    value,
                    target: None,
                })
                .collect();
            host.on_sound(command_op(0x2F).unwrap(), &operands);
        }
        let volume = game.bgm.channels[1].volume;
        assert_eq!(volume, sfx::pan_volume(85, 85));
        assert!(
            sfx::volume_gain(volume) > sfx::volume_gain(-9999),
            "the seed's gain rose from silence"
        );
        assert_eq!(game.bgm.channels[1].pan_pair, (85, 85));
    }

    fn courtyard_game(player: u8, flags: &[u8]) -> (RoomId, GameState) {
        let id = RoomId {
            stage: 3,
            room: 0x07,
            player_flag: player,
            mansion2: false,
        };
        let mut game = game_for(id);
        for &flag in flags {
            game.flags[1].apply(flag, 0);
        }
        set_row(&mut game, id, 0x08);
        (id, game)
    }

    #[test]
    fn stage_two_room_seven_keeps_the_third_channel_for_jill_only() {
        // Chris never keeps it.
        let (id, mut chris) = courtyard_game(0, &[0x48, 0x5C]);
        update_room_bgm(&mut chris, id, None);
        assert_eq!(chris.bgm.channels[0].track, Some(0x109));
        assert_eq!(chris.bgm.channels[1].track, Some(0x03a));
        assert!(chris.bgm.channels[2].track.is_none());

        // Jill without both flags drops it.
        let (id, mut jill) = courtyard_game(1, &[0x48]);
        update_room_bgm(&mut jill, id, None);
        assert!(jill.bgm.channels[2].track.is_none());

        // Jill with 0x55 set drops it too.
        let (id, mut jill) = courtyard_game(1, &[0x48, 0x5C, 0x55]);
        update_room_bgm(&mut jill, id, None);
        assert!(jill.bgm.channels[2].track.is_none());

        // Jill with 0x48 and 0x5C set and 0x55 clear keeps V110_00.
        let (id, mut jill) = courtyard_game(1, &[0x48, 0x5C]);
        update_room_bgm(&mut jill, id, None);
        assert_eq!(jill.bgm.channels[2].track, Some(0x118));
        assert!(!jill.bgm.channels[2].looping);
        assert!(jill.bgm.channels[2].pending_load);
    }

    /// An empty on-disk pack for driving `apply_live`'s counter advances.
    fn empty_pack(name: &str) -> (std::path::PathBuf, Pack) {
        let path =
            std::env::temp_dir().join(format!("arklay-bgm-{}-{}.akpak", std::process::id(), name));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        crate::pack::PackWriter::new().write(&path).unwrap();
        let pack = Pack::open(&path).unwrap();
        (path, pack)
    }

    /// An on-disk pack carrying one `bgm/<track id>.wav` entry.
    fn pack_with_se(track: crate::music::TrackId, bytes: &[u8]) -> (std::path::PathBuf, Pack) {
        let path = std::env::temp_dir().join(format!(
            "arklay-bgm-{}-{track:03x}.akpak",
            std::process::id()
        ));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut writer = crate::pack::PackWriter::new();
        writer
            .add(&crate::music::bgm_entry(track), bytes.to_vec())
            .unwrap();
        writer.write(&path).unwrap();
        let pack = Pack::open(&path).unwrap();
        (path, pack)
    }

    /// A minimal 16-bit mono PCM wav.
    fn wav_bytes(samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36u32 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&22050u32.to_le_bytes());
        out.extend_from_slice(&(22050u32 * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    /// An RE2 channel's track length comes from the pack with no mixer, so
    /// a sub played once ends on the same tick with or without an audio
    /// device: two seconds at 22050 Hz is 60 ticks.
    #[test]
    fn an_re2_tracks_length_is_read_without_a_mixer() {
        let (_path, pack) = pack_with_se(0x105, &wav_bytes(&vec![0; 44100]));
        let mut game = GameState::default();
        game.is_re2_room = true;
        game.re2.music.channels[3].track = Some(0x105);
        let mut cache = BgmCache::default();
        apply_live(&mut None, &mut game, &mut cache, &pack);
        assert_eq!(
            game.re2.music.channels[3].length,
            crate::bgm2::TrackLength::new(44100, 22050)
        );
        // No track, no length.
        game.re2.music.channels[3].track = None;
        apply_live(&mut None, &mut game, &mut cache, &pack);
        assert_eq!(game.re2.music.channels[3].length, None);
    }

    #[test]
    fn a_non_looping_bgm_channel_stops_at_the_end_of_its_buffer() {
        let _sdl = crate::audio::test_lock::sdl();
        // The guardhouse control room's water-drain cue: group 0x29's channel
        // 1 (`Se_4b`) carries loop flag 0, so `bgm_play 1` plays it once and
        // the channel falls silent. The mixer wrapper used to force every
        // channel to loop, so the drain sound restarted forever after the
        // action's cutscene.
        let (_path, pack) = pack_with_se(0x10c, &wav_bytes(&[100, 200, 300, 400]));
        let id = RoomId::parse("411").unwrap();
        let mut game = game_for(id);
        game.bgm.channels[1] = BgmChannelState {
            track: Some(0x10c),
            looping: false,
            volume: -1,
            pan: 0,
            pan_pair: (0, 0),
            restart: false,
            pending_load: true,
            stop: false,
        };
        game.bgm.state = 0x10;

        let _ = unsafe {
            sdl3_sys::hints::SDL_SetHint(sdl3_sys::hints::SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr())
        };
        let Some(mixer) = Mixer::open() else {
            eprintln!("skipping non-looping BGM test: no audio device");
            return;
        };
        let mut music = Some(mixer);
        let mut cache = BgmCache::default();
        apply_live(&mut music, &mut game, &mut cache, &pack);
        let mixer = music.as_mut().unwrap();
        assert!(mixer.bgm_channel_playing(1), "the drain cue started");

        // Render past the four-sample buffer: a non-looping bank stops itself.
        mixer.render_for_test(4);
        assert!(
            !mixer.bgm_channel_playing(1),
            "the non-looping cue must stop at its buffer's end"
        );
    }

    /// `main06`, which RE 2 loads in one channel, plays the sum of its two,
    /// and in stereo once a film's end has made its buffer again.
    #[test]
    fn re2_a_listed_main_plays_its_channels_added() {
        let mut stereo = wav_bytes(&[1000, 3000].repeat(64));
        stereo[22] = 2;
        stereo[32] = 4;
        let (_path, pack) = pack_with_se(0x006, &stereo);
        let mut game = game_for(RoomId::parse("2020").unwrap());
        game.is_re2_room = true;
        let word = crate::bgm2::RoomMusic::from_word(0xff06);
        let place = game.re2_music_place();
        game.re2.music.enter_room(word, place);
        let mut mixer = Some(Mixer::capture());
        apply_live(&mut mixer, &mut game, &mut BgmCache::default(), &pack);
        let played = |mixer: &mut Option<Mixer>| {
            let mixer = mixer.as_mut().unwrap();
            mixer.take_captured();
            mixer.capture_frames(1, false);
            let out = mixer.captured().unwrap();
            [0, 2].map(|at| f32::from(i16::from_le_bytes([out[at], out[at + 1]])))
        };
        let gain = crate::se2::scaled_gain(game.re2.music.channels[0].volume, 100);
        let near = |got: [f32; 2], want: [f32; 2]| {
            let close = |side: usize| (got[side] - want[side] * gain).abs() < 1.5;
            assert!(close(0) && close(1), "{got:?}, {want:?} at {gain}");
        };
        near(played(&mut mixer), [4000.0; 2]);
        game.re2.music.ss_init2(true);
        mixer.as_mut().unwrap().set_bgm_channel_summed(0, false);
        near(played(&mut mixer), [1000.0, 3000.0]);
    }

    /// Under MONO a stereo track plays as the sum of its channels, as
    /// `mono_200` has it, by the mode its load found: one that plays when the
    /// option changes stays as it is, as `mono_option_200` has it, till the
    /// next load or a film's end.
    #[test]
    fn re2_a_track_takes_the_speakers_mode_it_loads_under() {
        let mut stereo = wav_bytes(&[1000, 3000].repeat(64));
        stereo[22] = 2;
        stereo[32] = 4;
        let (_path, pack) = pack_with_se(0x005, &stereo);
        let mut game = game_for(RoomId::parse("2000").unwrap());
        game.is_re2_room = true;
        let mut mixer = Some(Mixer::capture());
        let mut cache = BgmCache::default();
        let mut enter = |game: &mut GameState, mixer: &mut Option<Mixer>, main: u16| {
            let place = game.re2_music_place();
            let word = crate::bgm2::RoomMusic::from_word(0xff00 | main);
            game.re2.music.enter_room(word, place);
            apply_live(mixer, game, &mut cache, &pack);
        };
        let played = |game: &GameState, mixer: &mut Option<Mixer>| {
            let mixer = mixer.as_mut().unwrap();
            mixer.take_captured();
            mixer.capture_frames(1, game.re2.mono);
            let out = mixer.captured().unwrap();
            let gain = crate::se2::scaled_gain(game.re2.music.channels[0].volume, 100);
            [0, 2].map(|at| {
                let sample = f32::from(i16::from_le_bytes([out[at], out[at + 1]]));
                (sample / gain / 100.0).round() as i32 * 100
            })
        };
        let (both, sides) = ([4000; 2], [1000, 3000]);
        // Set after the room's words are read, as a session's start has it.
        let place = game.re2_music_place();
        let word = crate::bgm2::RoomMusic::from_word(0xff05);
        game.re2.music.enter_room(word, place);
        game.re2.set_mono(true);
        apply_live(&mut mixer, &mut game, &mut BgmCache::default(), &pack);
        assert_eq!(played(&game, &mut mixer), both);
        game.re2.set_mono(false);
        apply_live(&mut mixer, &mut game, &mut BgmCache::default(), &pack);
        assert_eq!(played(&game, &mut mixer), both, "it is loaded");
        enter(&mut game, &mut mixer, 0x3f);
        enter(&mut game, &mut mixer, 5);
        assert_eq!(played(&game, &mut mixer), sides);
        game.re2.set_mono(true);
        assert_eq!(played(&game, &mut mixer), sides, "it is loaded");
        // `SsSetPan` centres from its next call.
        let place = game.re2_music_place();
        game.re2.music.channels[0].pan = 9;
        game.re2.music.control([0, 0, 0, 0, 40], place);
        assert_eq!(game.re2.music.channels[0].pan, 0);
        game.re2.set_mono(false);
        game.re2.music.control([0, 0, 0, 0, 40], place);
        assert_eq!(game.re2.music.channels[0].pan, 39);
    }

    #[test]
    fn volume_ramp_steps_towards_silence_and_stops() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        game.bgm.state = 0x10;
        game.bgm.channels[1].track = Some(0x101);
        game.bgm.channels[1].volume = -9999;
        start_volume_ramp(&mut game, 1, 95, 30);
        assert_eq!(game.bgm.ramp.direction, (95 / 30) * 0x4E);
        assert_eq!(game.bgm.ramp.frames_left, 60);
        step_fade(&mut None, &mut game);
        assert!(
            game.bgm.channels[1].volume > -9999,
            "the first ramp tick raises the seed"
        );
        assert_eq!(game.bgm.ramp.frames_left, 59);

        // A ramp that passes silence stops the channel and resets the volume.
        game.bgm.channels[1].volume = -9999;
        start_volume_ramp(&mut game, 1, -95, 1);
        step_fade(&mut None, &mut game);
        assert!(!game.bgm.ramp.active());
        assert_eq!(game.bgm.channels[1].volume, -1);
        assert!(game.bgm.channels[1].stop);
    }

    /// `main_loop` runs `UpdateSoundDecay` right after `UpdateSoundFadeState`
    /// (MainLoop.cpp:215): a ramp on a fading channel steps from the volume
    /// the fade just left, and its `set_volume` reaches the bank at once.
    /// Reconciling the mixer after the tasks does not step it again.
    #[test]
    fn the_volume_ramp_steps_after_the_fade() {
        let (_path, pack) = empty_pack("ramp-order");
        let mut game = game_for(RoomId::parse("1000").unwrap());
        game.bgm.state = 0x08;
        game.bgm.channels[0].track = Some(0x013);
        game.bgm.channels[0].volume = -1000;
        let mut mixer = Some(audio::Mixer::capture());
        let wav = audio::Wav::from_s16(&[1000; 4096], 1, audio::SAMPLE_RATE);
        mixer.as_mut().unwrap().play_bgm_channel(0, wav, true);
        build_snd_fade_tbl(&mut game, -3, SCRIPT_FADE);
        start_volume_ramp(&mut game, 0, 90, 30);
        let direction = game.bgm.ramp.direction;
        step_fade(&mut mixer, &mut game);
        let faded = -1000 - 234;
        let ramped = faded + (400 / 60 * direction) / 100;
        assert_eq!(game.bgm.channels[0].volume, ramped);
        let gain = mixer.as_ref().unwrap().state().bgm_channel_gain(0);
        assert_eq!(gain, Some(sfx::volume_gain(ramped)));
        let mut cache = BgmCache::default();
        apply_live(&mut mixer, &mut game, &mut cache, &pack);
        assert_eq!(game.bgm.channels[0].volume, ramped);
        assert_eq!(game.bgm.ramp.frames_left, 59);

        // The ramp's last step stops the bank on the same tick.
        game.bgm.ramp.frames_left = 1;
        game.bgm.fade = Default::default();
        step_fade(&mut mixer, &mut game);
        assert!(!game.bgm.ramp.active());
        assert!(!game.bgm.channels[0].stop, "stopped straight away");
        assert!(!mixer.as_ref().unwrap().bgm_channel_playing(0));
        assert_eq!(
            mixer.as_ref().unwrap().state().bgm_channel_gain(0),
            Some(sfx::volume_gain(-1))
        );
    }

    /// The DIED screen's fade (`BuildSndFadeTbl(0xFD, 0x2B)`): 3 steps of
    /// 0x4E millibels, fade type 0x2B, and over once the step after the
    /// teardown's -2 has run.
    #[test]
    fn the_death_fade_runs_three_steps_down_a_tick() {
        let mut game = game_for(RoomId::parse("1000").unwrap());
        game.bgm.channels[0].track = Some(0x013);
        game.bgm.channels[0].volume = -1;
        let (steps, kind) = DEATH_FADE;
        build_snd_fade_tbl(&mut game, steps, kind);
        assert_eq!(game.bgm.fade.kind, 0x2B);
        assert_eq!(game.bgm.fade.dist_steps, -234);
        assert_eq!(game.bgm.fade.steps, [42, 0, 0]);

        let mut ticks = 0;
        while game.bgm.fade.active() {
            step_fade(&mut None, &mut game);
            ticks += 1;
        }
        assert_eq!(ticks, 42 + 29, "the steps, then -30 up to 0");
        step_fade(&mut None, &mut game);
        assert!(!game.bgm.fade.active(), "an idle fade stays idle");
    }

    #[test]
    fn snd_fade_steps_the_channels_down_then_stops_them() {
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        game.bgm.channels[0].track = Some(0x013);
        game.bgm.channels[0].volume = -1;
        game.bgm.channels[1].track = Some(0x101);
        game.bgm.channels[1].volume = -1;
        game.bgm.state = 0x08 | 0x10;
        build_snd_fade_tbl(&mut game, -5, SCRIPT_FADE);
        assert_eq!(game.bgm.fade.dist_steps, -5 * 0x4E);
        assert_eq!(game.bgm.fade.kind, 0x7F);
        assert_eq!(game.bgm.fade.steps[0], (-10000 + 1) / (-5 * 0x4E));
        assert_eq!(game.bgm.fade.steps[1], game.bgm.fade.steps[0]);
        assert_eq!(game.bgm.fade.steps[2], 0, "channel 2 has no bank");

        let steps = game.bgm.fade.steps[0];
        for _ in 0..steps {
            step_fade(&mut None, &mut game);
        }
        assert_eq!(
            game.bgm.channels[0].volume,
            (-1 - steps * 5 * 0x4E).max(-9999),
            "the fade stepped the channel down"
        );
        assert_eq!(game.bgm.fade.steps[0], 0);
        assert_eq!(game.bgm.fade.kind, -30, "the teardown countdown started");

        // The countdown stops the banks and finally clears them.
        for _ in 0..30 {
            step_fade(&mut None, &mut game);
        }
        assert!(!game.bgm.fade.active());
        assert!(game.bgm.channels.iter().all(|bank| bank.track.is_none()));
    }

    /// `UpdateSoundFade` sweeps the one-shot banks with the channels: a
    /// sounding effect steps down `dist_steps` a tick from its own volume, a
    /// `play_sfx` started mid-fade plays at its bank's faded volume, and the
    /// banks hold once the fade is over until they reload.
    #[test]
    fn snd_fade_steps_the_one_shot_banks_down_and_holds_them() {
        use crate::audio::{Wav, sfx_bank_key};
        let mut game = game_for(RoomId::parse("1000").unwrap());
        game.bgm.channels[0].track = Some(0x013);
        game.bgm.channels[0].volume = -1;
        let mut mixer = Some(audio::Mixer::capture());
        let wav = || Wav::from_s16(&[1000; 4096], 1, audio::SAMPLE_RATE);
        let footstep = sfx_bank_key(2, 5);
        let grunt = sfx_bank_key(3, 0);
        let unswept = sfx_bank_key(3, 9);
        {
            let mixer = mixer.as_mut().unwrap();
            mixer.play_sfx_on_bank(footstep, wav(), sfx::volume_gain(-1000), 0.5);
            mixer.play_bank_cue(unswept, wav(), None, None);
        }
        let state = |mixer: &Option<audio::Mixer>, key| {
            let state = mixer.as_ref().unwrap().state();
            (state.sfx_bank_volume(key), state.sfx_bank_gain(key))
        };

        build_snd_fade_tbl(&mut game, -3, SCRIPT_FADE);
        step_fade(&mut mixer, &mut game);
        // The first sweep steps the footstep's bank from the -1000 its
        // `set_volume` gave it.
        assert_eq!(state(&mixer, footstep).0, Some(-1000 - 234));
        assert_eq!(
            state(&mixer, footstep).1,
            Some(sfx::volume_gain(-1000 - 234))
        );
        assert_eq!(
            state(&mixer, unswept),
            (None, Some(1.0)),
            "record 9 is past the sweep"
        );

        // A grunt started mid-fade plays at its bank's faded volume.
        mixer
            .as_mut()
            .unwrap()
            .play_bank_cue(grunt, wav(), None, None);
        assert_eq!(state(&mixer, grunt).1, Some(sfx::volume_gain(-1 - 234)));
        // A `Play3DSnd` sets its bank's volume first, and the fade steps on
        // from there.
        mixer
            .as_mut()
            .unwrap()
            .play_sfx_on_bank(footstep, wav(), sfx::volume_gain(-1000), 0.5);
        assert_eq!(state(&mixer, footstep).0, Some(-1000));
        step_fade(&mut mixer, &mut game);
        assert_eq!(state(&mixer, footstep).0, Some(-1000 - 234));
        assert_eq!(
            state(&mixer, footstep).1,
            Some(sfx::volume_gain(-1000 - 234))
        );
        assert_eq!(state(&mixer, grunt).0, Some(-1 - 2 * 234));

        while game.bgm.fade.active() {
            step_fade(&mut mixer, &mut game);
        }
        // The channel's 42 steps, then the teardown's -1 nudge: held, not
        // stopped. The footstep's bank, reset to -1000 a tick in, hits the
        // floor; the grunt's, stepped from -1, stops short of it.
        let held = [(footstep, -9999), (grunt, -1 - 42 * 234 - 1)];
        for (key, volume) in held {
            assert_eq!(state(&mixer, key).0, Some(volume));
            assert_eq!(state(&mixer, key).1, Some(sfx::volume_gain(volume)));
        }
        assert_eq!(state(&mixer, unswept), (None, Some(1.0)));
        mixer
            .as_mut()
            .unwrap()
            .play_bank_cue(grunt, wav(), None, None);
        assert_eq!(state(&mixer, grunt).1, Some(sfx::volume_gain(held[1].1)));

        // `load_character_sfx` resets the character banks; the room's stay.
        game.reload_sfx_bank(3);
        step_fade(&mut mixer, &mut game);
        assert_eq!(state(&mixer, grunt).0, None);
        assert_eq!(state(&mixer, footstep).0, Some(-9999));
        mixer
            .as_mut()
            .unwrap()
            .play_bank_cue(grunt, wav(), None, None);
        assert_eq!(state(&mixer, grunt).1, Some(1.0));
    }

    /// The voice line fades with the banks.
    #[test]
    fn snd_fade_steps_the_voice_line_down() {
        let mut game = game_for(RoomId::parse("1000").unwrap());
        game.bgm.channels[0].track = Some(0x013);
        game.bgm.channels[0].volume = -1;
        let mut mixer = Some(audio::Mixer::capture());
        let wav = audio::Wav::from_s16(&[1000; 4096], 1, audio::SAMPLE_RATE);
        mixer
            .as_mut()
            .unwrap()
            .play_voice(wav, sfx::volume_gain(-300), 0.0);
        build_snd_fade_tbl(&mut game, -3, SCRIPT_FADE);
        for tick in 1..=3 {
            step_fade(&mut mixer, &mut game);
            let gain = mixer.as_ref().unwrap().state().voice_gain();
            assert_eq!(gain, Some(sfx::volume_gain(-300 - tick * 234)));
        }
    }

    /// The fade steps in [`step_fade`] alone: reconciling the mixer, which
    /// runs after the tick's tasks and again on a room load, neither steps
    /// the channels nor sweeps a sound a task just started.
    #[test]
    fn apply_live_does_not_step_the_fade() {
        use crate::audio::{Wav, sfx_bank_key};
        let (_path, pack) = empty_pack("fade-apply-live");
        let mut game = game_for(RoomId::parse("1000").unwrap());
        game.bgm.channels[0].track = Some(0x013);
        game.bgm.channels[0].volume = -1;
        let mut mixer = Some(audio::Mixer::capture());
        build_snd_fade_tbl(&mut game, -3, SCRIPT_FADE);
        step_fade(&mut mixer, &mut game);
        let key = sfx_bank_key(2, 5);
        mixer.as_mut().unwrap().play_sfx_on_bank(
            key,
            Wav::from_s16(&[1000; 4096], 1, audio::SAMPLE_RATE),
            sfx::volume_gain(-1000),
            0.0,
        );
        let mut cache = BgmCache::default();
        apply_live(&mut mixer, &mut game, &mut cache, &pack);
        assert_eq!(game.bgm.channels[0].volume, -1 - 234);
        assert_eq!(game.bgm.fade.steps[0], 41);
        let state = mixer.as_ref().unwrap().state();
        assert_eq!(state.sfx_bank_volume(key), Some(-1000));
        assert_eq!(state.sfx_bank_gain(key), Some(sfx::volume_gain(-1000)));
    }

    /// An RE2 room sweeps no bank volume, and leaves what one holds.
    #[test]
    fn an_re2_room_sweeps_no_bank_volume() {
        use crate::audio::{Wav, sfx_bank_key};
        let (_path, pack) = empty_pack("fade-re2");
        let mut game = game_for(RoomId::parse("1000").unwrap());
        let mut mixer = Some(audio::Mixer::capture());
        let key = sfx_bank_key(2, 0);
        mixer.as_mut().unwrap().play_sfx_on_bank(
            key,
            Wav::from_s16(&[1000; 4096], 1, audio::SAMPLE_RATE),
            0.5,
            0.0,
        );
        build_snd_fade_tbl(&mut game, -3, SCRIPT_FADE);
        step_fade(&mut mixer, &mut game);
        let stepped = mixer.as_ref().unwrap().state().sfx_bank_volume(key);
        assert!(stepped.is_some());
        let gain = mixer.as_ref().unwrap().state().sfx_bank_gain(key);
        game.is_re2_room = true;
        step_fade(&mut mixer, &mut game);
        let mut cache = BgmCache::default();
        apply_live(&mut mixer, &mut game, &mut cache, &pack);
        let state = mixer.as_ref().unwrap().state();
        assert_eq!(state.sfx_bank_volume(key), stepped);
        assert_eq!(state.sfx_bank_gain(key), gain, "no RE2 sweep");
    }

    #[test]
    fn bgm_stop_all_stops_banks_and_voice() {
        use crate::game::ScdGameHost;
        use crate::scd::host::ScdHost;
        use crate::scd::ir::Operand;
        use crate::scd::opcode::command_op;

        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);
        set_row(&mut game, id, 0x08);
        update_room_bgm(&mut game, id, None);
        game.voice.request = Some(crate::game::VoiceRequest {
            path: "voice/01_09.wav".to_string(),
            volume: 0,
            pan: 0,
        });
        game.set_voice_playing();
        let operands = [Operand {
            value: 0,
            target: None,
        }];
        {
            let mut host = ScdGameHost::new(&mut game);
            host.on_sound(command_op(0x4B).unwrap(), &operands);
        }
        assert_eq!(game.bgm.state, 0x08 << 8, "the mask moved to the high byte");
        assert!(!game.voice_playing(), "the voice wait flag cleared");
        assert!(game.voice.request.is_none());
        assert!(game.voice.stop_requested);
    }

    #[test]
    fn ff_room_target_stops_the_mixer_banks() {
        let _sdl = crate::audio::test_lock::sdl();
        let (_path, pack) = empty_pack("ff-stop");
        let id = RoomId::parse("1000").unwrap();
        let mut game = game_for(id);

        let _ = unsafe {
            sdl3_sys::hints::SDL_SetHint(sdl3_sys::hints::SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr())
        };
        let Some(mut mixer) = Mixer::open() else {
            eprintln!("skipping ff-room mixer test: no audio device");
            return;
        };
        mixer.play_bgm_channel(
            0,
            audio::Wav {
                format: audio::WavFormat::S16Le,
                channels: 1,
                sample_rate: 22050,
                data: vec![0, 0, 1, 0, 2, 0],
            },
            true,
        );
        assert!(mixer.bgm_channel_playing(0), "the fake bank is sounding");

        // The live state says channel 0 is enabled and loaded, then a 0xFF
        // room target fades everything out.
        game.bgm.state = 0x08;
        game.bgm.channels[0].track = Some(0x013);
        set_row(&mut game, id, 0xFF);
        update_room_bgm(&mut game, id, Some(id));
        assert!(game.bgm.stop_all, "the fade armed the mixer tear-down edge");

        let mut music = Some(mixer);
        let mut cache = BgmCache::default();
        apply_live(&mut music, &mut game, &mut cache, &pack);
        let mixer = music.as_ref().unwrap();
        assert!(
            !mixer.bgm_channel_playing(0),
            "a 0xFF room stops the sounding bank"
        );
        assert!(
            !mixer.bgm_channel_loaded(0),
            "fade_out_all destroys the mixer bank"
        );
        assert!(!game.bgm.stop_all, "the edge is consumed");
    }
}
