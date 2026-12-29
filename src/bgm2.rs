//! RE2 room music: `bio2.exe`'s room music table and its BGM tracks.
//!
//! Every room has one `u16` in the save's `bgm_tbl` (142 rooms: stage `s`'s
//! rooms start at [`STAGE_START`]`[s]`). The low byte picks the main music
//! and the high byte the sub music, each a 6-bit id plus two flag bits; an id
//! of `0x3f` (the `0xff` the scripts write) is none. A new game copies the
//! table from `INIT_TBL.DAT` ([`BgmTable::from_init_table`]), the room scripts'
//! `sce_bgmtbl_set` (opcode 0x57) rewrites words of it ([`BgmTable::set`]), and
//! `Snd_bgm_set` reads the current room's entry when the room loads.
//!
//! A main id loads up to three tracks at once (`bgm_lut`), played together
//! as BGM channels 0-2; a channel starts silent unless [`MAIN_AUDIBLE`] marks
//! it (or system flag 3 is set) and a script raises it later. A sub id loads
//! up to two (`sbgm_lut`, whose third column the loader never reads). Each
//! track is one streamed `.sap` WAV, `bgm/<track:03x>` in the pack
//! ([`crate::convert_re2::bgm_track`]).
//!
//! The pQES `.BGM` files beside the `.sap`s are the PlayStation sequences:
//! a `pQES` score, a `pBAV` VAB and its sample bodies, with a footer naming
//! the score-plus-header length and the VAB's offset. The PC executable has
//! no sequencer. `Snd_bgm_main` copies the score and VAB header into memory
//! only to size-check the VAB (a main track whose samples would not fit the
//! PlayStation's sound RAM is refused), and `SsSeqSetDecrescendo` is a
//! volume fade timer, so the streamed WAVs are all the music the PC plays and
//! the `.BGM` files are not packed.

/// Rooms in the music table.
pub const ROOMS: usize = 142;

/// The first table entry of each stage, 0-based (`0x53c790` in
/// `bio2 1.10.exe`); stage 7 runs to [`ROOMS`].
pub const STAGE_START: [u8; 7] = [0, 31, 61, 77, 96, 108, 134];

/// `Common/Data/INIT_TBL.DAT` in the pack: the save block a new game starts
/// from (`Memcpy` to `0x98e79c`), one record per character and scenario.
pub const INIT_TABLE_ENTRY: &str = "game/init_tbl.bin";
/// The length of an `INIT_TBL.DAT` record.
const INIT_RECORD_LEN: usize = 0x798;
/// Where `bgm_tbl` lies in a record.
const INIT_RECORD_TABLE: usize = 0x22c;

/// The id that means no music.
pub const NONE: u8 = 0x3f;

/// `mainbmg_name_tbl` (`0x522470`): the main track names, indexed by
/// [`MAIN_TRACKS`]; entries 50 and 58 point at a sentinel.
#[rustfmt::skip]
pub const MAIN_NAMES: [Option<&str>; 64] = [
    Some("main00_1"), Some("main01"), Some("main02"), Some("main03"), Some("main04"),
    Some("main05"), Some("main06"), Some("main07"), Some("main08"), Some("main09"),
    Some("main0a"), Some("main00"), Some("main0c"), Some("main0d"), Some("main0e"),
    Some("main0f"), Some("main10"), Some("main11"), Some("main12"), Some("main13"),
    Some("main14"), Some("main15"), Some("main16"), Some("main17"), Some("main18"),
    Some("main19"), Some("main1a"), Some("main1b"), Some("main1c"), Some("main1d"),
    Some("main1e"), Some("main1f"), Some("main20"), Some("main21"), Some("main22"),
    Some("main23"), Some("main24"), Some("main25"), Some("main26"), Some("main27"),
    Some("main28"), Some("main29"), Some("main2a"), Some("main2b"), Some("main2c"),
    Some("main2d"), Some("main2e"), Some("main2f"), Some("main30"), Some("main31"),
    None, Some("main33"), Some("main34"), Some("main35"), Some("main36"),
    Some("main37"), Some("main38"), Some("main39"), None, Some("main00_2"),
    Some("main04_1"), Some("main0f_1"), Some("main14_1"), Some("main1b_1"),
];

/// `subbgm_name_tbl` (`0x522628`): the sub track names, indexed by
/// [`SUB_TRACKS`]; entries 25 and 37 point at a sentinel and 69 is null.
#[rustfmt::skip]
pub const SUB_NAMES: [Option<&str>; 70] = [
    Some("sub00"), Some("sub01"), Some("sub02"), Some("sub03"), Some("sub04"),
    Some("sub05"), Some("sub2f_1"), Some("main16"), Some("main04_1"), Some("sub09"),
    Some("sub0a"), Some("sub0b"), Some("sub0c"), Some("sub0d"), Some("sub0e"),
    Some("sub0f"), Some("sub10"), Some("sub11"), Some("sub12"), Some("sub13"),
    Some("sub14"), Some("sub15"), Some("sub16"), Some("sub17"), Some("sub18"),
    None, Some("sub1a"), Some("sub1b"), Some("sub1c"), Some("main0f"),
    Some("sub1e"), Some("sub1f"), Some("sub20"), Some("sub21"), Some("sub22"),
    Some("sub23"), Some("sub24"), None, Some("sub26"), Some("sub27"),
    Some("sub28"), Some("sub29"), Some("sub2a"), Some("main14"), Some("main1b"),
    Some("sub2d"), Some("sub2e"), Some("sub2f"), Some("sub30"), Some("main0a"),
    Some("sub32"), Some("sub33"), Some("sub34"), Some("sub35"), Some("sub36"),
    Some("sub37"), Some("sub36"), Some("sub39"), Some("sub3a"), Some("sub3b"),
    Some("main12"), Some("sub20"), Some("sub3e"), Some("sub3f"), Some("sub40"),
    Some("sub41"), Some("sub42"), Some("sub43"), Some("sub44"), None,
];

/// `bgm_lut` (`0x522570`): each main id's three channels, as
/// [`MAIN_NAMES`] indices or -1.
#[rustfmt::skip]
pub const MAIN_TRACKS: [[i8; 3]; 61] = [
    [0, 11, 59], [1, -1, -1], [2, -1, -1], [3, -1, -1], [4, 60, -1], [5, -1, -1],
    [6, -1, -1], [7, -1, -1], [8, -1, -1], [-1, -1, -1], [10, -1, -1], [0, 59, -1],
    [12, -1, -1], [13, -1, -1], [14, -1, -1], [15, 61, -1], [16, -1, -1], [17, -1, -1],
    [18, -1, -1], [19, -1, -1], [20, 62, -1], [21, -1, -1], [22, -1, -1], [23, -1, -1],
    [24, -1, -1], [25, -1, -1], [26, -1, -1], [27, -1, -1], [28, -1, -1], [29, -1, -1],
    [30, -1, -1], [31, -1, -1], [32, -1, -1], [33, -1, -1], [34, -1, -1], [35, -1, -1],
    [36, -1, -1], [37, -1, -1], [38, -1, -1], [39, -1, -1], [40, -1, -1], [41, -1, -1],
    [42, -1, -1], [43, -1, -1], [44, -1, -1], [45, -1, -1], [46, -1, -1], [47, -1, -1],
    [48, -1, -1], [49, -1, -1], [50, -1, -1], [51, -1, -1], [52, -1, -1], [53, -1, -1],
    [54, -1, -1], [55, -1, -1], [56, -1, -1], [57, -1, -1], [58, -1, -1], [0, 0, 0],
    [0, 0, 0],
];

/// `sbgm_lut` (`0x522740`): each sub id's channels, as [`SUB_NAMES`]
/// indices or -1. The loader reads only the first two columns.
#[rustfmt::skip]
pub const SUB_TRACKS: [[i8; 3]; 56] = [
    [0, -1, -1], [1, -1, -1], [2, -1, -1], [3, -1, -1], [4, -1, -1], [5, -1, -1],
    [6, -1, -1], [7, -1, -1], [8, 9, -1], [10, 11, -1], [10, 12, -1], [13, -1, -1],
    [14, -1, -1], [15, -1, -1], [16, -1, -1], [17, 18, -1], [19, -1, -1], [20, 21, -1],
    [22, 23, -1], [20, 24, -1], [26, -1, -1], [27, -1, -1], [32, 28, 29], [35, 43, -1],
    [30, 31, -1], [32, 33, -1], [30, 34, -1], [29, -1, -1], [36, -1, -1], [37, -1, -1],
    [38, -1, -1], [40, -1, -1], [39, 46, -1], [41, -1, -1], [42, -1, -1], [44, -1, -1],
    [45, -1, -1], [47, 48, 6], [49, -1, -1], [50, -1, -1], [50, 51, -1], [50, 52, -1],
    [56, 53, -1], [54, -1, -1], [62, -1, -1], [57, -1, -1], [63, -1, -1], [59, 55, -1],
    [60, -1, -1], [58, -1, -1], [20, 64, -1], [65, 66, -1], [67, -1, -1], [68, -1, -1],
    [37, 11, -1], [0, 0, 0],
];

/// The sub channels the loader fills.
pub const SUB_CHANNELS: usize = 2;

/// `0x53c5d8`: whether each main id's channel starts at the BGM volume;
/// a clear channel starts silent unless system flag 3 is set.
#[rustfmt::skip]
pub const MAIN_AUDIBLE: [[bool; 3]; 61] = {
    const F: [bool; 3] = [false; 3];
    const T: [bool; 3] = [true, false, false];
    [
        F, F, T, T, F, T, F, T, T, F, F, F, T, F, T, F, F, T, F, T,
        F, F, F, T, F, F, F, F, T, F, F, F, F, F, T, T, T, T, F, F,
        F, T, F, F, F, F, F, T, T, T, T, T, T, T, T, T, T, T, T, F,
        F,
    ]
};

/// One room's music: the main and sub ids with their flag bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomMusic {
    /// The main byte: id in bits 0-5, flags in 6-7.
    pub main: u8,
    /// The sub byte: id in bits 0-5, flags in 6-7.
    pub sub: u8,
}

impl RoomMusic {
    /// The table word: main in the low byte.
    pub fn from_word(word: u16) -> Self {
        Self {
            main: word as u8,
            sub: (word >> 8) as u8,
        }
    }

    /// The main id, unless it is [`NONE`].
    pub fn main_id(self) -> Option<u8> {
        Some(self.main & 0x3f).filter(|&id| id != NONE)
    }

    /// The sub id, unless it is [`NONE`].
    pub fn sub_id(self) -> Option<u8> {
        Some(self.sub & 0x3f).filter(|&id| id != NONE)
    }
}

/// The rooms, by stage from 1 and room, whose subs start silent, as their
/// scripts raise them. The executable's `Snd_bgm_sub` starts every sub silent
/// but in rooms 100 and 104 (`Bgm_ck_room`); Classic REbirth calls a test of
/// its own there (`0x4ED205`), which finds the room in this list (the DLL's
/// `0x102C89B4`, for an install with no `sbgm_disable.xml`).
const SILENT_SUB_ROOMS: [(u8, u8); 13] = [
    (1, 0x01),
    (1, 0x0a),
    (1, 0x14),
    (2, 0x0c),
    (2, 0x0e),
    (2, 0x11),
    (3, 0x00),
    (3, 0x03),
    (4, 0x00),
    (4, 0x04),
    (4, 0x07),
    (4, 0x0a),
    (5, 0x05),
];

