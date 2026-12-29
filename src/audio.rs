//! WAV parsing and a software mixer feeding one SDL3 stream.
//!
//! [`Mixer`] owns the only SDL audio stream in the engine. Every source is
//! converted to 16-bit signed mono at 22050 Hz on load (8-bit samples are
//! upsampled, other rates are linearly resampled), except a two-channel BGM
//! track loaded through [`Mixer::load_bgm_channel`], which keeps its stereo.
//! Each [`Mixer::update`] renders and queues interleaved stereo samples: three
//! independently controlled BGM channels, one dedicated voice (dialogue)
//! channel and a pool of one-shot voices, each with its own gain and pan.
//!
//! A one-shot started on a bank restarts that bank's voice (seek to sample 0)
//! when it is already sounding, matching the original's one DirectSound buffer
//! per sound record; distinct banks append, and the unkeyed test/UI path always
//! appends. The BGM channels and the voice channel each hold one buffer: a load
//! replaces it, a stop rewinds it and keeps it loaded, and a restart begins it
//! again from sample 0, matching the original's fixed bank set. Voices are
//! summed as 32-bit floats and each output sample is saturated to the 16-bit
//! rail, matching the hardware sum the original mixer relies on. A missing
//! device or a failed SDL call leaves the engine silent, never fatal.

use std::collections::HashMap;
use std::ffi::{CStr, c_int};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, Result, bail};
use sdl3_sys::audio::{
    SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, SDL_AUDIO_S16LE, SDL_AudioSpec, SDL_AudioStream,
    SDL_ClearAudioStream, SDL_DestroyAudioStream, SDL_GetAudioStreamQueued,
    SDL_GetCurrentAudioDriver, SDL_OpenAudioDeviceStream, SDL_PauseAudioStreamDevice,
    SDL_PutAudioStreamData, SDL_ResumeAudioStreamDevice, SDL_SetAudioStreamFormat,
};
use sdl3_sys::init::{SDL_INIT_AUDIO, SDL_InitSubSystem};

use crate::budget;
use crate::engine::SdlHandle;
use crate::music::TrackKind;

/// Sample rate of every mixer voice and of the output stream.
pub const SAMPLE_RATE: u32 = 22050;
/// Maximum number of one-shot voices mixed at once.
pub const MAX_SFX_VOICES: usize = 16;
/// Frames the mixer keeps queued ahead of the device.
const TARGET_QUEUED_FRAMES: usize = 2048;
/// Upper bound on the frames rendered in one `update`.
const MAX_RENDER_FRAMES: usize = 8192;
/// Bytes per output frame: two 16-bit channels.
const BYTES_PER_FRAME: usize = 4;
/// How many times an RE 2 mixer gives the device each frame ([`held`]).
const HOLD: usize = 2;

/// `pcm` with every stereo frame [`HOLD`] times. At the high quality
/// (`MarniSnd_Frequency`, 44100) RE 2's `SsCreateBuffer` (`0x435930`) puts
/// each 22050 Hz file through Windows' ACM converter, which holds every
/// sample for two: the recordings' samples are equal in pairs. The images
/// that leaves over 11 kHz, 6 dB under the band they mirror, are part of the
/// game's sound, and SDL's resampler would filter them out.
fn held(pcm: &[u8]) -> Vec<u8> {
    pcm.as_chunks::<BYTES_PER_FRAME>()
        .0
        .iter()
        .flat_map(|frame| std::iter::repeat_n(frame, HOLD).flatten().copied())
        .collect()
}

/// The player's level for each kind of game sound, as linear gains applied
/// on top of each sound's own. The master gain scales everything, the film
/// audio included; the film audio has no level of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volumes {
    /// Everything.
    pub master: f32,
    /// The BGM channels carrying music.
    pub music: f32,
    /// The BGM channels carrying an ambient loop (see
    /// [`crate::music::track_kind`]).
    pub ambient: f32,
    /// The one-shot pool's gameplay cues.
    pub effects: f32,
    /// The voice (dialogue) channel and a spoken BGM track.
    pub voice: f32,
    /// The menus' cues ([`Mixer::play_menu_sfx`]).
    pub menu: f32,
}

impl Default for Volumes {
    fn default() -> Self {
        Self {
            master: 1.0,
            music: 1.0,
            ambient: 1.0,
            effects: 1.0,
            voice: 1.0,
            menu: 1.0,
        }
    }
}

/// The gain for a 0..=100 volume setting. The curve is squared so equal
/// steps sound roughly equally loud.
pub fn percent_gain(percent: u8) -> f32 {
    let level = f32::from(percent.min(100)) / 100.0;
    level * level
}

/// The setting [`percent_gain`] made `gain` of.
fn gain_percent(gain: f32) -> i32 {
    (gain.max(0.0).sqrt() * 100.0).round() as i32
}

/// The volumes every [`Mixer`] renders with, as `f32` bits (master, music,
/// ambient, effects, voice, menu); 1.0 until [`set_volumes`].
static VOLUMES: [AtomicU32; 6] = [const { AtomicU32::new(0x3F80_0000) }; 6];

/// Set the volumes every mixer renders with from its next update. Audio
/// already queued on a device (about a tenth of a second) keeps its level.
pub fn set_volumes(volumes: Volumes) {
    let gains = [
        volumes.master,
        volumes.music,
        volumes.ambient,
        volumes.effects,
        volumes.voice,
        volumes.menu,
    ];
    for (slot, gain) in VOLUMES.iter().zip(gains) {
        slot.store(gain.max(0.0).to_bits(), Ordering::Relaxed);
    }
}

/// The music's and the ambience's settings, in percent, as every mixer scales
/// RE 2's music by them ([`Mixer::set_bgm_channel_level`]).
pub fn music_percents() -> [u8; 2] {
    let volumes = volumes();
    [volumes.music, volumes.ambient].map(|gain| gain_percent(gain).clamp(0, 100) as u8)
}

/// Whether every mixer renders for one speaker (the original's MONO), off
/// until [`set_mono`].
static MONO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mix for one speaker from the next update, or for two again: every pan is
/// centred and the two channels are mixed down into both. RE 2's own MONO
/// goes by each sound's load ([`Mixer::set_own_mono`]).
pub fn set_mono(mono: bool) {
    MONO.store(mono, Ordering::Relaxed);
}

fn mono() -> bool {
    MONO.load(Ordering::Relaxed)
}

/// Whether RE 2's SOUND page is below its high quality ([`set_high_quality`]).
static COARSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// RE 2's sound quality: high (`Config_set_squal`, `0x50B9E0`) makes its
/// buffers at 44100 Hz, which gives the device each frame twice (`held`).
/// The lower two make them at the files' own rate. What is loaded keeps its
/// own, so a mixer takes a change with its next music, a film's end or in
/// silence.
pub fn set_high_quality(high: bool) {
    COARSE.store(!high, Ordering::Relaxed);
}

fn volumes() -> Volumes {
    let gain = |index: usize| f32::from_bits(VOLUMES[index].load(Ordering::Relaxed));
    Volumes {
        master: gain(0),
        music: gain(1),
        ambient: gain(2),
        effects: gain(3),
        voice: gain(4),
        menu: gain(5),
    }
}

/// PCM sample format of a parsed WAV file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavFormat {
    /// Unsigned 8-bit samples.
    U8,
    /// Signed 16-bit little-endian samples.
    S16Le,
}

/// Parsed WAV file: source format plus the raw `data` chunk bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wav {
    /// Sample format taken from the `fmt ` chunk.
    pub format: WavFormat,
    /// Channel count taken from the `fmt ` chunk.
    pub channels: u16,
    /// Sample rate in Hz taken from the `fmt ` chunk.
    pub sample_rate: u32,
    /// Raw bytes of the `data` chunk, still in the source format.
    pub data: Vec<u8>,
}

impl Wav {
    /// The sound as `SsCreateBuffer` (`0x435930`) makes its buffer: with the
    /// speakers on MONO (`mono`) in one channel, a two-channel file's two
    /// added and held to 16 bits.
    pub fn loaded(self, mono: bool) -> Wav {
        if !mono || self.channels != 2 {
            return self;
        }
        let data = match self.format {
            WavFormat::U8 => (self.data.as_chunks::<2>().0.iter())
                .map(|&[left, right]| {
                    (i16::from(left) + i16::from(right) - 128).clamp(0, 255) as u8
                })
                .collect(),
            WavFormat::S16Le => (self.data.as_chunks::<4>().0.iter())
                .flat_map(|&[a, b, c, d]| {
                    let (left, right) = (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d]));
                    left.saturating_add(right).to_le_bytes()
                })
                .collect(),
        };
        Wav {
            channels: 1,
            data,
            ..self
        }
    }

    /// How many sample frames it holds.
    pub fn frame_count(&self) -> usize {
        let sample = match self.format {
            WavFormat::U8 => 1,
            WavFormat::S16Le => 2,
        };
        self.data.len() / (sample * usize::from(self.channels.max(1)))
    }

    /// Build the WAV form from already-decoded interleaved 16-bit samples.
    ///
    /// The OGG Vorbis decoder hands back PCM rather than a container, so a
    /// decoded stream is returned in the same shape the mixer consumes a WAV
    /// in: signed 16-bit little-endian samples, one run per channel.
    pub fn from_s16(samples: &[i16], channels: u16, sample_rate: u32) -> Self {
        let mut data = Vec::with_capacity(samples.len() * 2);
        for &sample in samples {
            data.extend_from_slice(&sample.to_le_bytes());
        }
        Self {
            format: WavFormat::S16Le,
            channels,
            sample_rate,
            data,
        }
    }
}

/// Parse a RIFF/WAVE image, returning its format and `data` chunk bytes.
///
/// Walks the chunk list, skipping anything that is not `fmt ` or `data`.
/// Integer PCM (8-bit unsigned or 16-bit little-endian signed) is returned
/// as is; Microsoft ADPCM (RE2's codec) is decoded to 16-bit samples
/// ([`crate::adpcm`]). Any sample rate and non-zero channel count is
/// accepted.
pub fn parse_wav(bytes: &[u8]) -> Result<Wav> {
    if bytes.len() < 12 {
        bail!("WAV file is smaller than the 12-byte RIFF header");
    }
    if &bytes[0..4] != b"RIFF" {
        bail!("not a RIFF file");
    }
    if &bytes[8..12] != b"WAVE" {
        bail!("RIFF file is not of WAVE form");
    }

    let mut format = None;
    let mut adpcm = None;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut data = None;

    let mut offset = 12usize;
    while offset < bytes.len() {
        if bytes.len() - offset < 8 {
            bail!("truncated chunk header at byte {offset}");
        }
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .context("WAV chunk size overflows the address space")?;
        if end > bytes.len() {
            bail!(
                "chunk `{}` at byte {offset} is truncated: {} declared bytes, {} available",
                chunk_label(id),
                size,
                bytes.len() - start
            );
        }

        match id {
            b"fmt " => {
                if size < 16 {
                    bail!("`fmt ` chunk is too small: {size} bytes, expected at least 16");
                }
                let fmt = &bytes[start..end];
                let tag = u16::from_le_bytes([fmt[0], fmt[1]]);
                if tag == crate::adpcm::FORMAT_TAG {
                    let decoder = crate::adpcm::Format::parse(fmt)?;
                    channels = decoder.channels;
                    sample_rate = decoder.sample_rate;
                    format = Some(WavFormat::S16Le);
                    adpcm = Some(decoder);
                    offset = end + (size & 1);
                    continue;
                }
                if tag != 1 {
                    bail!(
                        "unsupported WAV format tag {tag}: only integer PCM (1) and MS-ADPCM (2) are supported"
                    );
                }
                adpcm = None;
                let fmt_channels = u16::from_le_bytes([fmt[2], fmt[3]]);
                let fmt_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
                format = Some(match bits {
                    8 => WavFormat::U8,
                    16 => WavFormat::S16Le,
                    _ => bail!(
                        "unsupported WAV sample width {bits}: only 8- and 16-bit PCM are supported"
                    ),
                });
                if fmt_channels == 0 {
                    bail!("WAV declares zero channels");
                }
                if fmt_rate == 0 {
                    bail!("WAV declares a zero sample rate");
                }
                channels = fmt_channels;
                sample_rate = fmt_rate;
            }
            b"data" => {
                budget::check_len(size, budget::MAX_WAV_DATA, "WAV data chunk size")?;
                data = Some(bytes[start..end].to_vec());
            }
            _ => {}
        }

        offset = end + (size & 1);
    }

    let format = format.context("WAV file has no `fmt ` chunk")?;
    let mut data = data.context("WAV file has no `data` chunk")?;
    if let Some(decoder) = adpcm {
        let samples = crate::adpcm::decode(&decoder, &data)?;
        data = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            data.extend(sample.to_le_bytes());
        }
    }
    Ok(Wav {
        format,
        channels,
        sample_rate,
        data,
    })
}

/// Render a four-byte chunk id for error messages.
fn chunk_label(id: &[u8]) -> String {
    String::from_utf8_lossy(id).into_owned()
}

/// Convert a parsed WAV to signed 16-bit mono at [`SAMPLE_RATE`].
///
/// 8-bit unsigned samples are centered and scaled up by 8 bits; 16-bit
/// samples are read little-endian. Multi-channel data is averaged down to
/// mono, and any other sample rate is linearly resampled. Both the source
/// sample count and the resampled result are capped at
/// [`budget::MAX_WAV_SAMPLES`], so a tiny sample rate cannot expand a small
/// file into an unbounded buffer.
fn to_mono(wav: &Wav) -> Result<Vec<i16>> {
    let mut mono: Vec<i16> = match wav.format {
        WavFormat::U8 => {
            budget::check_len(wav.data.len(), budget::MAX_WAV_SAMPLES, "WAV sample count")?;
            wav.data
                .iter()
                .map(|&byte| (i16::from(byte) - 128) << 8)
                .collect()
        }
        WavFormat::S16Le => {
            let samples = wav.data.len() / 2;
            budget::check_len(samples, budget::MAX_WAV_SAMPLES, "WAV sample count")?;
            wav.data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|chunk| i16::from_le_bytes(*chunk))
                .collect()
        }
    };

    if wav.channels > 1 {
        let channels = usize::from(wav.channels);
        budget::check_len(
            mono.len() / channels,
            budget::MAX_WAV_SAMPLES,
            "WAV frame count",
        )?;
        mono = mono
            .chunks(channels)
            .map(|frame| {
                let sum: i32 = frame.iter().map(|&sample| i32::from(sample)).sum();
                (sum / channels as i32) as i16
            })
            .collect();
    }

    if wav.sample_rate != SAMPLE_RATE {
        mono = resample_linear(&mono, wav.sample_rate, SAMPLE_RATE)?;
    }
    Ok(mono)
}

/// Linearly resample `input` from `from` Hz to `to` Hz.
///
/// The output length is checked against [`budget::MAX_WAV_SAMPLES`] and the
/// buffer is reserved through [`budget::alloc`].
fn resample_linear(input: &[i16], from: u32, to: u32) -> Result<Vec<i16>> {
    if input.is_empty() || from == 0 || to == 0 || from == to {
        return Ok(input.to_vec());
    }

    let out_len_u64 = input.len() as u64 * u64::from(to) / u64::from(from);
    let out_len = usize::try_from(out_len_u64).context("resampled WAV length overflows")?;
    budget::check_len(
        out_len,
        budget::MAX_WAV_SAMPLES,
        "resampled WAV sample count",
    )?;
    let mut out = budget::alloc::<i16>(out_len, "resampled WAV buffer")?;
    for index in 0..out_len {
        let position = index as f64 * f64::from(from) / f64::from(to);
        let base = position.floor() as usize;
        let fraction = (position - base as f64) as f32;
        let a = f32::from(input[base.min(input.len() - 1)]);
        let b = f32::from(input[(base + 1).min(input.len() - 1)]);
        out.push((a + (b - a) * fraction) as i16);
    }
    Ok(out)
}

/// Convert a parsed two-channel WAV to interleaved signed 16-bit stereo at
/// [`SAMPLE_RATE`], each channel converted as [`to_mono`] converts one.
fn to_stereo(wav: &Wav) -> Result<Vec<i16>> {
    let channel = |index: usize| -> Result<Vec<i16>> {
        let sample = match wav.format {
            WavFormat::U8 => 1,
            WavFormat::S16Le => 2,
        };
        let data: Vec<u8> = wav
            .data
            .chunks_exact(sample * 2)
            .flat_map(|frame| frame[index * sample..(index + 1) * sample].iter().copied())
            .collect();
        to_mono(&Wav {
            format: wav.format,
            channels: 1,
            sample_rate: wav.sample_rate,
            data,
        })
    };
    let (left, right) = (channel(0)?, channel(1)?);
    Ok(left
        .iter()
        .zip(&right)
        .flat_map(|(&l, &r)| [l, r])
        .collect())
}

