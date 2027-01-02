//! Writing a piano library: recordings coded into blocks, and a container laid out
//! around them.
//!
//! [`build`] takes [`Rules`] and a set of [`Recording`]s (one per root note, [`Bank`]
//! and velocity layer, with frames at [`codec::RATE`]) and returns a [`Library`] that
//! the parent module's writer turns into a file.
//!
//! # Coding
//!
//! A block's width fixes its frame count, `F(w) = ⌊8·(1022·C − 2)/(w·C)⌋`, so wider
//! fields mean shorter blocks, and choosing widths also segments the stroke. For each
//! block and each order up to [`codec::MAX_ORDER`], the coder takes the narrowest width
//! `w` whose residuals at that order all fit `w` signed bits and whose frames still fit
//! what the stroke has left. It then takes the order that reaches the narrowest width,
//! breaking ties toward the lowest order. Width 1 occurs, so there is no floor above it.
//!
//! Every block but the first opens by restating the previous block's last
//! [`codec::OVERLAP`] frames against the running history, so a block owns
//! `F(w) − OVERLAP` frames and the stroke owns their sum. The last block is an
//! ordinary full block whose trailing overlap sits past the stroke's end.
//!
//! A stroke therefore holds whole blocks, and it holds every frame it was given. When
//! the capped search lands exactly on the frame count, the stroke states that count.
//! When the remainder is shorter than any width's block, the capped blocks would stop
//! short of the audio. The stroke is then laid out again with no cap, reading the
//! source as silent past its end, and ends at the first block to reach the count. Such
//! a stroke ends in up to one block of silence, and no frame is dropped.
//!
//! Both layouts code again unchanged. The cap is what the stroke has left to own, so a
//! capped stroke gives the search the same room the second time. An uncapped stroke
//! states the sum of its blocks, and a capped search over that sum admits every one of
//! them, so it lays out the same blocks and this time lands exactly.
//!
//! Libraries built here load and play on the instrument: mono and stereo, every key of
//! a full-keyboard library including its lowest and highest root, each of three attack
//! layers, the release stroke at note-off, a long stroke to its end, and the keys
//! between roots transposed. A vendor library coded again from its own audio is
//! indistinguishable from the original in level and spectrum. Confirmed on hardware.
//!
//! Given a block's width, order and attenuation, this coder reproduces the block's
//! bytes. The width and order it derives match the file's, except where a library's
//! headers were chosen from a signal the file does not store. The attenuation is
//! similar: the vendor's encoder recorded it as a statistic, not as a function of the
//! stored frames, so a block coded again from its own audio can declare a neighboring
//! value. The recurrence does not use it. Inferred from specimens; not confirmed on
//! hardware.
//!
//! # What the audio does not say
//!
//! A stroke record carries fields no audio predicts: fifteen one-pole decay
//! coefficients, a velocity window, a per-stroke identifier, and two bytes the later
//! streams use. The audio does not predict the prefix's per-note tables and playback
//! parameters either. [`Rules`] state them, so a library is written from recordings
//! alone: a decay over each stroke and a fade over each held loop as vendor libraries
//! of that kind of instrument apply them, a fade at key-up, and the damper covering the
//! keys that kind of instrument damps. The trim follows the recording's level in a
//! [`Version::V6`] library, and its layer value in a [`Version::V5`] one.
//!
//! A stroke's note-off fade sets how long a released note takes to fall 40 dB, on any
//! key: 26 ms at 28, 36 ms at 31, 114 ms at 41, 181 ms at 45, 203 ms at 46 and 321 ms at
//! 50, each in a straight line in decibels. Confirmed on hardware (Electro 5). Those
//! times lie on one line, 321 ms × 10^((fade − 50) / 20); on it a fade of 32 takes about
//! 40 ms, 40 about 0.1 s and 60 about 1 s. Inferred from those points; not confirmed on
//! hardware. A fade of 0 cuts a note 40 dB within 10 ms. Confirmed on hardware. A built
//! electric piano states a slower fade than most kinds. Chosen by ear on an Electro 7;
//! not confirmed on other instruments. A built upright or Wurlitzer fades as its kind's
//! vendor libraries do, longest in the bass. Inferred from specimens; not confirmed on
//! hardware. A built grand fades longest in the bass too, slower than a vendor grand.
//! Chosen by ear on an Electro 7, on a grand with no release strokes; not confirmed on
//! other instruments.
//!
//! # Loops
//!
//! A recording with a [`Recording::sustain`] loop is coded up to the loop's end, and
//! the last block is filled out with the loop again, so the stroke ends where a vendor
//! stroke does. The marks state the loop and the blocks around its start. A held note
//! repeats the loop until the key is released, fading from the loop's start at the rate
//! the stroke states. Confirmed on hardware. A loop fades at
//! [`Rules::loop_fade`], faster up the keyboard, as a vendor loop of the same kind does.
//! A recording without a loop declares none, and plays to its end.

use super::codec::{self, MAX_ORDER, MAX_WIDTH, MIN_WIDTH, OVERLAP};
use super::Version;
use super::{
    block_bytes, midi_key, put16, put32, Bank, Library, Loop, Stroke, CNSP_MAGIC, DAMPER_TOP_AT,
    DECAYS, DECAY_PER_UNIT, DIRECTORY_AT, FINE_TUNE_AT, FORMAT, GAIN_AT, KEY_MAP_AT, KIND_AT,
    LADDER_UNITY, MARKS, NOTES, RECORD, REC_BANK, REC_BLOCKS, REC_DECAY, REC_DECAYS, REC_FRAMES,
    REC_ID, REC_LAYER, REC_MARKS, REC_MARK_BLOCK, REC_NOTE_OFF, REC_SEEDS, REC_THRESHOLD, REC_TRIM,
    REC_WINDOW, RELEASE_LEVEL_AT, SEEDS, UNCOVERED, V6_MOST_BOOST, VERSION_AT, VERSION_ECHO_AT,
};
use crate::cbin::Header;
use crate::error::{try_with_capacity, try_zeroed, Error, ParseError};
use crate::formats::nsmp::kernel;
use crate::formats::predictor;
use crate::wav::{self, Play};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// Full scale the header's attenuation statistic is measured against.
const FULL_SCALE: f64 = 8192.0;

/// Widest field a header can declare, as an index bound.
const WIDTHS: usize = MAX_WIDTH as usize + 1;

/// What a library states about itself besides its strokes. Everything else, such as
/// the stream version, the per-note tables and the word at body `0x06`, comes from the
/// [`Rules`] given to [`build`].
#[derive(Debug, Clone)]
pub struct Options {
    /// The half of the `Name#Variant` field before the separator.
    pub name: String,
    /// The half after it, whose last word a Stage 4 shows as the library's size.
    /// Confirmed on hardware. A [`Version::V6`] library states it as its description
    /// too.
    pub variant: String,
}

impl Options {
    pub fn new(name: &str) -> Options {
        Options {
            name: name.to_owned(),
            variant: String::new(),
        }
    }

    pub fn variant(mut self, variant: &str) -> Options {
        self.variant = variant.to_owned();
        self
    }
}

/// The kind of instrument a library states it holds, at body `0x18`.
///
/// The instrument files the library under it. Which code names which kind: Inferred
/// from specimens; not confirmed on hardware. The byte does not change how the library
/// sounds. Confirmed on hardware.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Kind {
    ElectricGrand = 1,
    /// The tine electric pianos.
    ElectricPiano = 2,
    /// The reed electric pianos.
    Wurlitzer = 3,
    Clavinet = 4,
    #[default]
    Grand = 5,
    Upright = 6,
    Harpsichord = 7,
    DigitalPiano = 14,
    /// The hybrid and ballad electric pianos.
    Hybrid = 15,
    Mallet = 16,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::ElectricGrand,
        Kind::ElectricPiano,
        Kind::Wurlitzer,
        Kind::Clavinet,
        Kind::Grand,
        Kind::Upright,
        Kind::Harpsichord,
        Kind::DigitalPiano,
        Kind::Hybrid,
        Kind::Mallet,
    ];

    pub fn from_code(code: u8) -> Option<Kind> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    /// The kind's name as `drawbar-cli piano build --kind` takes it and a take's settings
    /// state it: `wurlitzer`.
    pub fn word(self) -> &'static str {
        match self {
            Kind::ElectricGrand => "electric-grand",
            Kind::ElectricPiano => "electric-piano",
            Kind::Wurlitzer => "wurlitzer",
            Kind::Clavinet => "clavinet",
            Kind::Grand => "grand",
            Kind::Upright => "upright",
            Kind::Harpsichord => "harpsichord",
            Kind::DigitalPiano => "digital",
            Kind::Hybrid => "hybrid",
            Kind::Mallet => "mallet",
        }
    }

    pub fn from_word(word: &str) -> Option<Kind> {
        Self::ALL.into_iter().find(|kind| kind.word() == word)
    }

    /// How slowly this kind's attack strokes fade at key-up, as the note-off fade falls
    /// in a straight line from the first `(key, fade)` to the second, held past either:
    /// the larger, the longer a damper takes, longest in the bass. None for a kind with
    /// one fade on every key. An upright's and a reed piano's: Inferred from vendor
    /// libraries of the kind; not confirmed on hardware. A grand's: Chosen by ear on an
    /// Electro 7, on a grand with no release strokes; not confirmed on other instruments.
    /// A vendor grand's falls from 35 to 26.
    fn note_off_slope(self) -> Option<((u8, f64), (u8, f64))> {
        match self {
            Kind::Upright => Some(((22, 50.0), (108, 35.0))),
            Kind::Grand => Some(((22, 50.0), (107, 38.0))),
            Kind::Wurlitzer => Some(((31, 28.0), (79, 19.0))),
            _ => None,
        }
    }

    /// The [`Rules::damper_top`] this kind of instrument has. The acoustic pianos damp up
    /// to a key well below the top of the keyboard and let the rest ring, the reed pianos
    /// damp up to a higher key, and everything else damps every key.
    pub fn damper_top(self) -> u8 {
        match self {
            Kind::Grand | Kind::Upright => 90,
            Kind::Wurlitzer => 97,
            _ => ALL_KEYS_DAMPED,
        }
    }

    /// The [`Rules::loop_fade`] this kind of instrument has.
    pub fn loop_fade(self) -> u16 {
        self.fade_curve().0
    }

    /// How a held loop fades on this kind of instrument: tenths of a decibel per second
    /// at middle C, and the semitones over which that rate doubles up the keyboard.
    /// Vendor libraries state one rate per root, the same on every layer, on this curve.
    /// Fitted to one library of each kind and two digital pianos; no mallet library was
    /// at hand, so a mallet takes the grand's. Inferred from specimens; not confirmed on
    /// hardware.
    fn fade_curve(self) -> (u16, u8) {
        match self {
            Kind::ElectricGrand => (71, 15),
            Kind::ElectricPiano => (49, 25),
            Kind::Wurlitzer => (73, 19),
            Kind::Clavinet => (78, 25),
            Kind::Grand | Kind::Mallet => (52, 30),
            Kind::Upright => (50, 33),
            Kind::Harpsichord => (61, 33),
            Kind::DigitalPiano => (48, 36),
            Kind::Hybrid => (48, 37),
        }
    }

    /// How the [`DECAYS`] ladder fades an attack or resonance stroke of this kind from
    /// note-on, on the key it was recorded at: tenths of a decibel per second at middle
    /// C, and the semitones over which that rate doubles up the keyboard. `None` where
    /// vendor libraries of the kind apply no decay. Fitted to vendor 6.x attack ladders
    /// against their roots. Inferred from specimens; not confirmed on hardware.
    fn ladder_curve(self) -> Option<(u16, u8)> {
        match self {
            Kind::ElectricGrand => Some((22, 52)),
            Kind::ElectricPiano => Some((25, 21)),
            Kind::Wurlitzer => Some((38, 18)),
            Kind::Grand => Some((32, 39)),
            Kind::Upright => Some((34, 44)),
            Kind::Harpsichord => Some((39, 30)),
            Kind::DigitalPiano => Some((21, 39)),
            Kind::Mallet => Some((131, 32)),
            Kind::Clavinet | Kind::Hybrid => None,
        }
    }

    /// How much louder than its root's loudest layer a softer attack or resonance layer
    /// of this kind plays, by [`level`] less its trim: tenths of a decibel per 100 of
    /// version 6 layer value. Fitted to vendor 6.x attack strokes; vendor harpsichords
    /// have one layer, so lift none. Inferred from specimens; not confirmed on hardware.
    fn layer_lift(self) -> u16 {
        match self {
            Kind::ElectricGrand => 20,
            Kind::ElectricPiano => 40,
            Kind::Wurlitzer => 60,
            Kind::Clavinet => 28,
            Kind::Grand => 12,
            Kind::Upright => 9,
            Kind::Harpsichord => 0,
            Kind::DigitalPiano => 4,
            Kind::Hybrid => 35,
            Kind::Mallet => 16,
        }
    }
}

/// Decibels per second at `root` of a rate stated as tenths of a decibel per second at
/// middle C and the semitones over which it doubles up the keyboard.
fn per_second((tenths, doubling): (u16, u8), root: u8) -> f64 {
    let octaves = (f64::from(root) - 60.0) / f64::from(doubling);
    f64::from(tenths) / 10.0 * octaves.exp2()
}

/// A [`Rules::damper_top`] above the highest key the instrument plays, so that every
/// key is damped at note-off.
pub const ALL_KEYS_DAMPED: u8 = 109;

/// The [`Rules::gain`] a library states unless a caller says otherwise: +5.0 dB.
pub const DEFAULT_GAIN: i8 = 50;

/// What a library states about its playback.
///
/// These are the parameters a recording cannot carry: the library is heard at
/// [`Rules::gain`], each stroke is trimmed as [`build`] says, it decays from note-on
/// until its loop as vendor libraries of [`Rules::kind`] decay, the loop then fades at
/// [`Rules::loop_fade`], and the damper reaches [`Rules::damper_top`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// The format the library is written in.
    pub version: Version,
    pub kind: Kind,
    /// Body `0x40c`: a gain over the whole library in tenths of a decibel. Confirmed
    /// on hardware.
    pub gain: i8,
    /// Body `0x40d`: the highest key the instrument damps at note-off. Keys above it
    /// ring on, and [`ALL_KEYS_DAMPED`] leaves none of them. Confirmed on hardware.
    pub damper_top: u8,
    /// How fast a held loop at middle C fades, in tenths of a decibel per second, from
    /// the loop's start until the key is released. The rate doubles up the keyboard as
    /// [`Kind::loop_fade`]'s does for [`Rules::kind`], and 0 holds every loop at its
    /// level. Confirmed on hardware.
    pub loop_fade: u16,
    /// Whether a stroke fades from note-on as vendor libraries of [`Rules::kind`] fade
    /// theirs. False states no fade on any stroke, for sounds that sustain, such as
    /// organ, strings or pads: a held note then has only the recording's own decay, and
    /// with a [`Rules::loop_fade`] of 0, holds its loop at its level; a key-off keeps
    /// its recorded tail.
    pub decays: bool,
}

impl Rules {
    /// The neutral rules for one kind of instrument, in one format.
    pub fn new(version: Version, kind: Kind) -> Rules {
        Rules {
            version,
            kind,
            gain: DEFAULT_GAIN,
            damper_top: kind.damper_top(),
            loop_fade: kind.loop_fade(),
            decays: true,
        }
    }

    /// These rules with held notes decaying from note-on as their kind's do, or, without,
    /// each keeping its recording's own decay and its loop holding its level.
    pub fn decaying(self, decays: bool) -> Rules {
        Rules {
            decays,
            loop_fade: match decays {
                true => self.kind.loop_fade(),
                false => 0,
            },
            ..self
        }
    }

    /// Decibels per second the instrument fades a stroke of `bank` by from note-on until
    /// its loop, on top of the stroke's own decay, played on its own `root`: the rate of
    /// the [`DECAYS`] ladder [`build`] states.
    pub fn held_fade(&self, bank: Bank, root: u8) -> f64 {
        ladder_rate(self, bank, root)
    }

    /// Decibels per second a held loop on `root` fades by from the loop's start until
    /// the key is released, as [`build`] states it.
    pub fn loop_fading(&self, root: u8) -> f64 {
        per_second((self.loop_fade, self.kind.fade_curve().1), root)
    }

    /// Decibels per second the instrument fades a sounding attack or resonance stroke on
    /// `root` by at key-up, under the note-off fade [`build`] states for it.
    pub fn key_up_fade(&self, root: u8) -> f64 {
        40.0 / key_up_seconds(note_off_fade(Bank::Attack, self.kind, root))
    }
}

impl Default for Rules {
    fn default() -> Rules {
        Rules::new(Version::default(), Kind::default())
    }
}