/// The channels `Music` drives: the main's three, then the sub's two.
pub const CHANNELS: usize = 3 + SUB_CHANNELS;
/// The sequences `Seq_ctr` tracks: the main, and each sub channel.
const SEQUENCES: usize = 1 + SUB_CHANNELS;
/// A sequence's volume until a script changes it (`Snd_sys_init_sub2`).
const SEQUENCE_VOLUME: u8 = 0x6e;
/// The main's volume the results play theirs at.
const RESULT_VOLUME: u8 = 100;
/// `Seq_ctr[0]`, a sequence stopped by `sce_bgm_control`.
const STATE_STOPPED: u8 = 2;
/// `Seq_ctr[0]`, a sequence playing.
const STATE_PLAYING: u8 = 1;
/// `Seq_ctr[0]`, what a muted stop leaves.
const STATE_MUTED: u8 = 4;
/// `Seq_ctr[0]`, counting down a room table's fade to its stop at 5.
const STATE_ROOM_FADE: u8 = 0xf;
/// `Seq_ctr[0]`, counting down `sce_bgm_control`'s fade to its stop at 5.
const STATE_SCRIPT_FADE: u8 = 0x32;
/// `Snd_bgm_ck`'s `Fade_time`, the tick the fade to a new main stops at 1.
const DOOR_FADE_TICKS: u8 = 0x5a;
/// The ticks a room's or a script's `SsSeqSetDecrescendo` lowers a sequence
/// for, a step of 1 a tick.
const FADE_TICKS: u8 = 0x5a;
/// The ticks from `Snd_bgm_ck` to the door's `Snd_bgm_set`.
const DOOR_WAIT_TICKS: u8 = 0x5b;
/// `Seq_ctr[1]`, a sequence with nothing loaded to play.
const HOLD_NOTHING: u8 = 0xff;
/// `fg_system`'s bit that stops the game touching the music.
const SYSTEM_NO_MUSIC: u32 = 0x2000;
/// `fg_system`'s bit that leaves a main's channels at its volume on load.
const SYSTEM_ALL_AUDIBLE: u32 = 8;
/// `fg_system`'s bit that plays a main of stage 2's room 0 through once.
const SYSTEM_MAIN_ONCE: u32 = 0x100_0000;
/// `fg_system`'s bit that plays a sub through once.
const SYSTEM_SUB_ONCE: u32 = 0x20_0000;

/// A track's length, as its samples and their rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackLength {
    /// 30 times the samples: a tick at 30 a second plays `rate` of these.
    parts: u64,
    rate: u64,
}

impl TrackLength {
    /// `frames` samples at `rate` a second; `None` for none.
    pub fn new(frames: usize, rate: u32) -> Option<Self> {
        (frames > 0).then(|| Self {
            parts: frames as u64 * 30,
            rate: u64::from(rate.max(1)),
        })
    }

    /// The first tick to find the pass that plays at tick `at` over.
    fn pass_end(self, at: u32) -> u64 {
        let pass = u64::from(at) * self.rate / self.parts;
        ((pass + 1) * self.parts).div_ceil(self.rate)
    }

    #[cfg(test)]
    pub fn ticks(ticks: u32) -> Option<Self> {
        Self::new(ticks as usize, 30)
    }
}

/// One channel's wanted state, for the mixer to catch up with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Channel {
    /// The pack track loaded.
    pub track: Option<u16>,
    /// It is loaded in one channel, its file's two added ([`main_mono`]).
    pub mono: bool,
    /// It is loaded at 11025 Hz and 8 bits too ([`main_cut`]).
    pub cut: bool,
    /// `track` changed and wants loading.
    pub load: bool,
    /// `SsPlay`, with its loop flag: it starts a stopped channel and leaves a
    /// playing one where it is.
    pub play: Option<bool>,
    /// `SsStopGroup`.
    pub stop: bool,
    /// The buffer's volume as `SsSetVol` last set it: its argument, less
    /// what room 115 took off then. The mixer scales it.
    pub volume: u16,
    /// `SsSetPan`'s argument.
    pub pan: u8,
    /// The loaded track's length, once [`crate::bgm`] has read it from the
    /// pack, with or without a mixer; `None` for a missing track.
    pub length: Option<TrackLength>,
    /// The track `length` was read for.
    pub measured: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sequence {
    /// `Seq_ctr[0]`.
    state: u8,
    /// `Seq_ctr[1]`: 0 plays on the room's load.
    hold: u8,
    /// A track is loaded. The original's `Seq_ctr[2]` (0 or more) means its
    /// bank loaded; the two differ only for a bank whose row names no track
    /// (main 9, some subs), where nothing can play, so the steps this guards
    /// change nothing audible there.
    loaded: bool,
    /// `ss_timer`.
    fade: u8,
    /// The volume a start gives it (`DWORD_00693804` and on).
    volume: u8,
    /// The ticks since `SsPlay` started its buffer, while it isn't stopped:
    /// the play position is this modulo the track's length.
    since: Option<u32>,
    /// `since` when `SsPlay` last turned the loop off, for a buffer that
    /// plays once: it ends at the end of the pass it was in then.
    once_from: Option<u32>,
    /// `0x689DD8`, `0x689DDC` and `0x689DE0`: a fade has stepped its volume
    /// (`Snd_se_call`). A script's fade running out on a playing buffer puts
    /// it down, but the fade's volume steps outlast its state's count, so
    /// the next step raises it again; only `SsInit2`'s end (`FUN_004eee40`)
    /// puts it down for good. While it is up, `SsInit2` doesn't start the
    /// sequence again.
    faded: bool,
    /// `SsStopAll`'s mark (`0x689DCC`, `0x689DD0`): its buffer was playing
    /// when `SsClose` stopped it.
    closed: bool,
}

/// What `SsSetVol` (`0x434AB0`) does to a music volume ahead of its curve.
/// Reading the buffer's volume back (`SsGetVolume`, `0x434CF0`) undoes the
/// percent, but for its rounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    /// `Bgm_vol`, in percent: the player's music volume for the main's
    /// channels and their ambience volume for the subs', as the mixer has
    /// them.
    pub percent: [u8; 2],
    /// `Bgm_ck_room115`'s, off every volume set in that room.
    off: u16,
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            percent: [100; 2],
            off: 0,
        }
    }
}

impl Scale {
    fn percent(self, index: usize) -> u16 {
        u16::from(self.percent[usize::from(index >= 3)])
    }

    /// The level a channel's `volume` is in its buffer and at `0x693B30`.
    fn level(self, index: usize, volume: u16) -> u16 {
        (u32::from(volume) * u32::from(self.percent(index)) / 100) as u16
    }

    /// `SsGetVolume` of a channel's `volume`. The setting is 1 to 100 in the
    /// original; at 0, which is silent, the volume is as it was set.
    fn read_back(self, index: usize, volume: u16) -> u16 {
        let level = self.level(index, volume).min(0x7f) * 100;
        level.checked_div(self.percent(index)).unwrap_or(volume)
    }

    /// The volume of a new buffer, which no `SsSetVol` has lowered.
    fn full(self, index: usize) -> u16 {
        (0x7f * 100_u16).div_ceil(self.percent(index).max(1))
    }
}

/// `Main_vol` with nothing fading.
const MAIN_VOL: u8 = 0x7f;

/// `Main_vol` a tick further into a fade of `Snd_bgm_fade_ON`'s kind `0x18`:
/// `Snd_se_call` gives it to every music buffer on each. It is silent after
/// 84 ticks.
fn fade_main_vol(volume: u8) -> u8 {
    (u16::from(volume) * 0x62 / 100) as u8
}

/// `Main_vol` `ticks` into such a fade.
pub fn main_vol_after(ticks: u16) -> u8 {
    (0..ticks).fold(MAIN_VOL, |volume, _| fade_main_vol(volume))
}

/// What room 612's scene takes off the music ([`Music::step_scene_bars`]).
const SCENE_BARS_VOLUME: u16 = 0x19;

/// Where `sce_bgm_control` runs, which some of its cases ask.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Place {
    /// `scd_var_stage`, from 0.
    pub stage: u8,
    pub room: u8,
    pub cut: usize,
    /// `fg_system`.
    pub system: u32,
    /// `player_index`.
    pub player: u8,
}

/// What a room asked of the music while a door still waited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deferred {
    Enter(RoomMusic, Place),
    Control([u8; 5], Place),
}

/// The state of RE2's music, the `Seq_ctr` table and what it asks of the
/// channels (`Snd_bgm_set`, `Snd_bgm_play_ck`, `Snd_bgm_ctr` and the fades of
/// `Snd_se_call`). A save doesn't hold it: the load enters the room again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Music {
    /// `Bgm`: the table's word for the room entered last.
    current: RoomMusic,
    sequences: [Sequence; SEQUENCES],
    /// `Fade_time`, while `Snd_bgm_fade_ON`'s fade to a new main runs.
    door_fade: u8,
    /// `Snd_bgm_ck`'s wait: the door holds the room's load this long, so what
    /// the room asks of the music waits for it here.
    door_wait: u8,
    /// `Snd_se_call`'s state 2: the fade stopped the music, and the next
    /// tick frees its banks.
    door_free: bool,
    /// A door across a stage change: its `Snd_bgm_ck` runs on the next
    /// frame, ahead of that frame's `Snd_se_call`.
    ck_next: Option<(RoomMusic, u32)>,
    /// `0x689850`: the first main plays [`SCENE_BARS_VOLUME`] lower under a
    /// scene's bars ([`Self::step_scene_bars`]).
    lowered: bool,
    /// The fade is of the kind that `Main_vol` goes down with
    /// ([`Self::fade_out`]).
    main_fade: bool,
    main_vol: u8,
    /// The volumes `SsSetVol` last gave the main's buffers, which it keeps
    /// at `0x693B30` when [`Self::ss_init2`] makes them again.
    set_volumes: [u16; 3],
    pub scale: Scale,
    deferred: Vec<Deferred>,
    pub channels: [Channel; CHANNELS],
    /// The speakers are on MONO ([`crate::scd2::host::Re2State::set_mono`]):
    /// `SsCreateBuffer` makes a stereo track's buffer in one channel, and
    /// `SsSetPan` centres. What plays already stays as it is.
    pub one_speaker: bool,
}

impl Default for Music {
    fn default() -> Self {
        Self {
            current: RoomMusic {
                main: 0xff,
                sub: 0xff,
            },
            sequences: [Sequence {
                state: 0,
                hold: HOLD_NOTHING,
                loaded: false,
                fade: 0,
                volume: SEQUENCE_VOLUME,
                since: None,
                once_from: None,
                faded: false,
                closed: false,
            }; SEQUENCES],
            door_fade: 0,
            door_wait: 0,
            door_free: false,
            ck_next: None,
            lowered: false,
            main_fade: false,
            main_vol: MAIN_VOL,
            set_volumes: [0; 3],
            scale: Scale::default(),
            deferred: Vec::new(),
            channels: Default::default(),
            one_speaker: false,
        }
    }
}

/// The channels of sequence `sequence`.
fn sequence_channels(sequence: usize) -> std::ops::Range<usize> {
    match sequence {
        0 => 0..3,
        n => 2 + n..3 + n,
    }
}

impl Music {
    /// The trace's `bgm` field: the room's word, each sequence's state and
    /// hold, and the channels' tracks.
    pub fn trace_field(&self) -> String {
        let word = u16::from(self.current.sub) << 8 | u16::from(self.current.main);
        let sequences = self
            .sequences
            .map(|sequence| format!("{:02x}{:02x}", sequence.state, sequence.hold))
            .join(",");
        let tracks = self.channels.each_ref().map(|channel| match channel.track {
            Some(track) => format!("{track:03x}"),
            None => "-".to_string(),
        });
        format!("{word:04x},{sequences},{}", tracks.join(","))
    }

    /// Sequence `sequence`'s fade (`ss_timer`) is running.
    pub fn fading(&self, sequence: usize) -> bool {
        self.sequences
            .get(sequence)
            .is_some_and(|sequence| sequence.fade > 0)
    }

    fn set_volume(&mut self, sequence: usize, volume: u8) {
        for index in sequence_channels(sequence) {
            self.set_channel_volume(index, volume.into());
        }
    }

    /// `SsSetVol` on channel `index`, in the room of now.
    pub fn set_channel_volume(&mut self, index: usize, volume: u16) {
        let volume = volume.saturating_sub(self.scale.off);
        self.channels[index].volume = volume;
        if let Some(set) = self.set_volumes.get_mut(index) {
            *set = volume;
        }
    }

    /// `SsGetVolume` of channel `index`.
    fn read_volume(&self, index: usize) -> u16 {
        self.scale.read_back(index, self.channels[index].volume)
    }