/// Convert a WAV to mono for playback, logging and dropping an over-cap source.
fn mono_or_warn(wav: &Wav) -> Option<Vec<i16>> {
    match to_mono(wav) {
        Ok(mono) => Some(mono),
        Err(error) => {
            crate::warning!("[audio] dropping WAV: {error:#}");
            None
        }
    }
}

/// Convert a two-channel WAV to stereo for playback, logging and dropping an
/// over-cap source.
fn stereo_or_warn(wav: &Wav) -> Option<Vec<i16>> {
    match to_stereo(wav) {
        Ok(stereo) => Some(stereo),
        Err(error) => {
            crate::warning!("[audio] dropping WAV: {error:#}");
            None
        }
    }
}

/// The original's DirectSound pan law for `pan`, where -1 is hard left, 1 is
/// hard right and 0 is centered.
///
/// The game hands DirectSound a raw pan `(right - left) * 0x4E` in
/// `-10000..=10000` hundredths of a decibel. DirectSound keeps the near
/// channel at full scale and attenuates the far channel by `|pan|` hundredths
/// of a decibel, i.e. `10^(-|pan| / 2000)` in amplitude, so a centered cue
/// plays at full level in both channels and a hard pan leaves the far channel
/// at -100 dB.
fn pan_gains(pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    let far = 10.0f32.powf(-pan.abs() * 5.0);
    if pan > 0.0 { (far, 1.0) } else { (1.0, far) }
}

/// The original's one-buffer-per-bank key: the bank table in the high byte
/// (`play_sfx`'s 0 room SFX pair, 1 weapon, 2 room/enemy, 3 character) and
/// its slot in the low byte.
pub(crate) fn sfx_bank_key(bank: u8, slot: u8) -> u64 {
    (u64::from(bank) << 8) | u64::from(slot)
}

/// The one-shot records `UpdateSoundFade` sweeps, as `(bank table, records)`
/// in its order (0x004802f5-0x00480423): 16 weapon, 2 room SFX, the first 9
/// character and 48 room/enemy records.
const FADED_SFX_BANKS: [(u8, u8); 4] = [(1, 16), (0, 2), (3, 9), (2, 48)];

/// A bank's volume when it loads (`g_SfxVolume` and its siblings idle at -1).
const BANK_LOAD_VOLUME: i32 = -1;

/// What a one-shot bank's DirectSound buffer holds between its sounds. The
/// original's volume and pan belong to the buffer, not the sound: a load sets
/// them (`pan_set(bank, 0)`), and they outlive every sound the bank plays.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct BankMix {
    /// Millibels from the bank's last `set_volume` or fade step; `None` at
    /// its load volume, which plays at full gain.
    volume: Option<i32>,
    /// The pan from the bank's last `pan_set` (-1 left, 1 right).
    pan: f32,
}

/// `set_volume`'s clamp of a DirectSound volume to `-9999..=-1` millibels.
fn clamp_bank_volume(millibels: i32) -> i32 {
    millibels.clamp(-9999, -1)
}

/// The millibels a linear gain stands for (`10^(mB / 2000)` inverted).
pub(crate) fn gain_millibels(gain: f32) -> i32 {
    if gain <= 0.0 {
        return -10000;
    }
    (2000.0 * gain.log10()).round() as i32
}

/// `apply_vol_delta` (SoundApi): step a bank volume by `delta` millibels,
/// reading the 2000 sentinel as silence and clamping like `set_volume`.
fn step_bank_volume(volume: i32, delta: i32) -> i32 {
    let volume = if volume == 2000 { -9999 } else { volume };
    clamp_bank_volume(volume + delta)
}

/// A one-shot's or a voice line's samples at [`SAMPLE_RATE`].
#[derive(Clone, Debug)]
pub(crate) struct Pcm {
    /// Mono samples, or interleaved left and right when `stereo`.
    samples: Vec<i16>,
    stereo: bool,
}

impl From<Vec<i16>> for Pcm {
    fn from(samples: Vec<i16>) -> Self {
        Self {
            samples,
            stereo: false,
        }
    }
}

impl Pcm {
    /// The frames it holds.
    fn frames(&self) -> usize {
        if self.stereo {
            self.samples.len() / 2
        } else {
            self.samples.len()
        }
    }

    fn is_empty(&self) -> bool {
        self.frames() == 0
    }

    /// The left and right samples of frame `pos`.
    fn frame(&self, pos: usize) -> (f32, f32) {
        let (left, right) = if self.stereo {
            (self.samples[pos * 2], self.samples[pos * 2 + 1])
        } else {
            (self.samples[pos], self.samples[pos])
        };
        (f32::from(left), f32::from(right))
    }
}

/// One playing buffer with its mix parameters.
#[derive(Clone, Debug)]
struct Voice {
    pcm: Pcm,
    /// The position in frames.
    pos: usize,
    gain: f32,
    /// The voice channel's DirectSound volume in millibels, which the
    /// scripted fade steps (a one-shot's lives on its bank instead).
    volume: i32,
    pan: f32,
    looping: bool,
    /// Start order among one-shot voices; smaller values are older.
    seq: u64,
    /// The one-shot's bank, when it has one. A repeated cue on the same bank
    /// restarts this voice instead of appending a new one; `None` voices (the
    /// unkeyed test/UI entries) never match.
    bank: Option<u64>,
    /// The player's level it plays at.
    bus: SfxBus,
}

/// Which of the player's levels a one-shot follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SfxBus {
    /// The effects volume.
    Effects,
    /// A menu cue: the menu volume.
    Menu,
    /// None but the master: RE 2's `SsSetVol` has the effects volume in the
    /// gain already, ahead of its curve.
    InGain,
}

impl Voice {
    fn new(pcm: Pcm, gain: f32, pan: f32, looping: bool, seq: u64) -> Self {
        Self {
            pcm,
            pos: 0,
            gain,
            volume: clamp_bank_volume(gain_millibels(gain)),
            pan,
            looping,
            seq,
            bank: None,
            bus: SfxBus::Effects,
        }
    }

    /// Re-arm this voice for `bank`: replace the buffer and mix parameters,
    /// seek to sample 0 and take the newest start order.
    fn restart(&mut self, bank: u64, pcm: Pcm, gain: f32, pan: f32, seq: u64) {
        self.pcm = pcm;
        self.pos = 0;
        self.gain = gain.max(0.0);
        self.volume = clamp_bank_volume(gain_millibels(gain));
        self.pan = pan;
        self.looping = false;
        self.seq = seq;
        self.bank = Some(bank);
        self.bus = SfxBus::Effects;
    }

    /// Whether a one-shot voice has played its whole buffer.
    fn finished(&self) -> bool {
        !self.looping && self.pos >= self.pcm.frames()
    }
}

/// One of the three BGM banks: a loaded buffer, its mix parameters and
/// whether it is currently sounding.
///
/// `playing` separates "loaded but silent" (the original's `setSndStop`, or a
/// bank whose enable bit is clear) from "sounding"; the buffer stays loaded
/// either way so a later restart needs no reload.
#[derive(Clone, Debug)]
pub(crate) struct BgmChannel {
    /// Mono samples, or interleaved left and right when `stereo`.
    pcm: Vec<i16>,
    /// The position in frames.
    pos: usize,
    /// A two-channel track: the original's DirectSound buffers keep a stereo
    /// track's two channels, and its pan lowers one of them.
    stereo: bool,
    /// A stereo track that RE 2 loads in one channel
    /// ([`crate::bgm2::main_mono`]): its converter adds the two, and doesn't
    /// average them.
    summed: bool,
    /// RE 2 loads it at 11025 Hz and 8 bits, in one channel
    /// ([`crate::bgm2::main_cut`]).
    cut: bool,
    gain: f32,
    /// RE 2's level for `SsSetVol`, on top of `gain`: the player's volume
    /// scales it ahead of the curve, not after, and 127 is then full volume.
    level: Option<u16>,
    pan: f32,
    looping: bool,
    playing: bool,
    /// What the track carries, which picks the player volume it follows.
    kind: TrackKind,
}

impl BgmChannel {
    fn new(pcm: Vec<i16>, looping: bool) -> Self {
        Self {
            pcm,
            pos: 0,
            stereo: false,
            summed: false,
            cut: false,
            gain: 1.0,
            level: None,
            pan: 0.0,
            looping,
            playing: true,
            kind: TrackKind::Music,
        }
    }

    /// The channel's gain with the player's `volumes`. `SsSetVol`
    /// (`0x434AB0`) multiplies a level by `Bgm_vol`'s percent and puts the
    /// result through its curve; a gain without a level has the player's
    /// beside it. The two are apart, for the mix to take one after the other.
    fn mixed_gain(&self, volumes: &Volumes) -> [f32; 2] {
        let player = match self.kind {
            TrackKind::Music => volumes.music,
            TrackKind::Ambient => volumes.ambient,
            TrackKind::Voice => volumes.voice,
        };
        match self.level {
            Some(level) => [
                self.gain * crate::se2::scaled_gain(level, gain_percent(player)),
                1.0,
            ],
            None => [self.gain, player],
        }
    }

    /// The frames the buffer holds.
    fn frames(&self) -> usize {
        if self.stereo {
            self.pcm.len() / 2
        } else {
            self.pcm.len()
        }
    }

    /// Sample `at` of the track at 11025 Hz and 8 bits. Windows' ACM
    /// converter, which `SsCreateBuffer` (`0x435930`) goes through, adds the
    /// channels, keeps the second of each two samples and drops its low byte.
    fn cut_sample(&self, at: usize) -> f32 {
        let at = at * 2 + 1;
        let sample = if self.stereo {
            self.pcm[at * 2].saturating_add(self.pcm[at * 2 + 1])
        } else {
            self.pcm[at]
        };
        f32::from(sample & !0xff)
    }

    /// The left and right samples of the frame at `pos`. A stereo track
    /// loaded in one channel ([`Self::summed`]) plays its channels' sum on
    /// both sides, held to 16 bits. A [`Self::cut`] one plays the samples
    /// left of it, with the middle of two between them.
    fn frame(&self) -> (f32, f32) {
        if self.cut && self.frames() >= 2 {
            let kept = self.frames() / 2;
            let at = (self.pos / 2).min(kept - 1);
            let mut sample = self.cut_sample(at);
            if self.pos % 2 == 1 {
                sample = (sample + self.cut_sample((at + 1) % kept)) / 2.0;
            }
            return (sample, sample);
        }
        if self.stereo {
            let left = self.pcm[self.pos * 2];
            let right = self.pcm[self.pos * 2 + 1];
            if self.summed {
                let sum = f32::from(left.saturating_add(right));
                return (sum, sum);
            }
            (f32::from(left), f32::from(right))
        } else {
            let sample = f32::from(self.pcm[self.pos]);
            (sample, sample)
        }
    }
}

/// One playing film-audio track: interleaved stereo s16 at the mixer's rate,
/// its play offset in stereo frames and how many frames it has rendered.
///
/// The movie loader appends one frame of film audio at a time; the counter is
/// the audio-led playback clock, so it counts only frames the mixer actually
/// rendered (silence after the queued tail does not advance it).
#[derive(Clone, Debug)]
struct MovieAudio {
    pcm: Vec<i16>,
    /// Play offset in stereo frames.
    pos: usize,
    /// Stereo frames rendered since the track was loaded.
    consumed: u64,
}

/// Device-independent mixer state: the BGM banks, the voice channel, the
/// one-shot pool and their mix parameters.
///
/// Visible to the crate so behaviour tests can drive the mixer without an SDL
/// device. Every one-shot start appends a voice, so the same source may be
/// sounding many times over.
pub(crate) struct MixState {
    bgm_channels: [Option<BgmChannel>; MixState::BGM_CHANNELS],
    voice: Option<Voice>,
    voice_finished: bool,
    sfx: Vec<Voice>,
    next_sfx_seq: u64,
    /// The film's stereo audio, mixed alongside the game sounds.
    movie: Option<MovieAudio>,
    /// True while a film holds the game sounds: BGM, voice and one-shots are
    /// skipped but keep their buffers; the film still renders.
    game_paused: bool,
    /// BGM channels that were sounding when a film paused them, so a resume
    /// restarts exactly those from sample 0.
    paused_bgm: [bool; 3],
    /// Whether the voice bank was sounding when a film paused it.
    paused_voice: bool,
    /// The player's levels; [`Mixer::update`] refreshes them before each
    /// render.
    volumes: Volumes,
    /// The speakers' mode as of the last update ([`set_mono`]).
    mono: bool,
    /// The sounds are RE 2's, whose MONO is made at each load
    /// ([`Wav::loaded`]) and each `SsSetPan`: the mix isn't folded.
    own_mono: bool,
    /// RE 2's sound quality is below high ([`set_high_quality`]).
    coarse: bool,
    /// The DirectSound volume and pan each one-shot bank holds. A
    /// `Play3DSnd` or `PlayEntitySnd` sets the volume, a `Snd_em` the pan, a
    /// fade steps the volume, and every cue plays at whatever the bank holds
    /// of the rest until the bank reloads. A bank without an entry is as it
    /// loaded: full volume, centred.
    banks: HashMap<u64, BankMix>,
    /// The game's [`crate::game::GameState::sfx_bank_loads`] last seen.
    bank_loads: [u32; 4],
}

impl MixState {
    pub(crate) fn new() -> Self {
        Self {
            bgm_channels: Default::default(),
            voice: None,
            voice_finished: false,
            sfx: Vec::new(),
            next_sfx_seq: 0,
            movie: None,
            game_paused: false,
            paused_bgm: [false; 3],
            paused_voice: false,
            volumes: Volumes::default(),
            mono: false,
            own_mono: false,
            coarse: false,
            banks: HashMap::new(),
            bank_loads: [0; 4],
        }
    }

    /// One step of `UpdateSoundFade`'s bank sweeps (SoundApi.cpp, 0x004802f5-
    /// 0x00480423): the voice bank, then every faded one-shot record, each
    /// stepped by `delta` millibels through `apply_vol_delta`. A sounding
    /// voice takes its bank's new volume at once; its pan is untouched. The
    /// volumes hold once the fade is over: nothing stops the one-shots.
    pub(crate) fn fade_sound_banks(&mut self, delta: i32) {
        if let Some(voice) = &mut self.voice {
            voice.volume = step_bank_volume(voice.volume, delta);
            voice.gain = crate::sfx::volume_gain(voice.volume);
        }
        for (bank, records) in FADED_SFX_BANKS {
            for slot in 0..records {
                let key = sfx_bank_key(bank, slot);
                let mix = self.banks.entry(key).or_default();
                let volume = step_bank_volume(mix.volume.unwrap_or(BANK_LOAD_VOLUME), delta);
                mix.volume = Some(volume);
                let gain = crate::sfx::volume_gain(volume);
                if let Some(voice) = self.sfx.iter_mut().find(|voice| voice.bank == Some(key)) {
                    voice.gain = gain;
                }
            }
        }
    }

    /// Reset the held volume and pan of every bank table whose load count
    /// changed since the last call: a reload sets each bank's afresh.
    pub(crate) fn sync_sfx_bank_loads(&mut self, loads: [u32; 4]) {
        for (table, (seen, now)) in self.bank_loads.iter_mut().zip(loads).enumerate() {
            if *seen != now {
                *seen = now;
                self.banks.retain(|key, _| (key >> 8) as usize != table);
            }
        }
    }

    /// Drop every held bank volume and pan (RE2's `SsInit2` makes every
    /// buffer again).
    pub(crate) fn forget_sfx_banks(&mut self) {
        self.banks.clear();
    }

    /// `bank`'s held volume, once a sound or a fade has set it.
    #[cfg(test)]
    pub(crate) fn sfx_bank_volume(&self, bank: u64) -> Option<i32> {
        self.banks.get(&bank).and_then(|mix| mix.volume)
    }

    /// `bank`'s held pan.
    #[cfg(test)]
    pub(crate) fn sfx_bank_held_pan(&self, bank: u64) -> f32 {
        self.banks.get(&bank).map_or(0.0, |mix| mix.pan)
    }