/// One recording to code: what it is played for, and its frames.
#[derive(Debug, Clone)]
pub struct Recording {
    /// The note it was recorded at.
    pub root: u8,
    pub bank: Bank,
    /// The layer value the stroke record states, where 0 is the loudest recording of
    /// the root and bank. Selection reads this value, not a rank among the layers present
    /// ([`Stroke::layer`]); [`layer_value`] spreads a root's layers across the
    /// velocity range the way a vendor library does.
    pub layer: u8,
    /// One vector per channel at [`codec::RATE`], all the same length. Every
    /// recording of one library states the same channel count, 1 or 2.
    ///
    /// Without a loop, the stroke holds whole blocks and all of these frames, so it also
    /// states the silence that fills out the last block. The recording is never cut back
    /// to a block boundary.
    pub channels: Vec<Vec<i16>>,
    /// Where a held note loops, in frames of [`Recording::channels`]. The stroke ends
    /// with the block holding the loop's end, and frames past that end are replaced by
    /// the loop. The loop's last four frames become the four before its start. A release
    /// stroke plays once and cannot loop.
    pub sustain: Option<Loop>,
    /// How far under its own attack a release stroke was recorded, in decibels: under
    /// the attack stroke of its root at its layer, both measured as [`build`] measures
    /// a stroke's level, before either was raised. A [`Version::V6`] library
    /// plays such a release at that balance with its attack, as [`release_under`] lifts
    /// it. Releases without it keep their levels against each other, at one trim that
    /// puts the median of them [`RELEASE_UNDER_ATTACK`] under their attacks. The value is
    /// ignored on other strokes and in other libraries.
    pub under_attack: Option<f64>,
    /// Semitones its audio was pitched by from its recording, to play a root no recording
    /// holds: 0 where it plays its own. A pitched release adds no level of its own to
    /// those its releases' trim is set from.
    pub shift: i32,
}

/// The fewest frames a loop may hold. Its last [`SEEDS`] frames restate the ones before
/// its start, and must not overlap them or the first frames the seeds copy.
const SHORTEST_LOOP: usize = 2 * SEEDS;

/// How far, as a fraction, [`resample`] may retune a stroke to fit its loop to whole
/// frames: one part in this, which is under half a cent.
const FINEST_TUNING: u128 = 4_000;

/// The lattice a WAV at `rate` looping over `found` is resampled onto, as source frames
/// per lattice frames, and the loop on it. The ratio is the one nearest the rates' that
/// spans the loop with a whole number of lattice frames. The loop is stated as the fewest
/// passes of it that have such a ratio within [`FINEST_TUNING`] and hold
/// [`SHORTEST_LOOP`] frames.
///
/// The loop starts later than `found` does, by the [`SEEDS`] before a loop and the audio
/// the kernel, where it runs, reads behind a frame: from there on every frame, and the
/// history the loop is entered with, comes from the loop's own audio. Only one pass at
/// [`codec::RATE`] keeps its start, and so needs `found` to be seamless.
fn looped_lattice(found: wav::Loop, rate: u32) -> Result<(u32, u32, Loop), Error> {
    if found.play != Play::Forward {
        return Err(refuse(format!(
            "the loop from frame {} to {} does not play forward, and a stroke loops only \
             forward",
            found.start, found.end
        )));
    }
    let unplaced = || {
        refuse(format!(
            "the loop from frame {} to {} at {rate} Hz is empty or out of reach on the {} \
             Hz lattice",
            found.start,
            found.end,
            codec::RATE
        ))
    };
    let (from, to) = (u128::from(rate), u128::from(codec::RATE));
    let once = (u128::from(found.end) + 1).saturating_sub(u128::from(found.start));
    if once == 0 {
        return Err(unplaced());
    }
    let fit = |passes: u128| {
        let source = once * passes;
        let (under, over) = (source * to / from, source * to / from + 1);
        // How far `source / length` is from `from / to`, over `from · to · length`.
        let off = |length: u128| (source * to).abs_diff(length * from);
        let length = match off(under) * over <= off(over) * under {
            true => under,
            false => over,
        };
        (length >= SHORTEST_LOOP as u128 && off(length) * FINEST_TUNING <= length * from)
            .then_some((source, length))
    };
    // Fewer passes than this hold too few frames.
    let least = ((SHORTEST_LOOP as u128 - 1) * from / (once * to)).max(1);
    let (source, length) = (least..).find_map(fit).ok_or_else(unplaced)?;
    let found_start = u128::from(found.start);
    let start = match (rate == codec::RATE, source == once) {
        (true, true) => found_start,
        (true, false) => found_start + SEEDS as u128,
        (false, _) => {
            let within = found_start + kernel::REACH_BACK as u128;
            (within * length).div_ceil(source) + SEEDS as u128
        }
    };
    let whole = |frames: u128| u32::try_from(frames).ok();
    whole(source)
        .zip(whole(length))
        .zip(whole(start))
        .and_then(|((source, length), start)| Some((source, length, Loop::new(start, length)?)))
        .ok_or_else(unplaced)
}

/// The value the `index`-th loudest of a root's `layers` takes in a `version` library
/// when the caller states none: `round(index·s/(layers − 1))` up to the
/// [`Version::softest_layer`] `s` of `layers`, and 0 for a root with one layer.
///
/// A key plays a softer layer the softer it is struck ([`Stroke::layer`]). Spreading
/// the values puts a layer change under each part of the velocity range; values packed
/// at the loud end would leave the softest layer playing almost everywhere. An `index`
/// past the last layer is treated as the last.
pub fn layer_value(index: usize, layers: usize, version: Version) -> u8 {
    let last = layers.saturating_sub(1);
    if last == 0 {
        return 0;
    }
    let index = index.min(last);
    let scale = usize::from(version.softest_layer(layers));
    ((index * scale * 2 + last) / (last * 2)) as u8
}

/// What a WAV's name says about the velocity layer its stroke sits at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LayerTag {
    /// `l02`: the third-loudest layer of its root and bank, valued by the spread over
    /// that root and bank's layers.
    Index(u8),
    /// `v12`: the layer value itself, written to the record unchanged.
    Value(u8),
}

/// Whether a stroke name may start with a stem of the caller's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stem {
    /// `060-b0-l00` only.
    None,
    /// `Grand-060-b0-l00` as well; only the trailing fields are read.
    Any,
}

/// The stroke a file name, without its extension, states: `<root>-b<bank>-l<layer>`, or
/// `<root>-b<bank>-v<value>` to name the layer value itself.
///
/// A root of [`NOTES`] or above is not a note a library can hold, and gives `None`.
pub fn parse_stroke_name(name: &str, stem: Stem) -> Option<(u8, Bank, LayerTag)> {
    let mut parts = name.rsplit('-');
    let third = parts.next()?;
    let layer = match (third.strip_prefix('l'), third.strip_prefix('v')) {
        (Some(index), _) => LayerTag::Index(index.parse().ok()?),
        (None, Some(value)) => LayerTag::Value(value.parse().ok()?),
        (None, None) => return None,
    };
    let bank = Bank::from_code(parts.next()?.strip_prefix('b')?.parse().ok()?)?;
    let root: u8 = parts.next()?.parse().ok()?;
    if stem == Stem::None && parts.next().is_some() {
        return None;
    }
    (usize::from(root) < NOTES).then_some((root, bank, layer))
}

/// The name [`parse_stroke_name`] reads back as `root`, `bank` and `layer`:
/// `060-b0-l00`, or `060-b2-v12` for a layer value.
pub fn stroke_name(root: u8, bank: Bank, layer: LayerTag) -> String {
    let bank = bank.code();
    match layer {
        LayerTag::Index(index) => format!("{root:03}-b{bank}-l{index:02}"),
        LayerTag::Value(value) => format!("{root:03}-b{bank}-v{value:02}"),
    }
}

/// The end of a take region's label that makes it the fade of the stroke the rest
/// names: `084-b0-v00-fade`.
pub const FADE_SUFFIX: &str = "-fade";

/// Why the names for one root and bank give no layer values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerClash {
    pub root: u8,
    pub bank: Bank,
    pub how: Clash,
}

/// How the names for one root and bank fail to give each stroke a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clash {
    /// Some layers are named by index and some by value. The two forms disagree about
    /// how many layers the spread covers, so one root's bank must use one form.
    BothForms,
    /// One layer named twice, which the spread would hand two different values.
    Twice,
}

/// The layer value each stroke states in a `version` library, in the order they were
/// given.
///
/// A [`LayerTag::Value`] is that value; a [`LayerTag::Index`] is spread across its root
/// and bank's own layers, loudest first, by [`layer_value`].
pub fn layer_values(
    strokes: &[(u8, Bank, LayerTag)],
    version: Version,
) -> Result<Vec<u8>, LayerClash> {
    let mut groups: BTreeMap<(u8, Bank), Vec<usize>> = BTreeMap::new();
    for (index, &(root, bank, _)) in strokes.iter().enumerate() {
        groups.entry((root, bank)).or_default().push(index);
    }

    let mut values = vec![0u8; strokes.len()];
    for ((root, bank), mut members) in groups {
        let clash = |how| LayerClash { root, bank, how };
        let stated = members
            .iter()
            .filter(|&&i| matches!(strokes[i].2, LayerTag::Value(_)))
            .count();
        if stated != 0 && stated != members.len() {
            return Err(clash(Clash::BothForms));
        }
        members.sort_by_key(|&i| strokes[i].2);
        if members
            .windows(2)
            .any(|pair| strokes[pair[0]].2 == strokes[pair[1]].2)
        {
            return Err(clash(Clash::Twice));
        }
        let layers = members.len();
        for (rank, index) in members.into_iter().enumerate() {
            values[index] = match strokes[index].2 {
                LayerTag::Value(value) => value,
                LayerTag::Index(_) => layer_value(rank, layers, version),
            };
        }
    }
    Ok(values)
}

/// Build a library from recordings, taking from `rules` every field the audio does
/// not decide.
///
/// The recordings may arrive in any order. The directory sorts them by root, then bank,
/// then layer, the ascending root order the per-root counts require. The key map routes
/// every key up to one semitone above the highest root.
///
/// In a [`Version::V5`] library an attack or resonance stroke is trimmed 3 dB more than
/// its layer value states and a release stroke 12 dB. A [`Version::V6`] library is
/// trimmed by the strokes' levels instead. Each attack or resonance stroke plays at the
/// level of its root's loudest layer in its bank, less 3 dB, raised at a rate per
/// [`Kind`] for each unit of layer value above the loudest's. A release stroke whose
/// [`Recording::under_attack`] is known plays at that balance with its attack; the
/// others keep their levels against each other, at one trim that puts the median of them
/// [`RELEASE_UNDER_ATTACK`] under their roots' loudest attack strokes. A recording's level
/// is the most power any 10 ms of its first half second holds, on its louder channel.
/// Where an attack or resonance stroke would need more boost than [`V6_MOST_BOOST`] leaves
/// at the library's gain, every stroke is turned down by the shortfall, so the balance
/// holds; a release just plays quieter, at the most boost there is. A recording silent
/// over its first half second, or a release stroke whose root has no attack stroke, has
/// nothing to be leveled against and is refused.
pub fn build(
    rules: &Rules,
    options: &Options,
    recordings: &[Recording],
) -> Result<Library<'static>, Error> {
    let strokes = (recordings.iter())
        .map(code_recording)
        .collect::<Result<Vec<_>, Error>>()?;
    build_coded(rules, options, strokes)
}

/// A recording coded on its own, before the library it joins is known: all [`build_coded`]
/// needs of it, without its samples, so a library can be built a stroke at a time.
#[derive(Debug, Clone)]
pub struct CodedStroke {
    pub root: u8,
    pub bank: Bank,
    pub layer: u8,
    pub channels: u16,
    pub sustain: Option<Loop>,
    pub under_attack: Option<f64>,
    pub shift: i32,
    /// The loudness of its first half second, which a [`Version::V6`] library trims it
    /// by: none where it is silent there.
    pub level: Option<f64>,
    pub seeds: [[i16; SEEDS]; 2],
    /// Its coded blocks.
    pub audio: Vec<u8>,
    /// Frames the blocks own between them.
    pub owned: usize,
    /// The frame each block starts at.
    pub starts: Vec<usize>,
    pub marks: [u32; MARKS],
}

/// `recording` coded as [`build`] codes it, or the first thing about it a library cannot
/// state.
pub fn code_recording(recording: &Recording) -> Result<CodedStroke, Error> {
    check_recording(recording)?;
    let seeds = seeds_for(&recording.channels);
    let (source, target) = match recording.sustain {
        Some(sustain) => (
            looped(&recording.channels, &seeds, sustain),
            sustain.end() as usize,
        ),
        None => (
            Cow::Borrowed(&recording.channels[..]),
            recording.channels[0].len(),
        ),
    };
    let coded = code(&source, &seeds, target)?;
    Ok(CodedStroke {
        root: recording.root,
        bank: recording.bank,
        layer: recording.layer,
        channels: recording.channels.len() as u16,
        sustain: recording.sustain,
        under_attack: recording.under_attack,
        shift: recording.shift,
        level: level(&recording.channels),
        seeds,
        marks: loop_marks(recording.sustain, &coded.starts, coded.owned),
        audio: coded.audio,
        owned: coded.owned,
        starts: coded.starts,
    })
}

/// The library `strokes`, each coded by [`code_recording`], make under `rules`, as
/// [`build`] makes it.
pub fn build_coded(
    rules: &Rules,
    options: &Options,
    mut strokes: Vec<CodedStroke>,
) -> Result<Library<'static>, Error> {
    let channels = check_recordings(&strokes)?;
    let version = rules.version;
    check_layers(&strokes, version)?;

    let mut prefix = rules_prefix(rules);
    let roots: BTreeSet<u8> = strokes.iter().map(|r| r.root).collect();
    let attacks: BTreeSet<u8> = (strokes.iter())
        .filter(|r| r.bank == Bank::Attack)
        .map(|r| r.root)
        .collect();
    let map = key_map(&roots, &attacks);
    prefix[KEY_MAP_AT..KEY_MAP_AT + NOTES].copy_from_slice(&map);
    prefix[RELEASE_LEVEL_AT..RELEASE_LEVEL_AT + NOTES]
        .copy_from_slice(&release_levels(&map, &strokes));

    let mut library = Library {
        header: Header::new(FORMAT, (0, 0), content_version(version)),
        prefix,
        channels,
        strokes: Vec::new(),
    };
    library.set_name_and_variant(&options.name, &options.variant)?;
    if version == Version::V6 {
        library.set_description(&options.variant)?;
    }

    strokes.sort_by_key(|r| (r.root, r.bank.code(), r.layer));
    let order: Vec<&CodedStroke> = strokes.iter().collect();
    let thresholds = thresholds(&order, version);
    let trims = trims(rules, &order)?;
    let mut stated = Vec::with_capacity(order.len());
    for (index, ((stroke, threshold), trim)) in order.iter().zip(thresholds).zip(trims).enumerate()
    {
        let mut record = rules_record(stroke, index, rules);
        put16(&mut record, REC_WINDOW, window(stroke.bank, stroke.layer));
        put16(&mut record, REC_TRIM, trim as u16);
        record[REC_THRESHOLD] = threshold;
        stated.push(record);
    }
    for (stroke, stated) in strokes.into_iter().zip(stated) {
        let coded = Coded {
            audio: stroke.audio,
            owned: stroke.owned,
            starts: stroke.starts,
        };
        library.strokes.push(Stroke {
            root: stroke.root,
            record: record(
                &stated,
                &coded,
                stroke.bank.code(),
                stroke.layer,
                &stroke.seeds,
                stroke.marks,
            )?,
            audio: Cow::Owned(coded.audio),
            from: None,
        });
    }
    Ok(library)
}

/// Refuse `options` where a `version` library's name fields cannot state them, as
/// [`build`] would.
pub fn check_options(options: &Options, version: Version) -> Result<(), Error> {
    let mut library = Library {
        header: Header::new(FORMAT, (0, 0), content_version(version)),
        prefix: rules_prefix(&Rules::new(version, Kind::Grand)),
        channels: 1,
        strokes: Vec::new(),
    };
    library.set_name_and_variant(&options.name, &options.variant)
}