    #[cfg(test)]
    pub fn quieter(&self) -> u16 {
        self.scale.off
    }

    /// `scd_var_stage`, from 0, and `scd_var_room` are set, by a door as it
    /// places the player or by a load. `Bgm_ck_room115` (`0x4EEF50`) asks
    /// them on each `SsSetVol` from then on.
    pub fn set_place(&mut self, stage: u8, room: u8) {
        self.scale.off = if (stage, room) == (0, 0x15) { 0xf } else { 0 };
    }

    /// `SsPlay`: case 6 calls only the buffer's `Play`, with no `Stop` and
    /// no `SetCurrentPosition(0)`, so a buffer that plays already goes on
    /// from where it is and only its loop flag changes: turned off, it ends
    /// at the end of the pass it is in.
    fn play(&mut self, sequence: usize, looping: bool) {
        for index in sequence_channels(sequence) {
            self.channels[index].play = Some(looping);
        }
        let playing = self.sequences[sequence].since.is_some() && !self.ended(sequence);
        let state = &mut self.sequences[sequence];
        if !playing {
            state.since = Some(0);
            state.once_from = None;
        }
        if looping {
            state.once_from = None;
        } else if state.once_from.is_none() {
            state.once_from = state.since;
        }
    }

    /// Sequence `sequence`'s buffer, played once, has reached the end of
    /// its track. The end is counted in ticks at 30 a second from the
    /// track's length, as the voice lines' are, where the original's
    /// DirectSound buffer ends by the clock.
    fn ended(&self, sequence: usize) -> bool {
        let state = &self.sequences[sequence];
        let channel = sequence_channels(sequence).start;
        match (state.since, state.once_from, self.channels[channel].length) {
            (Some(since), Some(from), Some(length)) => u64::from(since) >= length.pass_end(from),
            _ => false,
        }
    }

    /// Sub sequence `sequence`'s channel plays (`0x4347B0`'s status bit 0):
    /// a track is loaded and started, not stopped since (`SsClose` stops
    /// every buffer), and one played once hasn't reached its end.
    pub(crate) fn sub_playing(&self, sequence: usize) -> bool {
        self.buffer_playing(sequence)
    }

    /// Sequence `sequence`'s buffer plays (`SsGetStatus`'s bit 0).
    fn buffer_playing(&self, sequence: usize) -> bool {
        let state = &self.sequences[sequence];
        state.loaded && state.since.is_some() && !self.ended(sequence)
    }

    /// The fade flag `SsInit2` tests (the sequence's `faded`).
    pub fn faded(&self, sequence: usize) -> bool {
        self.sequences
            .get(sequence)
            .is_some_and(|state| state.faded)
    }

    /// `SsStopAll` under `SsClose` (`movie_on`): every buffer stops, and each
    /// sequence whose buffer was playing is marked for `SsInit2`.
    pub fn ss_close(&mut self) {
        for sequence in 0..SEQUENCES {
            if self.buffer_playing(sequence) {
                self.sequences[sequence].closed = true;
            }
            self.sequences[sequence].since = None;
            self.sequences[sequence].once_from = None;
        }
    }

    /// A test's sequence `sequence`: its bank loaded, its buffer playing or
    /// stopped, and `SsStopAll`'s mark.
    #[cfg(test)]
    pub fn set_test_sequence(&mut self, sequence: usize, playing: bool, closed: bool) {
        let state = &mut self.sequences[sequence];
        state.loaded = true;
        state.since = playing.then_some(0);
        state.closed = closed;
    }

    /// `FUN_004eee40`, the end of `SsInit2`: each marked sequence without its
    /// fade flag starts again from its first sample, looping, and every fade
    /// flag goes down. A marked sequence whose flag was up stays stopped and
    /// marked. With the `music` off (`fg_system`'s `0x2000`) it does none of
    /// that. The buffers are new, at full volume. A main that starts takes
    /// `0x693B30`'s level, which has the scale in it already; a sub stays at
    /// full, for its `SsSetVol` takes a stale index. Returns the sequences it
    /// started.
    pub fn ss_init2(&mut self, music: bool) -> [bool; SEQUENCES] {
        let mut started = [false; SEQUENCES];
        // `SsInit2` makes every main's and sub's buffer again from its file,
        // past `SsLoadBanks` (`0x435865`): by the speakers' mode of now,
        // whatever the main, and in the centre until a script pans it again.
        for (index, channel) in self.channels.iter_mut().enumerate() {
            channel.mono = self.one_speaker;
            channel.cut = false;
            channel.pan = 0;
            channel.volume = self.scale.full(index);
        }
        // `SsInit2` calls it only when a main or sub bank is named.
        if !music || !self.sequences.iter().any(|state| state.loaded) {
            return started;
        }
        for (sequence, state) in self.sequences.iter_mut().enumerate() {
            if state.closed && !state.faded {
                state.closed = false;
                state.since = Some(0);
                state.once_from = None;
                started[sequence] = true;
            }
        }
        for state in &mut self.sequences {
            state.faded = false;
        }
        if started[0] {
            for (index, volume) in self.set_volumes.into_iter().enumerate() {
                self.set_channel_volume(index, self.scale.level(index, volume));
            }
        }
        started
    }

    fn stop(&mut self, sequence: usize) {
        self.sequences[sequence].since = None;
        self.sequences[sequence].once_from = None;
        for index in sequence_channels(sequence) {
            self.channels[index].stop = true;
            self.channels[index].play = None;
        }
    }

    fn load(&mut self, index: usize, track: Option<&str>, volume: u8) {
        self.channels[index] = Channel {
            track: track.and_then(crate::convert_re2::bgm_track),
            mono: false,
            cut: false,
            load: true,
            play: None,
            stop: true,
            volume: 0,
            pan: 0,
            length: None,
            measured: None,
        };
        self.set_channel_volume(index, volume.into());
    }

    /// `Snd_bgm_main`: the room's main replaces what's loaded. It succeeds
    /// when the id's `.BGM` bank loads ([`main_bank`]), whether or not its
    /// `bgm_lut` row names a track: main 9's names none, but it loads, so
    /// `Snd_bgm_set` gives its sequence the word's hold. Without a bank it
    /// returns before `SsLoadBanks`, so no track loads.
    fn load_main(&mut self, word: u8, system: u32) -> bool {
        let id = word & 0x3f;
        let bank = word != 0xff && main_bank(id);
        let tracks = if bank { main_tracks(id) } else { [None; 3] };
        let base = self.sequences[0].volume;
        for (index, &track) in tracks.iter().enumerate() {
            let audible = main_audible(id, index) || system & SYSTEM_ALL_AUDIBLE != 0;
            self.load(index, track, if audible { base } else { 0 });
            self.channels[index].mono = main_mono(id, index);
            self.channels[index].cut = main_cut(id, index);
        }
        let sequence = &mut self.sequences[0];
        sequence.state = 0;
        sequence.loaded = tracks.iter().any(Option::is_some);
        sequence.since = None;
        sequence.once_from = None;
        bank
    }

    /// `Snd_bgm_sub`: the room's sub replaces what's loaded. Its channels start
    /// at their sequences' volumes but in [`SILENT_SUB_ROOMS`]. Like [`Music::load_main`]
    /// it succeeds when the id's `.BGM` bank loads ([`sub_bank`]).
    fn load_sub(&mut self, word: u8, place: Place) -> bool {
        let bank = word != 0xff && sub_bank(word & 0x3f);
        let tracks = if bank {
            sub_tracks(word & 0x3f)
        } else {
            [None; SUB_CHANNELS]
        };
        let audible = sub_audible(place);
        for (channel, &track) in tracks.iter().enumerate() {
            let base = self.sequences[1 + channel].volume;
            self.load(3 + channel, track, if audible { base } else { 0 });
            let sequence = &mut self.sequences[1 + channel];
            sequence.state = 0;
            sequence.loaded = track.is_some();
            sequence.since = None;
            sequence.once_from = None;
        }
        bank
    }

    /// `SsSeqSetDecrescendo`: a step of 1 on each of `ticks`, none of the
    /// game's being so few that a step is more.
    fn fade(&mut self, sequence: usize, ticks: u8) {
        self.sequences[sequence].fade = ticks;
    }

    /// A step of a running fade.
    fn step_fade(&mut self, sequence: usize) {
        self.sequences[sequence].fade -= 1;
        for index in sequence_channels(sequence) {
            let volume = self.read_volume(index);
            self.set_channel_volume(index, volume.saturating_sub(1));
        }
        // The main's flag goes up with every step; a sub's when its
        // `SsSetVol` finds a buffer.
        let channel = sequence_channels(sequence).start;
        if sequence == 0 || self.channels[channel].track.is_some() {
            self.sequences[sequence].faded = true;
        }
    }

    /// `Snd_bgm_set`'s fade of music the room's word stops, with its first
    /// step: `Snd_se_call` counts it on the frame `Set_room` starts it on,
    /// after the task, where the door's frame here has counted before it.
    fn room_fade(&mut self, sequence: usize) {
        self.fade(sequence, FADE_TICKS);
        self.step_fade(sequence);
    }

    /// `Snd_bgm_ck`'s first test of a door's next room (`0x4ECC49`): `word`,
    /// the table's word for it, names another main than the one `Bgm` holds.
    /// Then `Snd_bgm_ck` starts the fade and returns without its sleep.
    pub fn main_changes(&self, word: RoomMusic) -> bool {
        (word.main ^ self.current.main) & 0x3f != 0
    }

    /// `Snd_bgm_ck`, as a door starts: `word` is the table's word for the room
    /// behind it. Music that won't play on there fades out through the door.
    pub fn leave_room(&mut self, word: RoomMusic, system: u32) {
        if system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        self.door_wait = DOOR_WAIT_TICKS;
        if self.main_changes(word) {
            self.fade_on(DOOR_FADE_TICKS, system);
        } else if (word.sub ^ self.current.sub) & 0x3f != 0 {
            // A sub fades only while its channel's buffer plays (`0x4347B0`'s
            // status bit 0 for BGM channel `sequence - 1`): a sub sequence
            // with no track has none, so its state stays (room 107's sub 5,
            // whose second channel names no track, into room 108), and so
            // does one whose track played once to its end.
            for sequence in 1..SEQUENCES {
                if self.sequences[sequence].state == STATE_PLAYING && self.sub_playing(sequence) {
                    self.fade(sequence, FADE_TICKS);
                    self.sequences[sequence].state = STATE_SCRIPT_FADE;
                }
            }
        }
    }

    /// [`Music::leave_room`] on a frame that has counted already: what the
    /// door starts takes its first step, as `Snd_se_call` gives it after
    /// `Set_door`, and what was running takes no second one.
    pub fn leave_room_counted(&mut self, word: RoomMusic, system: u32) {
        if system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        let played = self.sequences.map(|state| state.state == STATE_PLAYING);
        self.leave_room(word, system);
        let main_changes = self.main_changes(word);
        for (sequence, played) in played.into_iter().enumerate() {
            if !played {
                continue;
            }
            if main_changes {
                self.step_fade(sequence);
            } else if self.sequences[sequence].state == STATE_SCRIPT_FADE {
                self.step_fade(sequence);
                // The states wait while `Snd_bgm_fade_ON`'s fade counts.
                if self.door_fade == 0 {
                    self.sequences[sequence].state -= 1;
                }
            }
        }
        if main_changes {
            self.door_fade -= 1;
        }
        self.count_door_wait();
    }

    /// [`Music::leave_room`] for a door across a stage change, whose
    /// `Snd_bgm_ck` the original runs a frame after the door's: the next
    /// [`Music::tick`] runs it before its own count, so a sub's fade shows
    /// its state 0x32 on no tick.
    pub fn leave_room_next(&mut self, word: RoomMusic, system: u32) {
        if system & SYSTEM_NO_MUSIC == 0 {
            self.ck_next = Some((word, system));
        }
    }