    /// The gain of `bank`'s sounding one-shot.
    #[cfg(test)]
    pub(crate) fn sfx_bank_gain(&self, bank: u64) -> Option<f32> {
        self.sfx
            .iter()
            .find(|voice| voice.bank == Some(bank))
            .map(|voice| voice.gain)
    }

    /// The pan of `bank`'s sounding one-shot.
    #[cfg(test)]
    pub(crate) fn sfx_bank_pan(&self, bank: u64) -> Option<f32> {
        self.sfx
            .iter()
            .find(|voice| voice.bank == Some(bank))
            .map(|voice| voice.pan)
    }

    /// BGM channel `index`'s gain.
    #[cfg(test)]
    pub(crate) fn bgm_channel_gain(&self, index: usize) -> Option<f32> {
        self.bgm_channels
            .get(index)
            .and_then(Option::as_ref)
            .map(|channel| channel.mixed_gain(&Volumes::default()).iter().product())
    }

    /// The voice channel's gain.
    #[cfg(test)]
    pub(crate) fn voice_gain(&self) -> Option<f32> {
        self.voice.as_ref().map(|voice| voice.gain)
    }

    /// Number of BGM channel slots: RE1's three (`g_SndBank`), and RE2's sub
    /// BGM's two above its main's three.
    pub(crate) const BGM_CHANNELS: usize = 5;

    /// Whether BGM channel `index`'s track plays as one channel.
    #[cfg(test)]
    pub(crate) fn bgm_channel_summed(&self, index: usize) -> Option<bool> {
        Some(self.bgm_channels.get(index)?.as_ref()?.summed)
    }

    /// Number of one-shot voices currently sounding.
    #[cfg(test)]
    pub(crate) fn active_sfx(&self) -> usize {
        self.sfx.len()
    }

    /// Load `pcm` into BGM channel `index`, replacing any loaded bank. The
    /// channel is left stopped; the caller starts it with
    /// [`MixState::restart_bgm_channel`] or [`MixState::play_bgm_channel`].
    pub(crate) fn load_bgm_channel(&mut self, index: usize, pcm: Vec<i16>, looping: bool) {
        if index >= Self::BGM_CHANNELS {
            return;
        }
        self.bgm_channels[index] = (!pcm.is_empty()).then(|| BgmChannel::new(pcm, looping));
    }

    /// Play channel `index`'s stereo track as the sum of its channels, or not.
    pub(crate) fn set_bgm_channel_summed(&mut self, index: usize, summed: bool) {
        if let Some(Some(channel)) = self.bgm_channels.get_mut(index) {
            channel.summed = summed;
        }
    }

    /// Play channel `index`'s track cut to 11025 Hz and 8 bits, or not.
    pub(crate) fn set_bgm_channel_cut(&mut self, index: usize, cut: bool) {
        if let Some(Some(channel)) = self.bgm_channels.get_mut(index) {
            channel.cut = cut;
        }
    }

    /// [`MixState::load_bgm_channel`] for interleaved stereo `pcm`.
    pub(crate) fn load_bgm_channel_stereo(&mut self, index: usize, pcm: Vec<i16>, looping: bool) {
        if index >= Self::BGM_CHANNELS {
            return;
        }
        self.bgm_channels[index] = (pcm.len() >= 2).then(|| BgmChannel {
            stereo: true,
            ..BgmChannel::new(pcm, looping)
        });
    }

    /// Load `pcm` into BGM channel `index` and start it from sample 0.
    fn play_bgm_channel(&mut self, index: usize, pcm: Vec<i16>, looping: bool) {
        self.load_bgm_channel(index, pcm, looping);
        self.restart_bgm_channel(index);
    }

    /// Stop BGM channel `index`, rewinding it and keeping its buffer loaded.
    pub(crate) fn stop_bgm_channel(&mut self, index: usize) {
        if let Some(channel) = self.bgm_channels.get_mut(index).and_then(Option::as_mut) {
            channel.playing = false;
            channel.pos = 0;
        }
    }

    /// Start BGM channel `index` from sample 0 (the original's `SetSndSlot`).
    /// A channel with no loaded buffer is a no-op.
    pub(crate) fn restart_bgm_channel(&mut self, index: usize) {
        if let Some(channel) = self.bgm_channels.get_mut(index).and_then(Option::as_mut) {
            channel.playing = true;
            channel.pos = 0;
        }
    }

    /// Set BGM channel `index`'s gain; negative values are clamped to zero.
    pub(crate) fn set_bgm_channel_volume(&mut self, index: usize, gain: f32) {
        if let Some(channel) = self.bgm_channels.get_mut(index).and_then(Option::as_mut) {
            channel.gain = gain.max(0.0);
            channel.level = None;
        }
    }

    /// Set BGM channel `index` to RE 2's `level` (0-127), which the player's
    /// volume scales ahead of `SsSetVol`'s curve, with `fade` on top.
    pub(crate) fn set_bgm_channel_level(&mut self, index: usize, level: u16, fade: f32) {
        if let Some(channel) = self.bgm_channels.get_mut(index).and_then(Option::as_mut) {
            channel.gain = fade.max(0.0);
            channel.level = Some(level);
        }
    }

    /// Set BGM channel `index`'s pan (-1 left, 1 right).
    pub(crate) fn set_bgm_channel_pan(&mut self, index: usize, pan: f32) {
        if let Some(channel) = self.bgm_channels.get_mut(index).and_then(Option::as_mut) {
            channel.pan = pan.clamp(-1.0, 1.0);
        }
    }

    /// Set whether BGM channel `index` repeats when it reaches its end.
    pub(crate) fn set_bgm_channel_looping(&mut self, index: usize, looping: bool) {
        if let Some(channel) = self.bgm_channels.get_mut(index).and_then(Option::as_mut) {
            channel.looping = looping;
        }
    }

    /// Say what BGM channel `index`'s loaded track carries.
    pub(crate) fn set_bgm_channel_kind(&mut self, index: usize, kind: TrackKind) {
        if let Some(channel) = self.bgm_channels.get_mut(index).and_then(Option::as_mut) {
            channel.kind = kind;
        }
    }

    /// Whether BGM channel `index` has a loaded buffer.
    #[cfg(test)]
    pub(crate) fn bgm_channel_loaded(&self, index: usize) -> bool {
        self.bgm_channels.get(index).is_some_and(Option::is_some)
    }

    /// Whether BGM channel `index` is currently sounding.
    pub(crate) fn bgm_channel_playing(&self, index: usize) -> bool {
        self.bgm_channels
            .get(index)
            .and_then(Option::as_ref)
            .is_some_and(|channel| channel.playing)
    }

    /// Drop every BGM bank and its buffer.
    pub(crate) fn stop_all_bgm(&mut self) {
        self.bgm_channels = Default::default();
    }

    /// Replace the voice (dialogue) buffer and start it from sample 0.
    pub(crate) fn play_voice(&mut self, pcm: impl Into<Pcm>, gain: f32, pan: f32) {
        let pcm = pcm.into();
        self.voice_finished = false;
        self.voice = (!pcm.is_empty()).then(|| Voice::new(pcm, gain.max(0.0), pan, false, 0));
    }

    /// Drop every sounding one-shot.
    pub(crate) fn stop_all_sfx(&mut self) {
        self.sfx.clear();
    }

    /// Stop the voice channel and clear its finished report.
    pub(crate) fn stop_voice(&mut self) {
        self.voice = None;
        self.voice_finished = false;
    }

    /// Whether the voice channel has a buffer loaded.
    pub(crate) fn voice_playing(&self) -> bool {
        self.voice.is_some()
    }

    /// Whether the voice channel has played a buffer to its end since the last
    /// [`MixState::play_voice`] or [`MixState::stop_voice`]. The flag is sticky
    /// until then, so the engine cannot miss a completion between ticks.
    pub(crate) fn voice_finished(&self) -> bool {
        self.voice_finished
    }

    /// Start a one-shot voice on `bank`, the original's one-buffer-per-sound
    /// rule.
    ///
    /// When the bank already has a one-shot voice it is restarted (buffer and
    /// mix parameters replaced, seek to sample 0) instead of appending, so two
    /// cues on the same bank cut each other off exactly like DirectSound's
    /// single buffer does. Distinct banks still append, and a full pool steals
    /// the voice that has played the most of its buffer; voices tied on
    /// progress give way oldest-first, so a burst of new sounds can never
    /// evict the copy that was just started.
    pub(crate) fn play_sfx_on_bank(&mut self, bank: u64, pcm: impl Into<Pcm>, gain: f32, pan: f32) {
        self.play_bank_cue(bank, pcm, Some(gain), Some(pan));
    }

    /// Start a one-shot on `bank`, first setting the bank's volume to `gain`
    /// and its pan to `pan` where given; the rest plays at what the bank
    /// holds. RE1's `Play3DSnd` and `PlayEntitySnd` only `set_volume`
    /// (Bio.exe 0x468279, 0x468484), `Snd_em` only `pan_set`s (0x468503)
    /// and `play_sfx` sets neither (0x0047fb10): the sound plays at the
    /// volume and pan the bank's last sound or a fade left.
    pub(crate) fn play_bank_cue(
        &mut self,
        bank: u64,
        pcm: impl Into<Pcm>,
        gain: Option<f32>,
        pan: Option<f32>,
    ) {
        let pcm = pcm.into();
        if pcm.is_empty() {
            return;
        }
        let held = self.banks.get(&bank).copied().unwrap_or_default();
        if gain.is_some() || pan.is_some() {
            let mix = self.banks.entry(bank).or_default();
            if let Some(gain) = gain {
                mix.volume = Some(clamp_bank_volume(gain_millibels(gain)));
            }
            if let Some(pan) = pan {
                mix.pan = pan;
            }
        }
        let gain = gain.unwrap_or_else(|| held.volume.map_or(1.0, crate::sfx::volume_gain));
        self.start_sfx_on_bank(bank, pcm, gain, pan.unwrap_or(held.pan));
    }

    /// [`MixState::play_bank_cue`] with the buffer looping
    /// (`DSBPLAY_LOOPING`, RE2's `SsPlay` with flag 1): it plays until
    /// [`MixState::stop_sfx_bank`], or until the bank's next cue, which
    /// restarts the buffer without the loop as a second `Play` does.
    pub(crate) fn play_bank_loop(
        &mut self,
        bank: u64,
        pcm: impl Into<Pcm>,
        gain: Option<f32>,
        pan: Option<f32>,
    ) {
        let pcm = pcm.into();
        if pcm.is_empty() {
            return;
        }
        self.play_bank_cue(bank, pcm, gain, pan);
        if let Some(voice) = self.sfx.iter_mut().find(|voice| voice.bank == Some(bank)) {
            voice.looping = true;
        }
    }

    /// Set `bank`'s volume and pan ([`Mixer::set_sfx_bank`]).
    pub(crate) fn set_sfx_bank(&mut self, bank: u64, gain: f32, pan: f32) {
        let mix = self.banks.entry(bank).or_default();
        mix.volume = Some(clamp_bank_volume(gain_millibels(gain)));
        mix.pan = pan;
        if let Some(voice) = self.sfx.iter_mut().find(|voice| voice.bank == Some(bank)) {
            voice.gain = gain;
            voice.pan = pan;
        }
    }

    /// Stop `bank`'s buffer (RE2's `SsStopGroup` of one slot).
    pub(crate) fn stop_sfx_bank(&mut self, bank: u64) {
        self.sfx.retain(|voice| voice.bank != Some(bank));
    }

    /// Stop every buffer of bank table `table` (the high byte of
    /// [`sfx_bank_key`]): the table's buffers are released (RE2's
    /// `SsUnloadGroup`), and what they held of a volume and a pan with them.
    pub(crate) fn stop_sfx_table(&mut self, table: u8) {
        self.banks.retain(|bank, _| bank >> 8 != u64::from(table));
        self.sfx
            .retain(|voice| voice.bank.is_none_or(|bank| bank >> 8 != u64::from(table)));
    }

    /// Start or restart `bank`'s one-shot at `gain`.
    fn start_sfx_on_bank(&mut self, bank: u64, pcm: Pcm, gain: f32, pan: f32) {
        let seq = self.next_sfx_seq;
        if let Some(voice) = self.sfx.iter_mut().find(|voice| voice.bank == Some(bank)) {
            self.next_sfx_seq += 1;
            voice.restart(bank, pcm, gain, pan, seq);
            return;
        }
        // A full pool gives up a one-shot, never a loop: that plays until
        // it is stopped.
        if self.sfx.len() >= MAX_SFX_VOICES
            && let Some((index, _)) = self
                .sfx
                .iter()
                .enumerate()
                .filter(|(_, voice)| !voice.looping)
                .max_by_key(|(_, voice)| (voice.pos, std::cmp::Reverse(voice.seq)))
        {
            self.sfx.remove(index);
        }
        self.next_sfx_seq += 1;
        let mut voice = Voice::new(pcm, gain.max(0.0), pan, false, seq);
        voice.bank = Some(bank);
        self.sfx.push(voice);
    }

    /// Start an unkeyed one-shot voice, always appending.
    ///
    /// The UI cues and the offline tests use this path; the gameplay paths key
    /// their cues through [`MixState::play_sfx_on_bank`].
    pub(crate) fn play_sfx(&mut self, pcm: impl Into<Pcm>, gain: f32, pan: f32) {
        let pcm = pcm.into();
        if pcm.is_empty() {
            return;
        }
        if self.sfx.len() >= MAX_SFX_VOICES
            && let Some((index, _)) = self
                .sfx
                .iter()
                .enumerate()
                .max_by_key(|(_, voice)| (voice.pos, std::cmp::Reverse(voice.seq)))
        {
            self.sfx.remove(index);
        }
        let seq = self.next_sfx_seq;
        self.next_sfx_seq += 1;
        self.sfx
            .push(Voice::new(pcm, gain.max(0.0), pan, false, seq));
    }

    /// Start a one-shot menu cue, at the menu volume.
    pub(crate) fn play_menu_sfx(&mut self, pcm: Vec<i16>) {
        self.play_sfx(pcm, 1.0, 0.0);
        if let Some(voice) = self.sfx.last_mut() {
            voice.bus = SfxBus::Menu;
        }
    }

    /// Start a one-shot whose `gain` has the player's effects volume in it.
    pub(crate) fn play_scaled_sfx(&mut self, pcm: impl Into<Pcm>, gain: f32) {
        let pcm = pcm.into();
        if pcm.is_empty() {
            return;
        }
        self.play_sfx(pcm, gain, 0.0);
        if let Some(voice) = self.sfx.last_mut() {
            voice.bus = SfxBus::InGain;
        }
    }

    /// The gain `bank`'s sound plays at has the player's effects volume in
    /// it: the mix leaves that out until the bank's next cue.
    pub(crate) fn sfx_bank_is_scaled(&mut self, bank: u64) {
        if let Some(voice) = self.sfx.iter_mut().find(|voice| voice.bank == Some(bank)) {
            voice.bus = SfxBus::InGain;
        }
    }

    fn bgm_any_playing(&self) -> bool {
        self.bgm_channels
            .iter()
            .flatten()
            .any(|channel| channel.playing)
    }

    /// Queue one film-audio chunk, starting the movie channel on the first
    /// call. Chunks are appended in stream order.
    pub(crate) fn load_movie_audio(&mut self, pcm: Vec<i16>) {
        if pcm.is_empty() {
            return;
        }
        match &mut self.movie {
            Some(movie) => movie.pcm.extend_from_slice(&pcm),
            None => {
                self.movie = Some(MovieAudio {
                    pcm,
                    pos: 0,
                    consumed: 0,
                });
            }
        }
    }

    /// Stereo frames the movie channel has rendered. The engine's film clock
    /// uses [`Mixer::movie_samples_played`] instead; this render-ahead count
    /// stays the deterministic test seam.
    #[cfg(test)]
    pub(crate) fn movie_samples_consumed(&self) -> u64 {
        self.movie.as_ref().map_or(0, |movie| movie.consumed)
    }

    /// Whether a film-audio buffer is loaded.
    pub(crate) fn movie_active(&self) -> bool {
        self.movie.is_some()
    }

    /// Drop the film-audio buffer and its counter.
    pub(crate) fn stop_movie_audio(&mut self) {
        self.movie = None;
    }