/// The frames a looped recording codes: its own up to the loop's end, then the loop
/// again for as far as one block can reach past it.
///
/// The instrument keeps the predictor's history across the jump from the loop's end to
/// its start, so the loop's last [`SEEDS`] frames are replaced by the history its start
/// is decoded with: the frames before it, or `seeds` before the first frame. A seamless
/// loop holds them already. Without them, the error a jump leaves grows until the note
/// saturates within a few passes. Confirmed on hardware.
fn looped(
    channels: &[Vec<i16>],
    seeds: &[[i16; SEEDS]; 2],
    sustain: Loop,
) -> Cow<'static, [Vec<i16>]> {
    let (start, end) = (sustain.start() as usize, sustain.end() as usize);
    let reach = codec::block_frames(
        MIN_WIDTH,
        block_bytes(channels.len() as u16),
        channels.len(),
    );
    Cow::Owned(
        channels
            .iter()
            .zip(seeds)
            .map(|(channel, seeds)| {
                let history = (start..start + SEEDS).map(|at| match at.checked_sub(SEEDS) {
                    Some(frame) => channel[frame],
                    None => seeds[at],
                });
                channel[..end - SEEDS]
                    .iter()
                    .copied()
                    .chain(history)
                    .chain(channel[start..end].iter().copied().cycle().take(reach))
                    .collect()
            })
            .collect(),
    )
}

/// The content version the container states: a library's own version times a hundred,
/// as the instrument reports it. Vendor libraries of each version state 500..540 and
/// 600..630, and a library stating these loads and plays. Confirmed on hardware.
fn content_version(version: Version) -> u32 {
    match version {
        Version::V5 => 540,
        Version::V6 => 600,
    }
}

/// u32 that vendor libraries make distinct per library. The instrument does not read
/// it, so a built prefix states a fixed value. Confirmed on hardware.
const FILE_ID_AT: usize = 0x06;
const FILE_ID: u32 = 1;

/// The stream version again, ahead of the echo at [`VERSION_ECHO_AT`]. A built prefix
/// states [`Version::stream`] at all three.
const VERSION_REPEAT_AT: usize = 0x16;

/// The three bytes after [`KIND_AT`]: a model id within the kind and the library's
/// version digit, both left at zero in a built prefix, then a format constant.
const KIND_TRAILER: [u8; 3] = [0, 0, 2];

/// The per-note tables, [`NOTES`] bytes each, at neutral values: no retune at
/// [`FINE_TUNE_AT`], and for the rest the value a library that has been played holds.
/// Sweeping any of them moved nothing measurable. Confirmed on hardware. [`build`]
/// writes the release level at [`RELEASE_LEVEL_AT`] itself.
const PER_NOTE_TABLES: [(usize, u8); 5] = [
    (0x10c, 0),
    (FINE_TUNE_AT, 0),
    (0x20c, 57),
    (0x28c, 0),
    (0x38c, 0),
];

/// The release level a key states when its root has a release stroke
/// ([`Library::release_level`]): inside the range vendor libraries hold, and loud enough
/// that a 5.x release sounds.
const RELEASE_LEVEL: u8 = 42;

/// The release level of each key that `map` routes: [`RELEASE_LEVEL`] where its root
/// records a release stroke, as vendor libraries state it, and 0 elsewhere.
fn release_levels(map: &[u8; NOTES], recordings: &[CodedStroke]) -> [u8; NOTES] {
    let released: BTreeSet<u8> = recordings
        .iter()
        .filter(|r| r.bank == Bank::Release)
        .map(|r| r.root)
        .collect();
    map.map(|root| match released.contains(&root) {
        true => RELEASE_LEVEL,
        false => 0,
    })
}

/// The playback parameters, zero but for the fields [`rules_prefix`] writes into them.
const PARAMETERS: std::ops::Range<usize> = 0x40c..0x60f;
/// The three bytes after the damper limit. Their meaning is unknown, and every library
/// holds these values.
const PARAMETER_TAIL_AT: usize = 0x40e;
const PARAMETER_TAIL: [u8; 3] = [10, 108, 1];
/// Nineteen bytes before the damper cut. Their meaning is unknown, and every library
/// holds these values.
const BEFORE_DAMPER_CUT_AT: usize = 0x489;
const BEFORE_DAMPER_CUT: [u8; 19] = [128; 19];
/// The damper cut per note, [`NOTES`] bytes of [`damper_cut`].
const DAMPER_CUT_AT: usize = 0x49d;
const _: () = assert!(DAMPER_CUT_AT + NOTES <= PARAMETERS.end);

/// The prefix a library states: the stream's constants, the parameters `rules` carries,
/// and zero wherever vendor libraries hold something only a recording session knows.
///
/// [`build`] and the container's writer add the name, the key map and the counts.
fn rules_prefix(rules: &Rules) -> Vec<u8> {
    let mut prefix = vec![0u8; DIRECTORY_AT];
    prefix[..CNSP_MAGIC.len()].copy_from_slice(CNSP_MAGIC);
    for at in [VERSION_AT, VERSION_REPEAT_AT, VERSION_ECHO_AT] {
        put16(&mut prefix, at, rules.version.stream());
    }
    put32(&mut prefix, FILE_ID_AT, FILE_ID);
    prefix[KIND_AT] = rules.kind.code();
    prefix[KIND_AT + 1..KIND_AT + 1 + KIND_TRAILER.len()].copy_from_slice(&KIND_TRAILER);
    for (at, value) in PER_NOTE_TABLES {
        prefix[at..at + NOTES].fill(value);
    }
    prefix[GAIN_AT] = rules.gain as u8;
    prefix[DAMPER_TOP_AT] = rules.damper_top;
    prefix[PARAMETER_TAIL_AT..PARAMETER_TAIL_AT + PARAMETER_TAIL.len()]
        .copy_from_slice(&PARAMETER_TAIL);
    prefix[BEFORE_DAMPER_CUT_AT..BEFORE_DAMPER_CUT_AT + BEFORE_DAMPER_CUT.len()]
        .copy_from_slice(&BEFORE_DAMPER_CUT);
    for note in 0..NOTES {
        prefix[DAMPER_CUT_AT + note] = damper_cut(note);
    }
    prefix
}

/// The damper cut's entry for `note`, at [`DAMPER_CUT_AT`] `+ note`.
///
/// A plateau over the lowest notes, a straight fall to the highest key an instrument
/// plays, and a fixed value past it. A curve of this shape damps a held key within tens
/// of milliseconds, where a flat table of any level takes about half a second.
/// Confirmed on hardware. Which axis the instrument reads the table on is unknown.
fn damper_cut(note: usize) -> u8 {
    /// The last note of the plateau, where the fall begins; it ends on `TOP`.
    const FLAT_TO: usize = 24;
    const TOP: usize = 108;
    const PLATEAU: f64 = 79.0;
    const FALL: f64 = 59.0;
    /// What every note past [`TOP`] states, which no key reaches.
    const PAST_TOP: u8 = 30;

    if note < FLAT_TO {
        PLATEAU as u8
    } else if note <= TOP {
        (PLATEAU - FALL * (note - FLAT_TO) as f64 / (TOP - FLAT_TO) as f64).round_ties_even() as u8
    } else {
        PAST_TOP
    }
}

/// The record a stroke states: the decay ladder `rules` state for its bank and root,
/// the fade they state for its loop, a note-off fade for its bank, and its place in the
/// directory as the identifier.
///
/// [`record`] writes the audio's fields and the loop over this.
fn rules_record(recording: &CodedStroke, index: usize, rules: &Rules) -> [u8; RECORD] {
    let mut out = [0u8; RECORD];
    if recording.sustain.is_some() {
        put32(&mut out, REC_DECAY, loop_decay(rules, recording.root));
    }
    out[REC_NOTE_OFF] = note_off_fade(recording.bank, rules.kind, recording.root);
    let rate = ladder_rate(rules, recording.bank, recording.root);
    for (entry, value) in ladder(rate).into_iter().enumerate() {
        put32(&mut out, REC_DECAYS + entry * 4, value);
    }
    put32(&mut out, REC_ID, index as u32 + 1);
    out
}

/// The coefficient that fades a stroke `per_second` decibels a second.
fn fading(per_second: f64) -> u32 {
    LADDER_UNITY - (per_second / DECAY_PER_UNIT).round() as u32
}

/// The [`REC_DECAY`] that fades a held loop on `root` at the rate `rules` state there.
fn loop_decay(rules: &Rules, root: u8) -> u32 {
    let (_, doubling) = rules.kind.fade_curve();
    fading(per_second((rules.loop_fade, doubling), root))
}

/// Decibels per second the ladder fades a [`Version::V6`] release stroke
/// by on its root, at every pitch: inside the 28 to 42 vendor 6.x release strokes
/// state. Inferred from specimens; not confirmed on hardware.
const RELEASE_DECAY: f64 = 36.0;

/// Decibels per second the ladder fades a stroke of `bank` by, played on
/// its own `root`: [`Kind::ladder_curve`] for an attack or resonance stroke, and
/// [`RELEASE_DECAY`] for a [`Version::V6`] release stroke. A [`Version::V5`] release
/// stroke takes none, since it fades about 35 dB/s under any ladder below unity.
/// Confirmed on hardware. Rules that do not decay state none on any stroke, so a
/// sustained sound's key-off keeps the tail it was recorded with. Confirmed on
/// hardware.
fn ladder_rate(rules: &Rules, bank: Bank, root: u8) -> f64 {
    match (bank, rules.version) {
        _ if !rules.decays => 0.0,
        (Bank::Attack | Bank::Resonance, _) => rules
            .kind
            .ladder_curve()
            .map_or(0.0, |curve| per_second(curve, root)),
        (Bank::Release, Version::V6) => RELEASE_DECAY,
        (Bank::Release, Version::V5) => 0.0,
    }
}

/// The [`DECAYS`] ladder that fades a stroke `per_second` decibels a second on its root.
///
/// Entry `k` serves the key `1 − k` semitones above the root, and sits `2^((1 − k)/12)`
/// times entry 1's distance below [`LADDER_UNITY`], so the decay a key applies scales
/// with the rate it plays the stroke at, as vendor ladders do. Inferred from specimens;
/// not confirmed on hardware.
fn ladder(per_second: f64) -> [u32; DECAYS] {
    std::array::from_fn(|entry| fading(per_second * ((1.0 - entry as f64) / 12.0).exp2()))
}

/// How long a released note takes to fall 40 dB under a note-off fade of `fade`, in
/// seconds. At the fades of [`KEY_UP_MEASURED`] it is the time measured there. Between
/// and beyond them, it lies on the straight line in log time through the nearest two:
/// Inferred from those points; not confirmed on hardware.
fn key_up_seconds(fade: u8) -> f64 {
    let at = KEY_UP_MEASURED
        .windows(2)
        .position(|pair| fade <= pair[1].0)
        .unwrap_or(KEY_UP_MEASURED.len() - 2);
    let ((low, from), (high, to)) = (KEY_UP_MEASURED[at], KEY_UP_MEASURED[at + 1]);
    let along = (f64::from(fade) - f64::from(low)) / f64::from(high - low);
    from * (to / from).powf(along)
}

/// Note-off fades, and the seconds a released note took to fall 40 dB under each, the
/// same within 1 ms in every take. Confirmed on hardware (Electro 5). They lie on the
/// line 321 ms × 10^((fade − 50) / 20).
const KEY_UP_MEASURED: [(u8, f64); 6] = [
    (28, 0.0255),
    (31, 0.0360),
    (41, 0.1140),
    (45, 0.1807),
    (46, 0.2028),
    (50, 0.3212),
];

/// The fade [`REC_NOTE_OFF`] states for a stroke of `bank` on `root` in an instrument of
/// `kind`. Vendor electric pianos hold 26 to 35 on attack strokes and 46 to 70 on release
/// strokes. An attack or resonance stroke of an upright, a grand or a Wurlitzer states
/// its kind's [`Kind::note_off_slope`] at its root. Most other kinds' state 32, which
/// fades a released note without a click: Confirmed on hardware. An upright's and a
/// grand's lowest keys state 50, a fall of 321 ms on an Electro 5. An electric piano's
/// states 40, a slower fade outside the range vendor electric pianos hold: Chosen by ear
/// on an Electro 7; not confirmed on other instruments. A release stroke states 60:
/// Inferred from specimens; not confirmed on hardware. By [`key_up_seconds`] an Electro 5
/// takes about 0.1 s over a fall of 40 dB at 40, and about 1 s at 60.
fn note_off_fade(bank: Bank, kind: Kind, root: u8) -> u8 {
    match (bank, kind.note_off_slope()) {
        (Bank::Release, _) => 60,
        (Bank::Attack | Bank::Resonance, Some(((low, from), (high, to)))) => {
            let at = f64::from(root.clamp(low, high) - low) / f64::from(high - low);
            (from + (to - from) * at).round_ties_even() as u8
        }
        (Bank::Attack | Bank::Resonance, None) => match kind {
            Kind::ElectricPiano => 40,
            _ => 32,
        },
    }
}

/// The trim [`layer_trim`] gives a release stroke, in decibels.
const RELEASE_TRIM: f64 = 12.0;

/// The trim an attack or resonance stroke states beyond its softness, in decibels: the
/// softness its layer value states in [`layer_trim`], and its level against its root's
/// loudest layer in [`level_trims`].
const LAYER_TRIM: f64 = 3.0;

/// The largest trim [`layer_trim`] states, in decibels.
const WIDEST_TRIM: f64 = 31.0;

/// The u16 at [`REC_WINDOW`] a stroke of `bank` and `layer` states: its layer value, as
/// vendor records hold it, and 0 on a release stroke.
fn window(bank: Bank, layer: u8) -> u16 {
    match bank {
        Bank::Release => 0,
        Bank::Attack | Bank::Resonance => u16::from(layer),
    }
}

/// The [`REC_TRIM`] each of `order`'s recordings states, sorted as the directory sorts
/// them: [`level_trims`] in a [`Version::V6`] library, and [`layer_trim`] in a
/// [`Version::V5`] one.
fn trims(rules: &Rules, order: &[&CodedStroke]) -> Result<Vec<i16>, Error> {
    match rules.version {
        Version::V6 => level_trims(order, rules),
        Version::V5 => Ok(order
            .iter()
            .map(|recording| layer_trim(recording.bank, recording.layer))
            .collect()),
    }
}

/// The trim a stroke of `bank` and `layer` states in a [`Version::V5`] library, by its
/// layer value alone.
///
/// Vendor 5.x libraries trim a stroke by about its layer value in decibels. Inferred
/// from specimens; not confirmed on hardware. An attack or resonance stroke is trimmed
/// three decibels more than that, so a root's softer layers play softer than its loud
/// ones by their layer values. A release stroke takes a fixed trim, since its layer
/// value plays no part in selecting it.
fn layer_trim(bank: Bank, layer: u8) -> i16 {
    let decibels = match bank {
        Bank::Release => RELEASE_TRIM,
        Bank::Attack | Bank::Resonance => (f64::from(layer) + LAYER_TRIM).min(WIDEST_TRIM),
    };
    (decibels / Version::V5.trim_step()).round() as i16
}

/// How far under their roots' loudest attack strokes the median of the [`Version::V6`]
/// releases whose balance with their attack is not known is trimmed, in decibels. Chosen
/// by ear on an Electro 7; not confirmed on other instruments.
///
/// ⚠️ A key-off plays at its trim only after a short note, since it follows the note's level
/// at key-up ([`Library::release_level`]). On an Electro 5, two releases trimmed to sit 5.5
/// and 15.5 dB under their attacks played 9.0 and 18.8 dB under the attack at key-up: about
/// 3.4 dB further under than their trims set. Confirmed on hardware (Electro 5). On an
/// Electro 5 a release trimmed 18 dB under played about 35 dB under the note at key-up.
/// Confirmed on hardware. Vendor 6.x libraries, whose release audio is as loud as their
/// attacks', trim their releases about 9 dB over their attacks instead. Inferred from
/// specimens; not confirmed on hardware.
pub const RELEASE_UNDER_ATTACK: f64 = 5.5;

/// The most [`release_under`] lifts a release stroke over its recorded level, in decibels.
/// Chosen by ear on an Electro 7; not confirmed on other instruments. ⚠️ A lift raises the
/// recording's noise too: quiet key-offs lifted 25 to 40 dB brought theirs up with them.
/// Confirmed on hardware.
pub const RELEASE_LIFT: f64 = 24.0;

/// How near its attack [`release_under`] lifts a release stroke, in decibels under it.
pub const RELEASE_NEAREST: f64 = 14.0;

/// How far under its own attack a release recorded `recorded` decibels under it plays:
/// lifted toward [`RELEASE_NEAREST`] under it by at most [`RELEASE_LIFT`]. One recorded
/// nearer than that keeps its level. Scaled with their attack alone, key-offs sat 35 to
/// 57 dB down and could not be heard; up to about 49 dB under played fine. Confirmed on
/// hardware.
pub fn release_under(recorded: f64) -> f64 {
    recorded - (recorded - RELEASE_NEAREST).clamp(0.0, RELEASE_LIFT)
}

/// [`loudness`] of a recording at the codec's rate.
fn level(channels: &[Vec<i16>]) -> Option<f64> {
    let frames = channels.first().map_or(0, Vec::len);
    loudness(channels.len(), frames, codec::RATE, |frame, channel| {
        f64::from(channels[channel][frame])
    })
}