    /// `Snd_bgm_set` and `Snd_bgm_play_ck`, as a room loads: `word` is the
    /// table's word for it.
    pub fn enter_room(&mut self, word: RoomMusic, place: Place) {
        self.set_place(place.stage, place.room);
        if self.waiting() {
            self.deferred.push(Deferred::Enter(word, place));
            return;
        }
        if place.system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        self.set_room(word, place);
        self.play_ck();
    }

    /// `Snd_bgm_fade_ON(time, 0x18)`, as the results start: [`Self::fade_on`]
    /// with every buffer at `Main_vol`, whatever it was at, which the fade
    /// takes down.
    pub fn fade_out(&mut self, time: u8, system: u32) {
        self.fade_on(time, system);
        if system & SYSTEM_NO_MUSIC == 0 {
            self.main_fade = true;
        }
    }

    fn set_main_vol(&mut self, volume: u8) {
        self.main_vol = volume;
        for index in 0..CHANNELS {
            self.set_channel_volume(index, volume.into());
        }
    }

    /// `Snd_bgm_fade_ON(time, kind)` (`0x4ED260`) of any other kind: the
    /// sequences that play fade, and `Snd_se_call` stops them all once
    /// `Fade_time` is down to 1 and frees their banks a tick later. Nothing
    /// under the demo's bit, or with no sound device (the caller's).
    pub fn fade_on(&mut self, time: u8, system: u32) {
        if system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        self.door_fade = time;
        self.main_fade = false;
        for sequence in 0..SEQUENCES {
            if self.sequences[sequence].state == STATE_PLAYING {
                self.fade(sequence, time);
            }
        }
    }

    /// `Fade_rtn` and `Fade_time`: 1 while `Snd_bgm_fade_ON`'s fade counts,
    /// 2 on the tick it has stopped the music and frees its banks next, 0
    /// otherwise.
    pub fn fade_rtn(&self) -> (u8, u8) {
        if self.door_fade > 0 {
            (1, self.door_fade)
        } else if self.door_free {
            (2, 1)
        } else {
            (0, 0)
        }
    }

    /// `Snd_bgm_main` with a table word of its own (`pBgm_table`'s
    /// `0xFF00 | id`) and `Seq_ctr[1]` 0, as the results play their music:
    /// what is loaded stops and goes, main `id` loads with no sub, and its
    /// sequence takes hold 0. The room's word (`Bgm`) stays. Main `0xFF`
    /// only stops and frees the main: `Snd_bgm_main` returns before the
    /// subs.
    pub fn play_main(&mut self, id: u8, system: u32) {
        if system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        if self.sequences[0].state != 0 {
            self.stop(0);
            self.sequences[0].state = 0;
        }
        if id == 0xFF {
            for channel in 0..3 {
                self.load(channel, None, 0);
            }
            self.sequences[0].loaded = false;
            return;
        }
        for sequence in 1..SEQUENCES {
            if self.sequences[sequence].loaded {
                if self.sequences[sequence].state != 0 {
                    self.stop(sequence);
                    self.sequences[sequence].state = 0;
                }
                self.load(2 + sequence, None, 0);
                self.sequences[sequence].loaded = false;
            }
        }
        // `Seq_ctr[0]`'s volumes, 100 each.
        self.sequences[0].volume = RESULT_VOLUME;
        self.load_main(id, system);
        self.sequences[0].hold = 0;
    }

    /// `Snd_bgm_sub` with a table word of its own (the word's second byte,
    /// `id`) and `Seq_ctr[1]` and `[2]` at 0 with holds of 0 and volumes of 100, as a
    /// scenario B's results play the credits: the subs stop and go, and sub
    /// `id` loads, audible by the room the game ended in
    /// (`sub_audible`).
    pub fn play_sub(&mut self, id: u8, place: Place) {
        if place.system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        for sequence in 1..SEQUENCES {
            if self.sequences[sequence].state != 0 {
                self.stop(sequence);
                self.sequences[sequence].state = 0;
            }
            self.sequences[sequence].volume = RESULT_VOLUME;
            // `Result_01` zeroes both holds (`0x693809`, `0x693811`), which
            // `Snd_bgm_sub` leaves: a last room with no sub bank doesn't
            // keep the credits from playing.
            self.sequences[sequence].hold = 0;
        }
        self.load_sub(id, place);
    }

    /// `Snd_bgm_ck`'s wait still holds what a room asks of the music.
    pub fn waiting(&self) -> bool {
        self.door_wait > 0 || self.ck_next.is_some()
    }

    /// `Snd_bgm_set` alone, which a held door's `Set_room` gets through a
    /// frame before the room's load: the banks load, and [`Music::play_ck`]
    /// starts them with the load. The caller's frame has counted already, so
    /// a fade the word starts takes its first step here (`room_fade`).
    pub fn set_room(&mut self, word: RoomMusic, place: Place) {
        self.set_place(place.stage, place.room);
        if place.system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        let main_changed = (word.main ^ self.current.main) & 0x3f != 0;
        if main_changed {
            let loaded = self.load_main(word.main, place.system);
            self.sequences[0].hold = if loaded { word.main >> 6 } else { HOLD_NOTHING };
        } else if word.main & 0xc0 == 0 {
            if self.sequences[0].state == STATE_STOPPED {
                if self.sequences[0].loaded {
                    let base = self.sequences[0].volume;
                    self.set_volume(0, base);
                }
                self.sequences[0].hold = 0;
            }
        } else if !matches!(self.sequences[0].state, 0 | 0xff) {
            self.room_fade(0);
            self.sequences[0].state = STATE_ROOM_FADE - 1;
        }
        if (word.sub ^ self.current.sub) & 0x3f == 0 && !main_changed {
            if word.sub & 0x40 != 0 && self.sequences[1].state != 0 {
                self.room_fade(1);
            }
            if word.sub & 0x80 != 0 && self.sequences[2].state != 0 {
                self.room_fade(2);
            }
        } else if self.load_sub(word.sub, place) {
            self.sequences[1].hold = (word.sub >> 6) & 1;
            self.sequences[2].hold = word.sub >> 7;
        } else {
            self.sequences[1].hold = HOLD_NOTHING;
            self.sequences[2].hold = HOLD_NOTHING;
        }
        self.current = word;
    }

    /// `Snd_sys_init2`'s music, as the game over ends (`Die_move_end`): every
    /// sequence stops, its state goes to 0 and its banks are freed. The holds
    /// and the room's word stay.
    pub fn sys_init2(&mut self) {
        for sequence in 0..SEQUENCES {
            if self.sequences[sequence].state != 0 {
                self.stop(sequence);
                self.sequences[sequence].state = 0;
            }
            self.sequences[sequence].loaded = false;
            self.sequences[sequence].fade = 0;
        }
        for channel in &mut self.channels {
            channel.track = None;
            channel.load = true;
            channel.play = None;
        }
    }

    /// `Snd_bgm_play_ck`: the sequences the room plays on its load start.
    pub fn play_ck(&mut self) {
        for sequence in 0..SEQUENCES {
            if self.sequences[sequence].hold == 0 {
                if self.sequences[sequence].loaded {
                    self.play(sequence, true);
                }
                self.sequences[sequence].state = STATE_PLAYING;
            }
        }
    }

    /// `Snd_bgm_ctr`, `sce_bgm_control`'s operands. The volume and pan count
    /// from 1, 0 leaving them be.
    pub fn control(&mut self, operands: [u8; 5], place: Place) {
        if place.system & SYSTEM_NO_MUSIC != 0 {
            return;
        }
        if self.waiting() {
            self.deferred.push(Deferred::Control(operands, place));
            return;
        }
        let [target, op, channel, volume, pan] = operands;
        let sequence = usize::from(target);
        if place.system & SYSTEM_NO_MUSIC != 0 || sequence >= SEQUENCES {
            return;
        }
        let mut pan = pan;
        if place.stage == 0 && place.room == 0x0b && place.cut == 0x0d {
            self.sequences[0].volume = 0x3f;
            pan = 0x40;
        }
        // `Seq_ctr[2]` is 0xFF only while its family has no bank at all, which
        // `hold` already says: a sub sequence with no track of its own still
        // takes the state (`Snd_bgm_sub` gives it the bank's bit, 0), so the
        // game over's stop marks it stopped. `SsPlay` on it plays nothing.
        let state = self.sequences[sequence];
        if state.hold == HOLD_NOTHING {
            return;
        }
        let looping = !plays_once(target, place);
        match op {
            1 => {
                if sequence == 0 {
                    self.set_channel_volume(0, state.volume.into());
                } else {
                    self.set_volume(sequence, state.volume);
                }
                if state.loaded {
                    self.play(sequence, looping);
                }
                self.sequences[sequence].state = STATE_PLAYING;
            }
            2 if state.state != 0 => {
                self.set_volume(sequence, state.volume);
                self.stop(sequence);
                self.sequences[sequence].state = STATE_STOPPED;
            }
            3 => {
                self.set_volume(sequence, state.volume);
                if state.loaded {
                    self.play(sequence, sequence == 0);
                }
                self.sequences[sequence].state = STATE_PLAYING;
            }
            4 => {
                self.set_volume(sequence, 0);
                self.stop(sequence);
                self.sequences[sequence].state = STATE_MUTED;
            }
            5 => {
                self.fade(sequence, FADE_TICKS);
                self.sequences[sequence].state = STATE_SCRIPT_FADE;
            }
            _ => {}
        }
        // Its numbers are of the main's channels or of the sub's: a sub's
        // sequence doesn't change which channel 1 or 2 means.
        let family = if sequence == 0 { 0..3 } else { 3..CHANNELS };
        let targets = match channel {
            0 => family,
            n => {
                let index = family.start + usize::from(n) - 1;
                index..(index + 1).min(family.end)
            }
        };
        if volume != 0 {
            for (offset, index) in targets.clone().enumerate() {
                let level = main_room8_volume(sequence, channel, offset, place);
                self.set_channel_volume(index, level.unwrap_or(volume - 1).into());
            }
        }
        if pan != 0 {
            for index in targets {
                self.channels[index].pan = if self.one_speaker { 0 } else { pan - 1 };
            }
        }
    }

    /// `System_trans`'s last part (`0x4C4CD0`), on each frame after the bars'
    /// step: in room 612's cut 0, outside scenario B, a scene's bars lower
    /// the first main's volume, and it stays so in the scene's other cuts
    /// until the bars are gone. Returns whether it changed.
    pub fn step_scene_bars(&mut self, bars: bool, place: Place, scenario_b: bool) -> bool {
        let room = (place.stage, place.room, place.cut) == (5, 0x12, 0) && !scenario_b;
        let volume = self.read_volume(0);
        let volume = if bars && !self.lowered && room {
            volume.saturating_sub(SCENE_BARS_VOLUME)
        } else if !bars && self.lowered {
            volume + SCENE_BARS_VOLUME
        } else {
            return false;
        };
        self.set_channel_volume(0, volume);
        self.lowered = bars;
        true
    }

    /// One of play's 30 frames a second.
    pub fn tick(&mut self) {
        self.tick_frame(1);
    }

    /// The buffers play for `steps` of play's ticks, by the clock.
    pub fn play_on(&mut self, steps: u8) {
        for sequence in &mut self.sequences {
            if let Some(since) = sequence.since.as_mut() {
                *since = since.saturating_add(u32::from(steps));
            }
        }
    }