    /// Suspend the game sounds (BGM, voice, one-shots) for a film.
    ///
    /// The original's `PauseSounds` stops the sounding BGM banks and the voice
    /// bank; `ResumePausedSounds` starts exactly those again from sample 0. The
    /// port does the same for the BGM channels and the voice channel. The
    /// one-shot pool is the port's own model (the original has no pool), so it
    /// is only frozen and keeps its position.
    pub(crate) fn pause_game_sounds(&mut self) {
        self.game_paused = true;
        for (index, channel) in self.bgm_channels.iter_mut().enumerate() {
            let Some(channel) = channel else { continue };
            self.paused_bgm[index] = channel.playing;
            if channel.playing {
                channel.playing = false;
                channel.pos = 0;
            }
        }
        self.paused_voice = self
            .voice
            .as_ref()
            .is_some_and(|voice| voice.pos < voice.pcm.frames());
        if self.paused_voice
            && let Some(voice) = &mut self.voice
        {
            voice.pos = 0;
        }
    }

    /// Undo [`MixState::pause_game_sounds`], restarting the banks it stopped
    /// from sample 0.
    pub(crate) fn resume_game_sounds(&mut self) {
        self.game_paused = false;
        let paused = self.paused_bgm;
        self.paused_bgm = [false; 3];
        for (channel, was_playing) in self.bgm_channels.iter_mut().zip(paused) {
            if was_playing && let Some(channel) = channel {
                channel.playing = true;
                channel.pos = 0;
            }
        }
        if self.paused_voice {
            if let Some(voice) = &mut self.voice {
                voice.pos = 0;
            }
            self.voice_finished = false;
            self.paused_voice = false;
        }
    }

    /// Whether the device gets each frame [`HOLD`] times: the sounds are RE
    /// 2's, at its high quality. A film's sound isn't one of `DirectSound`'s
    /// buffers.
    fn is_held(&self) -> bool {
        self.own_mono && !self.coarse && self.movie.is_none()
    }

    fn is_silent(&self) -> bool {
        if self.movie.is_some() {
            return false;
        }
        if self.game_paused {
            return true;
        }
        !self.bgm_any_playing() && self.voice.is_none() && self.sfx.is_empty()
    }

    /// Mix `frames` stereo frames and append them to `out`.
    ///
    /// Voices are summed without a per-voice headroom term; each sample is
    /// saturated by [`push_sample`], which is how the original's hardware mixer
    /// handles overlapping banks. A paused mixer skips the game sounds but
    /// still renders the film.
    pub(crate) fn render(&mut self, frames: usize, out: &mut Vec<u8>) {
        let volumes = self.volumes;
        let mono = self.mono && !self.own_mono;
        // Under MONO every pan is centred.
        let pan_gains = |pan: f32| if mono { (1.0, 1.0) } else { pan_gains(pan) };
        let bgm_gains = self.bgm_channels.each_ref().map(|channel| {
            let channel = channel.as_ref();
            channel.map_or([0.0; 2], |channel| channel.mixed_gain(&volumes))
        });
        for _ in 0..frames {
            let mut left = 0.0f32;
            let mut right = 0.0f32;

            if !self.game_paused {
                for (channel, [gain, player]) in self.bgm_channels.iter_mut().zip(bgm_gains) {
                    let Some(channel) = channel else {
                        continue;
                    };
                    if !channel.playing {
                        continue;
                    }
                    if channel.pos >= channel.frames() {
                        if channel.looping {
                            channel.pos = 0;
                        } else {
                            channel.playing = false;
                            continue;
                        }
                    }
                    let (sample_l, sample_r) = channel.frame();
                    let (l, r) = pan_gains(channel.pan);
                    left += sample_l * gain * player * l;
                    right += sample_r * gain * player * r;
                    channel.pos += 1;
                    if channel.pos >= channel.frames() {
                        if channel.looping {
                            channel.pos = 0;
                        } else {
                            channel.playing = false;
                        }
                    }
                }

                if let Some(voice) = &mut self.voice
                    && voice.pos < voice.pcm.frames()
                {
                    let (sample_l, sample_r) = voice.pcm.frame(voice.pos);
                    let (l, r) = pan_gains(voice.pan);
                    left += sample_l * voice.gain * volumes.voice * l;
                    right += sample_r * voice.gain * volumes.voice * r;
                    voice.pos += 1;
                    if voice.pos >= voice.pcm.frames() {
                        self.voice_finished = true;
                    }
                }
                if self.voice_finished {
                    self.voice = None;
                }

                for voice in &mut self.sfx {
                    if voice.pos >= voice.pcm.frames() {
                        continue;
                    }
                    let bus = match voice.bus {
                        SfxBus::Effects => volumes.effects,
                        SfxBus::Menu => volumes.menu,
                        SfxBus::InGain => 1.0,
                    };
                    let (sample_l, sample_r) = voice.pcm.frame(voice.pos);
                    let (l, r) = pan_gains(voice.pan);
                    left += sample_l * voice.gain * bus * l;
                    right += sample_r * voice.gain * bus * r;
                    voice.pos += 1;
                    if voice.looping && voice.pos >= voice.pcm.frames() {
                        voice.pos = 0;
                    }
                }
                self.sfx.retain(|voice| !voice.finished());
            }

            if let Some(movie) = &mut self.movie {
                let samples = movie.pcm.len() / 2;
                if movie.pos < samples {
                    left += f32::from(movie.pcm[movie.pos * 2]);
                    right += f32::from(movie.pcm[movie.pos * 2 + 1]);
                    movie.pos += 1;
                    movie.consumed += 1;
                }
            }

            if mono {
                let mid = (left + right) * 0.5;
                (left, right) = (mid, mid);
            }
            push_sample(out, left * volumes.master);
            push_sample(out, right * volumes.master);
        }
    }

    /// Legacy single-track start: load channel 0 and start it.
    fn play_bgm(&mut self, pcm: Vec<i16>) {
        self.play_bgm_channel(0, pcm, true);
    }

    /// Legacy single-track stop: stop channel 0, keeping its buffer loaded.
    fn stop_bgm(&mut self) {
        self.stop_bgm_channel(0);
    }

    /// Legacy single-track volume: channel 0's gain.
    fn set_bgm_volume(&mut self, gain: f32) {
        self.set_bgm_channel_volume(0, gain);
    }
}

/// Clamp and append one mixed sample as little-endian signed 16-bit.
fn push_sample(out: &mut Vec<u8>, sample: f32) {
    let sample = sample.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    out.extend_from_slice(&sample.to_le_bytes());
}

/// A software mixer backed by a single SDL audio stream.
pub struct Mixer {
    /// The SDL stream, or null for a capture mixer ([`Mixer::capture`]).
    stream: *mut SDL_AudioStream,
    state: MixState,
    /// A capture mixer's rendered output, interleaved stereo s16le.
    capture: Option<Vec<u8>>,
    /// Stereo frames put into the stream since it was last cleared. The
    /// device-playback cursor is this minus what is still queued.
    written_frames: u64,
    /// The stream takes each frame [`HOLD`] times, at that many times
    /// [`SAMPLE_RATE`].
    held: bool,
    /// A share of the SDL lifetime: declared last so [`Drop`] destroys the
    /// stream before this releases the ref, and `SDL_Quit` cannot tear the
    /// audio subsystem down under a live stream.
    _sdl: Option<SdlHandle>,
}

impl Mixer {
    /// A mixer with no device that renders only when told to
    /// ([`Mixer::capture_frames`]), for writing a run's sound to a WAV.
    pub fn capture() -> Mixer {
        Mixer {
            stream: ptr::null_mut(),
            state: MixState::new(),
            capture: Some(Vec::new()),
            written_frames: 0,
            held: false,
            _sdl: None,
        }
    }

    /// Render `frames` stereo frames into a capture mixer's output, at the
    /// default levels, for one speaker under the run's MONO (`mono`) as a
    /// device mixer is under the settings'. A device mixer ignores it.
    pub fn capture_frames(&mut self, frames: usize, mono: bool) {
        if let Some(out) = &mut self.capture {
            self.state.mono = mono;
            self.state.render(frames, out);
            self.written_frames += frames as u64;
        }
    }

    /// A capture mixer's output so far, interleaved stereo s16le at
    /// [`SAMPLE_RATE`].
    pub fn captured(&self) -> Option<&[u8]> {
        self.capture.as_deref()
    }

    /// Take a capture mixer's output so far, leaving it capturing from
    /// empty: the caller then owns the mix whatever becomes of the mixer.
    pub fn take_captured(&mut self) -> Option<Vec<u8>> {
        self.capture.as_mut().map(std::mem::take)
    }