/// How loud audio plays, in decibels over a steady sample of one unit: the most power
/// any 10 ms of its first half second averages, on its louder channel. The audio is
/// `frames` frames of `channels` at `rate`, `sample` giving each frame's sample on each
/// channel. Audio shorter than 10 ms is measured whole, and silence has no level.
///
/// The sums are exact for 16-bit samples, so a recording measures the same whichever
/// way it reaches here.
pub fn loudness(
    channels: usize,
    frames: usize,
    rate: u32,
    sample: impl Fn(usize, usize) -> f64,
) -> Option<f64> {
    let span = frames.min(rate as usize / 2);
    let width = span.min(rate as usize / 100).max(1);
    let loudest = (0..channels)
        .map(|channel| {
            let power = |frame: usize| sample(frame, channel).powi(2);
            let mut sum: f64 = (0..width.min(span)).map(power).sum();
            let mut most = sum;
            for frame in width..span {
                sum += power(frame) - power(frame - width);
                most = most.max(sum);
            }
            most / width as f64
        })
        .fold(0.0, f64::max);
    (loudest > 0.0).then(|| 10.0 * loudest.log10())
}

/// The trims [`build`] states for `order`'s recordings in a [`Version::V6`] library
/// from `rules`, with `order` sorted as the directory sorts them, so that the first of
/// each root and bank is its loudest layer.
///
/// A stroke's playback level is its audio through the instrument's velocity curve, less
/// its trim, plus the library gain; the layer value and threshold do not change it.
/// Confirmed on hardware.
///
/// Releases whose balance with their attack is not known, as releases in files of their
/// own are, share one trim: they keep their levels against each other, as a bass key-off
/// is louder than a treble one, and the median of them sits [`RELEASE_UNDER_ATTACK`]
/// under their roots' loudest attacks. Two recorded 10 dB apart played 9.8 dB apart.
/// Confirmed on hardware (Electro 5). ⚠️ Their audio must share one gain, as
/// [`crate::take::build`] gives it, or the trim sets them apart by their gains.
fn level_trims(order: &[&CodedStroke], rules: &Rules) -> Result<Vec<i16>, Error> {
    let levels = order
        .iter()
        .map(|recording| {
            recording.level.ok_or_else(|| {
                refuse(format!(
                    "{} is silent over its first half second, so it has no level to set \
                     against its root's",
                    describe(recording.root, recording.bank, recording.layer)
                ))
            })
        })
        .collect::<Result<Vec<f64>, Error>>()?;
    let mut loudest: BTreeMap<(u8, u8), (f64, u8)> = BTreeMap::new();
    for (recording, &level) in order.iter().zip(&levels) {
        loudest
            .entry((recording.root, recording.bank.code()))
            .or_insert((level, recording.layer));
    }

    let lift = f64::from(rules.kind.layer_lift()) / 10.0 / 100.0;
    let step = Version::V6.trim_step();
    let unbalanced = |recording: &CodedStroke| {
        recording.bank == Bank::Release && recording.under_attack.is_none()
    };
    // How far each such release sits under its root's loudest attack, and whether it is
    // pitched. Pitched ones count only where no release plays at its own pitch.
    let gaps: Vec<(f64, bool)> = (order.iter().zip(&levels))
        .filter(|(recording, _)| unbalanced(recording))
        .filter_map(|(recording, &level)| {
            let &(reference, _) = loudest.get(&(recording.root, Bank::Attack.code()))?;
            Some((reference - level, recording.shift != 0))
        })
        .collect();
    let own: Vec<f64> = (gaps.iter())
        .filter(|(_, pitched)| !pitched)
        .map(|(gap, _)| *gap)
        .collect();
    let counted = match own.is_empty() {
        true => gaps.iter().map(|(gap, _)| *gap).collect(),
        false => own,
    };
    let shared = LAYER_TRIM + RELEASE_UNDER_ATTACK - median(counted).unwrap_or(0.0);
    let mut tenths = Vec::with_capacity(order.len());
    for (recording, level) in order.iter().zip(levels) {
        let against = match recording.bank {
            Bank::Attack | Bank::Resonance => recording.bank,
            Bank::Release => Bank::Attack,
        };
        let &(reference, loudest_layer) = loudest
            .get(&(recording.root, against.code()))
            .ok_or_else(|| {
                refuse(format!(
                    "{} has no attack stroke at its root to set its level against",
                    describe(recording.root, recording.bank, recording.layer)
                ))
            })?;
        let layer_under =
            |layer: u8| LAYER_TRIM - lift * (f64::from(layer) - f64::from(loudest_layer));
        let trim = match (recording.bank, recording.under_attack) {
            (Bank::Attack | Bank::Resonance, _) => layer_under(recording.layer) + level - reference,
            (Bank::Release, Some(recorded)) => {
                layer_under(recording.layer) + release_under(recorded) + level - reference
            }
            (Bank::Release, None) => shared,
        };
        tenths.push((trim / step).round());
    }

    // A release plays quieter on its own when short of boost; any other stroke turns the
    // library down.
    let on_its_own = |recording: &CodedStroke| recording.bank == Bank::Release;
    let lowest = f64::from(rules.gain) - f64::from(V6_MOST_BOOST);
    let shortfall = order
        .iter()
        .zip(&tenths)
        .filter(|(recording, _)| !on_its_own(recording))
        .fold(0.0, |most, (_, &trim)| f64::max(most, lowest - trim));
    order
        .iter()
        .zip(tenths)
        .map(|(recording, trim)| match on_its_own(recording) {
            true => v6_trim((trim + shortfall).max(lowest)),
            false => v6_trim(trim + shortfall),
        })
        .collect()
}

/// The middle of `values`, or the mean of the middle two; none of none.
pub fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    match values.len() {
        0 => None,
        n if n % 2 == 1 => Some(values[half]),
        _ => Some((values[half - 1] + values[half]) / 2.0),
    }
}

/// `tenths` of a decibel as a [`Version::V6`] trim, refused outside [`Version::trims`].
fn v6_trim(tenths: f64) -> Result<i16, Error> {
    let range = Version::V6.trims();
    if !(f64::from(*range.start())..=f64::from(*range.end())).contains(&tenths) {
        return Err(ParseError::OutOfBounds {
            value: format!("a trim of {tenths} tenths of a decibel"),
            bound: "the trims a 6.x stroke plays".into(),
        }
        .into());
    }
    Ok(tenths as i16)
}

/// The [`REC_THRESHOLD`] each of `order`'s recordings states, sorted as the directory
/// sorts them: [`Version::threshold`] in a [`Version::V6`] library, as vendor libraries
/// state it, and 0 in a [`Version::V5`] library, whose keys ignore the byte.
fn thresholds(order: &[&CodedStroke], version: Version) -> Vec<u8> {
    let mut previous: Option<(u8, Bank, u8)> = None;
    order
        .iter()
        .map(|recording| {
            let louder = previous
                .filter(|&(root, bank, _)| (root, bank) == (recording.root, recording.bank))
                .map(|(_, _, layer)| layer);
            previous = Some((recording.root, recording.bank, recording.layer));
            match version {
                Version::V5 => 0,
                Version::V6 => version.threshold(louder, recording.layer) as u8,
            }
        })
        .collect()
}

/// What [`resample`] produced.
pub struct Resampled {
    /// One vector per channel at [`codec::RATE`].
    pub channels: Vec<Vec<i16>>,
    /// The loop, in frames of `channels`.
    pub sustain: Option<Loop>,
    /// Samples the filter put outside `i16`, saturated to fit.
    pub clipped: usize,
}

/// Resample 16-bit PCM at `rate`, interleaved by channel, onto the stroke lattice, with
/// the loop `held` its WAV states.
///
/// The tap bank is [`nsmp`](crate::formats::nsmp::kernel)'s and the lattice is
/// `t(f) = rate·f / RATE`. Audio already at [`codec::RATE`] passes through untouched,
/// because the bank interpolates and would filter the source for nothing at a ratio of
/// one.
///
/// The kernel's cutoff follows the rates: a source faster than [`codec::RATE`] is
/// band-limited to the lattice's Nyquist frequency, and a slower one keeps its whole
/// band.
///
/// A held note plays what the source's loop, written out pass after pass, resamples to.
/// For that the whole stroke is retuned by under half a cent, a very short loop comes back
/// as several passes of itself, and the loop starts a few frames into the source's. Audio
/// after the loop's end is never read: the loop plays on there. A loop that runs past the
/// audio is refused.
///
/// The lattice length follows the rate the source declares. A source that would
/// stretch past the frame count a stroke can state is refused before anything is
/// allocated.
pub fn resample(
    samples: &[i16],
    channels: usize,
    rate: u32,
    held: Option<wav::Loop>,
) -> Result<Resampled, Error> {
    if channels == 0 || rate == 0 || !samples.len().is_multiple_of(channels) {
        return Err(ParseError::OutOfBounds {
            value: format!(
                "{} sample(s) of {channels} channel(s) at {rate} Hz",
                samples.len()
            ),
            bound: "whole frames of at least one channel at a positive rate".into(),
        }
        .into());
    }
    let frames = samples.len() / channels;
    let (num, den, sustain) = match held {
        Some(held) => {
            if held.end as usize >= frames {
                return Err(refuse(format!(
                    "the loop from frame {} to {} runs past the audio's {frames} frame(s)",
                    held.start, held.end
                )));
            }
            let (num, den, sustain) = looped_lattice(held, rate)?;
            (num, den, Some(sustain))
        }
        None => (rate, codec::RATE, None),
    };
    let stretched = frames as u128 * u128::from(den) / u128::from(num);
    let fields = usize::try_from(stretched)
        .ok()
        .filter(|&fields| u32::try_from(fields).is_ok())
        .ok_or_else(|| ParseError::OutOfBounds {
            value: format!("{frames} frame(s) at {rate} Hz, which is {stretched} on the lattice"),
            bound: "the u32 frame count a stroke record holds".into(),
        })?;
    let (samples, fields) = match (held, sustain) {
        (Some(held), Some(sustain)) => {
            let fields = fields.max(sustain.end() as usize);
            let read = fields as u128 * u128::from(num) / u128::from(den);
            let read = read as usize + kernel::REACH + 1;
            (Cow::Owned(held.playing_on(samples, channels, read)), fields)
        }
        _ => (Cow::Borrowed(samples), fields),
    };
    if rate == codec::RATE {
        let mut lanes = vec![Vec::new(); channels];
        for (i, &sample) in samples[..fields * channels].iter().enumerate() {
            lanes[i % channels].push(sample);
        }
        return Ok(Resampled {
            channels: lanes,
            sustain,
            clipped: 0,
        });
    }

    let kernel = kernel::Kernel::new(num, den);
    let mut clipped = 0;
    let mut lanes = Vec::with_capacity(channels);
    for channel in 0..channels {
        let lane: Vec<i16> = samples
            .iter()
            .skip(channel)
            .step_by(channels)
            .copied()
            .collect();
        let mut out = try_with_capacity(fields, "frame(s)")?;
        out.extend(
            (0..fields).map(|f| predictor::saturate_i16(kernel.field(&lane, f), &mut clipped)),
        );
        lanes.push(out);
    }
    Ok(Resampled {
        channels: lanes,
        sustain,
        clipped,
    })
}

/// The first thing about `recording` alone a library cannot state.
fn check_recording(recording: &Recording) -> Result<(), Error> {
    let what = describe(recording.root, recording.bank, recording.layer);
    let channels = recording.channels.len();
    if !(1..=2).contains(&channels) {
        return Err(ParseError::OutOfBounds {
            value: format!("{channels} channels"),
            bound: "1 or 2, which is what a library states".into(),
        }
        .into());
    }
    midi_key("root", recording.root)?;
    let frames = recording.channels[0].len();
    if recording.channels.iter().any(|c| c.len() != frames) {
        return Err(refuse(format!(
            "{what} has channels of unequal length; a frame is one sample of each"
        )));
    }
    if frames == 0 {
        return Err(refuse(format!("{what} has no frames")));
    }
    match (recording.sustain, recording.bank) {
        (Some(_), Bank::Release) => Err(refuse(format!(
            "{what} has a loop; a release stroke plays once"
        ))),
        (Some(sustain), _) if sustain.end() as usize > frames => Err(refuse(format!(
            "{what} loops from frame {} to {}, past its {frames} frame(s)",
            sustain.start(),
            sustain.end()
        ))),
        (Some(sustain), _) if (sustain.length() as usize) < SHORTEST_LOOP => Err(refuse(format!(
            "{what} loops over {} frame(s), fewer than the {SHORTEST_LOOP} a loop \
                 needs to restate the {SEEDS} before its start",
            sustain.length()
        ))),
        _ => Ok(()),
    }
}

/// The channel count the strokes agree on, or the first thing about them together a
/// library cannot state.
fn check_recordings(strokes: &[CodedStroke]) -> Result<u16, Error> {
    let Some(first) = strokes.first() else {
        return Err(refuse(
            "a library with no recordings at all has nothing to play",
        ));
    };
    let channels = first.channels;
    let mut seen = BTreeSet::new();
    for stroke in strokes {
        let what = describe(stroke.root, stroke.bank, stroke.layer);
        if stroke.channels != channels {
            return Err(refuse(format!(
                "{what} has {} channel(s) where another has {channels}; one library plays \
                 one channel count",
                stroke.channels
            )));
        }
        if !seen.insert((stroke.root, stroke.bank.code(), stroke.layer)) {
            return Err(refuse(format!(
                "{what} is recorded twice; a root's layers are numbered within one bank"
            )));
        }
    }
    Ok(channels)
}

/// Refuse a recording whose layer value no velocity selects in a `version` library.
fn check_layers(strokes: &[CodedStroke], version: Version) -> Result<(), Error> {
    let highest = version.highest_played_layer();
    match strokes.iter().find(|r| r.layer > highest) {
        Some(stroke) => Err(refuse(format!(
            "{} states a layer value no velocity selects; {highest} is the largest a key \
             of a {version} library ever sounds",
            describe(stroke.root, stroke.bank, stroke.layer)
        ))),
        None => Ok(()),
    }
}

fn describe(root: u8, bank: Bank, layer: u8) -> String {
    format!("root {root} {bank} layer {layer}")
}

fn refuse(what: impl Into<String>) -> Error {
    ParseError::AssertFail(what.into()).into()
}

/// The root each key plays: its own where that is one of `attacks`, the roots with an
/// attack stroke, and otherwise the lowest root the key sits no more than a semitone
/// above. A key more than a semitone above the highest root is left uncovered.
///
/// That root may have no attack stroke, and an Electro 5 plays nothing at a key routed
/// to one. Confirmed on hardware: an Electro 5 played each key at the pitch this map
/// gives. No other model was tried.
fn key_map(roots: &BTreeSet<u8>, attacks: &BTreeSet<u8>) -> [u8; NOTES] {
    let mut map = [UNCOVERED; NOTES];
    for (key, slot) in map.iter_mut().enumerate() {
        let key = key as u8;
        let own = attacks.contains(&key).then_some(key);
        if let Some(root) = own.or_else(|| roots.range(key.saturating_sub(1)..).next().copied()) {
            *slot = root;
        }
    }
    map
}

/// One stroke's blocks, and what its record has to say about them.
struct Coded {
    audio: Vec<u8>,
    /// Frames the blocks own between them.
    owned: usize,
    /// The frame each block starts at.
    starts: Vec<usize>,
}

/// Where one block sits and what its header will say.
#[derive(Debug, Clone, Copy)]
struct Placed {
    at: usize,
    order: u8,
    width: u8,
}

/// Code whole blocks over `target` frames of `source` (one vector per channel) and
/// report the frames they own, which is never fewer than `target`.
///
/// Each block is capped at what `target` has left to own, and when the blocks land
/// exactly on `target` that is the stroke. When the remainder is shorter than
/// [`shortest_block`], no width's block fits it, so the stroke is laid out again with
/// no cap, reading the source as silent past its end, and ends at the first block to
/// reach `target`. Anything it owns past `target` is silence.
fn code(source: &[Vec<i16>], seeds: &[[i16; SEEDS]; 2], target: usize) -> Result<Coded, Error> {
    let channels = source.len();
    let block = block_bytes(channels as u16);
    let counts = frame_counts(block, channels);
    let widest = counts[usize::from(MIN_WIDTH)];
    let total = target
        .checked_add(widest)
        .and_then(|total| total.checked_mul(channels).map(|_| total))
        .ok_or_else(|| refuse("a stroke longer than this platform can address"))?;
    let planes = planes(source, seeds, total)?;

    let mut placed = lay_capped(&planes, channels, &counts, target);
    if placed.is_empty() || owned_by(&placed, &counts) != target {
        placed = lay_uncapped(&planes, channels, &counts, target);
    }

    let mut audio = Vec::new();
    for block_at in &placed {
        let frames = counts[usize::from(block_at.width)];
        let span = block_at.at * channels..(block_at.at + frames) * channels;
        let peak = planes[0][span.clone()]
            .iter()
            .map(|&v| i64::from(v).abs())
            .max()
            .unwrap_or(0);
        pack(
            &mut audio,
            block_at.order,
            block_at.width,
            attenuation(peak),
            &planes[usize::from(block_at.order)][span],
            block,
        );
    }
    Ok(Coded {
        audio,
        owned: owned_by(&placed, &counts),
        starts: placed.iter().map(|b| b.at).collect(),
    })
}