    /// One frame of `Snd_se_call`'s fades, which count frames at any rate.
    /// The buffers play by the clock, `steps` of play's ticks in this frame
    /// ([`crate::scd2::host::Re2State::frame_steps`]).
    pub fn tick_frame(&mut self, steps: u8) {
        if let Some((word, system)) = self.ck_next.take() {
            self.leave_room(word, system);
        }
        for sequence in 0..SEQUENCES {
            if let Some(since) = self.sequences[sequence].since.as_mut() {
                *since = since.saturating_add(u32::from(steps));
            }
            if self.sequences[sequence].fade > 0 {
                self.step_fade(sequence);
            }
        }
        if std::mem::take(&mut self.door_free) {
            // The banks go and their names with them; the frame does nothing
            // else of the music's.
            for channel in &mut self.channels {
                channel.track = None;
                channel.load = true;
                channel.play = None;
            }
            self.count_door_wait();
            return;
        }
        for sequence in 0..SEQUENCES {
            if self.door_fade == 0 && self.sequences[sequence].state > 5 {
                self.sequences[sequence].state -= 1;
                if self.sequences[sequence].state == 5 {
                    // The main's flag goes down whatever plays; a sub's only
                    // with its buffer playing, as it is stopped.
                    if sequence == 0 || self.buffer_playing(sequence) {
                        self.sequences[sequence].faded = false;
                    }
                    self.sequences[sequence].state = 0;
                    self.stop(sequence);
                }
            }
        }
        if self.door_fade > 0 {
            self.door_fade -= 1;
            if self.main_fade {
                self.set_main_vol(fade_main_vol(self.main_vol));
            }
            if self.door_fade == 1 {
                self.door_fade = 0;
                for sequence in 0..SEQUENCES {
                    if self.sequences[sequence].state != 0 {
                        self.sequences[sequence].state = 0;
                        self.stop(sequence);
                    }
                }
                if self.main_fade {
                    self.set_main_vol(MAIN_VOL);
                }
                self.door_free = true;
            }
        }
        self.count_door_wait();
    }

    /// The door's hold on what the room asks of the music.
    fn count_door_wait(&mut self) {
        if self.door_wait > 0 {
            self.door_wait -= 1;
            if self.door_wait == 0 {
                for deferred in std::mem::take(&mut self.deferred) {
                    match deferred {
                        Deferred::Enter(word, place) => self.enter_room(word, place),
                        Deferred::Control(operands, place) => self.control(operands, place),
                    }
                }
            }
        }
    }
}

/// The main's volumes `Snd_bgm_ctr` fixes for two cuts of stage 1's room 8.
fn main_room8_volume(sequence: usize, channel: u8, offset: usize, place: Place) -> Option<u8> {
    const CUT_0: [u8; 3] = [0x48, 0x39, 0x1d];
    const CUT_D: [u8; 3] = [0, 0x45, 0x1d];
    if sequence != 0 || channel != 0 || place.stage != 0 || place.room != 8 {
        return None;
    }
    match place.cut {
        0 => CUT_0.get(offset).copied(),
        0x0d => CUT_D.get(offset).copied(),
        _ => None,
    }
}

/// `Snd_bgm_ctr`'s rooms whose start of `target` doesn't loop.
fn plays_once(target: u8, place: Place) -> bool {
    let room = place.room;
    let by_room = match place.stage {
        0 => matches!(room, 0x13..=0x15) && target == 1,
        1 => room == 0x19 || (matches!(room, 0x1b | 6) && target == 2),
        2 => match room {
            0 => target == 2 || (target == 0 && place.system & SYSTEM_MAIN_ONCE == 0),
            1 => true,
            4 | 8 | 10 | 0x0b => target == 1,
            _ => false,
        },
        3 => match room {
            0 => target == 2 && place.player < 10 && place.player & 1 != 0,
            7 => target == 2,
            _ => false,
        },
        5 => match room {
            0x0c => matches!(target, 1 | 2),
            0x14 => target == 2,
            _ => false,
        },
        _ => false,
    };
    by_room || (place.system & SYSTEM_SUB_ONCE != 0 && target == 1)
}

/// The room music table (`bgm_tbl`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BgmTable {
    rooms: [u16; ROOMS],
}

impl Default for BgmTable {
    fn default() -> Self {
        Self { rooms: [0; ROOMS] }
    }
}

/// The table index of `stage` (0-based) and `room`, if the table has one.
pub fn index(stage: u8, room: u8) -> Option<usize> {
    let start = usize::from(*STAGE_START.get(usize::from(stage))?);
    let end = STAGE_START
        .get(usize::from(stage) + 1)
        .map_or(ROOMS, |&next| usize::from(next));
    let index = start + usize::from(room);
    (index < end).then_some(index)
}

impl BgmTable {
    /// A new game's table: `row` of `INIT_TBL.DAT`, which is `BYTE_00989e7e`
    /// (the character times two, plus one for Scenario B).
    pub fn from_init_table(data: &[u8], row: usize) -> Option<Self> {
        let start = row * INIT_RECORD_LEN + INIT_RECORD_TABLE;
        let words = data.get(start..start + ROOMS * 2)?;
        let mut table = Self::default();
        for (room, raw) in table.rooms.iter_mut().zip(words.as_chunks::<2>().0) {
            *room = u16::from_le_bytes(*raw);
        }
        Some(table)
    }

    /// The table's raw words, for a save.
    pub fn words(&self) -> &[u16; ROOMS] {
        &self.rooms
    }

    pub fn words_mut(&mut self) -> &mut [u16; ROOMS] {
        &mut self.rooms
    }

    /// The music of `stage` (0-based) and `room`.
    pub fn get(&self, stage: u8, room: u8) -> Option<RoomMusic> {
        Some(RoomMusic::from_word(self.rooms[index(stage, room)?]))
    }

    /// Apply one `sce_bgmtbl_set`: `stage` is 1-based as the opcode
    /// carries it, and the word is the opcode's two `u16` operands or'd
    /// together (`Sce_bgmtbl_set`). A room outside the table is ignored.
    pub fn set(&mut self, room: u8, stage: u8, low: u16, high: u16) {
        if let Some(index) = stage.checked_sub(1).and_then(|stage| index(stage, room)) {
            self.rooms[index] = low | high;
        }
    }
}

/// The pack stem of track name `name` (`bgm/<track:03x>`).
pub fn track_stem(name: &str) -> Option<String> {
    crate::convert_re2::bgm_track(name).map(|track| format!("bgm/{track:03x}"))
}

/// The track names main id `id` plays on channels 0-2.
pub fn main_tracks(id: u8) -> [Option<&'static str>; 3] {
    let row = MAIN_TRACKS.get(usize::from(id)).copied().unwrap_or([-1; 3]);
    row.map(|name| {
        MAIN_NAMES
            .get(usize::try_from(name).ok()?)
            .copied()
            .flatten()
    })
}

/// Whether `SsLoadBanks` (`0x4344A0`) loads main id `id`'s `channel` in one
/// channel, though its file is stereo: it sets `SpeakerConfig` to MONO while
/// it loads the names `SsIsDualBgm` (`0x436370`) lists, so `SsCreateBuffer`
/// converts them. The converter adds the two channels: the recordings hold
/// `main06` at `SsSetVol`'s own gain on left plus right. After a film they
/// are stereo ([`Music::ss_init2`]). `SsIsDualBgm` lists nine sub names too
/// (`sub04`, `05`, `0b`, `10`, `14`, `1b`, `22`, `33` and `34`), but the
/// loader's sub half only keeps `SpeakerConfig` and puts it back
/// (`0x4346E8`), so every sub stays stereo.
pub fn main_mono(id: u8, channel: usize) -> bool {
    const MONO: [i8; 11] = [
        0x03, 0x06, 0x0a, 0x0d, 0x10, 0x12, 0x13, 0x15, 0x17, 0x1a, 0x1e,
    ];
    MAIN_TRACKS
        .get(usize::from(id))
        .and_then(|row| row.get(channel))
        .is_some_and(|name| MONO.contains(name))
}

/// Whether `SsLoadBanks` loads main id `id`'s `channel` at 11025 Hz and 8 bits
/// too: `SsLoadHack` (`0x436420`) names three of [`main_mono`]'s. It names
/// subs as well (`sub14`, `33` and `34`), but the loader's sub half only keeps
/// the rate and depth and puts them back. Room 617's recording has `main12`
/// so: next to its low end it holds half of the file at 5.2 kHz, a tenth at 8
/// and none at 10.
pub fn main_cut(id: u8, channel: usize) -> bool {
    const CUT: [i8; 3] = [0x0a, 0x10, 0x12];
    MAIN_TRACKS
        .get(usize::from(id))
        .and_then(|row| row.get(channel))
        .is_some_and(|name| CUT.contains(name))
}

/// The track names sub id `id` plays on its two channels.
pub fn sub_tracks(id: u8) -> [Option<&'static str>; SUB_CHANNELS] {
    let row = SUB_TRACKS.get(usize::from(id)).copied().unwrap_or([-1; 3]);
    [row[0], row[1]].map(|name| {
        SUB_NAMES
            .get(usize::try_from(name).ok()?)
            .copied()
            .flatten()
    })
}

/// The main ids with a `Common/Sound/BGM/MAINxx.BGM` bank in the retail
/// data, a bit each: all but 0x26, 0x32, 0x3B, 0x3C and 0x3F. None of them is
/// over `Snd_bgm_main`'s size limit (0x38800), so these are the ids it loads.
const MAIN_BANKS: u64 = !(1 << 0x26 | 1 << 0x32 | 1 << 0x3b | 1 << 0x3c | 1 << 0x3f);
/// The sub ids with a `SUB_xx.BGM` bank: 0x00 to 0x37, and 0x3E.
const SUB_BANKS: u64 = ((1 << 0x38) - 1) | (1 << 0x3e);

/// Whether `Snd_bgm_main` loads main id `id`: `BufferizeFile` finds its bank.
pub fn main_bank(id: u8) -> bool {
    id < 64 && MAIN_BANKS >> id & 1 != 0
}

/// Whether `Snd_bgm_sub` loads sub id `id`.
pub fn sub_bank(id: u8) -> bool {
    id < 64 && SUB_BANKS >> id & 1 != 0
}

/// Whether a sub loaded in `place`'s room starts at its sequences' volumes
/// ([`SILENT_SUB_ROOMS`]).
fn sub_audible(place: Place) -> bool {
    !SILENT_SUB_ROOMS.contains(&(place.stage + 1, place.room))
}