    /// Initialize SDL audio and open a default playback device.
    ///
    /// Returns `None` when the audio subsystem or a default playback device
    /// cannot be opened; audio is optional and a failure is never fatal.
    pub fn open() -> Option<Mixer> {
        if !unsafe { SDL_InitSubSystem(SDL_INIT_AUDIO) } {
            return None;
        }
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_S16LE,
            channels: 2,
            freq: SAMPLE_RATE as c_int,
        };
        let stream = unsafe {
            SDL_OpenAudioDeviceStream(
                SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK,
                &spec,
                None,
                ptr::null_mut(),
            )
        };
        if stream.is_null() {
            return None;
        }
        let mut state = MixState::new();
        state.coarse = COARSE.load(Ordering::Relaxed);
        Some(Mixer {
            stream,
            state,
            capture: None,
            written_frames: 0,
            held: false,
            _sdl: Some(SdlHandle::retain()),
        })
    }

    /// Load `wav` into BGM channel `index` and start it from sample 0.
    ///
    /// `looping` is the channel's whole-buffer loop flag, the original's
    /// `g_BgmLoopTable[group][channel]` value stored in `g_SndBank[channel].slot`
    /// and handed to `SetSndSlot`. A non-looping track (the water-drain
    /// `Se_4b`, the `Se_53`/`Se_54` cues) plays once and stops; hardcoding it
    /// here made every BGM channel repeat forever.
    ///
    /// The stream is fed on the next [`Mixer::update`], so the caller can set
    /// the channel's volume and pan before the first samples are rendered (a
    /// bank that loads muted must not leak a full-gain burst). A two-channel
    /// track is mixed down to mono here; [`Mixer::load_bgm_channel`] keeps it.
    pub fn play_bgm_channel(&mut self, index: usize, wav: Wav, looping: bool) {
        let Some(mono) = mono_or_warn(&wav) else {
            return;
        };
        self.state.load_bgm_channel(index, mono, looping);
        self.state.restart_bgm_channel(index);
        self.resume();
    }

    /// Load `wav` into BGM channel `index` without starting it.
    ///
    /// `looping` is the channel's whole-buffer loop flag; see
    /// [`Mixer::play_bgm_channel`]. A two-channel track keeps its stereo here,
    /// which RE 2's music uses; any other track loads as
    /// [`Mixer::play_bgm_channel`] loads it.
    pub fn load_bgm_channel(&mut self, index: usize, wav: Wav, looping: bool) {
        self.take_quality();
        if wav.channels == 2 {
            let Some(stereo) = stereo_or_warn(&wav) else {
                return;
            };
            self.state.load_bgm_channel_stereo(index, stereo, looping);
        } else {
            let Some(mono) = mono_or_warn(&wav) else {
                return;
            };
            self.state.load_bgm_channel(index, mono, looping);
        }
        self.resume();
    }

    /// The sounds are RE 2's: what is loaded under MONO is in one channel and
    /// what is panned under it centred, and nothing else of the mix changes
    /// with the mode, so a sound from before a change plays as it did.
    pub fn set_own_mono(&mut self) {
        self.state.own_mono = true;
    }

    /// `wav` for a one-shot or a voice line. RE 2's DirectSound buffers keep a
    /// stereo file's two channels (`door98`'s, two of stage 8's voices), so an
    /// RE 2 mixer does; any other mixes them down.
    fn one_shot(&self, wav: &Wav) -> Option<Pcm> {
        if self.state.own_mono && wav.channels == 2 {
            let samples = stereo_or_warn(wav)?;
            return Some(Pcm {
                samples,
                stereo: true,
            });
        }
        mono_or_warn(wav).map(Pcm::from)
    }

    /// Whether BGM channel `index`'s stereo track plays as one channel, the
    /// sum of its two, as RE 2 loads some of its mains
    /// ([`crate::bgm2::main_mono`]) and all its music under MONO.
    pub fn set_bgm_channel_summed(&mut self, index: usize, summed: bool) {
        self.state.set_bgm_channel_summed(index, summed);
    }

    /// Whether BGM channel `index`'s track plays at 11025 Hz and 8 bits, as
    /// RE 2 loads three of its mains ([`crate::bgm2::main_cut`]).
    pub fn set_bgm_channel_cut(&mut self, index: usize, cut: bool) {
        self.state.set_bgm_channel_cut(index, cut);
    }

    /// Stop BGM channel `index`, rewinding it and keeping its buffer loaded.
    pub fn stop_bgm_channel(&mut self, index: usize) {
        self.state.stop_bgm_channel(index);
    }

    /// Start BGM channel `index` from sample 0.
    pub fn restart_bgm_channel(&mut self, index: usize) {
        self.state.restart_bgm_channel(index);
        self.resume();
    }

    /// Set BGM channel `index`'s gain; negative values are clamped to zero.
    pub fn set_bgm_channel_volume(&mut self, index: usize, gain: f32) {
        self.state.set_bgm_channel_volume(index, gain);
    }

    /// Set BGM channel `index` to RE 2's `level`
    /// (`MixState::set_bgm_channel_level`).
    pub fn set_bgm_channel_level(&mut self, index: usize, level: u16, fade: f32) {
        self.state.set_bgm_channel_level(index, level, fade);
    }

    /// Set BGM channel `index`'s pan (-1 left, 1 right).
    pub fn set_bgm_channel_pan(&mut self, index: usize, pan: f32) {
        self.state.set_bgm_channel_pan(index, pan);
    }

    /// Set whether BGM channel `index` repeats when it reaches its end.
    pub fn set_bgm_channel_looping(&mut self, index: usize, looping: bool) {
        self.state.set_bgm_channel_looping(index, looping);
    }

    /// Say what BGM channel `index`'s loaded track carries, which picks the
    /// player volume it follows.
    pub fn set_bgm_channel_kind(&mut self, index: usize, kind: TrackKind) {
        self.state.set_bgm_channel_kind(index, kind);
    }

    /// Whether BGM channel `index` is currently sounding.
    pub fn bgm_channel_playing(&self, index: usize) -> bool {
        self.state.bgm_channel_playing(index)
    }

    /// BGM channel `index`'s gain, if it has a buffer.
    #[cfg(test)]
    pub fn bgm_channel_gain(&self, index: usize) -> Option<f32> {
        self.state
            .bgm_channels
            .get(index)?
            .as_ref()
            .map(|channel| channel.mixed_gain(&Volumes::default()).iter().product())
    }

    /// Whether BGM channel `index` has a loaded buffer.
    #[cfg(test)]
    pub(crate) fn bgm_channel_loaded(&self, index: usize) -> bool {
        self.state.bgm_channel_loaded(index)
    }

    /// Stop and drop every BGM channel.
    pub fn stop_all_bgm(&mut self) {
        self.state.stop_all_bgm();
    }

    /// Replace the looping BGM track and start it on channel 0.
    ///
    /// This is the legacy single-track entry point; it still clears the
    /// queued stream so a fresh track starts clean, exactly as M5 left it.
    pub fn play_bgm(&mut self, wav: Wav) -> Result<()> {
        self.state.stop_bgm();
        if !self.stream.is_null() && !unsafe { SDL_ClearAudioStream(self.stream) } {
            bail!("SDL_ClearAudioStream failed");
        }
        self.written_frames = 0;
        self.state.play_bgm(to_mono(&wav)?);
        self.resume();
        self.update();
        Ok(())
    }

    /// Stop channel 0 and clear anything still queued.
    pub fn stop_bgm(&mut self) {
        self.state.stop_bgm();
        self.clear_stream();
    }

    /// Set channel 0's gain; negative values are clamped to zero.
    pub fn set_bgm_volume(&mut self, gain: f32) {
        self.state.set_bgm_volume(gain);
    }

    /// Replace the voice (dialogue) buffer and start it from sample 0.
    pub fn play_voice(&mut self, wav: Wav, gain: f32, pan: f32) {
        let Some(pcm) = self.one_shot(&wav) else {
            return;
        };
        self.state.play_voice(pcm, gain, pan);
        self.resume();
    }

    /// Stop the voice channel.
    pub fn stop_voice(&mut self) {
        self.state.stop_voice();
    }

    /// Stop every sounding one-shot.
    pub fn stop_all_sfx(&mut self) {
        self.state.stop_all_sfx();
    }

    /// Whether the voice channel has a buffer loaded.
    pub fn voice_playing(&self) -> bool {
        self.state.voice_playing()
    }

    /// Whether the voice channel has played its buffer to the end.
    pub fn voice_finished(&self) -> bool {
        self.state.voice_finished()
    }

    /// Start a one-shot voice with `gain` and `pan` (-1 left, 1 right).
    ///
    /// The unkeyed path always appends; the engine's gameplay cues use
    /// [`Mixer::play_sfx_on_bank`] instead.
    pub fn play_sfx(&mut self, wav: Wav, gain: f32, pan: f32) {
        let Some(pcm) = self.one_shot(&wav) else {
            return;
        };
        self.state.play_sfx(pcm, gain, pan);
        self.resume();
        self.update();
    }

    /// Start a one-shot menu cue (a cursor move, a confirm), at the menu
    /// volume.
    pub fn play_menu_sfx(&mut self, wav: Wav) {
        let Some(mono) = mono_or_warn(&wav) else {
            return;
        };
        self.state.play_menu_sfx(mono);
        self.resume();
        self.update();
    }

    /// Start a one-shot at an RE 2 effect's `gain`, which has the player's
    /// effects volume in it (`MixState::play_scaled_sfx`).
    pub fn play_scaled_sfx(&mut self, wav: Wav, gain: f32) {
        let Some(pcm) = self.one_shot(&wav) else {
            return;
        };
        self.state.play_scaled_sfx(pcm, gain);
        self.resume();
        self.update();
    }

    /// [`Mixer::play_bank_cue`] of an RE 2 effect, whose gain has the
    /// player's effects volume in it, looping when `looped`.
    pub fn play_scaled_cue(
        &mut self,
        bank: u64,
        wav: Wav,
        gain: Option<f32>,
        pan: Option<f32>,
        looped: bool,
    ) {
        let Some(pcm) = self.one_shot(&wav) else {
            return;
        };
        if looped {
            self.state.play_bank_loop(bank, pcm, gain, pan);
        } else {
            self.state.play_bank_cue(bank, pcm, gain, pan);
        }
        self.state.sfx_bank_is_scaled(bank);
        self.resume();
        self.update();
    }

    /// Start a one-shot voice on `bank`, restarting that bank's voice when it
    /// is already sounding (the original's one DirectSound buffer per sound
    /// record).
    pub fn play_sfx_on_bank(&mut self, bank: u64, wav: Wav, gain: f32, pan: f32) {
        let Some(pcm) = self.one_shot(&wav) else {
            return;
        };
        self.state.play_sfx_on_bank(bank, pcm, gain, pan);
        self.resume();
        self.update();
    }

    /// [`Mixer::play_sfx_on_bank`] that sets only the given parts of the
    /// bank's volume and pan, and plays at what the bank holds of the rest
    /// (`MixState::play_bank_cue`).
    pub fn play_bank_cue(&mut self, bank: u64, wav: Wav, gain: Option<f32>, pan: Option<f32>) {
        let Some(pcm) = self.one_shot(&wav) else {
            return;
        };
        self.state.play_bank_cue(bank, pcm, gain, pan);
        self.resume();
        self.update();
    }

    /// Set `bank`'s volume and pan without a play, as RE 2's `SsSetVol` and
    /// `SsSetPan` do: its sounding one-shot takes them, and the next one with
    /// none of its own.
    pub fn set_sfx_bank(&mut self, bank: u64, gain: f32, pan: f32) {
        self.state.set_sfx_bank(bank, gain, pan);
    }

    /// Stop `bank`'s buffer (`MixState::stop_sfx_bank`).
    pub fn stop_sfx_bank(&mut self, bank: u64) {
        self.state.stop_sfx_bank(bank);
        self.update();
    }

    /// Stop every buffer of a bank table (`MixState::stop_sfx_table`).
    pub fn stop_sfx_table(&mut self, table: u8) {
        self.state.stop_sfx_table(table);
        self.update();
    }

    /// One step of the scripted fade's sweep over the voice and one-shot
    /// banks (`MixState::fade_sound_banks`).
    pub fn fade_sound_banks(&mut self, delta: i32) {
        self.state.fade_sound_banks(delta);
    }

    /// Reset the held volumes and pans of the bank tables the game reloaded
    /// ([`crate::game::GameState::sfx_bank_loads`]).
    pub fn sync_sfx_bank_loads(&mut self, loads: [u32; 4]) {
        self.state.sync_sfx_bank_loads(loads);
    }

    /// Drop every held bank volume and pan.
    pub fn forget_sfx_banks(&mut self) {
        self.state.forget_sfx_banks();
    }

    /// The mixer state, for tests.
    #[cfg(test)]
    pub(crate) fn state(&self) -> &MixState {
        &self.state
    }

    /// Append one film-audio chunk (interleaved stereo s16 at
    /// [`SAMPLE_RATE`]), starting the movie channel on the first call.
    pub fn load_movie_audio(&mut self, pcm: Vec<i16>) {
        self.state.load_movie_audio(pcm);
        self.resume();
    }

    /// Stereo frames the device has actually played since the stream was last
    /// cleared: everything put into the stream minus what is still queued on
    /// it. This is the film clock with a real device, the port's equivalent of
    /// the original's `waveOutGetPosition` cursor, so the picture follows the
    /// audible position rather than the mixer's render-ahead.
    pub fn movie_samples_played(&self) -> u64 {
        if self.stream.is_null() {
            return self.written_frames;
        }
        let queued = unsafe { SDL_GetAudioStreamQueued(self.stream) };
        let queued_frames = if queued > 0 {
            queued as u64 / self.device_frame_bytes() as u64
        } else {
            0
        };
        self.written_frames.saturating_sub(queued_frames)
    }

    /// Whether a film-audio buffer is loaded.
    pub fn movie_active(&self) -> bool {
        self.state.movie_active()
    }

    /// Drop the film-audio buffer, its counter and any film audio already
    /// queued on the device, so the tail cannot bleed past the film's end.
    pub fn stop_movie_audio(&mut self) {
        self.state.stop_movie_audio();
        self.clear_stream();
    }

    /// Suspend the game sounds while a film plays. The sounding banks are
    /// stopped and will restart from sample 0 on resume, and the device queue
    /// is cleared so queued game audio cannot bleed over the film's start.
    pub fn pause_game_sounds(&mut self) {
        self.state.pause_game_sounds();
        self.clear_stream();
    }

    /// Resume the game sounds after a film, restarting the paused banks from
    /// sample 0.
    pub fn resume_game_sounds(&mut self) {
        self.state.resume_game_sounds();
    }

    /// Whether the game sounds are suspended for a film. Test seam for the
    /// engine's film hand-off.
    #[cfg(test)]
    pub(crate) fn game_sounds_paused(&self) -> bool {
        self.state.game_paused
    }

    /// Whether SDL selected the silent dummy driver, whose stream is never
    /// consumed: the engine then treats the run as device-less and paces films
    /// with the fixed 30 Hz tick.
    pub fn is_dummy(&self) -> bool {
        if self.stream.is_null() {
            return true;
        }
        let driver = unsafe { SDL_GetCurrentAudioDriver() };
        if driver.is_null() {
            return false;
        }
        unsafe { CStr::from_ptr(driver) }.to_bytes() == b"dummy"
    }

    /// The buffers are made again, by RE 2's sound quality of now
    /// ([`set_high_quality`]): a load's, a film's end's, or in silence.
    pub fn take_quality(&mut self) {
        self.state.coarse = COARSE.load(Ordering::Relaxed);
    }

    /// The bytes the stream holds for each frame of the mix.
    fn device_frame_bytes(&self) -> usize {
        BYTES_PER_FRAME * if self.held { HOLD } else { 1 }
    }

    /// Start or stop giving the device each frame [`HOLD`] times. What is
    /// queued goes, so the queue is always in one format: the change comes
    /// with the first sound, with a load after a change of the quality, or
    /// with a film's start or end, which clear the queue themselves.
    fn set_held(&mut self, held: bool) {
        if self.held == held {
            return;
        }
        let rate = SAMPLE_RATE as usize * if held { HOLD } else { 1 };
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_S16LE,
            channels: 2,
            freq: rate as c_int,
        };
        if unsafe { SDL_SetAudioStreamFormat(self.stream, &spec, ptr::null()) } {
            self.clear_stream();
            self.held = held;
        }
    }

    /// Render and queue enough samples to keep the device fed; call once per
    /// frame. A no-op when no voice is active.
    pub fn update(&mut self) {
        if self.stream.is_null() {
            return;
        }
        if self.state.is_silent() {
            self.take_quality();
            return;
        }
        self.set_held(self.state.is_held());
        let queued = unsafe { SDL_GetAudioStreamQueued(self.stream) };
        if queued < 0 {
            return;
        }
        let queued_frames = queued as usize / self.device_frame_bytes();
        let frames = TARGET_QUEUED_FRAMES
            .saturating_sub(queued_frames)
            .min(MAX_RENDER_FRAMES);
        if frames == 0 {
            return;
        }

        let mut pcm = Vec::with_capacity(frames * BYTES_PER_FRAME);
        self.state.volumes = volumes();
        self.state.mono = mono();
        self.state.render(frames, &mut pcm);
        if self.held {
            pcm = held(&pcm);
        }
        let Ok(len) = c_int::try_from(pcm.len()) else {
            return;
        };
        if unsafe { SDL_PutAudioStreamData(self.stream, pcm.as_ptr().cast(), len) } {
            self.written_frames += frames as u64;
        }
    }

    /// Advance the mixer state by `frames` without the queued-frames throttle,
    /// so a test can play a short buffer to its end deterministically.
    #[cfg(test)]
    pub(crate) fn render_for_test(&mut self, frames: usize) {
        let mut pcm = Vec::new();
        self.state.render(frames, &mut pcm);
    }

    /// Whether BGM channel 0 is currently sounding.
    pub fn is_playing(&self) -> bool {
        self.state.bgm_channel_playing(0)
    }

    /// Number of live one-shot voices. Test seam for the engine's bank keys.
    #[cfg(test)]
    pub(crate) fn active_sfx(&self) -> usize {
        self.state.active_sfx()
    }

    /// Alias for [`Mixer::play_bgm`], kept for the engine's music path.
    pub fn play(&mut self, wav: Wav) -> Result<()> {
        self.play_bgm(wav)
    }

    /// Alias for [`Mixer::stop_bgm`].
    pub fn stop(&mut self) {
        self.stop_bgm();
    }

    /// Alias for [`Mixer::set_bgm_volume`].
    pub fn set_volume(&mut self, gain: f32) {
        self.set_bgm_volume(gain);
    }

    /// Hold (or release) the device in place: everything sounding stops
    /// where it is and carries on from the same sample, for a pause overlay.
    /// The queue stays topped up, so [`Mixer::update`] renders nothing more
    /// while it is held.
    pub fn set_device_paused(&mut self, paused: bool) {
        if self.stream.is_null() {
            return;
        }
        if paused {
            let _ = unsafe { SDL_PauseAudioStreamDevice(self.stream) };
        } else {
            self.resume();
        }
    }

    /// Resume the device, ignoring failure: audio is best-effort.
    fn resume(&self) {
        if self.stream.is_null() {
            return;
        }
        let _ = unsafe { SDL_ResumeAudioStreamDevice(self.stream) };
    }

    /// Drop every sample already queued on the device; the next
    /// [`Mixer::update`] refills from the current mixer state. The playback
    /// cursor rewinds to zero with the queue.
    fn clear_stream(&mut self) {
        if !self.stream.is_null() {
            let _ = unsafe { SDL_ClearAudioStream(self.stream) };
        }
        self.written_frames = 0;
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        if !self.stream.is_null() {
            unsafe { SDL_DestroyAudioStream(self.stream) };
        }
    }
}

/// Compatibility alias for the engine's music path.
pub type MusicPlayer = Mixer;

/// Serializes the tests that open SDL audio or video.
///
/// SDL's lifetime and the dummy-driver hint are process-wide globals, so
/// tests that open devices concurrently race on SDL's setup and teardown.
/// Every test that opens a [`Mixer`] or a display must hold this lock for its
/// whole body.
#[cfg(test)]
pub(crate) mod test_lock {
    use std::sync::{Mutex, MutexGuard, OnceLock};

    pub(crate) fn sdl() -> MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use sdl3_sys::hints::{SDL_HINT_AUDIO_DRIVER, SDL_ResetHint, SDL_SetHint};

    fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn fmt_payload(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let block_align = channels * bits.div_ceil(8);
        let mut payload = Vec::new();
        payload.extend_from_slice(&tag.to_le_bytes());
        payload.extend_from_slice(&channels.to_le_bytes());
        payload.extend_from_slice(&rate.to_le_bytes());
        payload.extend_from_slice(&(rate * u32::from(block_align)).to_le_bytes());
        payload.extend_from_slice(&block_align.to_le_bytes());
        payload.extend_from_slice(&bits.to_le_bytes());
        payload
    }

    fn riff(body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(body);
        out
    }

    fn wav_bytes(format: WavFormat, channels: u16, rate: u32, data: &[u8]) -> Vec<u8> {
        let bits = match format {
            WavFormat::U8 => 8,
            WavFormat::S16Le => 16,
        };
        let mut body = chunk(b"fmt ", &fmt_payload(1, channels, rate, bits));
        body.extend_from_slice(&chunk(b"data", data));
        riff(&body)
    }

    fn parse_body(body: &[u8]) -> String {
        parse_wav(&riff(body)).unwrap_err().to_string()
    }

    fn s16_bytes(samples: &[i16]) -> Vec<u8> {
        samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    }