/// Frames a layout owns between its blocks.
fn owned_by(placed: &[Placed], counts: &[usize; WIDTHS]) -> usize {
    placed
        .last()
        .map_or(0, |b| b.at + counts[usize::from(b.width)] - OVERLAP)
}

/// Blocks over the frames from zero, each capped at what `target` has left to own.
///
/// They land exactly on `target` or stop short of it by less than [`shortest_block`].
fn lay_capped(
    planes: &[Vec<i32>],
    channels: usize,
    counts: &[usize; WIDTHS],
    target: usize,
) -> Vec<Placed> {
    let shortest = shortest_block(counts);
    let mut out = Vec::new();
    let mut at = 0usize;
    while target - at >= shortest {
        let block = place(planes, at, channels, counts, Some(target - at));
        at += counts[usize::from(block.width)] - OVERLAP;
        out.push(block);
    }
    out
}

/// Blocks over the frames from zero with nothing capping their length, up to and
/// including the first one whose frames reach `target`.
///
/// A capped search over the frames these own admits every one of them, since each is
/// no longer than what is left when it starts. It therefore lays out the same blocks
/// and lands exactly on that count, so the stroke codes again unchanged.
fn lay_uncapped(
    planes: &[Vec<i32>],
    channels: usize,
    counts: &[usize; WIDTHS],
    target: usize,
) -> Vec<Placed> {
    let mut out = Vec::new();
    let mut at = 0usize;
    loop {
        let block = place(planes, at, channels, counts, None);
        at += counts[usize::from(block.width)] - OVERLAP;
        out.push(block);
        if at >= target {
            return out;
        }
    }
}

/// The block starting at frame `at`, `room` being what the stroke has left to own.
fn place(
    planes: &[Vec<i32>],
    at: usize,
    channels: usize,
    counts: &[usize; WIDTHS],
    room: Option<usize>,
) -> Placed {
    let (order, width) = choose(planes, at, channels, counts, room)
        .expect("order zero states a sample outright, which always fits sixteen bits");
    Placed { at, order, width }
}

/// Frames owned by the shortest block a header can declare, the one with the widest
/// field. It is the smallest remainder a capped search can still fill.
fn shortest_block(counts: &[usize; WIDTHS]) -> usize {
    counts[usize::from(MAX_WIDTH)] - OVERLAP
}

/// Frames a block of each candidate width carries, the overlap included.
fn frame_counts(block: usize, channels: usize) -> [usize; WIDTHS] {
    let mut out = [0; WIDTHS];
    for width in MIN_WIDTH..=MAX_WIDTH {
        out[usize::from(width)] = codec::block_frames(width, block, channels);
    }
    out
}

/// `Δ^order` of the covered frames for every order a header can declare, each
/// interleaved by channel the way a block emits them and read as silent past the
/// source's end.
fn planes(
    source: &[Vec<i16>],
    seeds: &[[i16; SEEDS]; 2],
    total: usize,
) -> Result<Vec<Vec<i32>>, Error> {
    let channels = source.len();
    let sample = |channel: usize, n: isize| -> i64 {
        match usize::try_from(n) {
            Ok(n) => i64::from(source[channel].get(n).copied().unwrap_or(0)),
            Err(_) => i64::from(seeds[channel][(SEEDS as isize + n) as usize]),
        }
    };
    let mut out = Vec::with_capacity(MAX_ORDER + 1);
    for order in 0..=MAX_ORDER {
        let mut plane = try_zeroed(total * channels, "residual(s)")?;
        for n in 0..total {
            for channel in 0..channels {
                let acc: i64 = predictor::DIFFERENCE[order]
                    .iter()
                    .enumerate()
                    .map(|(j, &c)| c * sample(channel, n as isize - j as isize))
                    .sum();
                plane[n * channels + channel] = acc as i32;
            }
        }
        out.push(plane);
    }
    Ok(out)
}

/// The `(order, width)` a block starting at frame `at` declares.
///
/// `owned_left` caps a block's owned frames at what the stroke has left to own. The
/// narrowest width gives the longest block, so the cap rules out the narrowest widths
/// first. A cap of [`shortest_block`] leaves only the widest, which order zero always
/// reaches, so a cap at least that large always names a block. `None` lifts the cap,
/// for a last block that reaches past the source.
fn choose(
    planes: &[Vec<i32>],
    at: usize,
    channels: usize,
    counts: &[usize; WIDTHS],
    owned_left: Option<usize>,
) -> Option<(u8, u8)> {
    let mut best: Option<(u8, u8)> = None;
    for (order, plane) in planes.iter().enumerate() {
        let mut lo = 0i32;
        let mut hi = 0i32;
        let mut scanned = at;
        let mut narrowest = None;
        // Wider fields mean shorter blocks, so walking widths down grows the window a
        // step at a time, and the range the residuals need only grows.
        for width in (MIN_WIDTH..=MAX_WIDTH).rev() {
            let frames = counts[usize::from(width)];
            for &value in &plane[scanned * channels..(at + frames) * channels] {
                lo = lo.min(value);
                hi = hi.max(value);
            }
            scanned = at + frames;
            let bound = 1i32 << (width - 1);
            if lo < -bound || hi >= bound {
                break;
            }
            if owned_left.is_none_or(|left| frames - OVERLAP <= left) {
                narrowest = Some(width);
            }
        }
        if let Some(width) = narrowest {
            if best.is_none_or(|(_, reached)| width < reached) {
                best = Some((order as u8, width));
            }
        }
    }
    best
}

/// Append one block: the header word, then the residuals as `width`-bit two's
/// complement fields low-bit-first, then zero to the block's length.
fn pack(out: &mut Vec<u8>, order: u8, width: u8, stat: u8, residuals: &[i32], block: usize) {
    let start = out.len();
    let header = (u16::from(stat) << 8) | (u16::from(order) << 5) | u16::from(width);
    out.extend_from_slice(&header.to_be_bytes());
    let mask = (1u64 << width) - 1;
    let mut reservoir = 0u64;
    let mut held = 0u32;
    for &value in residuals {
        reservoir |= (i64::from(value) as u64 & mask) << held;
        held += u32::from(width);
        while held >= 16 {
            out.extend_from_slice(&((reservoir & 0xffff) as u16).to_be_bytes());
            reservoir >>= 16;
            held -= 16;
        }
    }
    if held > 0 {
        out.extend_from_slice(&((reservoir & 0xffff) as u16).to_be_bytes());
    }
    out.resize(start + block, 0);
}

/// The header's high byte: how far a block's loudest frame sits below [`FULL_SCALE`],
/// in dB, rounded to a whole one and clamped to `0..=100`.
///
/// A silent block declares 100, where a peak of one declares 78. Inferred from specimens;
/// not confirmed on hardware.
fn attenuation(peak: i64) -> u8 {
    if peak == 0 {
        return 100;
    }
    let db = -20.0 * (peak as f64 / FULL_SCALE).log10();
    (db + 0.5).floor().clamp(0.0, 100.0) as u8
}

/// The four seeds a new recording declares, oldest first: a zero, then the recording's
/// own first three frames.
///
/// Vendor strokes carry the four frames before the recording, the oldest of them zero.
/// A new recording has no frames before it. For one that starts in silence, these
/// seeds are zeros, as the vendor's would be. Inferred from specimens; not confirmed on
/// hardware.
fn seeds_for(source: &[Vec<i16>]) -> [[i16; SEEDS]; 2] {
    let mut out = [[0i16; SEEDS]; 2];
    for (channel, group) in source.iter().zip(out.iter_mut()) {
        for (i, slot) in group.iter_mut().skip(1).enumerate() {
            *slot = channel.get(i).copied().unwrap_or(0);
        }
    }
    out
}

/// `stated` with everything the audio decides written over it, and `marks`.
///
/// The block index at `+0x2c` is the block holding the loop's start.
fn record(
    stated: &[u8; RECORD],
    coded: &Coded,
    bank: u8,
    layer: u8,
    seeds: &[[i16; SEEDS]; 2],
    marks: [u32; MARKS],
) -> Result<[u8; RECORD], Error> {
    let owned = u32::try_from(coded.owned).map_err(|_| ParseError::OutOfBounds {
        value: format!("{} frames", coded.owned),
        bound: "the u32 frame count a stroke record holds".into(),
    })?;
    let blocks = u16::try_from(coded.starts.len()).map_err(|_| ParseError::OutOfBounds {
        value: format!("{} blocks", coded.starts.len()),
        bound: "the u16 block count a stroke record holds".into(),
    })?;

    let mut out = *stated;
    out[REC_BANK] = bank;
    out[REC_LAYER] = layer;
    put32(&mut out, REC_FRAMES, owned);
    put16(&mut out, REC_BLOCKS, blocks);
    for (channel, group) in seeds.iter().enumerate() {
        for (i, seed) in group.iter().enumerate() {
            let at = REC_SEEDS + (channel * SEEDS + i) * 2;
            put16(&mut out, at, *seed as u16);
        }
    }

    for (mark, value) in marks.into_iter().enumerate() {
        put32(&mut out, REC_MARKS + mark * 4, value);
    }
    let holding = coded
        .starts
        .iter()
        .rposition(|&start| start as u64 <= u64::from(marks[0]))
        .unwrap_or(0);
    put16(&mut out, REC_MARK_BLOCK, holding as u16);
    Ok(out)
}