/// Whether main id `id`'s `channel` starts audible ([`MAIN_AUDIBLE`]).
pub fn main_audible(id: u8, channel: usize) -> bool {
    MAIN_AUDIBLE
        .get(usize::from(id))
        .is_some_and(|row| row.get(channel).copied().unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn street() -> Place {
        Place {
            stage: 0,
            room: 0x10,
            ..Place::default()
        }
    }

    fn word(main: u8, sub: u8) -> RoomMusic {
        RoomMusic { main, sub }
    }

    #[test]
    fn a_room_starts_its_main_silent_and_a_script_raises_it() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        for channel in &music.channels[..3] {
            assert_eq!(channel.play, Some(true));
        }
        assert!(
            music.channels[..3]
                .iter()
                .any(|channel| channel.track.is_some())
        );
        assert!(!main_audible(0, 0));
        assert_eq!(music.channels[0].volume, 0);
        music.control([0, 0, 1, 120, 51], street());
        assert_eq!(music.channels[0].volume, 119);
        assert_eq!(music.channels[0].pan, 50);
        assert_eq!(music.channels[1].volume, 0);
    }

    /// The results' music (`result_4th`): `Snd_bgm_fade_ON(0xB4)` counts
    /// 180 ticks, stops every sequence on the tick `Fade_time` reaches 1
    /// (`Fade_rtn` 2) and frees the banks on the next (0); then their main
    /// loads alone, takes hold 0 and plays, and the room's word stays.
    #[test]
    fn the_results_fade_the_music_out_then_play_their_main() {
        let mut music = Music::default();
        music.enter_room(word(0, 1), street());
        music.channels[1].volume = 0;
        music.fade_out(0xB4, 0);
        let (mut rtn, mut volumes) = (Vec::new(), Vec::new());
        for _ in 0..180 {
            music.tick();
            rtn.push(music.fade_rtn());
            let [first, rest @ ..] = music.channels.map(|channel| channel.volume);
            assert_eq!(rest, [first; 4], "`Main_vol`, the silent one's too");
            volumes.push(first);
        }
        assert_eq!(volumes[..3], [124, 121, 118]);
        assert_eq!(volumes.iter().position(|&volume| volume == 0), Some(83));
        assert_eq!(main_vol_after(83), 1);
        assert_eq!(main_vol_after(84), 0);
        assert_eq!(rtn[0], (1, 179));
        assert_eq!(rtn[178], (2, 1));
        assert!(music.sequences.iter().all(|sequence| sequence.state == 0));
        assert_eq!(rtn[179], (0, 0));
        assert!(music.channels.iter().all(|channel| channel.track.is_none()));
        music.play_main(0x30, 0);
        music.control([0, 1, 0, 0, 0], street());
        assert_eq!(music.sequences[0].state, STATE_PLAYING);
        assert_eq!(music.sequences[0].hold, 0);
        assert_eq!(
            music.channels[0].track,
            crate::convert_re2::bgm_track("main30")
        );
        assert!(
            music.channels[3..]
                .iter()
                .all(|channel| channel.track.is_none())
        );
        assert_eq!(music.current, word(0, 1));
    }

    /// A scenario B's credits (sub 0x33) after a last room with no sub
    /// bank: `Result_01` zeroes the holds the room left at `0xFF`.
    #[test]
    fn the_credits_sub_takes_holds_of_0_after_a_room_with_no_sub() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        assert_eq!(music.sequences[1].hold, HOLD_NOTHING);
        music.play_sub(0x33, street());
        assert_eq!(music.sequences[1].hold, 0);
        assert_eq!(music.sequences[2].hold, 0);
    }

    /// Room 612's scene (Claire A): lowered from cut 0 on, once, through its
    /// other cuts, and put back when the bars are gone.
    #[test]
    fn room_612s_scene_lowers_the_main_under_its_bars() {
        let at = |room, cut| Place {
            stage: 5,
            room,
            cut,
            ..Place::default()
        };
        let mut music = Music::default();
        music.channels[0].volume = 110;
        music.channels[3].volume = 110;
        let mut step = |bars, place, b| {
            let changed = music.step_scene_bars(bars, place, b);
            assert_eq!(music.channels[3].volume, 110, "the main's alone");
            (changed, music.channels[0].volume)
        };
        assert_eq!(step(false, at(0x12, 0), false), (false, 110));
        for (place, b) in [
            (at(0x12, 1), false),
            (at(0x11, 0), false),
            (at(0x12, 0), true),
        ] {
            assert_eq!(step(true, place, b), (false, 110));
        }
        assert_eq!(step(true, at(0x12, 0), false), (true, 85));
        assert_eq!(step(true, at(0x12, 0), false), (false, 85));
        assert_eq!(step(true, at(0x12, 6), false), (false, 85));
        assert_eq!(step(false, at(0x12, 6), false), (true, 110));
        music.channels[0].volume = 20;
        assert!(music.step_scene_bars(true, at(0x12, 0), false));
        assert_eq!(music.channels[0].volume, 0);
        assert!(music.step_scene_bars(false, at(0x12, 0), false));
        assert_eq!(music.channels[0].volume, 25);
    }

    /// A fade's step reads the buffer's volume back, so at half the music
    /// volume each takes two of the volume's own, and room 115's 15 comes
    /// off with every one.
    #[test]
    fn a_fade_steps_from_the_volume_it_reads_back() {
        let silent = |percent, sequence: usize, room, leave: bool| {
            let mut music = Music::default();
            music.scale.percent = percent;
            music.set_place(0, room);
            let index = sequence_channels(sequence).start;
            music.set_channel_volume(index, 110);
            if leave {
                music.set_place(0, 0x14);
            }
            music.sequences[sequence].fade = 200;
            (1..200).find(|_| {
                music.tick();
                music.scale.level(index, music.channels[index].volume) == 0
            })
        };
        assert_eq!(silent([100; 2], 0, 0, false), Some(110));
        assert_eq!(silent([50, 100], 0, 0, false), Some(55));
        assert_eq!(silent([70, 100], 0, 0, false), Some(44));
        assert_eq!(silent([50, 100], 1, 0, false), Some(110), "the ambience's");
        assert_eq!(silent([100, 50], 1, 0, false), Some(55));
        assert_eq!(silent([100, 0], 1, 0, false), Some(1));
        assert_eq!(silent([100; 2], 0, 0x15, false), Some(6));
        // A door sets the room as it places the player, before the fade.
        assert_eq!(silent([100; 2], 0, 0x15, true), Some(95));
    }

    /// `SsInit2` makes the buffers again, at full volume whatever `Bgm_vol`,
    /// and only a main it starts takes a level: its last, in which the
    /// percent and room 115's 15 are already, less them once more.
    #[test]
    fn a_film_s_end_leaves_new_buffers_at_full_volume() {
        for percent in [1, 30, 50, 70, 100] {
            let mut music = Music::default();
            music.scale.percent = [percent; 2];
            music.set_place(0, 0x15);
            music.sequences[1].loaded = true;
            music.sequences[1].closed = true;
            music.channels[3].volume = 20;
            assert_eq!(music.ss_init2(true), [false, true, false]);
            for (index, channel) in music.channels.iter().enumerate() {
                assert_eq!(music.scale.level(index, channel.volume), 0x7f, "{percent}");
            }
        }
        let mut music = Music::default();
        music.scale.percent = [50, 100];
        music.set_place(0, 0x15);
        music.set_channel_volume(0, 115);
        music.sequences[0].loaded = true;
        music.sequences[0].closed = true;
        assert!(music.ss_init2(true)[0]);
        assert_eq!(music.channels[0].volume, 35);
        assert_eq!(music.channels[3].volume, 127);
        // One it doesn't start is at full volume, whatever the player then
        // makes of theirs, and the next film's end finds its level again.
        music.scale.percent = [1; 2];
        assert!(!music.ss_init2(true)[0]);
        assert_eq!(music.channels[0].volume, 12700);
        music.scale.percent = [100; 2];
        assert_eq!(music.read_volume(0), 127);
        music.sequences[0].closed = true;
        assert!(music.ss_init2(true)[0]);
        assert_eq!(music.channels[0].volume, 20);
    }

    #[test]
    fn the_same_main_keeps_playing_through_a_door() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.control([0, 0, 1, 120, 51], street());
        for channel in &mut music.channels {
            channel.load = false;
        }
        music.enter_room(word(0, 0xff), street());
        assert!(!music.channels[0].load);
        assert_eq!(music.channels[0].volume, 119);
    }

    /// `Snd_bgm_play_ck` still plays what the first room started, so the fade
    /// lowers the main by its 90 steps and doesn't stop it.
    #[test]
    fn a_room_flagged_to_end_the_main_fades_it() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.control([0, 0, 0, 101, 0], street());
        music.channels[0].stop = false;
        music.enter_room(word(0x40, 0xff), street());
        for _ in 0..200 {
            music.tick();
        }
        assert_eq!(music.channels[0].volume, 10);
        assert!(!music.channels[0].stop);
    }

    #[test]
    fn a_main_first_loaded_by_a_flagged_room_waits_for_a_script() {
        let mut music = Music::default();
        music.enter_room(word(0x40, 0xff), street());
        assert_eq!(music.channels[0].play, None);
        music.control([0, 1, 0, 0, 0], street());
        assert_eq!(music.channels[0].play, Some(true));
    }

    #[test]
    fn a_new_main_fades_through_the_door_and_stops() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.control([0, 0, 0, 101, 0], street());
        music.channels[0].stop = false;
        music.leave_room(word(1, 0xff), 0);
        for _ in 0..88 {
            music.tick();
        }
        assert_eq!(music.channels[0].volume, 12);
        assert!(!music.channels[0].stop);
        music.tick();
        assert!(music.channels[0].stop);
    }

    /// A room's word with 0x40 stops the main it shares with the last room,
    /// which a script started (20D's, into 20C): `Seq_ctr[0]` goes from 15
    /// to 5 and to 0, one a frame, the first of them the frame of
    /// `Snd_bgm_set` itself.
    #[test]
    fn a_rooms_word_that_stops_the_main_counts_from_its_own_frame() {
        let mut music = Music::default();
        music.enter_room(word(0x40, 0xff), street());
        music.control([0, 1, 0, 0, 0], street());
        music.control([0, 0, 0, 101, 0], street());
        assert_eq!(music.sequences[0].state, STATE_PLAYING);
        music.set_room(word(0x40, 0xff), street());
        music.play_ck();
        assert_eq!(music.channels[0].volume, 99);
        for left in (6..=0xe).rev() {
            assert_eq!(music.sequences[0].state, left);
            music.tick();
        }
        assert_eq!(music.sequences[0].state, 0);
        assert!(music.channels[0].stop);
        assert_eq!(music.channels[0].volume, 90);
    }

    /// The same of a sub (0x40 for the first, 0x80 for the second), which
    /// only fades.
    #[test]
    fn a_rooms_word_that_fades_a_sub_counts_from_its_own_frame() {
        for (sequence, flag) in [(1, 0x40), (2, 0x80)] {
            let mut music = Music::default();
            music.enter_room(word(0xff, 5), street());
            assert_eq!(music.sequences[sequence].state, STATE_PLAYING);
            music.set_room(word(0xff, 5 | flag), street());
            assert_eq!(music.sequences[sequence].fade, FADE_TICKS - 1);
            assert_eq!(music.sequences[3 - sequence].fade, 0);
            assert_eq!(music.sequences[sequence].state, STATE_PLAYING);
        }
    }

    /// A door on a frame that has counted gives what it starts its first
    /// step, as the frame's count after `Set_door` does, and nothing to a
    /// fade that was running.
    #[test]
    fn a_door_on_a_counted_frame_steps_only_what_it_starts() {
        for next in [word(1, 0xff), word(0, 0xff)] {
            let mut door = Music::default();
            door.enter_room(word(0, 0xff), street());
            door.control([0, 0, 0, 101, 0], street());
            let mut counted = door.clone();
            door.leave_room(next, 0);
            door.tick();
            counted.leave_room_counted(next, 0);
            assert_eq!(counted.trace_field(), door.trace_field());
            assert_eq!(counted.door_fade, door.door_fade);
            for (counted, door) in counted.channels.iter().zip(&door.channels) {
                assert_eq!(counted.volume, door.volume);
            }
            assert_eq!(counted.door_wait, door.door_wait);
        }
        // Another sub: the one that plays fades, and its state waits under a
        // `Snd_bgm_fade_ON` that is counting.
        for (door_fade, state) in [(0, STATE_SCRIPT_FADE - 1), (5, STATE_SCRIPT_FADE)] {
            let mut music = Music::default();
            music.enter_room(RoomMusic::from_word(0x0500), Place::default());
            music.door_fade = door_fade;
            music.leave_room_counted(RoomMusic::from_word(0xC200), 0);
            assert_eq!(music.sequences[1].state, state);
            assert_eq!(music.sequences[1].fade, FADE_TICKS - 1);
        }
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.sequences[0].state = STATE_ROOM_FADE;
        music.fade(0, FADE_TICKS);
        music.tick();
        let fade = music.sequences[0].fade;
        music.leave_room_counted(word(0, 0xff), 0);
        assert_eq!(music.sequences[0].state, STATE_ROOM_FADE - 1);
        assert_eq!(music.sequences[0].fade, fade);
        assert_eq!(music.door_wait, DOOR_WAIT_TICKS - 1);
    }

    /// `Snd_se_call`'s state 2: the frame after the fade's stop frees the
    /// banks and their names, and does nothing else.
    #[test]
    fn a_doors_stop_frees_the_banks_on_the_next_tick() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.leave_room(word(1, 0xff), 0);
        for _ in 0..89 {
            music.tick();
        }
        assert!(music.channels[0].stop);
        assert!(music.channels[0].track.is_some());
        music.channels[0].load = false;
        music.tick();
        assert!(music.channels.iter().all(|channel| channel.track.is_none()));
        assert!(music.channels[0].load);
    }

    /// The mains the recordings' own audio has in mono (3, 6 and 0xD, whose
    /// files are stereo) and in stereo (0, 5, 8), and a sub on a main's track.
    #[test]
    fn the_mains_ss_is_dual_bgm_lists_load_in_mono() {
        for id in [3, 6, 0xA, 0xD, 0x10, 0x12, 0x13, 0x15, 0x17, 0x1A, 0x1E] {
            assert!(main_mono(id, 0), "main {id:#x}");
        }
        for id in [0, 1, 2, 5, 7, 8, 0xC, 0xE, 0x19, 0x22] {
            assert!((0..3).all(|channel| !main_mono(id, channel)), "{id:#x}");
        }
        assert!(!main_mono(0xff, 0) && !main_mono(3, 7));
        let mut music = Music::default();
        // Sub 0x26 plays `main0a`, which is mono as a main's.
        music.set_room(word(6, 0x26), street());
        assert_eq!(
            music.channels[0].track,
            crate::convert_re2::bgm_track("main06")
        );
        assert_eq!(
            music.channels[3].track,
            crate::convert_re2::bgm_track("main0a")
        );
        assert_eq!(
            music.channels.map(|channel| channel.mono),
            [true, false, false, false, false]
        );
        // A film's end reloads it in stereo, until the next load of it, and
        // under MONO all of them in one channel.
        music.one_speaker = true;
        music.ss_init2(true);
        assert!(music.channels.iter().all(|channel| channel.mono));
        music.one_speaker = false;
        music.ss_init2(true);
        assert!(!music.channels[0].mono);
        music.set_room(word(5, 0x26), street());
        assert!(!music.channels[0].mono);
        music.set_room(word(6, 0x26), street());
        assert!(music.channels[0].mono);
    }

    /// `SsLoadHack`'s mains lose half their rate and 8 bits, until a film's end
    /// makes their buffers again past the loader; a sub on one's track doesn't.
    #[test]
    fn the_mains_ss_load_hack_names_are_cut() {
        for id in 0..0x40 {
            let cut = [0xA, 0x10, 0x12].contains(&id);
            assert_eq!(main_cut(id, 0), cut, "main {id:#x}");
            assert!(!cut || main_mono(id, 0), "main {id:#x}");
        }
        let mut music = Music::default();
        music.set_room(word(0x12, 0x26), street());
        assert_eq!(
            music.channels.map(|channel| channel.cut),
            [true, false, false, false, false]
        );
        music.one_speaker = true;
        music.ss_init2(true);
        assert!(!music.channels[0].cut && music.channels[0].mono);
    }

    /// A held door's `Set_room` gets through `Snd_bgm_set` a frame before the
    /// room's load, whose `Snd_bgm_play_ck` starts the sequences.
    #[test]
    fn snd_bgm_set_loads_and_the_play_check_starts() {
        let mut music = Music::default();
        music.set_room(word(0, 0xff), street());
        assert_eq!(
            music.channels[0].track,
            crate::convert_re2::bgm_track("main00_1")
        );
        assert_eq!(music.channels[0].play, None);
        assert!(
            music.trace_field().starts_with("ff00,0000,"),
            "{}",
            music.trace_field()
        );
        music.play_ck();
        assert_eq!(music.channels[0].play, Some(true));
        assert!(
            music.trace_field().starts_with("ff00,0100,"),
            "{}",
            music.trace_field()
        );
    }

    #[test]
    fn the_next_rooms_music_waits_for_the_door() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.leave_room(word(1, 0xff), 0);
        music.enter_room(word(1, 0xff), street());
        music.control([0, 0, 0, 51, 0], street());
        let main = crate::convert_re2::bgm_track("main00_1");
        assert_eq!(music.channels[0].track, main);
        for _ in 0..DOOR_WAIT_TICKS {
            music.tick();
        }
        assert_eq!(
            music.channels[0].track,
            crate::convert_re2::bgm_track("main01")
        );
        assert_eq!(music.channels[0].volume, 50);
    }

    #[test]
    fn the_same_main_plays_on_through_a_door() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.control([0, 0, 0, 101, 0], street());
        music.channels[0].stop = false;
        music.leave_room(word(0, 0xff), 0);
        for _ in 0..200 {
            music.tick();
        }
        assert_eq!(music.channels[0].volume, 100);
        assert!(!music.channels[0].stop);
    }

    #[test]
    fn a_new_games_table_is_its_row_of_the_init_table() {
        let mut data = vec![0; INIT_RECORD_LEN * 2];
        data[INIT_RECORD_LEN + INIT_RECORD_TABLE] = 0x0b;
        data[INIT_RECORD_LEN + INIT_RECORD_TABLE + 1] = 0x01;
        let table = BgmTable::from_init_table(&data, 1).unwrap();
        assert_eq!(table.get(0, 0), Some(RoomMusic::from_word(0x010b)));
        assert_eq!(
            BgmTable::from_init_table(&data, 0).unwrap().get(0, 0),
            Some(RoomMusic::from_word(0))
        );
        assert!(BgmTable::from_init_table(&data, 2).is_none());
    }

    #[test]
    fn a_script_fade_stops_the_main_after_its_count() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.control([0, 0, 0, 101, 0], street());
        music.channels[0].stop = false;
        music.control([0, 5, 0, 0, 0], street());
        for _ in 0..44 {
            music.tick();
        }
        assert_eq!(music.channels[0].volume, 56);
        assert!(!music.channels[0].stop);
        music.tick();
        assert!(music.channels[0].stop);
    }

    #[test]
    fn a_stopped_main_plays_again_on_entering_a_room() {
        let mut music = Music::default();
        music.enter_room(word(0, 0xff), street());
        music.channels[0].play = None;
        music.control([0, 2, 0, 0, 0], street());
        assert!(music.channels[0].stop);
        music.enter_room(word(0, 0xff), street());
        assert_eq!(music.channels[0].play, Some(true));
    }

    /// A track of 31.25 ticks played on without its loop at tick 63 is in
    /// its third pass, whose end is tick 93.75's.
    #[test]
    fn a_pass_ends_by_the_track_s_own_length() {
        let length = TrackLength::new(3125, 3000).unwrap();
        assert_eq!(length.pass_end(0), 32);
        assert_eq!(length.pass_end(62), 63);
        assert_eq!(length.pass_end(63), 94);
        // The tick a pass begins on is the new one's.
        let five = TrackLength::ticks(5).unwrap();
        assert_eq!((five.pass_end(4), five.pass_end(5)), (5, 10));
        assert_eq!(TrackLength::new(0, 22050), None);
    }

    /// A film's end makes the buffers again: centred, and what it starts
    /// again loops. With the music off nothing starts, but they are new.
    #[test]
    fn a_film_s_end_centres_the_music_and_loops_it() {
        for music_on in [true, false] {
            let mut music = Music::default();
            music.enter_room(word(0xff, 5), street());
            music.control([1, 3, 0, 0, 30], street());
            assert_eq!(music.channels[3].pan, 29);
            music.channels[3].length = TrackLength::ticks(5);
            music.ss_close();
            assert_eq!(music.ss_init2(music_on)[1], music_on);
            assert_eq!(music.channels[3].pan, 0);
            assert_eq!(music.sequences[1].closed, !music_on);
            assert_eq!(music.sequences[1].once_from, None);
        }
    }

    #[test]
    fn a_sub_loads_on_its_own_channels_and_holds_by_its_flags() {
        let mut music = Music::default();
        let id = (0..0x38)
            .find(|&id| sub_tracks(id).iter().all(Option::is_some))
            .unwrap();
        // Room 10A's sub starts silent.
        let room_10a = Place {
            room: 0x0a,
            ..street()
        };
        music.enter_room(word(0xff, id | 0x80), room_10a);
        assert_eq!(music.channels[3].play, Some(true));
        assert_eq!(music.channels[4].play, None);
        assert_eq!(music.channels[3].volume, 0);
        music.control([1, 0, 1, 81, 0], room_10a);
        assert_eq!(music.channels[3].volume, 80);
    }

    /// Room 107's rain (sub 5) sounds from the door with no script's word, as
    /// Classic REbirth has it; a room of its list starts silent.
    #[test]
    fn a_sub_starts_audible_but_in_the_rooms_of_the_list() {
        for (stage, room, volume) in [
            (0, 0x07, 110),
            (0, 0x03, 110),
            (3, 0x08, 110),
            (4, 0x01, 110),
        ]
        .into_iter()
        .chain(SILENT_SUB_ROOMS.map(|(stage, room)| (stage - 1, room, 0)))
        {
            let place = Place {
                stage,
                room,
                ..street()
            };
            let mut music = Music::default();
            music.sequences[1].volume = 110;
            assert!(music.load_sub(5, place));
            assert_eq!(
                music.channels[3].volume, volume,
                "stage {stage} room {room:02X}"
            );
        }
    }

    /// `Snd_bgm_ck` on a new sub fades the sub sequences whose channel
    /// plays: one with no track keeps its state.
    #[test]
    fn a_door_to_a_new_sub_fades_only_the_sub_channels_that_play() {
        // Room 107's word is 0x0500 (main 0, sub 5) and 108's 0xC200
        // (main 0, sub 2 held); sub 5 has a track on its first channel only.
        let tracks = sub_tracks(5);
        assert!(tracks[0].is_some() && tracks[1].is_none());
        let room_107 = Place {
            stage: 0,
            room: 7,
            ..Place::default()
        };
        let mut music = Music::default();
        music.enter_room(RoomMusic::from_word(0x0500), room_107);
        assert_eq!(music.sequences[1].state, STATE_PLAYING);
        assert_eq!(music.sequences[2].state, STATE_PLAYING);
        music.leave_room(RoomMusic::from_word(0xC200), 0);
        assert_eq!(music.sequences[1].state, STATE_SCRIPT_FADE);
        assert!(music.fading(1));
        assert_eq!(music.sequences[2].state, STATE_PLAYING);
        assert!(!music.fading(2));
    }

    /// A door's fade (`Snd_bgm_fade_ON`) steps each playing sequence's
    /// volume, which raises its fade flag, and nothing on that path puts it
    /// down: after a film `SsInit2` leaves the sub stopped, so the next door
    /// to a new sub finds no buffer playing and leaves its state (409's
    /// word 0x9814 into 410's 0xE214 after Annette's scene).
    #[test]
    fn a_door_s_fade_keeps_a_sub_stopped_through_a_film() {
        let tracks = sub_tracks(5);
        assert!(tracks[0].is_some());
        let mut music = Music::default();
        music.enter_room(RoomMusic::from_word(0x0500), Place::default());
        music.leave_room(RoomMusic::from_word(0x0501), 0);
        while music.waiting() {
            music.tick();
        }
        assert!(music.faded(0) && music.faded(1));
        music.enter_room(RoomMusic::from_word(0x0501), Place::default());
        assert!(music.buffer_playing(1));
        music.ss_close();
        let started = music.ss_init2(true);
        assert!(!started[0] && !started[1]);
        assert!(!music.faded(0) && !music.faded(1));
        music.leave_room(RoomMusic::from_word(0x0201), 0);
        assert_eq!(music.sequences[1].state, STATE_PLAYING);
        assert!(!music.sub_playing(1));
        // With no fade since, the next film starts the sub again and a door
        // fades it.
        music.ss_close();
        assert!(music.ss_init2(true)[1]);
        music.leave_room(RoomMusic::from_word(0x0301), 0);
        assert_eq!(music.sequences[1].state, STATE_SCRIPT_FADE);
    }

    /// A sub's script fade running out on its playing buffer puts its fade
    /// flag down as it stops it, but the fade's volume steps outlast the
    /// state's count (`ss_timer` 0x5A against 0x32), and the next one raises
    /// it again: only `SsInit2` puts it down for good, and does nothing
    /// without a bank.
    #[test]
    fn a_sub_s_fade_running_out_puts_its_flag_down_for_a_tick() {
        let tracks = sub_tracks(5);
        assert!(tracks[0].is_some());
        let room_107 = Place {
            stage: 0,
            room: 7,
            ..Place::default()
        };
        let mut music = Music::default();
        music.enter_room(RoomMusic::from_word(0x0500), room_107);
        music.leave_room(RoomMusic::from_word(0xC200), 0);
        music.tick();
        assert!(music.faded(1));
        while music.sequences[1].state != 0 {
            music.tick();
        }
        assert!(!music.faded(1));
        assert!(music.sequences[1].fade > 0);
        music.tick();
        assert!(music.faded(1), "the fade's next step");
        music.ss_init2(true);
        assert!(!music.faded(1));
        let mut empty = Music::default();
        empty.sequences[1].faded = true;
        empty.ss_init2(true);
        assert!(
            empty.faded(1),
            "no bank: SsInit2 doesn't reach FUN_004eee40"
        );
    }

    /// Across a stage change `Snd_bgm_ck` runs a frame after the door's,
    /// ahead of that frame's `Snd_se_call`: the sub's fade state is first
    /// seen counted once (21B's word 0xD1FF into 10D's 0xFFFF, at 0x31).
    #[test]
    fn a_stage_change_door_counts_its_sub_fade_from_the_next_frame() {
        let tracks = sub_tracks(5);
        assert!(tracks[0].is_some());
        let mut music = Music::default();
        music.enter_room(RoomMusic::from_word(0x05ff), Place::default());
        music.leave_room_next(RoomMusic::from_word(0xffff), 0);
        assert_eq!(music.sequences[1].state, STATE_PLAYING);
        assert!(music.waiting());
        music.control([1, 4, 0, 0, 0], Place::default());
        assert_eq!(music.sequences[1].state, STATE_PLAYING, "held for the door");
        music.tick();
        assert_eq!(music.sequences[1].state, STATE_SCRIPT_FADE - 1);
        assert!(music.fading(1));
        assert!(music.waiting());
    }

    /// A sub `sce_bgm_control`'s op 3 started without its loop plays its
    /// track once: past its end its buffer no longer plays, so the door
    /// leaves its state, and before the end the door fades it.
    #[test]
    fn a_door_leaves_a_sub_that_played_once_to_its_end() {
        let room_107 = Place {
            stage: 0,
            room: 7,
            ..Place::default()
        };
        for (ticks, fades) in [(4, true), (5, false)] {
            let mut music = Music::default();
            music.enter_room(RoomMusic::from_word(0x0500), room_107);
            music.control([1, 3, 0, 0, 0], room_107);
            assert_eq!(music.channels[3].play, Some(false), "once");
            music.channels[3].length = TrackLength::ticks(5);
            for _ in 0..ticks {
                music.tick();
            }
            music.leave_room(RoomMusic::from_word(0xC200), 0);
            assert_eq!(music.fading(1), fades, "after {ticks} ticks");
            assert_eq!(
                music.sequences[1].state,
                if fades {
                    STATE_SCRIPT_FADE
                } else {
                    STATE_PLAYING
                }
            );
        }
    }

    /// The track plays by the clock, so the first of two frames at 60 a
    /// second doesn't bring its end nearer; a fade steps on both.
    #[test]
    fn a_track_keeps_its_length_under_a_60_hz_screen() {
        let mut music = Music::default();
        let room_107 = Place {
            stage: 0,
            room: 7,
            ..Place::default()
        };
        music.enter_room(RoomMusic::from_word(0x0500), room_107);
        music.control([1, 3, 0, 0, 0], room_107);
        music.channels[3].length = TrackLength::ticks(5);
        music.fade_on(100, 0);
        for frame in 1..=10 {
            assert!(music.sub_playing(1), "frame {frame}");
            music.tick_frame(1 - frame % 2);
        }
        assert!(!music.sub_playing(1));
        assert_eq!(music.fade_rtn(), (1, 90));
    }

    /// A slowed frame lasts two of play's, so the track is over in half as
    /// many; a fade steps once on each.
    #[test]
    fn a_track_ends_by_the_clock_over_slowed_frames() {
        let mut music = Music::default();
        let room_107 = Place {
            stage: 0,
            room: 7,
            ..Place::default()
        };
        music.enter_room(RoomMusic::from_word(0x0500), room_107);
        music.control([1, 3, 0, 0, 0], room_107);
        music.channels[3].length = TrackLength::ticks(9);
        music.fade_on(100, 0);
        for frame in 1..=5 {
            assert!(music.sub_playing(1), "frame {frame}");
            music.tick_frame(2);
        }
        assert!(!music.sub_playing(1));
        assert_eq!(music.fade_rtn(), (1, 95));
    }

    /// `SsPlay` on a sub that plays already only turns its loop off: it goes
    /// on from where it is and ends at the end of the pass it is in, not a
    /// whole track later.
    #[test]
    fn a_sub_played_once_while_it_plays_ends_with_its_pass() {
        let room_107 = Place {
            stage: 0,
            room: 7,
            ..Place::default()
        };
        let mut music = Music::default();
        music.enter_room(RoomMusic::from_word(0x0500), room_107);
        music.channels[3].length = TrackLength::ticks(10);
        // Into its second pass, then op 3.
        for _ in 0..14 {
            music.tick();
        }
        music.control([1, 3, 0, 0, 0], room_107);
        for _ in 0..5 {
            music.tick();
        }
        assert!(music.sub_playing(1), "19 ticks in, the second pass plays");
        music.tick();
        assert!(!music.sub_playing(1), "and ends at 20");
        // Played again once it has ended, it starts over.
        music.control([1, 3, 0, 0, 0], room_107);
        for _ in 0..9 {
            music.tick();
        }
        assert!(music.sub_playing(1));
        music.tick();
        assert!(!music.sub_playing(1));
    }

    #[test]
    fn a_stop_marks_a_sub_sequence_with_no_track_stopped() {
        let mut music = Music::default();
        let id = (0..0x38)
            .find(|&id| {
                let tracks = sub_tracks(id);
                tracks[0].is_some() && tracks[1].is_none()
            })
            .unwrap();
        music.enter_room(word(0xff, id), street());
        assert_eq!(music.sequences[2].state, STATE_PLAYING);
        music.control([2, 2, 0, 0, 0], street());
        assert_eq!(music.sequences[2].state, STATE_STOPPED);
        assert_eq!(music.channels[4].play, None);
        music.control([2, 1, 0, 0, 0], street());
        assert_eq!(music.sequences[2].state, STATE_PLAYING);
        assert_eq!(music.channels[4].play, None);
    }

    #[test]
    fn control_on_nothing_loaded_does_nothing() {
        let mut music = Music::default();
        music.enter_room(word(0xff, 0xff), street());
        music.control([0, 1, 0, 101, 0], street());
        assert_eq!(music.channels[0].play, None);
        assert_eq!(music.channels[0].volume, 0);
    }

    #[test]
    fn the_attract_demo_leaves_the_music_as_it_is() {
        let demo = Place {
            system: SYSTEM_NO_MUSIC,
            ..street()
        };
        let mut music = Music::default();
        music.enter_room(word(0x01, 0xff), demo);
        music.control([0, 1, 0, 101, 0], demo);
        music.leave_room(word(0x02, 0xff), demo.system);
        assert_eq!(music, Music::default());
        assert_eq!(music.trace_field(), "ffff,00ff,00ff,00ff,-,-,-,-,-");
    }

    #[test]
    fn a_main_with_a_bank_but_no_track_holds_by_its_word() {
        // Room 201's licker scene writes 0xc449: main 9, whose `bgm_lut` row
        // names no track, but MAIN09.BGM loads, so the hold is 0x49 >> 6
        // (route_200_208 in the original, `c449,0001,...`).
        assert_eq!(main_tracks(9), [None; 3]);
        let mut music = Music::default();
        music.enter_room(word(0x49, 0xc4), street());
        assert_eq!(&music.trace_field()[..9], "c449,0001");
        assert_eq!(music.channels[0].track, None);
    }

    #[test]
    fn a_main_without_a_bank_holds_nothing() {
        let mut music = Music::default();
        music.enter_room(word(0x26, 0xff), street());
        assert_eq!(&music.trace_field()[..9], "ff26,00ff");
        music.control([0, 1, 0, 101, 0], street());
        assert_eq!(music.channels[0].volume, 0);
        // `Snd_bgm_main` returns before `SsLoadBanks`: `bgm_lut`'s row for
        // 0x3b names main00_1 three times, but nothing loads.
        assert!(main_tracks(0x3b).iter().all(Option::is_some));
        music.enter_room(word(0x3b, 0xff), street());
        assert_eq!(
            music.channels.map(|channel| channel.track),
            [None; CHANNELS]
        );
    }

    #[test]
    fn the_bank_tables_leave_out_the_missing_banks() {
        // The retail `Common/Sound/BGM` folder and the six Steam language
        // folders all lack exactly these banks.
        let mains: Vec<u8> = (0..64).filter(|&id| !main_bank(id)).collect();
        assert_eq!(mains, [0x26, 0x32, 0x3b, 0x3c, 0x3f]);
        let subs: Vec<u8> = (0..64).filter(|&id| sub_bank(id)).collect();
        assert_eq!(subs, (0..0x38).chain([0x3e]).collect::<Vec<u8>>());
        // A sub whose `sbgm_lut` row names no track still loads its bank.
        assert_eq!(sub_tracks(0x1d), [None; 2]);
        let mut music = Music::default();
        music.enter_room(word(0xff, 0x1d), street());
        assert_eq!(&music.trace_field()[..19], "1dff,00ff,0100,0100");
    }

    /// The bank tables agree with the banks the install `ARKLAY_RE2_ROOT`
    /// names has in `data/Common/Sound/BGM`, when it is set.
    #[test]
    fn the_bank_tables_match_the_installed_banks() {
        let Some(root) = std::env::var_os("ARKLAY_RE2_ROOT").map(std::path::PathBuf::from) else {
            return;
        };
        let names: Vec<String> = std::fs::read_dir(root.join("data/Common/Sound/BGM"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_uppercase())
            .collect();
        let has = |name: String| names.contains(&name);
        for id in 0..64u8 {
            assert_eq!(
                main_bank(id),
                has(format!("MAIN{id:02X}.BGM")),
                "main {id:#04x}"
            );
            assert_eq!(
                sub_bank(id),
                has(format!("SUB_{id:02X}.BGM")),
                "sub {id:#04x}"
            );
        }
    }

    #[test]
    fn stages_index_their_slice_of_the_table() {
        assert_eq!(index(0, 0), Some(0));
        assert_eq!(index(0, 30), Some(30));
        assert_eq!(index(0, 31), None);
        assert_eq!(index(1, 0), Some(31));
        assert_eq!(index(6, 7), Some(141));
        assert_eq!(index(6, 8), None);
        assert_eq!(index(7, 0), None);
    }

    #[test]
    fn scripts_write_the_table() {
        let mut table = BgmTable::default();
        // Room 108: `sce_bgmtbl_set 0, 8, 1, 65280, 0`.
        table.set(8, 1, 0xff00, 0);
        let music = table.get(0, 8).unwrap();
        assert_eq!(music.main_id(), Some(0));
        assert_eq!(music.sub_id(), None);
        // A flag operand ors into the word.
        table.set(25, 2, 4863, 0xc000);
        let music = table.get(1, 25).unwrap();
        assert_eq!(
            music,
            RoomMusic {
                main: 0xff,
                sub: 0xd2
            }
        );
        assert_eq!(music.main_id(), None);
        assert_eq!(music.sub_id(), Some(0x12));
        // Stage 0 and rooms past a stage are not in the table.
        let before = table.clone();
        table.set(0, 0, 1, 0);
        table.set(8, 7, 1, 0);
        assert_eq!(table, before);
    }

    #[test]
    fn ids_resolve_to_tracks() {
        assert_eq!(
            main_tracks(0),
            [Some("main00_1"), Some("main00"), Some("main00_2")]
        );
        assert_eq!(main_tracks(9), [None; 3]);
        assert_eq!(main_tracks(0x26), [Some("main26"), None, None]);
        assert_eq!(main_tracks(0x32), [None; 3]);
        assert_eq!(main_tracks(NONE), [None; 3]);
        assert_eq!(sub_tracks(0x16), [Some("sub20"), Some("sub1c")]);
        assert_eq!(sub_tracks(0x25), [Some("sub2f"), Some("sub30")]);
        assert_eq!(track_stem("main00_2").as_deref(), Some("bgm/400"));
        assert_eq!(track_stem("sub2f_1").as_deref(), Some("bgm/32f"));
        assert!(main_audible(2, 0));
        assert!(!main_audible(2, 1));
        assert!(!main_audible(0, 0));
        assert!(!main_audible(NONE, 0));
    }
}