    fn out_samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes(*chunk))
            .collect()
    }

    #[test]
    fn parses_u8_mono() {
        let data: Vec<u8> = (0..=255).collect();
        let wav = parse_wav(&wav_bytes(WavFormat::U8, 1, 22050, &data)).unwrap();
        assert_eq!(wav.format, WavFormat::U8);
        assert_eq!(wav.channels, 1);
        assert_eq!(wav.sample_rate, 22050);
        assert_eq!(wav.data, data);
    }

    #[test]
    fn parses_s16le_stereo() {
        let data: Vec<u8> = (0..=15).collect();
        let wav = parse_wav(&wav_bytes(WavFormat::S16Le, 2, 44100, &data)).unwrap();
        assert_eq!(wav.format, WavFormat::S16Le);
        assert_eq!(wav.channels, 2);
        assert_eq!(wav.sample_rate, 44100);
        assert_eq!(wav.data, data);
    }

    #[test]
    fn accepts_empty_data() {
        let wav = parse_wav(&wav_bytes(WavFormat::U8, 1, 8000, &[])).unwrap();
        assert!(wav.data.is_empty());
    }

    #[test]
    fn skips_unknown_and_odd_sized_chunks() {
        let data: Vec<u8> = (0..100).collect();
        let mut body = chunk(b"LIST", b"INFOxxxx");
        body.extend_from_slice(&chunk(b"fmt ", &fmt_payload(1, 2, 11025, 16)));
        body.extend_from_slice(&chunk(b"junk", b"odd-sized"));
        body.extend_from_slice(&chunk(b"data", &data));
        let wav = parse_wav(&riff(&body)).unwrap();
        assert_eq!(wav.format, WavFormat::S16Le);
        assert_eq!(wav.channels, 2);
        assert_eq!(wav.sample_rate, 11025);
        assert_eq!(wav.data, data);
    }

    #[test]
    fn parses_data_chunk_before_fmt() {
        let data = vec![7u8; 33];
        let mut body = chunk(b"data", &data);
        body.extend_from_slice(&chunk(b"fmt ", &fmt_payload(1, 1, 8000, 8)));
        let wav = parse_wav(&riff(&body)).unwrap();
        assert_eq!(wav.data, data);
        assert_eq!(wav.sample_rate, 8000);
    }

    #[test]
    fn rejects_missing_fmt() {
        let body = chunk(b"data", &[0u8; 4]);
        assert!(parse_body(&body).contains("fmt"));
    }

    #[test]
    fn rejects_missing_data() {
        let body = chunk(b"fmt ", &fmt_payload(1, 1, 22050, 8));
        assert!(parse_body(&body).contains("data"));
    }

    #[test]
    fn rejects_truncated_data_chunk() {
        let mut bytes = wav_bytes(WavFormat::U8, 1, 22050, &[1, 2, 3, 4]);
        bytes.truncate(bytes.len() - 2);
        let err = parse_wav(&bytes).unwrap_err().to_string();
        assert!(err.contains("truncated"), "{err}");
    }

    #[test]
    fn rejects_truncated_fmt_chunk() {
        let mut bytes = wav_bytes(WavFormat::U8, 1, 22050, &[1, 2, 3, 4]);
        bytes.truncate(12 + 8 + 4);
        let err = parse_wav(&bytes).unwrap_err().to_string();
        assert!(err.contains("truncated"), "{err}");
    }

    #[test]
    fn rejects_short_fmt_chunk() {
        let mut body = chunk(b"fmt ", &[0u8; 12]);
        body.extend_from_slice(&chunk(b"data", &[0u8; 4]));
        let err = parse_body(&body);
        assert!(err.contains("too small"), "{err}");
    }

    #[test]
    fn rejects_bad_containers() {
        assert!(parse_wav(b"nope").unwrap_err().to_string().contains("RIFF"));
        let mut bytes = wav_bytes(WavFormat::U8, 1, 22050, &[1]);
        bytes[8..12].copy_from_slice(b"AVI ");
        assert!(parse_wav(&bytes).unwrap_err().to_string().contains("WAVE"));
    }

    #[test]
    fn rejects_unsupported_encodings() {
        let mut body = chunk(b"fmt ", &fmt_payload(3, 1, 22050, 8));
        body.extend_from_slice(&chunk(b"data", &[0u8; 4]));
        let err = parse_body(&body);
        assert!(err.contains("format tag 3"), "{err}");

        let mut body = chunk(b"fmt ", &fmt_payload(1, 1, 22050, 24));
        body.extend_from_slice(&chunk(b"data", &[0u8; 4]));
        let err = parse_body(&body);
        assert!(err.contains("sample width 24"), "{err}");

        let mut body = chunk(b"fmt ", &fmt_payload(1, 0, 22050, 8));
        body.extend_from_slice(&chunk(b"data", &[0u8; 4]));
        let err = parse_body(&body);
        assert!(err.contains("zero channels"), "{err}");

        let mut body = chunk(b"fmt ", &fmt_payload(1, 1, 0, 8));
        body.extend_from_slice(&chunk(b"data", &[0u8; 4]));
        let err = parse_body(&body);
        assert!(err.contains("zero sample rate"), "{err}");
    }

    #[test]
    fn decodes_ms_adpcm_to_s16() {
        let mut fmt = fmt_payload(2, 1, 22050, 4);
        fmt[12..14].copy_from_slice(&8u16.to_le_bytes());
        fmt.extend_from_slice(&4u16.to_le_bytes());
        fmt.extend_from_slice(&4u16.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&256i16.to_le_bytes());
        fmt.extend_from_slice(&0i16.to_le_bytes());
        let mut body = chunk(b"fmt ", &fmt);
        body.extend_from_slice(&chunk(b"fact", &4u32.to_le_bytes()));
        body.extend_from_slice(&chunk(b"data", &[0, 16, 0, 7, 0, 3, 0, 0x10]));
        let wav = parse_wav(&riff(&body)).unwrap();
        assert_eq!(wav.format, WavFormat::S16Le);
        assert_eq!((wav.channels, wav.sample_rate), (1, 22050));
        assert_eq!(to_mono(&wav).unwrap(), vec![3, 7, 23, 23]);
    }

    #[test]
    fn mixer_upsamples_u8_to_s16() {
        let wav = parse_wav(&wav_bytes(WavFormat::U8, 1, 22050, &[0, 128, 255])).unwrap();
        assert_eq!(to_mono(&wav).unwrap(), vec![-32768, 0, 32512]);
    }

    /// `SsCreateBuffer`'s converter under MONO: two channels are added and
    /// held to their width; one channel, and any file in STEREO, is as it was.
    #[test]
    fn a_sound_loaded_under_mono_has_its_channels_added() {
        let wav = |format, channels, data: &[u8]| {
            parse_wav(&wav_bytes(format, channels, 22050, data)).unwrap()
        };
        let data = s16_bytes(&[1000, 3000, -1000, -3000, 30000, 10000, -30000, -10000]);
        let stereo = wav(WavFormat::S16Le, 2, &data);
        let summed = stereo.clone().loaded(true);
        assert_eq!((summed.channels, summed.frame_count()), (1, 4));
        assert_eq!(to_mono(&summed).unwrap(), [4000, -4000, 32767, -32768]);
        assert_eq!(stereo.clone().loaded(false), stereo);
        let mono = wav(WavFormat::S16Le, 1, &data);
        assert_eq!(mono.clone().loaded(true), mono);
        let bytes = wav(WavFormat::U8, 2, &[128, 130, 100, 120, 250, 200, 5, 10]);
        assert_eq!(bytes.loaded(true).data, [130, 92, 255, 0]);
    }

    #[test]
    fn mixer_averages_channels_to_mono() {
        let data = s16_bytes(&[1000, 3000, -1000, -3000]);
        let wav = parse_wav(&wav_bytes(WavFormat::S16Le, 2, 22050, &data)).unwrap();
        assert_eq!(to_mono(&wav).unwrap(), vec![2000, -2000]);
    }

    #[test]
    fn mixer_resamples_44100_to_22050() {
        let data = s16_bytes(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let wav = parse_wav(&wav_bytes(WavFormat::S16Le, 1, 44100, &data)).unwrap();
        assert_eq!(to_mono(&wav).unwrap(), vec![0, 2, 4, 6, 8]);
    }

    #[test]
    fn rejects_a_resample_bomb_before_allocating_it() {
        // A 1 Hz source expands by 22,050x; a small file would otherwise ask
        // for hundreds of millions of samples.
        let wav = Wav {
            format: WavFormat::U8,
            channels: 1,
            sample_rate: 1,
            data: vec![0u8; 8192],
        };
        let message = budget::assert_cap_error(to_mono(&wav));
        assert!(message.contains("resampled WAV sample count"), "{message}");
    }

    #[test]
    fn mixer_pan_is_the_directsound_decibel_law() {
        // Centered is unity on both channels; only the far channel attenuates.
        assert_eq!(pan_gains(0.0), (1.0, 1.0));
        assert_eq!(pan_gains(-1.0), (1.0, 1e-5));
        assert_eq!(pan_gains(1.0), (1e-5, 1.0));
        // Half pan: the far channel is down 50 dB.
        assert!((pan_gains(-0.5).0 - 1.0).abs() < 1e-6);
        assert!((pan_gains(-0.5).1 - 10.0f32.powf(-2.5)).abs() < 1e-6);
        assert!((pan_gains(0.5).0 - 10.0f32.powf(-2.5)).abs() < 1e-6);
        assert!((pan_gains(0.5).1 - 1.0).abs() < 1e-6);
        assert_eq!(pan_gains(-2.0), pan_gains(-1.0));
        assert_eq!(pan_gains(2.0), pan_gains(1.0));
    }

    #[test]
    fn mixer_pan_follows_the_3d_curves_at_the_documented_angles() {
        // The sfx tests' camera geometry: straight ahead at 1000 units, 90
        // degrees off the look axis, and the far wide-angle case. The pan pair
        // runs through `pan_position` and then the DirectSound dB law.
        let gains = |from, to, sound| {
            let (_, pan) = crate::sfx::sound_gain_pan(from, to, sound);
            pan_gains(pan)
        };
        let ahead = gains([0, 0, 0], [1000, 0, 0], [1000, 0, 0]);
        assert_eq!(ahead, (1.0, 1.0));

        // scene_pan gives (123, 83): pan = (83 - 123) * 78 / 10000 = -0.312,
        // so the right channel is down 31.2 dB.
        let wide = gains([0, 0, 0], [1000, 0, 0], [0, 0, 2000]);
        assert!((wide.0 - 1.0).abs() < 1e-6, "{wide:?}");
        assert!((wide.1 - 10.0f32.powf(-1.56)).abs() < 1e-5, "{wide:?}");

        // scene_pan gives (67, 41) far away: pan = (41 - 67) * 78 / 10000.
        let far = gains([0, 0, 0], [1000, 0, 0], [0, 0, 30000]);
        assert!((far.0 - 1.0).abs() < 1e-6, "{far:?}");
        assert!((far.1 - 10.0f32.powf(-1.014)).abs() < 1e-5, "{far:?}");
    }

    #[test]
    fn mixer_applies_gain_and_pan() {
        let mut state = MixState::new();
        state.play_bgm(vec![1000, 1000]);
        state.set_bgm_volume(0.5);

        let mut out = Vec::new();
        state.render(1, &mut out);
        // Centered: full gain in both channels.
        assert_eq!(out_samples(&out), vec![500, 500]);
    }

    #[test]
    fn mixer_bgm_loops_its_whole_buffer() {
        let mut state = MixState::new();
        state.play_bgm(vec![100, -100, 50]);
        assert!(!state.is_silent());

        let mut out = Vec::new();
        state.render(3, &mut out);
        assert_eq!(out_samples(&out), vec![100, 100, -100, -100, 50, 50]);
        assert!(state.bgm_channel_loaded(0));
        assert!(state.bgm_channel_playing(0));
        assert_eq!(state.bgm_channels[0].as_ref().unwrap().pos, 0);

        state.stop_bgm();
        assert!(!state.bgm_channel_playing(0));
        assert!(state.is_silent());
    }

    /// MONO centres every pan and mixes the two channels down into both.
    #[test]
    fn mono_centres_the_pans_and_mixes_the_channels_down() {
        let mut state = MixState::new();
        state.mono = true;
        state.load_bgm_channel_stereo(0, vec![100, -40, 60, 20], true);
        state.restart_bgm_channel(0);
        state.set_bgm_channel_pan(0, 1.0);
        state.play_sfx(vec![200, 200], 1.0, -1.0);
        let mut out = Vec::new();
        state.render(2, &mut out);
        // (100 - 40) / 2 + 200, then (60 + 20) / 2 + 200, in both.
        assert_eq!(out_samples(&out), vec![230, 230, 240, 240]);
    }

    #[test]
    fn mixer_bgm_keeps_a_stereo_track_and_pans_it() {
        let mut state = MixState::new();
        state.load_bgm_channel_stereo(0, vec![100, -40, 60, 20], true);
        state.restart_bgm_channel(0);
        let mut out = Vec::new();
        state.render(3, &mut out);
        // Each channel to its own side, the two frames then the loop.
        assert_eq!(out_samples(&out), vec![100, -40, 60, 20, 100, -40]);

        // A pan to the right lowers the left channel only, as DirectSound's
        // `SetPan` does on a stereo buffer.
        state.set_bgm_channel_pan(0, 0.2);
        let (far, near) = pan_gains(0.2);
        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(
            out_samples(&out),
            vec![(60.0 * far) as i16, (20.0 * near) as i16]
        );
    }

    #[test]
    fn a_stereo_wav_converts_each_channel() {
        let wav = Wav::from_s16(&[1000, -1000, 2000, -2000], 2, SAMPLE_RATE);
        assert_eq!(to_stereo(&wav).unwrap(), vec![1000, -1000, 2000, -2000]);
        let wav = Wav::from_s16(&[1000, -1000, 2000, -2000], 2, SAMPLE_RATE * 2);
        assert_eq!(to_stereo(&wav).unwrap().len(), 2);
    }

    #[test]
    fn mixer_one_shots_expire() {
        let mut state = MixState::new();
        state.play_sfx(vec![100, 200], 1.0, 0.0);
        assert_eq!(state.sfx.len(), 1);

        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(state.sfx.len(), 1);
        state.render(1, &mut out);
        assert!(state.sfx.is_empty());
        assert!(state.is_silent());

        // Rendering after expiry is a silent no-op.
        let mut out = Vec::new();
        state.render(2, &mut out);
        assert_eq!(out_samples(&out), vec![0; 4]);
    }

    #[test]
    fn mixer_movie_channel_renders_and_counts() {
        let mut state = MixState::new();
        assert!(!state.movie_active());
        state.load_movie_audio(vec![1000, -1000, 2000, -2000]);
        assert!(state.movie_active());

        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![1000, -1000]);
        assert_eq!(state.movie_samples_consumed(), 1);

        // The counter stops at the queued tail instead of counting silence.
        state.render(5, &mut out);
        assert_eq!(state.movie_samples_consumed(), 2);
        state.load_movie_audio(vec![300, 400]);
        state.render(1, &mut out);
        assert_eq!(state.movie_samples_consumed(), 3);
        assert_eq!(out_samples(&out)[out_samples(&out).len() - 2..], [300, 400]);

        state.stop_movie_audio();
        assert!(!state.movie_active());
        assert_eq!(state.movie_samples_consumed(), 0);
    }

    /// `UpdateSoundFade`'s sweep steps a sounding one-shot's bank volume
    /// through `apply_vol_delta`'s clamp, keeps its pan, and leaves unkeyed
    /// and menu cues alone; a table's reload drops only its own banks.
    #[test]
    fn fade_sweep_steps_the_bank_volumes_and_a_reload_resets_them() {
        let mut state = MixState::new();
        let weapon = sfx_bank_key(1, 15);
        let room = sfx_bank_key(0, 1);
        state.play_sfx_on_bank(weapon, vec![1000; 64], crate::sfx::volume_gain(-500), -1.0);
        state.play_sfx(vec![1000; 64], 0.5, 0.0);
        state.play_menu_sfx(vec![1000; 64]);
        state.fade_sound_banks(-0x4E * 200);
        assert_eq!(state.sfx_bank_volume(weapon), Some(-9999));
        assert_eq!(state.sfx_bank_volume(room), Some(-9999));
        assert_eq!(state.sfx_bank_volume(sfx_bank_key(1, 16)), None);
        assert_eq!(state.sfx_bank_volume(sfx_bank_key(2, 47)), Some(-9999));
        assert_eq!(state.sfx_bank_volume(sfx_bank_key(2, 48)), None);
        let voice = state.sfx.iter().find(|v| v.bank == Some(weapon)).unwrap();
        assert_eq!(voice.gain, crate::sfx::volume_gain(-9999));
        assert_eq!(voice.pan, -1.0);
        let unkeyed: Vec<f32> = state
            .sfx
            .iter()
            .filter(|v| v.bank.is_none())
            .map(|v| v.gain)
            .collect();
        assert_eq!(unkeyed, [0.5, 1.0]);

        // An upward step clamps at -1.
        state.fade_sound_banks(20000);
        assert_eq!(state.sfx_bank_volume(weapon), Some(-1));

        state.sync_sfx_bank_loads([0, 1, 0, 0]);
        assert_eq!(state.sfx_bank_volume(weapon), None);
        assert_eq!(state.sfx_bank_volume(room), Some(-1));
        state.sync_sfx_bank_loads([0, 1, 0, 0]);
        assert_eq!(state.sfx_bank_volume(room), Some(-1), "no new reload");
    }

    /// `apply_vol_delta` reads `GetVol`'s 2000 sentinel as -9999 before the
    /// step, then clamps like `set_volume`.
    #[test]
    fn bank_volume_steps_read_the_sentinel_as_silence() {
        assert_eq!(step_bank_volume(2000, 500), -9499);
        assert_eq!(step_bank_volume(2000, -234), -9999);
        assert_eq!(step_bank_volume(-1000, -234), -1234);
        assert_eq!(step_bank_volume(-100, 234), -1);
    }

    /// The first fade step attenuates from the volume a `Play3DSnd` set
    /// before the fade, not from the load volume.
    #[test]
    fn the_first_fade_step_starts_from_the_set_volume() {
        let mut state = MixState::new();
        let key = sfx_bank_key(2, 5);
        state.play_sfx_on_bank(key, vec![1000; 64], crate::sfx::volume_gain(-1000), 0.0);
        assert_eq!(state.sfx_bank_volume(key), Some(-1000));
        state.fade_sound_banks(-234);
        assert_eq!(state.sfx_bank_volume(key), Some(-1234));
        assert_eq!(
            state.sfx_bank_gain(key),
            Some(crate::sfx::volume_gain(-1234))
        );
    }

    /// A bank keeps its volume once its sound has ended: the fade steps it
    /// while idle, and the next `play_sfx` plays at it.
    #[test]
    fn an_idle_bank_keeps_its_volume() {
        let mut state = MixState::new();
        let key = sfx_bank_key(2, 5);
        state.play_sfx_on_bank(key, vec![1000; 4], crate::sfx::volume_gain(-1000), 0.0);
        let mut out = Vec::new();
        state.render(8, &mut out);
        assert_eq!(state.active_sfx(), 0, "the sound ended");
        state.fade_sound_banks(-234);
        assert_eq!(state.sfx_bank_volume(key), Some(-1234));
        state.play_bank_cue(key, vec![1000; 4], None, None);
        assert_eq!(
            state.sfx_bank_gain(key),
            Some(crate::sfx::volume_gain(-1234))
        );
    }

    /// A bank keeps its pan too: a `Snd_em` pans it, a `Play3DSnd` sets only
    /// its volume and a `play_sfx` neither, so both play at the `Snd_em`'s pan
    /// until the bank's table reloads, which centres it again.
    #[test]
    fn a_bank_keeps_its_pan_until_it_reloads() {
        let mut state = MixState::new();
        let key = sfx_bank_key(2, 5);
        state.play_bank_cue(key, vec![1000; 64], None, None);
        assert_eq!(
            state.sfx_bank_pan(key),
            Some(0.0),
            "a loaded bank is centred"
        );
        assert_eq!(state.sfx_bank_gain(key), Some(1.0));
        state.play_bank_cue(key, vec![1000; 64], None, Some(-0.25));
        assert_eq!(state.sfx_bank_gain(key), Some(1.0), "a pan sets no volume");
        let gain = crate::sfx::volume_gain(-1000);
        state.play_bank_cue(key, vec![1000; 64], Some(gain), None);
        assert_eq!(state.sfx_bank_pan(key), Some(-0.25));
        assert_eq!(state.sfx_bank_gain(key), Some(gain));
        let mut out = Vec::new();
        state.render(64, &mut out);
        assert_eq!(state.active_sfx(), 0, "the sound ended");
        state.play_bank_cue(key, vec![1000; 64], None, None);
        assert_eq!(state.sfx_bank_pan(key), Some(-0.25));
        assert_eq!(state.sfx_bank_gain(key), Some(gain));
        // Another table's reload leaves it; its own centres it.
        state.sync_sfx_bank_loads([0, 1, 0, 0]);
        assert_eq!(state.sfx_bank_held_pan(key), -0.25);
        state.sync_sfx_bank_loads([0, 1, 1, 0]);
        assert_eq!(state.sfx_bank_held_pan(key), 0.0);
        state.play_bank_cue(key, vec![1000; 64], None, None);
        assert_eq!(state.sfx_bank_pan(key), Some(0.0));
        assert_eq!(state.sfx_bank_gain(key), Some(1.0));
    }

    #[test]
    fn mixer_movie_pauses_and_restarts_the_sound_banks() {
        let mut state = MixState::new();
        state.play_bgm_channel(0, vec![100, 200, 300, 400], true);
        state.play_voice(vec![10, 20, 30, 40], 1.0, 0.0);
        state.load_movie_audio(vec![1000, 1000, 2000, 2000, 3000, 3000]);

        // Unpaused: the looping BGM, the voice bank and the film sum. Both
        // banks are centered, so each contributes its full sample per channel.
        let mut out = Vec::new();
        state.render(1, &mut out);
        let mixed = (100.0 + 10.0) as i16;
        assert_eq!(out_samples(&out), vec![1000 + mixed, 1000 + mixed]);

        // Pausing stops the BGM and voice banks and rewinds them; the film
        // still renders.
        state.pause_game_sounds();
        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![2000, 2000]);
        assert!(!state.bgm_channel_playing(0));
        assert_eq!(state.bgm_channels[0].as_ref().unwrap().pos, 0);

        // Resuming restarts the paused banks from sample 0, exactly like the
        // original's stop/play pairs, so the first BGM and voice samples sound
        // again rather than continuing at sample 1.
        state.resume_game_sounds();
        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![3000 + mixed, 3000 + mixed]);
        assert!(state.bgm_channel_playing(0));
        assert_eq!(state.bgm_channels[0].as_ref().unwrap().pos, 1);
        assert_eq!(state.voice.as_ref().unwrap().pos, 1);
    }

    #[test]
    fn mixer_pause_only_restarts_the_banks_that_were_playing() {
        let mut state = MixState::new();
        state.play_bgm_channel(0, vec![100, 200, 300], true);
        state.stop_bgm_channel(0);
        state.play_bgm_channel(1, vec![400, 500, 600], true);
        state.stop_bgm_channel(1);
        state.play_voice(vec![7, 8, 9], 1.0, 0.0);
        state.stop_voice();

        state.pause_game_sounds();
        state.resume_game_sounds();
        assert!(
            !state.bgm_channel_playing(0),
            "a stopped bank stays stopped"
        );
        assert!(
            !state.bgm_channel_playing(1),
            "a stopped bank stays stopped"
        );
        assert!(!state.voice_playing(), "a stopped voice stays stopped");
    }

    #[test]
    fn mixer_same_bank_restarts_the_voice() {
        let mut state = MixState::new();
        state.play_sfx_on_bank(7, vec![1000i16; 8], 1.0, 0.0);
        assert_eq!(state.active_sfx(), 1);
        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![1000, 1000]);

        // The same bank one tick later must restart that one voice from sample
        // 0 with the new buffer and parameters, not append a second copy.
        state.play_sfx_on_bank(7, vec![2000i16; 8], 1.0, 0.0);
        assert_eq!(state.active_sfx(), 1, "the second cue appended a voice");
        assert_eq!(state.sfx[0].pos, 0, "the bank voice did not seek to zero");
        assert_eq!(
            state.sfx[0].pcm.samples[0], 2000,
            "the buffer was not replaced"
        );

        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![2000, 2000]);

        // A voice restarted after expiry starts fresh, not at old progress.
        state.render(7, &mut out);
        assert!(state.sfx.is_empty());
        state.play_sfx_on_bank(7, vec![100i16; 2], 1.0, 0.0);
        assert_eq!(state.active_sfx(), 1);
        assert_eq!(state.sfx[0].pos, 0);
    }

    #[test]
    fn mixer_distinct_banks_append_and_sum() {
        let mut state = MixState::new();
        state.play_sfx_on_bank(1, vec![1000i16; 8], 1.0, 0.0);
        assert_eq!(state.active_sfx(), 1);

        // A different bank is a different one-shot: it appends and sums.
        state.play_sfx_on_bank(2, vec![1000i16; 8], 1.0, 0.0);
        assert_eq!(state.active_sfx(), 2, "the distinct cue replaced the first");
        assert_eq!(state.sfx[0].pos, 0);
        assert_eq!(state.sfx[1].pos, 0);

        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![2000, 2000]);
        assert_eq!(state.sfx[0].pos, 1);
        assert_eq!(state.sfx[1].pos, 1);
    }

    #[test]
    fn mixer_four_distinct_banks_stack() {
        let mut state = MixState::new();
        for bank in 0..4 {
            state.play_sfx_on_bank(bank, vec![1000i16; 4], 1.0, 0.0);
        }
        assert_eq!(state.active_sfx(), 4);

        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![4000, 4000]);
        assert!(state.sfx.iter().all(|voice| voice.pos == 1));

        // All four expire together and the mixer goes silent.
        state.render(3, &mut out);
        assert_eq!(state.active_sfx(), 0);
        assert!(state.is_silent());
    }

    #[test]
    fn mixer_pool_exhaustion_steals_the_furthest_voice() {
        let mut state = MixState::new();
        state.play_sfx(vec![111; 32], 1.0, 0.0);
        let mut out = Vec::new();
        state.render(5, &mut out);
        for index in 1..MAX_SFX_VOICES {
            state.play_sfx(vec![index as i16; 32], 1.0, 0.0);
        }
        assert_eq!(state.active_sfx(), MAX_SFX_VOICES);
        assert_eq!(state.sfx[0].pos, 5, "the lone older voice should lead");

        // The full pool drops the most-played voice, not the newest one.
        state.play_sfx(vec![999; 32], 1.0, 0.0);
        assert_eq!(state.active_sfx(), MAX_SFX_VOICES);
        assert!(
            !state.sfx.iter().any(|voice| voice.pcm.samples[0] == 111),
            "the furthest voice was not the one stolen"
        );
        assert!(state.sfx.iter().any(|voice| voice.pcm.samples[0] == 999));
        assert!(state.sfx.iter().any(|voice| voice.pcm.samples[0] == 15));
    }

    #[test]
    fn mixer_pool_exhaustion_ties_break_oldest_first() {
        let mut state = MixState::new();
        for index in 0..MAX_SFX_VOICES {
            state.play_sfx(vec![index as i16; 8], 1.0, 0.0);
        }
        // Nothing has rendered, so every voice is tied at position zero: the
        // oldest voice must be the one evicted.
        state.play_sfx(vec![999; 8], 1.0, 0.0);
        assert_eq!(state.active_sfx(), MAX_SFX_VOICES);
        assert!(
            !state.sfx.iter().any(|voice| voice.pcm.samples[0] == 0),
            "the oldest voice was not the one stolen"
        );
        assert!(state.sfx.iter().any(|voice| voice.pcm.samples[0] == 15));
        assert_eq!(state.sfx.last().unwrap().pcm.samples[0], 999);
    }

    #[test]
    fn mixer_long_bgm_mixes_with_overlapping_sfx() {
        let mut state = MixState::new();
        let bgm = vec![100i16; 64];
        state.play_bgm(bgm);
        state.set_bgm_volume(1.0);

        // Two identical one-shots over a BGM that keeps looping.
        state.play_sfx(vec![1000i16; 8], 1.0, 0.0);
        state.play_sfx(vec![1000i16; 8], 1.0, 0.0);

        let expected = (100.0 + 2.0 * 1000.0) as i16;
        let mut out = Vec::new();
        state.render(1, &mut out);
        assert_eq!(out_samples(&out), vec![expected, expected]);
        assert!(state.bgm_channel_playing(0), "the BGM channel was dropped");
        assert_eq!(state.active_sfx(), 2);

        // Render past the BGM buffer and the one-shots: the loop survives.
        state.render(64, &mut out);
        assert!(state.bgm_channel_playing(0));
        assert_eq!(state.active_sfx(), 0);
        assert!(!state.is_silent());
    }

    #[test]
    fn stop_all_sfx_drops_only_the_one_shots() {
        let mut state = MixState::new();
        state.play_bgm(vec![100i16; 64]);
        state.play_sfx(vec![1000i16; 8], 1.0, 0.0);
        state.play_sfx_on_bank(3, vec![1000i16; 8], 1.0, 0.0);
        state.stop_all_sfx();
        assert_eq!(state.active_sfx(), 0);
        assert!(state.bgm_channel_playing(0), "the BGM is left alone");
    }

    /// A looped bank buffer (RE2's `SsPlay(.., 1)`) plays on past its end
    /// until it is stopped, a full pool never gives it up, and the bank's
    /// next cue restarts it as a one-shot.
    #[test]
    fn a_looped_bank_buffer_plays_until_it_is_stopped() {
        let (looped, other) = (sfx_bank_key(2, 0x2f), sfx_bank_key(2, 0x0d));
        let mut state = MixState::new();
        state.play_bank_loop(looped, vec![1000i16; 8], None, None);
        state.play_sfx_on_bank(other, vec![1000i16; 8], 1.0, 0.0);
        let mut out = Vec::new();
        state.render(64, &mut out);
        assert_eq!(state.active_sfx(), 1, "the one-shot ended, the loop plays");
        // More cues than the pool holds: the loop is not the one given up.
        for slot in 0..MAX_SFX_VOICES as u8 + 4 {
            state.play_sfx_on_bank(sfx_bank_key(1, slot), vec![1000i16; 1024], 1.0, 0.0);
        }
        state.render(8, &mut out);
        state.stop_sfx_table(1);
        assert_eq!(state.active_sfx(), 1, "the other table's cues are stopped");
        state.render(64, &mut out);
        assert_eq!(state.active_sfx(), 1);
        // Another bank's stop leaves it, its own ends it.
        state.stop_sfx_bank(other);
        assert_eq!(state.active_sfx(), 1);
        state.stop_sfx_bank(looped);
        assert_eq!(state.active_sfx(), 0);
        // Played again without the flag, the buffer runs once.
        state.play_bank_loop(looped, vec![1000i16; 8], None, None);
        state.play_sfx_on_bank(looped, vec![1000i16; 8], 1.0, 0.0);
        state.render(64, &mut out);
        assert_eq!(state.active_sfx(), 0);
        // The table's unload stops a loop too.
        state.play_bank_loop(looped, vec![1000i16; 8], None, None);
        state.stop_sfx_table(2);
        assert_eq!(state.active_sfx(), 0);
    }

    #[test]
    fn mixer_many_voices_clamp_instead_of_wrapping() {
        let mut state = MixState::new();
        for _ in 0..4 {
            state.play_sfx(vec![20000i16; 2], 2.0, -1.0);
        }
        let mut out = Vec::new();
        state.render(1, &mut out);
        // Four copies of 20000 at gain 2 sum to 160000 on the hard-left
        // channel: it saturates at the rail and never wraps negative. The
        // unused channel keeps only the far-channel attenuation tail.
        assert_eq!(out_samples(&out), vec![i16::MAX, 1]);
    }

    /// RE 2's output holds each 22050 Hz frame for two at 44100 Hz; RE 1's
    /// and a film's go to SDL as they are mixed.
    #[test]
    fn re2_frames_are_held_for_the_device() {
        let twice = [1, 2, 3, 4, 1, 2, 3, 4, 5, 6, 7, 8, 5, 6, 7, 8];
        assert_eq!(held(&[1, 2, 3, 4, 5, 6, 7, 8]), twice);
        let mut state = MixState::new();
        assert!(!state.is_held());
        state.own_mono = true;
        assert!(state.is_held());
        state.load_movie_audio(vec![0; 64]);
        assert!(!state.is_held());
        state.stop_movie_audio();
        assert!(state.is_held());
        state.coarse = true;
        assert!(!state.is_held(), "the lower qualities keep the files' rate");
    }

    /// An RE 2 mixer's first sound turns its stream to 44100 Hz, with the
    /// same time queued as RE 1's.
    #[test]
    #[ignore = "requires an audio device or SDL dummy driver"]
    fn dummy_driver_takes_re2_frames_twice() {
        let _sdl = crate::audio::test_lock::sdl();
        let _ = unsafe { SDL_SetHint(SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr()) };
        let mut mixer = Mixer::open().expect("dummy audio device should open");
        let _ = unsafe { SDL_ResetHint(SDL_HINT_AUDIO_DRIVER) };
        mixer.set_own_mono();
        mixer
            .play_bgm(Wav::from_s16(&[1000; 44100], 1, SAMPLE_RATE))
            .unwrap();
        mixer.update();
        assert!(mixer.held);
        let queued = unsafe { SDL_GetAudioStreamQueued(mixer.stream) } as usize;
        assert!(queued > 0 && queued <= TARGET_QUEUED_FRAMES * BYTES_PER_FRAME * HOLD);
        mixer.load_movie_audio(vec![0; 4096]);
        mixer.update();
        assert!(!mixer.held);
    }

    /// A volume and pan set with no play go to the bank's sounding voice, and
    /// to the next one that sets none.
    #[test]
    fn a_bank_is_set_without_a_play() {
        let mut state = MixState::new();
        state.set_sfx_bank(7, 0.5, -0.25);
        state.play_bank_cue(7, vec![1000; 64], None, None);
        assert!((state.sfx_bank_gain(7).unwrap() - 0.5).abs() < 0.001);
        assert_eq!(state.sfx_bank_pan(7), Some(-0.25));
        state.set_sfx_bank(7, 1.0, 0.0);
        assert_eq!(state.sfx_bank_gain(7), Some(1.0));
        assert_eq!(state.sfx_bank_pan(7), Some(0.0));
        // Held until its table's buffers go.
        state.set_sfx_bank(7, 0.5, -0.25);
        state.stop_sfx_table(1);
        assert_eq!(state.sfx_bank_held_pan(7), -0.25);
        state.stop_sfx_table(0);
        assert_eq!(state.sfx_bank_volume(7), None);
        assert_eq!(state.sfx_bank_held_pan(7), 0.0);
    }

    #[test]
    fn mixer_empty_sources_are_ignored() {
        let mut state = MixState::new();
        state.play_bgm(Vec::new());
        state.play_sfx(Vec::new(), 1.0, 0.0);
        assert!(state.is_silent());
    }

    #[test]
    #[ignore = "requires an audio device or SDL dummy driver"]
    fn dummy_driver_plays_loops_and_stops() {
        let _sdl = crate::audio::test_lock::sdl();
        let _ = unsafe { SDL_SetHint(SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr()) };
        let mut player = Mixer::open().expect("dummy audio device should open");
        let _ = unsafe { SDL_ResetHint(SDL_HINT_AUDIO_DRIVER) };

        let data: Vec<u8> = (0..2205).map(|i| (i % 251) as u8).collect();
        let wav = parse_wav(&wav_bytes(WavFormat::U8, 1, 22050, &data)).unwrap();
        player.play_bgm(wav).unwrap();
        assert!(player.is_playing());
        assert!(unsafe { SDL_GetAudioStreamQueued(player.stream) } > 0);

        player.update();
        player.update();
        player.set_bgm_volume(0.5);

        let sfx = parse_wav(&wav_bytes(WavFormat::S16Le, 1, 22050, &[0u8; 64])).unwrap();
        player.play_sfx(sfx, 0.25, 0.5);
        player.update();

        player.stop_bgm();
        assert!(!player.is_playing());

        // Stopping a film drops its queued tail from the device stream.
        player.load_movie_audio(vec![1234; 512 * 4]);
        player.update();
        assert!(unsafe { SDL_GetAudioStreamQueued(player.stream) } > 0);
        player.stop_movie_audio();
        assert_eq!(unsafe { SDL_GetAudioStreamQueued(player.stream) }, 0);

        // Pausing for a film drops the queued game audio too.
        let wav = parse_wav(&wav_bytes(WavFormat::U8, 1, 22050, &data)).unwrap();
        player.play_bgm(wav).unwrap();
        player.update();
        assert!(unsafe { SDL_GetAudioStreamQueued(player.stream) } > 0);
        player.pause_game_sounds();
        assert_eq!(unsafe { SDL_GetAudioStreamQueued(player.stream) }, 0);
        player.resume_game_sounds();
        assert!(player.is_playing());
    }

    #[test]
    #[ignore = "requires a real RE1 installation via ARKLAY_RE1_ROOT"]
    fn real_footstep_wav_parses_and_plays() {
        let _sdl = crate::audio::test_lock::sdl();
        let Ok(root) = std::env::var("ARKLAY_RE1_ROOT") else {
            return;
        };
        let sound = std::path::Path::new(&root).join("JPN/sound");
        let entry = std::fs::read_dir(&sound)
            .unwrap_or_else(|error| panic!("failed to list {}: {error}", sound.display()))
            .filter_map(|entry| entry.ok())
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("ft_wda.wav")
            })
            .unwrap_or_else(|| panic!("no ft_wdA.wav in {}", sound.display()));
        let wav = parse_wav(&std::fs::read(entry.path()).unwrap()).unwrap();
        assert_eq!(wav.sample_rate, SAMPLE_RATE);
        assert!(wav.channels >= 1);

        let _ = unsafe { SDL_SetHint(SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr()) };
        let mut player = Mixer::open().expect("dummy audio device should open");
        let _ = unsafe { SDL_ResetHint(SDL_HINT_AUDIO_DRIVER) };
        player.play_sfx(wav, 1.0, 0.0);
        player.update();
        player.update();
    }

    #[test]
    fn mixer_bgm_channels_are_independent() {
        let mut state = MixState::new();
        state.play_bgm_channel(0, vec![1000, 1000], true);
        state.play_bgm_channel(2, vec![1000, 1000], true);
        assert!(state.bgm_channel_playing(0));
        assert!(!state.bgm_channel_playing(1));
        assert!(state.bgm_channel_playing(2));

        state.set_bgm_channel_volume(1, 0.25);
        assert!(
            !state.bgm_channel_playing(1),
            "volume does not start a bank"
        );

        state.stop_bgm_channel(0);
        state.set_bgm_channel_volume(2, 0.5);
        state.set_bgm_channel_pan(2, 1.0);

        let mut out = Vec::new();
        state.render(1, &mut out);
        // Only channel 2 sounds: half gain, hard right.
        assert_eq!(out_samples(&out), vec![0, 500]);
        assert!(state.bgm_channel_loaded(0), "stop keeps the buffer loaded");
    }

    #[test]
    fn mixer_bgm_restart_seeks_to_sample_zero() {
        let mut state = MixState::new();
        state.play_bgm_channel(0, vec![100, 200, 300], false);
        let mut out = Vec::new();
        state.render(2, &mut out);
        assert_eq!(out_samples(&out).len(), 4);

        state.restart_bgm_channel(0);
        let mut out = Vec::new();
        state.render(1, &mut out);
        let expected = 100;
        assert_eq!(out_samples(&out), vec![expected, expected]);

        // A non-looping bank stops itself at the end but stays loaded.
        state.render(4, &mut out);
        assert!(!state.bgm_channel_playing(0));
        assert!(state.bgm_channel_loaded(0));
        state.restart_bgm_channel(0);
        assert!(state.bgm_channel_playing(0));
    }

    #[test]
    fn mixer_stop_all_bgm_drops_every_bank() {
        let mut state = MixState::new();
        for index in 0..MixState::BGM_CHANNELS {
            state.play_bgm_channel(index, vec![100, 100], true);
        }
        assert!(state.bgm_any_playing());
        state.stop_all_bgm();
        for index in 0..MixState::BGM_CHANNELS {
            assert!(!state.bgm_channel_loaded(index));
            assert!(!state.bgm_channel_playing(index));
        }
        assert!(state.is_silent());
    }

    #[test]
    fn mixer_voice_replaces_and_reports_finish() {
        let mut state = MixState::new();
        state.play_voice(vec![100, 200], 1.0, 0.0);
        assert!(state.voice_playing());
        assert!(!state.voice_finished());

        let mut out = Vec::new();
        state.render(1, &mut out);
        assert!(state.voice_playing());
        assert!(!state.voice_finished());
        state.render(1, &mut out);
        assert!(!state.voice_playing());
        assert!(state.voice_finished());

        // The finish report is sticky until the next play or stop.
        state.render(4, &mut out);
        assert!(state.voice_finished());

        // A replacement restarts the buffer and clears the report.
        state.play_voice(vec![7, 8], 1.0, 0.0);
        assert!(state.voice_playing());
        assert!(!state.voice_finished());
        state.stop_voice();
        assert!(!state.voice_playing());
        assert!(!state.voice_finished());
    }

    #[test]
    fn mixer_voice_mixes_with_bgm_and_one_shots() {
        let mut state = MixState::new();
        state.play_bgm(vec![100, 100]);
        state.play_voice(vec![1000, 1000], 1.0, -1.0);
        state.play_sfx(vec![1000, 1000], 1.0, 1.0);

        let mut out = Vec::new();
        state.render(1, &mut out);
        let left = (100.0 + 1000.0) as i16;
        let right = (100.0 + 1000.0) as i16;
        let samples = out_samples(&out);
        assert!(
            (i32::from(samples[0]) - i32::from(left)).abs() <= 1,
            "{samples:?}"
        );
        assert!(
            (i32::from(samples[1]) - i32::from(right)).abs() <= 1,
            "{samples:?}"
        );
        assert!(state.voice_playing());
    }

    #[test]
    fn player_volumes_scale_each_kind_of_sound() {
        let mut state = MixState::new();
        state.volumes = Volumes {
            master: 1.0,
            music: 0.5,
            ambient: 0.25,
            effects: 0.0,
            voice: 2.0,
            menu: 0.5,
        };
        let level = |state: &mut MixState| {
            let mut out = Vec::new();
            state.render(1, &mut out);
            out_samples(&out)[0]
        };
        state.play_bgm_channel(0, vec![1000, 1000], true);
        assert_eq!(level(&mut state), 500, "music");
        state.set_bgm_channel_kind(0, TrackKind::Ambient);
        assert_eq!(level(&mut state), 250, "ambient");
        state.set_bgm_channel_kind(0, TrackKind::Voice);
        assert_eq!(level(&mut state), 2000, "a spoken track");
        state.stop_all_bgm();
        state.play_sfx(vec![1000, 1000], 1.0, 0.0);
        assert_eq!(level(&mut state), 0, "effects");
        state.play_voice(vec![1000, 1000], 1.0, 0.0);
        assert_eq!(level(&mut state), 2000, "voice");
        state.stop_voice();
        state.play_menu_sfx(vec![1000, 1000]);
        assert_eq!(level(&mut state), 500, "a menu cue");
        state.volumes.master = 0.5;
        assert_eq!(level(&mut state), 250, "the master scales the rest");
    }

    /// `SsSetVol` (`0x434AB0`) scales RE 2's levels by the setting ahead of
    /// its curve, so a quieter sound loses more: half of level 100 is 50,
    /// 9 dB down, and half of 50 is 25, 31 dB down.
    #[test]
    fn re2_levels_are_scaled_ahead_of_the_curve() {
        for percent in 0..=100 {
            assert_eq!(gain_percent(percent_gain(percent)), i32::from(percent));
        }
        let mut state = MixState::new();
        let half = percent_gain(50);
        state.volumes = Volumes {
            music: half,
            ambient: 1.0,
            effects: half,
            ..Volumes::default()
        };
        let sample = |state: &mut MixState| {
            let mut out = Vec::new();
            state.render(1, &mut out);
            f32::from(out_samples(&out)[0])
        };
        let near = |got: f32, gain: f32| {
            let want = gain * 30000.0;
            assert!((got - want).abs() <= 1.0, "{got}, {want}");
        };
        state.play_bgm_channel(0, vec![30000; 8], true);
        state.set_bgm_channel_level(0, 100, 1.0);
        near(sample(&mut state), crate::se2::volume_gain(50));
        state.set_bgm_channel_level(0, 50, 1.0);
        near(sample(&mut state), crate::se2::volume_gain(25));
        state.set_bgm_channel_level(0, 100, 0.5);
        near(sample(&mut state), crate::se2::volume_gain(50) * 0.5);
        state.set_bgm_channel_kind(0, TrackKind::Ambient);
        state.set_bgm_channel_level(0, 50, 1.0);
        near(sample(&mut state), crate::se2::volume_gain(50));
        // A plain gain has the setting beside it, as RE 1's do.
        state.set_bgm_channel_kind(0, TrackKind::Music);
        state.set_bgm_channel_volume(0, 0.5);
        near(sample(&mut state), 0.125);
        state.stop_all_bgm();
        // An effect's gain has it already, until the bank's next cue.
        state.play_bank_cue(7, vec![30000; 8], Some(0.5), None);
        near(sample(&mut state), 0.125);
        state.sfx_bank_is_scaled(7);
        near(sample(&mut state), 0.5);
        state.play_bank_cue(7, vec![30000; 8], None, None);
        near(sample(&mut state), 0.125);
        state.stop_all_sfx();
        state.play_scaled_sfx(vec![30000; 8], 0.5);
        near(sample(&mut state), 0.5);
    }

    /// RE 2's stereo effects and voices keep their two channels, and a pan
    /// lowers one of them; any other game's are mixed down.
    #[test]
    fn re2_stereo_one_shots_keep_their_channels() {
        let samples = [1000, 3000].repeat(64);
        let wav = || Wav::from_s16(&samples, 2, SAMPLE_RATE);
        let first = |mixer: &mut Mixer| {
            mixer.capture_frames(4, false);
            let out = out_samples(&mixer.take_captured().unwrap());
            [out[0], out[1]]
        };
        let mut mixer = Mixer::capture();
        mixer.play_sfx_on_bank(1, wav(), 1.0, 0.0);
        assert_eq!(first(&mut mixer), [2000, 2000], "averaged");
        let mut mixer = Mixer::capture();
        mixer.set_own_mono();
        mixer.play_sfx_on_bank(1, wav(), 1.0, 0.0);
        assert_eq!(first(&mut mixer), [1000, 3000]);
        mixer.capture_frames(100, false);
        assert_eq!(mixer.active_sfx(), 0, "over after its 64 frames");
        mixer.take_captured();
        mixer.play_sfx_on_bank(1, wav(), 1.0, 1.0);
        let [left, right] = first(&mut mixer);
        assert!(left < 10 && right == 3000, "{left} {right}");
        mixer.stop_all_sfx();
        mixer.play_voice(wav(), 1.0, 0.0);
        assert_eq!(first(&mut mixer), [1000, 3000]);
    }

    #[test]
    fn volume_percent_is_a_squared_curve() {
        assert_eq!(percent_gain(0), 0.0);
        assert_eq!(percent_gain(50), 0.25);
        assert_eq!(percent_gain(100), 1.0);
        assert_eq!(percent_gain(200), 1.0);
    }

    #[test]
    fn a_stereo_track_is_mixed_down_unless_it_is_loaded_as_re2_stereo() {
        // Left 1000 and right -3000 on every frame: a mixed-down track plays
        // the same average on both sides, a kept stereo track does not.
        let samples: Vec<i16> = (0..64).flat_map(|_| [1000, -3000]).collect();
        let track = || Wav::from_s16(&samples, 2, SAMPLE_RATE);
        let played = |mixer: &mut Mixer| {
            mixer.capture_frames(64, false);
            mixer
                .captured()
                .expect("a capture mixer keeps its output")
                .as_chunks::<4>()
                .0
                .iter()
                .map(|frame| {
                    (
                        i16::from_le_bytes([frame[0], frame[1]]),
                        i16::from_le_bytes([frame[2], frame[3]]),
                    )
                })
                .collect::<Vec<_>>()
        };

        let mut mixer = Mixer::capture();
        mixer.play_bgm_channel(0, track(), true);
        let mixed = played(&mut mixer);
        assert!(mixed.iter().any(|&(left, _)| left != 0), "the track sounds");
        assert!(
            mixed.iter().all(|&(left, right)| left == right),
            "play_bgm_channel mixes the track down"
        );

        let mut mixer = Mixer::capture();
        mixer.load_bgm_channel(0, track(), true);
        mixer.restart_bgm_channel(0);
        let stereo = played(&mut mixer);
        assert!(
            stereo.iter().any(|&(left, right)| left != right),
            "load_bgm_channel keeps the track's two channels"
        );

        // RE 2's one-channel load: the two channels' sum, not
        // their average.
        let level = |frames: &[(i16, i16)]| {
            let &(left, right) = frames.iter().find(|frame| frame.0 != 0).unwrap();
            assert!(frames.iter().all(|frame| frame.0 == frame.1));
            assert_eq!(left, right);
            left
        };
        let own = stereo.iter().map(|frame| frame.0).max().unwrap();
        mixer.set_bgm_channel_summed(0, true);
        let summed = level(&played(&mut mixer)[64..]);
        assert_eq!(i32::from(summed), -2 * i32::from(own), "1000 - 3000");
        // The run's MONO leaves a track in one channel at its level.
        mixer.capture_frames(64, true);
        let all = played(&mut mixer);
        assert_eq!(level(&all[128..192]), summed, "under MONO");
        mixer.set_bgm_channel_summed(0, false);
        let all = played(&mut mixer);
        assert_eq!(all[256..], stereo[..64], "in stereo again");
        // Held to 16 bits before the gain.
        let loud: Vec<i16> = vec![30000; 128];
        let mut channel = BgmChannel::new(loud, true);
        channel.stereo = true;
        channel.summed = true;
        assert_eq!(channel.frame(), (32767.0, 32767.0));
    }

    /// `SsLoadHack`'s three mains: the second of each two frames, its
    /// channels added and its low byte gone, with the middle of two between
    /// them, and the last leading into the first.
    #[test]
    fn re2_a_cut_track_plays_at_half_the_rate_and_8_bits() {
        let left = [9999, 0x1234, 9999, -0x1234, 9999, 30000];
        let pcm = left.iter().flat_map(|&left| [left, left / 2]).collect();
        let mut channel = BgmChannel::new(pcm, true);
        channel.stereo = true;
        channel.cut = true;
        let frames: Vec<f32> = (0..6)
            .map(|pos| {
                channel.pos = pos;
                let (left, right) = channel.frame();
                assert_eq!(left, right);
                left
            })
            .collect();
        // 0x1234 + 0x91A is 0x1B4E; its negative's low byte goes downwards.
        let kept = [f32::from(0x1B00i16), f32::from(-0x1C00i16), 32512.0];
        let between = |a: usize, b: usize| (kept[a] + kept[b]) / 2.0;
        assert_eq!(
            frames,
            [
                kept[0],
                between(0, 1),
                kept[1],
                between(1, 2),
                kept[2],
                between(2, 0)
            ]
        );
    }
}