/// The marks `sustain` states over blocks starting at `starts`: the loop's start and
/// length, then the first frame of the block holding the start and of the next block,
/// which is `owned` past the last. All zero without a loop.
fn loop_marks(sustain: Option<Loop>, starts: &[usize], owned: usize) -> [u32; MARKS] {
    let Some(sustain) = sustain else {
        return [0; MARKS];
    };
    let holding = starts
        .iter()
        .rposition(|&start| start as u64 <= u64::from(sustain.start()))
        .unwrap_or(0);
    let first = |block: usize| starts.get(block).map_or(owned, |&start| start) as u32;
    [
        sustain.start(),
        sustain.length(),
        first(holding),
        first(holding + 1),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::npno::{be16, be32, Piano, DECAYS};

    /// A decaying tone, which is the shape the coder's width search is built for.
    fn tone(frames: usize, hertz: f64, channels: usize) -> Vec<Vec<i16>> {
        (0..channels)
            .map(|c| {
                (0..frames)
                    .map(|n| {
                        let t = n as f64 / f64::from(codec::RATE);
                        let envelope = (-3.0 * t).exp() * (1.0 - (-400.0 * t).exp());
                        let phase = std::f64::consts::TAU * hertz * (c as f64 * 0.01 + 1.0) * t;
                        (9000.0 * envelope * phase.sin()) as i16
                    })
                    .collect()
            })
            .collect()
    }

    fn one(root: u8, bank: Bank, layer: u8, channels: Vec<Vec<i16>>) -> Recording {
        Recording {
            root,
            bank,
            layer,
            channels,
            sustain: None,
            under_attack: None,
            shift: 0,
        }
    }

    /// Build a library from `recordings`, write it, and read it back.
    fn round_trip(recordings: &[Recording]) -> Piano {
        let built = build(
            &Rules::new(Version::V5, Kind::Grand),
            &Options::new("Synth").variant("Test"),
            recordings,
        )
        .unwrap();
        let bytes = {
            let piano = built.to_piano().unwrap();
            let mut out = std::io::Cursor::new(Vec::new());
            piano.write_to(&mut out).unwrap();
            out.into_inner()
        };
        Piano::read_from(&mut std::io::Cursor::new(bytes)).unwrap()
    }

    /// The frames the blocks of `stroke` own, read off their headers: every block owns
    /// its frame count less the overlap it restates.
    fn owned_by_headers(stroke: &Stroke<'_>, channels: u16) -> u32 {
        let block = block_bytes(channels);
        stroke
            .audio()
            .chunks_exact(block)
            .map(|header| {
                let width = header[1] & 0x1f;
                (codec::block_frames(width, block, usize::from(channels)) - OVERLAP) as u32
            })
            .sum()
    }

    /// A built library written straight from its strokes is the file its piano writes.
    #[test]
    fn a_library_written_from_its_strokes_is_its_piano_s_file() {
        let recordings = [
            one(48, Bank::Attack, 0, tone(9_000, 130.0, 2)),
            one(60, Bank::Attack, 0, tone(12_000, 262.0, 2)),
            one(60, Bank::Release, 0, tone(3_000, 262.0, 2)),
        ];
        let rules = Rules::new(Version::V6, Kind::Grand);
        let built = build(&rules, &Options::new("Synth"), &recordings).unwrap();
        let mut piano = std::io::Cursor::new(Vec::new());
        built.to_piano().unwrap().write_to(&mut piano).unwrap();
        let mut direct = std::io::Cursor::new(Vec::new());
        built.write_to(&mut direct).unwrap();
        assert!(direct.into_inner() == piano.into_inner(), "the same file");
    }

    /// A stroke holds whole blocks and states every frame of its recording, with less
    /// than one block past it.
    #[test]
    fn a_built_stroke_states_every_frame_and_less_than_a_block_more() {
        let source = tone(20_000, 220.0, 2);
        let piano = round_trip(&[one(60, Bank::Attack, 0, source.clone())]);
        let library = piano.library().unwrap();
        assert_eq!(library.name(), ("Synth".into(), "Test".into()));
        assert_eq!(library.channels(), 2);

        let stroke = &library.strokes()[0];
        let longest = codec::block_frames(MIN_WIDTH, library.block_bytes(), 2) - OVERLAP;
        let padding = (stroke.frames() as usize)
            .checked_sub(source[0].len())
            .unwrap_or_else(|| {
                panic!(
                    "the stroke states {} frames of a {} frame recording",
                    stroke.frames(),
                    source[0].len()
                )
            });
        assert!(
            padding < longest,
            "the stroke states {padding} frames past the recording, a whole block or more"
        );
    }

    /// Wherever a recording ends against the block grid, the stroke states every frame,
    /// and the frame count its record states is the one its blocks own.
    #[test]
    fn a_recording_of_any_length_codes_to_a_stroke_that_holds_it() {
        for frames in [
            1, 63, 64, 65, 445, 446, 447, 509, 891, 892, 893, 1_102, 2_658,
        ] {
            for channels in [1u16, 2] {
                let source = tone(frames, 262.0, usize::from(channels));
                let piano = round_trip(&[one(60, Bank::Attack, 0, source)]);
                let library = piano.library().unwrap();
                let stroke = &library.strokes()[0];
                let what = format!("{frames} frame(s) over {channels} channel(s)");
                assert!(
                    stroke.frames() as usize >= frames,
                    "{what}: the stroke states {}",
                    stroke.frames()
                );
                assert_eq!(
                    stroke.frames(),
                    owned_by_headers(stroke, channels),
                    "{what}: the record and the blocks disagree"
                );
            }
        }
    }

    #[test]
    fn the_directory_orders_strokes_by_root_then_bank_then_layer() {
        let short = tone(6_000, 300.0, 1);
        let piano = round_trip(&[
            one(72, Bank::Attack, 0, short.clone()),
            one(60, Bank::Release, 0, short.clone()),
            one(60, Bank::Attack, 4, short.clone()),
            one(60, Bank::Attack, 0, short.clone()),
        ]);
        let library = piano.library().unwrap();
        let seen: Vec<(u8, Option<Bank>, u8)> = library
            .strokes()
            .iter()
            .map(|s| (s.root, s.bank(), s.layer()))
            .collect();
        assert_eq!(
            seen,
            [
                (60, Some(Bank::Attack), 0),
                (60, Some(Bank::Attack), 4),
                (60, Some(Bank::Release), 0),
                (72, Some(Bank::Attack), 0),
            ]
        );
    }

    /// The default spread decides which velocities reach which layer, so its values are
    /// the contract: 20 a layer in 6.x, spanning at least 50 and at most 100, and a
    /// fifth of that in 5.x.
    #[test]
    fn the_default_layer_values_step_20_a_layer_between_spans_of_50_and_100() {
        let spread = |layers, version| {
            (0..layers)
                .map(|i| layer_value(i, layers, version))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            spread(1, Version::V6),
            vec![0],
            "a lone layer plays at every velocity"
        );
        assert_eq!(spread(2, Version::V6), vec![0, 50]);
        assert_eq!(spread(3, Version::V6), vec![0, 25, 50]);
        assert_eq!(spread(4, Version::V6), vec![0, 20, 40, 60]);
        assert_eq!(spread(6, Version::V6), vec![0, 20, 40, 60, 80, 100]);
        assert_eq!(
            spread(9, Version::V6),
            vec![0, 13, 25, 38, 50, 63, 75, 88, 100]
        );

        assert_eq!(spread(1, Version::V5), vec![0]);
        assert_eq!(spread(2, Version::V5), vec![0, 10]);
        assert_eq!(spread(3, Version::V5), vec![0, 5, 10]);
        assert_eq!(spread(6, Version::V5), vec![0, 4, 8, 12, 16, 20]);
        assert_eq!(spread(9, Version::V5), vec![0, 3, 5, 8, 10, 13, 15, 18, 20]);
        assert_eq!(
            layer_value(9, 9, Version::V5),
            20,
            "an index past the last is the last"
        );
        assert_eq!(layer_value(0, 0, Version::V5), 0);
    }

    /// A layer value is a field of the record, not a position in the directory, so a
    /// written library keeps each stroke's value.
    #[test]
    fn a_written_library_keeps_the_layer_value_every_stroke_states() {
        let short = tone(6_000, 300.0, 1);
        let piano = round_trip(&[
            one(60, Bank::Attack, 0, short.clone()),
            one(60, Bank::Attack, 6, short.clone()),
            one(60, Bank::Attack, 12, short),
        ]);
        let library = piano.library().unwrap();
        let values: Vec<u8> = library.strokes().iter().map(|s| s.layer()).collect();
        assert_eq!(values, [0, 6, 12]);
    }

    /// The frame each of `stroke`'s blocks starts at, read off the block headers: every
    /// block owns its frame count less the overlap it restates.
    fn block_starts(stroke: &Stroke<'_>, channels: u16) -> Vec<u32> {
        let block = block_bytes(channels);
        let mut at = 0;
        stroke
            .audio()
            .chunks_exact(block)
            .map(|header| {
                let start = at;
                let width = header[1] & 0x1f;
                at += (codec::block_frames(width, block, usize::from(channels)) - OVERLAP) as u32;
                start
            })
            .collect()
    }

    /// A looped stroke ends with the block holding the loop's end, and states the loop
    /// and the blocks around its start the way vendor strokes do.
    #[test]
    fn a_looped_stroke_ends_on_its_loop_and_marks_the_blocks_around_its_start() {
        for channels in [1u16, 2] {
            let mut source = tone(30_000, 220.0, usize::from(channels));
            for channel in &mut source {
                channel[25_000..].fill(1234);
            }
            let sustain = Loop::new(14_321, 7_000).unwrap();
            let mut looped = one(60, Bank::Attack, 0, source.clone());
            looped.sustain = Some(sustain);
            let piano = round_trip(&[looped]);
            let library = piano.library().unwrap();
            let stroke = &library.strokes()[0];

            let end = sustain.end();
            let starts = block_starts(stroke, channels);
            let last = *starts.last().unwrap();
            assert!(
                (last..stroke.frames()).contains(&end),
                "the stroke ends with the block holding the loop's end {end}: blocks from \
                 {last} to {}",
                stroke.frames()
            );

            let holding = starts.iter().rposition(|&s| s <= sustain.start()).unwrap();
            let marks: Vec<u32> = (0..MARKS)
                .map(|m| be32(stroke.record(), REC_MARKS + m * 4))
                .collect();
            let next = starts.get(holding + 1).copied().unwrap_or(stroke.frames());
            assert_eq!(
                marks,
                [14_321, 7_000, starts[holding], next],
                "{channels} channel(s)"
            );
            assert_eq!(usize::from(be16(stroke.record(), REC_MARK_BLOCK)), holding);
            assert_eq!(stroke.sustain(), Some(sustain));
        }
    }

    /// The instrument keeps the predictor's history across the jump from a loop's end to
    /// its start, so a looped source ends on the history its start is decoded with: the
    /// frames before it, or the record's seeds for a loop that starts at the beginning.
    #[test]
    fn a_loop_ends_on_the_history_its_start_is_decoded_with() {
        for (channels, start) in [(1usize, 9_000u32), (2, 9_000), (1, 0), (2, 2)] {
            let source = tone(20_000, 196.0, channels);
            let seeds = seeds_for(&source);
            let sustain = Loop::new(start, 4_500).unwrap();
            let coded = looped(&source, &seeds, sustain);
            let (start, end) = (start as usize, start as usize + 4_500);
            for (lane, seeds) in coded.iter().zip(seeds) {
                let history: Vec<i16> = seeds.iter().chain(lane).copied().collect();
                assert_eq!(
                    history[end..end + SEEDS],
                    history[start..start + SEEDS],
                    "{channels} channel(s), loop from {start}: the history at the loop's end"
                );
            }
        }
    }

    /// A loop that runs past the recording's end, one too short to restate the history
    /// before its start, or one on a release stroke, which plays once, is refused before
    /// anything is coded.
    #[test]
    fn a_loop_a_stroke_cannot_play_is_refused() {
        let short = tone(6_000, 300.0, 1);
        let cases = [
            (
                Bank::Attack,
                Loop::new(5_000, 1_001),
                "past its 6000 frame(s)",
            ),
            (Bank::Attack, Loop::new(100, 7), "fewer than the 8"),
            (
                Bank::Release,
                Loop::new(0, 1_000),
                "a release stroke plays once",
            ),
        ];
        for (bank, sustain, reason) in cases {
            let mut recording = one(60, bank, 0, short.clone());
            recording.sustain = sustain;
            let error = build(&Rules::default(), &Options::new("L"), &[recording])
                .expect_err("expected a refusal")
                .to_string();
            assert!(error.contains(reason), "want {reason:?}, got {error}");
        }
    }

    #[test]
    fn a_name_check_name_accepts_builds_and_one_it_refuses_does_not() {
        use crate::formats::npno::{check_name, fitted_name, NameRefusal};
        let rules = Rules::new(Version::V6, Kind::Grand);
        let strokes = [one(60, Bank::Attack, 0, tone(6_000, 300.0, 1))];
        let builds = |name: &str| build(&rules, &Options::new(name), &strokes).is_ok();
        let most = "x".repeat(30);
        for name in [most.as_str(), "Grand 2", "Flgel"] {
            assert!(check_name(name).is_ok() && builds(name), "{name}");
        }
        let longer = "x".repeat(31);
        for name in [longer.as_str(), "Grand #2", "Flügel"] {
            assert!(check_name(name).is_err() && !builds(name), "{name}");
        }
        assert_eq!(
            check_name(&longer),
            Err(NameRefusal::TooLong {
                bytes: 31,
                most: 30
            })
        );
        assert_eq!(check_name("Grand #2"), Err(NameRefusal::Refuses('#')));
        assert_eq!(check_name("Flügel"), Err(NameRefusal::Refuses('ü')));
        assert_eq!(fitted_name("Grand #2"), "Grand 2");
        assert_eq!(fitted_name("Flügel"), "Flgel");
        assert_eq!(
            fitted_name(&"Flügel ".repeat(6)),
            "Flgel Flgel Flgel Flgel Flgel "
        );
    }

    /// A held loop fades as a vendor loop of the library's kind does: a grand's 5.2 dB/s
    /// at middle C, doubling every 30 semitones up the keyboard. A stroke that never
    /// loops states no fade, and a fade of 0 holds every loop.
    #[test]
    fn a_rule_written_loop_fades_faster_up_the_keyboard() {
        let short = tone(6_000, 300.0, 1);
        let looped = |root| {
            let mut recording = one(root, Bank::Attack, 0, short.clone());
            recording.sustain = Loop::new(2_000, 3_000);
            recording
        };
        let recordings = [
            looped(30),
            looped(60),
            looped(90),
            one(72, Bank::Attack, 0, short.clone()),
        ];
        let fades = |rules| {
            let built = build(&rules, &Options::new("L"), &recordings).unwrap();
            built
                .strokes()
                .iter()
                .map(|s| (s.root, LADDER_UNITY - s.decay()))
                .collect::<Vec<_>>()
        };
        // At 0.024 dB/s per unit: 5.2 dB/s is 217 units, 2.6 is 108, 10.4 is 433.
        assert_eq!(
            fades(Rules::new(Version::V6, Kind::Grand)),
            [(30, 108), (60, 217), (72, LADDER_UNITY), (90, 433)]
        );
        let held = Rules {
            loop_fade: 0,
            ..Rules::new(Version::V6, Kind::Grand)
        };
        assert_eq!(fades(held), [(30, 0), (60, 0), (72, LADDER_UNITY), (90, 0)]);
    }

    /// Rules that do not decay state no fade from note-on on any stroke, on any kind:
    /// a key-off keeps its recorded tail.
    #[test]
    fn rules_that_do_not_decay_hold_an_attack_and_a_release() {
        for kind in Kind::ALL {
            let rules = Rules {
                decays: false,
                ..Rules::new(Version::V6, kind)
            };
            assert_eq!(rules.held_fade(Bank::Attack, 60), 0.0, "{kind:?}");
            assert_eq!(rules.held_fade(Bank::Resonance, 30), 0.0, "{kind:?}");
            assert_eq!(rules.held_fade(Bank::Release, 60), 0.0, "{kind:?}");
        }
        let decaying = Rules::new(Version::V6, Kind::Grand);
        assert!(decaying.held_fade(Bank::Attack, 60) > 0.0);
        assert_eq!(decaying.held_fade(Bank::Release, 60), RELEASE_DECAY);
    }

    /// The fastest fade a caller can state, on the top key of every kind's curve, still
    /// leaves a coefficient between silence and unity.
    #[test]
    fn the_fastest_loop_fade_fits_its_field_on_every_kind() {
        for kind in Kind::ALL {
            let rules = Rules {
                loop_fade: u16::MAX,
                ..Rules::new(Version::V6, kind)
            };
            let decay = loop_decay(&rules, 127);
            assert!(decay > 0 && decay < LADDER_UNITY, "{kind:?}: {decay:#x}");
        }
    }

    /// The loop `found` comes back as from 10,000 silent frames at `rate`.
    fn moved(found: wav::Loop, rate: u32) -> Result<Loop, Error> {
        let made = resample(&[0i16; 10_000], 1, rate, Some(found))?;
        assert!(made.sustain.unwrap().end() as usize <= made.channels[0].len());
        Ok(made.sustain.unwrap())
    }

    /// A WAV's loop counts the last frame as part of the loop. At the lattice's rate it
    /// keeps its frames exactly. From another it starts after the 14 frames the kernel
    /// reads back and four more, and lasts the whole number of lattice frames whose ratio
    /// to its own is nearest the rates'.
    #[test]
    fn a_wav_loop_moves_onto_the_lattice_with_its_frames() {
        let at = |start, end| wav::Loop::forward(start, end);
        let on = |start, length| Loop::new(start, length).unwrap();
        assert_eq!(moved(at(100, 199), codec::RATE).unwrap(), on(100, 100));
        // 3,000 frames are 2,381.09 on the lattice, and frame 1,014 is 804.78.
        assert_eq!(moved(at(1_000, 3_999), 44_100).unwrap(), on(809, 2_381));
        // 3,499 frames are 2,551.5 to a hair under: 2,552 is the nearer ratio.
        assert_eq!(moved(at(0, 3_498), 48_000).unwrap().length(), 2_552);
    }

    /// A loop too short for a whole number of lattice frames near its own pitch, or for
    /// the encoder, comes back as the fewest passes that are neither.
    #[test]
    fn a_short_loop_comes_back_as_several_passes_of_itself() {
        for (frames, rate, passes, length) in [
            (44, 44_100, 12, 419),
            (1, 96_000, 96, 35),
            (1, codec::RATE / 2, 4, 8),
            (3, codec::RATE, 3, 9),
        ] {
            let found = moved(wav::Loop::forward(5_000, 5_000 + frames - 1), rate).unwrap();
            assert_eq!(found.length(), length, "{frames} frame(s) at {rate} Hz");
            let played = f64::from(passes * frames) * f64::from(codec::RATE) / f64::from(rate);
            let cents = 1200.0 * (played / f64::from(length)).log2();
            assert!(cents.abs() < 0.5, "{frames} at {rate} Hz: {cents} cents");
        }
        assert!(moved(wav::Loop::forward(0, 0), 384_000).is_ok());
    }

    #[test]
    fn a_wav_loop_that_cannot_be_played_is_refused() {
        let at = |start, end| wav::Loop::forward(start, end);
        let alternating = wav::Loop {
            play: Play::Alternating,
            ..at(0, 99)
        };
        for rate in [codec::RATE, 48_000] {
            for (found, reason) in [
                (alternating, "does not play forward"),
                (at(100, 0), "empty"),
                (at(100, 99), "empty"),
                (at(1, 10_000), "past the audio's 10000 frame(s)"),
                (at(0, u32::MAX), "past the audio's 10000 frame(s)"),
            ] {
                let error = moved(found, rate).unwrap_err().to_string();
                assert!(error.contains(reason), "want {reason:?}, got {error}");
            }
        }
        assert!(moved(at(0, 99), 0).is_err(), "0 Hz");
    }

    /// The kind byte is what the instrument files a library under, so every kind must
    /// read back as itself and no other code may name one.
    #[test]
    fn every_kind_reads_back_from_the_code_it_writes() {
        for kind in Kind::ALL {
            assert_eq!(Kind::from_code(kind.code()), Some(kind));
        }
        let named: Vec<Kind> = (0..=u8::MAX).filter_map(Kind::from_code).collect();
        assert_eq!(named, Kind::ALL, "a code names a kind ALL does not list");
    }

    /// A built library reads back the kind, gain and damper limit its rules state, 5.x
    /// strokes trimmed according to their layer values, and identifiers counting the
    /// directory. The corpus suite compares these bytes with a library that has been
    /// played.
    #[test]
    fn a_built_library_states_what_its_rules_say() {
        let short = tone(6_000, 300.0, 1);
        let rules = Rules {
            version: Version::V5,
            kind: Kind::Wurlitzer,
            gain: -20,
            damper_top: 97,
            loop_fade: Kind::Wurlitzer.loop_fade(),
            decays: true,
        };
        let built = build(
            &rules,
            &Options::new("Reeds"),
            &[
                one(60, Bank::Attack, 0, short.clone()),
                one(60, Bank::Attack, 17, short.clone()),
                one(60, Bank::Release, 0, short.clone()),
            ],
        )
        .unwrap();

        assert_eq!(Kind::from_code(built.kind_code()), Some(Kind::Wurlitzer));
        assert_eq!(built.gain(), -20);
        assert_eq!(built.damper_top(), 97);
        assert_eq!(built.version(), Version::V5);
        assert_eq!(built.header.version, 540);
        assert_eq!(
            Rules::new(Version::V6, Kind::Wurlitzer).damper_top,
            rules.damper_top,
            "the kind names its own damper limit"
        );

        let stated: Vec<(u8, u16, i16, u32)> = built
            .strokes()
            .iter()
            .map(|s| {
                let record = s.record();
                (
                    s.layer(),
                    be16(record, REC_WINDOW),
                    s.trim(),
                    be32(record, REC_ID),
                )
            })
            .collect();
        assert_eq!(stated, [(0, 0, 3, 1), (17, 17, 20, 2), (0, 0, 12, 3)]);
        for stroke in built.strokes() {
            let record = stroke.record();
            assert!((0..MARKS).all(|m| be32(record, REC_MARKS + m * 4) == 0));
            assert_eq!(
                stroke.decay(),
                0,
                "{stroke:?} never loops, so states no fade"
            );
        }
    }

    /// A version 6 library built from rules states the stream, the container version and
    /// the names a vendor version 6 library does, its trims in tenths of a decibel, and a
    /// threshold midway between each layer value and the next louder one's. Layers of
    /// one level are lifted 1.2 dB per 100 of layer value over the root's loudest, as a
    /// grand's are, and a release of that level is trimmed 5.5 dB under the loudest.
    #[test]
    fn a_version_6_library_built_from_rules_states_its_own_scale() {
        let short = tone(6_000, 300.0, 1);
        let built = build(
            &Rules::new(Version::V6, Kind::Grand),
            &Options::new("Felt").variant("Soft"),
            &[
                one(60, Bank::Attack, 0, short.clone()),
                one(60, Bank::Attack, 50, short.clone()),
                one(60, Bank::Attack, 100, short.clone()),
                one(60, Bank::Release, 0, short.clone()),
                one(72, Bank::Attack, 50, short),
            ],
        )
        .unwrap();
        assert_eq!(built.version(), Version::V6);
        assert_eq!(built.header.version, 600);
        assert_eq!(be16(&built.prefix, VERSION_REPEAT_AT), Version::V6.stream());
        assert_eq!(built.long_name().as_deref(), Some("Felt"));
        assert_eq!(built.description().as_deref(), Some("Soft"));
        let stated: Vec<(u8, u8, i16, u8)> = built
            .strokes()
            .iter()
            .map(|s| (s.root, s.layer(), s.trim(), s.threshold()))
            .collect();
        assert_eq!(
            stated,
            [
                (60, 0, 30, 0),
                (60, 50, 24, 25),
                (60, 100, 18, 75),
                (60, 0, 85, 0),
                (72, 50, 30, 25),
            ]
        );
        let piano = built.to_piano().unwrap();
        assert_eq!(piano.library().unwrap().version(), Version::V6);
    }

    /// A square wave of `amplitude`, whose power over any window is `amplitude²`.
    fn steady(amplitude: i16) -> Vec<Vec<i16>> {
        vec![(0..6_000)
            .map(|n| match (n / 20) % 2 {
                0 => amplitude,
                _ => -amplitude,
            })
            .collect()]
    }

    /// A loud attack layer, then a soft one and a release 12 dB under it:
    /// 20·log10(7962/2000) = 12.00.
    fn twelve_decibels_apart() -> [Recording; 3] {
        [
            one(60, Bank::Attack, 0, steady(7_962)),
            one(60, Bank::Attack, 10, steady(2_000)),
            one(60, Bank::Release, 0, steady(2_000)),
        ]
    }

    fn trims_at(version: Version, kind: Kind, gain: i8, recordings: &[Recording]) -> Vec<i16> {
        let rules = Rules {
            gain,
            ..Rules::new(version, kind)
        };
        build(&rules, &Options::new("Level"), recordings)
            .unwrap()
            .strokes()
            .iter()
            .map(|s| s.trim())
            .collect()
    }

    /// A 6.x library from rules trims each stroke against its root's loudest layer, so a
    /// layer recorded 12 dB softer is boosted by 12 dB and plays at the loudest's level,
    /// and a release is trimmed 5.5 dB under it. A harpsichord lifts no layer above that.
    /// A 5.x library keeps trimming by layer value.
    #[test]
    fn a_6_x_rule_build_levels_each_stroke_against_its_roots_loudest_layer() {
        let recordings = twelve_decibels_apart();
        assert_eq!(
            trims_at(Version::V6, Kind::Harpsichord, 0, &recordings),
            [30, -90, -35],
            "3 dB on the loudest, 3 − 12 on the soft layer, 3 + 5.5 − 12 on the release"
        );
        assert_eq!(
            trims_at(Version::V5, Kind::Harpsichord, 0, &recordings),
            [3, 13, 12],
            "a 5.x stroke is trimmed by its layer value whatever its audio"
        );
    }

    /// At +5.0 dB of gain a 6.x stroke boosts at most 5.8 dB, short of the 9.0 the soft
    /// layer needs, so every stroke gives up the 3.2 dB missing and the balance holds.
    #[test]
    fn a_layer_too_quiet_for_the_boost_left_moves_every_trim_by_the_shortfall() {
        assert_eq!(
            trims_at(
                Version::V6,
                Kind::Harpsichord,
                DEFAULT_GAIN,
                &twelve_decibels_apart()
            ),
            [62, -58, -3]
        );
    }

    /// A release from a take, 40 dB under its attack, would need more boost to keep its
    /// lifted balance than the 5.8 dB left at +5.0 dB of gain. It plays quieter, at the
    /// most boost there is, and the attack keeps its trim.
    #[test]
    fn a_take_release_too_quiet_for_the_boost_left_plays_quieter_on_its_own() {
        let mut recordings = [
            one(60, Bank::Attack, 0, steady(7_962)),
            one(60, Bank::Release, 0, steady(80)),
        ];
        recordings[1].under_attack = Some(40.0);
        assert_eq!(
            trims_at(Version::V6, Kind::Harpsichord, DEFAULT_GAIN, &recordings),
            [30, -58]
        );
    }

    /// A release from a directory of WAVs, 40 dB under its attack, would need a trim of
    /// 3 + 5.5 − 40 = −31.5 dB, more boost than the 5.8 dB left at +5.0 dB of gain. It
    /// plays quieter, at the most boost there is, and the attack keeps its trim.
    #[test]
    fn a_directory_release_too_quiet_for_the_boost_left_plays_quieter_on_its_own() {
        let recordings = [
            one(60, Bank::Attack, 0, steady(7_962)),
            one(60, Bank::Release, 0, steady(80)),
        ];
        assert_eq!(
            trims_at(Version::V6, Kind::Harpsichord, DEFAULT_GAIN, &recordings),
            [30, -58]
        );
    }

    /// The trims of `recordings`' release strokes, at no gain.
    fn release_trims(recordings: &[Recording]) -> Vec<i16> {
        let rules = Rules {
            gain: 0,
            ..Rules::new(Version::V6, Kind::Harpsichord)
        };
        build(&rules, &Options::new("Level"), recordings)
            .unwrap()
            .strokes()
            .iter()
            .filter(|stroke| stroke.bank() == Some(Bank::Release))
            .map(|stroke| stroke.trim())
            .collect()
    }

    /// An attack at `root` and a release `under` dB under it, each in a file of its own.
    fn under_its_attack(root: u8, under: f64) -> [Recording; 2] {
        let release = (7_962.0 * 10f64.powf(-under / 20.0)).round() as i16;
        [
            one(root, Bank::Attack, 0, steady(7_962)),
            one(root, Bank::Release, 0, steady(release)),
        ]
    }

    /// One release far from the others does not move their trim. Four 15 dB under their
    /// attacks and one 60 dB under share 3 + 5.5 − 15 = −6.5 dB, the median's; nine 18 dB
    /// under and one at its attack's level share 3 + 5.5 − 18 = −9.5 dB.
    #[test]
    fn an_outlying_release_does_not_move_the_shared_trim() {
        let quiet: Vec<Recording> = [(60, 15.0), (62, 15.0), (64, 15.0), (65, 15.0), (67, 60.0)]
            .into_iter()
            .flat_map(|(root, under)| under_its_attack(root, under))
            .collect();
        assert_eq!(release_trims(&quiet), [-65; 5], "a near-silent one");
        let loud: Vec<Recording> = (60..70)
            .flat_map(|root| under_its_attack(root, if root == 69 { 0.0 } else { 18.0 }))
            .collect();
        assert_eq!(release_trims(&loud), [-95; 10], "one as loud as its attack");
    }

    /// A release pitched to a root beyond the take counts once, as its recording: 30, 10
    /// and 10 dB under their attacks, with the 30 dB one pitched an octave down too, set
    /// the trim at 3 + 5.5 − 10 = −1.5 dB.
    #[test]
    fn a_pitched_release_counts_once_toward_the_shared_trim() {
        let mut recordings: Vec<Recording> = [(60, 30.0), (62, 10.0), (64, 10.0)]
            .into_iter()
            .flat_map(|(root, under)| under_its_attack(root, under))
            .collect();
        recordings.extend(under_its_attack(48, 30.0).map(|recording| Recording {
            shift: -12,
            ..recording
        }));
        assert_eq!(release_trims(&recordings), [-15; 4]);
    }

    /// A library whose only such release is pitched still sets the trim from it: 15 dB
    /// under its attack, it is trimmed 3 + 5.5 − 15 = −6.5 dB.
    #[test]
    fn a_pitched_release_alone_sets_the_shared_trim() {
        let recordings = under_its_attack(60, 15.0).map(|recording| Recording {
            shift: -1,
            ..recording
        });
        assert_eq!(release_trims(&recordings), [-65]);
    }

    /// Releases in files of their own keep the levels they were recorded at against each
    /// other: recorded 10 and 20 dB under equal attacks trimmed 3 dB, they share one trim,
    /// 3 + 5.5 − 15 = −6.5 dB, so they play 0.5 and 10.5 dB under their attacks, 5.5 dB on
    /// average.
    #[test]
    fn directory_releases_share_one_trim_over_their_recorded_levels() {
        let recordings = [
            one(60, Bank::Attack, 0, steady(7_962)),
            one(60, Bank::Release, 0, steady(2_518)),
            one(64, Bank::Attack, 0, steady(7_962)),
            one(64, Bank::Release, 0, steady(796)),
        ];
        assert_eq!(
            trims_at(Version::V6, Kind::Harpsichord, 0, &recordings),
            [30, -65, 30, -65],
            "3 dB on each attack, 3 + 5.5 − 15 on both releases"
        );
    }

    /// A softer layer plays louder than its root's loudest by its kind's lift per 100 of
    /// layer value counted from the loudest's: 6 dB for a Wurlitzer, so a root recorded
    /// at one level and valued 20/45/70 is trimmed 3.0, 1.5 and 0 dB.
    #[test]
    fn a_6_x_rule_build_lifts_softer_layers_by_their_kinds_rate() {
        let recordings = [
            one(60, Bank::Attack, 20, steady(2_000)),
            one(60, Bank::Attack, 45, steady(2_000)),
            one(60, Bank::Attack, 70, steady(2_000)),
        ];
        assert_eq!(
            trims_at(Version::V6, Kind::Wurlitzer, 0, &recordings),
            [30, 15, 0]
        );
        assert_eq!(
            trims_at(Version::V6, Kind::Grand, 0, &recordings),
            [30, 27, 24],
            "a grand lifts 1.2 dB per 100"
        );
    }

    /// A release that states how far under its attack it was recorded plays at that
    /// balance with its attack, lifted toward 14 dB under it by at most 24 dB: recorded
    /// 10 dB under, it stays there; 20 dB under, it plays 14 under; 32 under, 14 under;
    /// 44 under, 20 under.
    /// Its trim is its attack's, plus that, less what its audio stands under its
    /// attack's: here 12 dB.
    #[test]
    fn a_6_x_rule_build_keeps_a_releases_recorded_balance_with_its_attack() {
        for (recorded, plays) in [(10.0, 100), (20.0, 140), (32.0, 140), (44.0, 200)] {
            let mut recordings = twelve_decibels_apart();
            recordings[2].under_attack = Some(recorded);
            let trims = trims_at(Version::V6, Kind::Harpsichord, 0, &recordings);
            assert_eq!(
                trims[2] - trims[0],
                plays - 120,
                "recorded {recorded} dB under"
            );
        }
    }

    /// A 6.x library from rules levels every stroke against its root's, so a silent
    /// recording, or a release with no attack stroke at its root, is refused by name.
    #[test]
    fn a_6_x_rule_build_refuses_a_stroke_it_cannot_level() {
        let cases = [
            (
                vec![
                    one(60, Bank::Attack, 0, steady(2_000)),
                    one(60, Bank::Attack, 10, vec![vec![0; 6_000]]),
                ],
                "root 60 attack layer 10 is silent over its first half second",
            ),
            (
                vec![
                    one(60, Bank::Attack, 0, steady(2_000)),
                    one(72, Bank::Release, 0, steady(2_000)),
                ],
                "root 72 release layer 0 has no attack stroke at its root",
            ),
        ];
        for (recordings, reason) in cases {
            let error = build(
                &Rules::new(Version::V6, Kind::Grand),
                &Options::new("Level"),
                &recordings,
            )
            .expect_err("expected a refusal")
            .to_string();
            assert!(error.contains(reason), "want {reason:?}, got {error}");
        }
    }

    /// Each entry's distance below unity, in units of 0.024 dB/s.
    fn below_unity(stroke: &Stroke<'_>) -> [u32; DECAYS] {
        stroke.ladder().map(|entry| LADDER_UNITY - entry)
    }

    /// An attack or resonance stroke decays from note-on as vendor libraries of its kind
    /// do: a tine piano 2.5 dB/s on its root at C4, doubling 21 semitones up. Entry 1
    /// plays the root, entry 0 a semitone up, and entry 13 an octave down at half the
    /// rate. A clavinet applies none.
    #[test]
    fn a_rule_written_ladder_decays_as_the_kinds_curve_says() {
        let short = tone(6_000, 300.0, 1);
        let ladders = |kind| {
            build(
                &Rules::new(Version::V6, kind),
                &Options::new("Decay"),
                &[
                    one(60, Bank::Attack, 0, short.clone()),
                    one(60, Bank::Resonance, 0, short.clone()),
                    one(81, Bank::Attack, 0, short.clone()),
                ],
            )
            .unwrap()
            .strokes()
            .iter()
            .map(below_unity)
            .collect::<Vec<_>>()
        };
        let tines = ladders(Kind::ElectricPiano);
        // 2.5 / 0.024 = 104.2, 2.5·2^(1/12) / 0.024 = 110.4, 1.25 / 0.024 = 52.1.
        assert_eq!(
            (tines[0][1], tines[0][0], tines[0][13]),
            (104, 110, 52),
            "C4"
        );
        assert_eq!(
            tines[1], tines[0],
            "a resonance stroke decays as its attack"
        );
        // 5.0 / 0.024 = 208.3.
        assert_eq!(tines[2][1], 208, "A5, 21 semitones up");
        assert!(
            ladders(Kind::Clavinet)
                .iter()
                .all(|ladder| *ladder == [0; DECAYS]),
            "a clavinet keeps every entry at unity"
        );
    }

    /// A 6.x release stroke decays 36 dB/s on every root, scaled per entry as an attack
    /// ladder is. A 5.x release stroke fades fast under any ladder, so it states unity,
    /// while the 5.x attack stroke beside it still decays.
    #[test]
    fn a_rule_written_release_decays_flat_in_6_x_and_not_at_all_in_5_x() {
        let short = tone(6_000, 300.0, 1);
        let recordings = [
            one(36, Bank::Attack, 0, short.clone()),
            one(36, Bank::Release, 0, short.clone()),
            one(96, Bank::Attack, 0, short.clone()),
            one(96, Bank::Release, 0, short.clone()),
        ];
        let releases = |version| {
            build(
                &Rules::new(version, Kind::Grand),
                &Options::new("Release"),
                &recordings,
            )
            .unwrap()
            .strokes()
            .iter()
            .map(|s| (s.bank(), below_unity(s)))
            .collect::<Vec<_>>()
        };
        for (bank, ladder) in releases(Version::V6) {
            if bank == Some(Bank::Release) {
                // 36 / 0.024 = 1500, 36·2^(1/12) / 0.024 = 1589.2, and half of 1500.
                assert_eq!((ladder[1], ladder[0], ladder[13]), (1500, 1589, 750));
            }
        }
        for (bank, ladder) in releases(Version::V5) {
            match bank {
                Some(Bank::Release) => assert_eq!(ladder, [0; DECAYS], "5.x release"),
                _ => assert_ne!(ladder, [0; DECAYS], "5.x attack"),
            }
        }
    }

    /// On every key a library can hold, every kind's ladder stays between silence and
    /// unity and never decreases from entry to entry, as vendor ladders do.
    #[test]
    fn every_rule_written_ladder_fits_its_field_and_never_decreases() {
        for kind in Kind::ALL {
            for version in Version::ALL {
                let rules = Rules::new(version, kind);
                for (bank, root) in [Bank::Attack, Bank::Resonance, Bank::Release]
                    .into_iter()
                    .flat_map(|bank| (0..NOTES as u8).map(move |root| (bank, root)))
                {
                    let entries = ladder(ladder_rate(&rules, bank, root));
                    let what = format!("{kind:?} {version} {bank} root {root}: {entries:?}");
                    assert!(
                        entries.iter().all(|&e| e > 0 && e <= LADDER_UNITY),
                        "{what}"
                    );
                    assert!(entries.windows(2).all(|w| w[0] <= w[1]), "{what}");
                }
            }
        }
    }

    /// A 5.x key plays no release stroke while its release level is 0, so every key whose
    /// root records a release states one.
    #[test]
    fn every_key_whose_root_has_a_release_states_a_release_level() {
        let short = tone(6_000, 300.0, 1);
        let recordings = [
            one(48, Bank::Attack, 0, short.clone()),
            one(60, Bank::Attack, 0, short.clone()),
            one(60, Bank::Release, 0, short),
        ];
        let rules = Rules::new(Version::V5, Kind::Grand);
        let built = build(&rules, &Options::new("Keys"), &recordings).unwrap();
        assert_eq!(
            [40, 48, 49, 50, 60, 61, 62, 100].map(|key| built.release_level(key).unwrap()),
            [0, 0, 0, RELEASE_LEVEL, RELEASE_LEVEL, RELEASE_LEVEL, 0, 0]
        );
    }

    /// A key-up takes the time measured on an Electro 5 at each fade measured there, and
    /// between and beyond them a time within 2% of the line they lie on.
    #[test]
    fn a_key_up_falls_40_db_in_the_time_measured_for_its_fade() {
        let ms = |fade: u8| key_up_seconds(fade) * 1000.0;
        for (fade, measured) in [
            (28, 25.5),
            (31, 36.0),
            (41, 114.0),
            (45, 180.7),
            (46, 202.8),
            (50, 321.2),
        ] {
            assert!(
                (ms(fade) - measured).abs() < 1e-9,
                "{fade}: {} ms",
                ms(fade)
            );
        }
        for fade in 19..60 {
            assert!(ms(fade) < ms(fade + 1), "{fade}: {} ms", ms(fade));
            let line = 321.0 * 10f64.powf((f64::from(fade) - 50.0) / 20.0);
            assert!(
                (ms(fade) / line - 1.0).abs() < 0.02,
                "{fade}: {} ms",
                ms(fade)
            );
        }
    }

    /// A clavinet's note falls 40 dB in 40.4 ms at key-up on every key, an electric
    /// piano's in 101.6 ms, and an upright's lowest in 321.2 ms.
    #[test]
    fn a_key_up_fades_at_the_rate_the_built_fade_states() {
        let ms = |kind: Kind, root: u8| 40_000.0 / Rules::new(Version::V6, kind).key_up_fade(root);
        for (kind, root, expected) in [
            (Kind::Clavinet, 21, 40.4),
            (Kind::Clavinet, 108, 40.4),
            (Kind::ElectricPiano, 60, 101.6),
            (Kind::Upright, 21, 321.2),
        ] {
            let got = ms(kind, root);
            assert!((got - expected).abs() < 0.1, "{kind:?} {root}: {got:.1} ms");
        }
    }

    /// An upright's dampers take longest in the bass, as a vendor upright's strokes
    /// state: its attack fade falls from the bottom key to the top, held past both, and
    /// its release fade does not slope. 50 − 15 × 43/86 = 42.5 at F4.
    #[test]
    fn an_upright_s_attack_fades_longer_at_key_up_the_lower_its_root() {
        let fade = |bank, root| note_off_fade(bank, Kind::Upright, root);
        assert_eq!(
            [21, 22, 65, 108].map(|root| fade(Bank::Attack, root)),
            [50, 50, 42, 35]
        );
        assert_eq!(fade(Bank::Release, 21), fade(Bank::Release, 108));
        assert_eq!(
            note_off_fade(Bank::Attack, Kind::Clavinet, 21),
            note_off_fade(Bank::Attack, Kind::Clavinet, 108),
            "a kind with no slope fades alike on every key"
        );
    }

    #[test]
    fn a_rule_written_stroke_fades_out_at_note_off() {
        let short = tone(6_000, 300.0, 1);
        let fades = |kind: Kind| -> Vec<(Option<Bank>, u8)> {
            build(
                &Rules::new(Version::V6, kind),
                &Options::new("Tines"),
                &[
                    one(60, Bank::Attack, 0, short.clone()),
                    one(60, Bank::Resonance, 0, short.clone()),
                    one(60, Bank::Release, 0, short.clone()),
                ],
            )
            .unwrap()
            .strokes()
            .iter()
            .map(|s| (s.bank(), s.note_off_fade()))
            .collect()
        };
        assert_eq!(
            fades(Kind::Clavinet),
            [
                (Some(Bank::Attack), 32),
                (Some(Bank::Resonance), 32),
                (Some(Bank::Release), 60)
            ]
        );
        assert_eq!(
            fades(Kind::ElectricPiano),
            [
                (Some(Bank::Attack), 40),
                (Some(Bank::Resonance), 40),
                (Some(Bank::Release), 60)
            ],
            "an electric piano's notes fade slower at key-up"
        );
    }

    /// 50 − 12 × 43/85 = 43.9 at F4.
    #[test]
    fn a_grand_s_attack_fades_longer_at_key_up_the_lower_its_root() {
        let fade = |root| note_off_fade(Bank::Attack, Kind::Grand, root);
        assert_eq!([21, 22, 65, 107, 108].map(fade), [50, 50, 44, 38, 38]);
    }

    /// The damper cut is flat over the lowest notes, falls straight to the highest key
    /// an instrument plays, and states one value past it.
    #[test]
    fn the_damper_cut_is_a_plateau_then_a_straight_fall_to_the_top_key() {
        let curve: Vec<u8> = (0..NOTES).map(damper_cut).collect();
        assert_eq!(curve[..25], [79; 25]);
        assert_eq!((curve[66], curve[108], curve[109]), (50, 20, 30));
        assert!(
            curve[24..=108].windows(2).all(|w| w[0] >= w[1]),
            "the fall never rises"
        );
        assert!(curve[109..].iter().all(|&v| v == 30));
    }

    #[test]
    fn a_wav_name_states_its_root_bank_and_layer() {
        use LayerTag::{Index, Value};
        assert_eq!(
            parse_stroke_name("060-b0-l00", Stem::None),
            Some((60, Bank::Attack, Index(0)))
        );
        assert_eq!(
            parse_stroke_name("36-b2-l7", Stem::None),
            Some((36, Bank::Release, Index(7)))
        );
        assert_eq!(
            parse_stroke_name("101-b1-v12", Stem::None),
            Some((101, Bank::Resonance, Value(12)))
        );
        assert_eq!(
            parse_stroke_name("127-b0-l00", Stem::None),
            Some((127, Bank::Attack, Index(0)))
        );
        for bad in [
            "060-b3-l00",
            "300-b0-l00",
            "128-b0-l00",
            "060-0-l00",
            "060-b0-x2",
            "060-b0",
            "060-b0-l00-take2",
            "C4-b0-l00",
        ] {
            assert_eq!(parse_stroke_name(bad, Stem::None), None, "{bad}");
        }
    }

    #[test]
    fn a_stroke_name_reads_back_as_the_stroke_it_was_made_from() {
        use LayerTag::{Index, Value};
        for (root, bank, layer, name) in [
            (60, Bank::Attack, Index(0), "060-b0-l00"),
            (7, Bank::Release, Value(100), "007-b2-v100"),
            (101, Bank::Resonance, Index(3), "101-b1-l03"),
        ] {
            assert_eq!(stroke_name(root, bank, layer), name);
            assert_eq!(
                parse_stroke_name(name, Stem::None),
                Some((root, bank, layer))
            );
        }
    }

    /// With [`Stem::Any`], a name with its own prefix before the stroke fields still
    /// names the stroke.
    #[test]
    fn a_stem_before_the_stroke_is_taken_only_where_the_caller_takes_one() {
        assert_eq!(
            parse_stroke_name("Grand-060-b0-l00", Stem::Any),
            Some((60, Bank::Attack, LayerTag::Index(0)))
        );
        assert_eq!(parse_stroke_name("Grand-060-b0-l00", Stem::None), None);
        assert_eq!(
            parse_stroke_name("060-b0-l00", Stem::Any),
            Some((60, Bank::Attack, LayerTag::Index(0))),
            "a name with no stem states the same stroke either way"
        );
        assert_eq!(parse_stroke_name("Grand-060-b0-take2", Stem::Any), None);
    }

    /// The velocity a layer answers to is its value, so the names decide which part of
    /// the range each recording plays over.
    #[test]
    fn indexed_layers_spread_over_their_own_root_and_bank() {
        let named = [
            (60, Bank::Attack, LayerTag::Index(2)),
            (60, Bank::Attack, LayerTag::Index(0)),
            (60, Bank::Attack, LayerTag::Index(1)),
            (60, Bank::Release, LayerTag::Index(0)),
            (72, Bank::Attack, LayerTag::Index(0)),
            (72, Bank::Attack, LayerTag::Index(1)),
        ];
        assert_eq!(
            layer_values(&named, Version::V5).unwrap(),
            [10, 0, 5, 0, 0, 10],
            "values come back in the order given, ranked within each root and bank"
        );
    }

    #[test]
    fn a_named_layer_value_is_written_as_it_stands() {
        let named = [
            (60, Bank::Attack, LayerTag::Value(0)),
            (60, Bank::Attack, LayerTag::Value(6)),
            (60, Bank::Attack, LayerTag::Value(12)),
        ];
        assert_eq!(layer_values(&named, Version::V5).unwrap(), [0, 6, 12]);
    }

    /// Indices and stated values disagree about how many layers a root has, and two
    /// names claiming one layer would be spread to two different values.
    #[test]
    fn one_roots_bank_names_its_layers_one_way_and_each_of_them_once() {
        let mixed = [
            (60, Bank::Attack, LayerTag::Index(0)),
            (60, Bank::Attack, LayerTag::Value(12)),
        ];
        assert_eq!(
            layer_values(&mixed, Version::V5),
            Err(LayerClash {
                root: 60,
                bank: Bank::Attack,
                how: Clash::BothForms,
            })
        );
        let twice = [
            (60, Bank::Attack, LayerTag::Index(0)),
            (60, Bank::Attack, LayerTag::Index(0)),
        ];
        assert_eq!(
            layer_values(&twice, Version::V5),
            Err(LayerClash {
                root: 60,
                bank: Bank::Attack,
                how: Clash::Twice,
            })
        );
        let apart = [
            (60, Bank::Attack, LayerTag::Index(0)),
            (60, Bank::Release, LayerTag::Value(12)),
        ];
        assert_eq!(
            layer_values(&apart, Version::V5).unwrap(),
            [0, 12],
            "each bank may use its own form"
        );
    }

    #[test]
    fn every_key_up_to_the_highest_roots_own_plays_the_root_above_it() {
        let roots: BTreeSet<u8> = [25, 30, 60].into_iter().collect();
        let map = key_map(&roots, &roots);
        assert_eq!(map[0], 25, "the lowest root takes everything under it");
        assert_eq!(map[26], 25, "a key one semitone above its root");
        assert_eq!(map[27], 30, "and the next one belongs to the root above");
        assert_eq!(map[31], 30, "a root reaches one semitone above itself");
        assert_eq!(map[32], 60, "and the key after that is the next root's");
        assert_eq!(map[61], 60, "the highest root reaches one semitone up");
        assert_eq!(map[62], UNCOVERED);
        assert_eq!(map[NOTES - 1], UNCOVERED);
    }

    #[test]
    fn a_key_with_a_root_of_its_own_plays_it() {
        let roots: BTreeSet<u8> = (60..=77).collect();
        let map = key_map(&roots, &roots);
        for (key, &root) in (60u8..=77).zip(&map[60..=77]) {
            assert_eq!(
                root, key,
                "key {key} plays its own root, not the one under it"
            );
        }
        assert_eq!(map[59], 60, "under the lowest root, the lowest root");
        assert_eq!(
            map[78], 77,
            "a semitone over the highest root, the highest root"
        );
        assert_eq!(map[79], UNCOVERED);
    }

    #[test]
    fn a_key_whose_own_root_holds_no_attack_plays_the_root_a_semitone_under_it() {
        for version in Version::ALL {
            let library = build(
                &Rules::new(version, Kind::Grand),
                &Options::new("Resonance"),
                &[
                    one(60, Bank::Attack, 0, steady(8_000)),
                    one(61, Bank::Resonance, 0, steady(8_000)),
                    one(64, Bank::Attack, 0, steady(8_000)),
                ],
            )
            .unwrap();
            assert_eq!(library.key_root(61).unwrap(), Some(60), "{version}");
        }
    }

    #[test]
    fn the_attenuation_states_decibels_below_full_scale() {
        assert_eq!(attenuation(8192), 0);
        assert_eq!(
            attenuation(9000),
            0,
            "louder than full scale clamps at zero"
        );
        assert_eq!(attenuation(819), 20);
        assert_eq!(attenuation(82), 40);
        assert_eq!(attenuation(1), 78);
        assert_eq!(attenuation(0), 100, "silence is not 78 dB down");
    }

    #[test]
    fn a_recording_a_library_cannot_state_is_refused_by_name() {
        let rules = Rules::new(Version::V5, Kind::Grand);
        let options = Options::new("Synth");
        let short = tone(6_000, 300.0, 1);
        let error = |recordings: &[Recording]| {
            build(&rules, &options, recordings)
                .expect_err("expected a refusal")
                .to_string()
        };

        assert!(error(&[]).contains("no recordings"));
        assert!(error(&[one(60, Bank::Attack, 0, vec![])]).contains("1 or 2"));
        assert!(error(&[one(60, Bank::Attack, 0, vec![vec![]])]).contains("no frames"));
        assert!(
            error(&[one(60, Bank::Attack, 0, vec![short[0].clone(), vec![0; 3]])])
                .contains("unequal length")
        );
        assert!(error(&[
            one(60, Bank::Attack, 0, short.clone()),
            one(60, Bank::Attack, 0, short.clone()),
        ])
        .contains("recorded twice"));
        let highest = Version::V5.highest_played_layer();
        let unplayable = error(&[one(60, Bank::Attack, highest + 1, short.clone())]);
        assert!(unplayable.contains("no velocity selects"), "{unplayable}");
        assert!(
            unplayable.contains("40 is the largest a key of a 5.x library ever sounds"),
            "{unplayable}"
        );
        build(
            &rules,
            &options,
            &[one(60, Bank::Attack, highest, short.clone())],
        )
        .expect("a key plays the bound itself");
        assert!(error(&[
            one(60, Bank::Attack, 0, short.clone()),
            one(
                60,
                Bank::Attack,
                1,
                vec![short[0].clone(), short[0].clone()]
            ),
        ])
        .contains("one channel count"));
    }

    #[test]
    fn the_resampler_leaves_audio_already_on_the_lattice_alone() {
        let interleaved: Vec<i16> = (0..64).map(|n| (n * 100 - 3000) as i16).collect();
        let out = resample(&interleaved, 2, codec::RATE, None).unwrap();
        assert_eq!(out.clipped, 0);
        assert_eq!(out.channels[0][..3], [-3000, -2800, -2600]);
        assert_eq!(out.channels[1][..3], [-2900, -2700, -2500]);

        assert!(resample(&[1, 2, 3], 2, codec::RATE, None).is_err());
        assert!(resample(&[1, 2], 1, 0, None).is_err());
    }

    /// The lattice length is the source's length scaled by the rate the source
    /// declares. A rate far below the lattice's stretches a modest source past every
    /// frame count a stroke can state, and that is refused before allocating.
    #[test]
    fn a_rate_that_stretches_a_source_past_a_strokes_frame_count_is_refused() {
        let frames = u32::MAX as usize / codec::RATE as usize + 1;
        let error = match resample(&vec![0i16; frames], 1, 1, None) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("expected a refusal"),
        };
        assert!(error.contains("at 1 Hz"), "{error}");
        assert!(error.contains("u32 frame count"), "{error}");
    }

    /// A source faster than the lattice is band-limited to the lattice's Nyquist
    /// frequency. A tone above it comes through as near silence instead of aliasing
    /// back into the band, and a tone well inside the band keeps its level.
    #[test]
    fn resampling_a_faster_source_drops_what_the_lattice_cannot_hold() {
        let rate = 96_000;
        let tone_at = |hertz: f64| -> Vec<i16> {
            (0..rate as usize / 4)
                .map(|n| {
                    let t = n as f64 / f64::from(rate);
                    (8000.0 * (std::f64::consts::TAU * hertz * t).sin()) as i16
                })
                .collect()
        };
        // The kernel rings in and out at the ends, so the level is read off the middle.
        let peak = |lane: &[i16]| {
            lane[400..lane.len() - 400]
                .iter()
                .map(|&s| i32::from(s).abs())
                .max()
                .unwrap_or(0)
        };

        let above = resample(&tone_at(24_000.0), 1, rate, None).unwrap();
        assert_eq!(above.clipped, 0);
        let level = peak(&above.channels[0]);
        assert!(level < 400, "a 24 kHz tone came through at {level} of 8000");

        let inside = resample(&tone_at(1_000.0), 1, rate, None).unwrap();
        let level = peak(&inside.channels[0]);
        assert!(
            level > 7_900,
            "a 1 kHz tone came through at {level} of 8000"
        );
    }

    #[test]
    fn resampling_a_slower_source_stretches_it_onto_the_lattice() {
        let rate = 22_050;
        let frames = 4_000;
        let source: Vec<i16> = (0..frames)
            .map(|n| {
                let t = n as f64 / f64::from(rate);
                (8000.0 * (std::f64::consts::TAU * 100.0 * t).sin()) as i16
            })
            .collect();
        let out = resample(&source, 1, rate, None).unwrap();
        assert_eq!(
            out.channels[0].len(),
            frames * codec::RATE as usize / rate as usize
        );
        // A 100 Hz sine keeps its zero crossings, so the resampled lattice holds the
        // same count of them over the same span of time.
        let crossings = |signal: &[i16]| {
            signal
                .windows(2)
                .filter(|w| (w[0] < 0) != (w[1] < 0))
                .count()
        };
        assert_eq!(
            crossings(&out.channels[0][100..]),
            crossings(&source[100..])
        );
    }
}
