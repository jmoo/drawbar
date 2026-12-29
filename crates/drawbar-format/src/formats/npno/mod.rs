//! Piano libraries (`.npno`).
//!
//! The body is a `CNSP` stream. A metadata prefix carries the name, a 128-entry key
//! map and ten per-note tables. A directory of **strokes** follows, one recorded note
//! each, and then the encoded audio those strokes own. [`Piano`] is the file, with the
//! body kept as read and the checksum verified. [`Library`] is the parsed container,
//! and its writer re-lays the directory and the audio from the strokes it holds.
//! [`codec`] describes how one stroke's frames are coded into blocks.
//!
//! Offsets below are relative to the body's first byte. The stream's integers are
//! big-endian, unlike the CBIN header's.
//!
//! | body offset | field |
//! |---|---|
//! | `0x00` | `"CNSP"` |
//! | `0x04` | u16 stream version, `0x450` or `0x464`: the [`Version`] |
//! | `0x06` | u32, unique per file; meaning unknown |
//! | `0x1c` | `Name#Variant`, NUL-padded to 32 bytes |
//! | `0x3c` | the bare name, and at `0x5c` the description ([`Version::V6`] only) |
//! | `0x8c` | 128-entry key map: the root note that plays each key, `0xFF` uncovered |
//! | `0x18c` | 128-entry per-key fine tune, one of ten per-note tables from `0x10c` |
//! | `0x61c` | u16 stream version, echoed |
//! | `0x61e` | u16 channel count, 1 or 2 |
//! | `0x620` | u16 stroke count `N` |
//! | `0x622` | 128 × u16 strokes per root note, summing to `N` |
//! | `0x732` | `N` × 118-byte stroke records, grouped in ascending root order |
//!
//! The prefix's individual field placements: Inferred from specimens; not confirmed on
//! hardware.
//!
//! The container layout that [`Library::to_body`] writes loads on the instrument and
//! plays at the original's level, both for a library whose directory and audio this
//! crate re-laid and for one whose audio [`encode`] coded from scratch. Within that
//! layout, the key map holds the recording's root note, a stroke's [`Bank`] says when
//! it plays, and [`Stroke::layer`] states the softness the velocity threshold reads.
//! Confirmed on hardware.
//!
//! Audio follows the directory, one span per record in directory order. The first span
//! starts at the next `1022 × channels` boundary, offset by [`AUDIO_ALIGN_BIAS`], and
//! the gap before it is zero. Each span abuts the one before, and the last ends at the
//! body's end. A stroke carries its own predictor seeds and its blocks overlap only
//! each other, so a span is self-contained and moves unchanged. The transforms on
//! [`Library`] therefore only re-lay spans.
//!
//! ⚠️ Real libraries are tens of megabytes, and reading one allocates the whole body.
//! [`Index`] reads the prefix and the directory alone and says where each stroke's
//! audio sits, so one stroke can be read by range, and [`Library::write_from`] writes an
//! edited library holding one stroke at a time. [`crate::cbin::inspect`] answers
//! container questions in O(1).
//!
//! ⚠️ The header's `location` and `aux` are not checked. In a library these words hold
//! something other than a bank and slot, and no specimen shows what. Checking them
//! would refuse real files.

pub mod codec;
pub mod encode;
mod index;
/// A library laid out from a description. Test-only: behind the `synthetic` feature,
/// and always available to this crate's own tests.
#[cfg(any(test, feature = "synthetic"))]
pub mod synthetic;

pub use index::Index;

use crate::cbin::{self, Cbin, Header, RawBody};
use crate::error::{Error, ParseError};
use crate::formats::ne5;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{Read, Seek, Write};
use std::ops::{Range, RangeInclusive};

pub const FORMAT: &str = "npno";

/// The body's stream magic.
pub const CNSP_MAGIC: &[u8; 4] = b"CNSP";

/// MIDI notes the key map, the count table and each per-note table cover.
pub const NOTES: usize = 128;

/// A key map entry for a note the library does not cover.
pub const UNCOVERED: u8 = 0xff;

/// The most semitones a key may sit above the root it plays; see [`Library::set_key_root`].
pub const MOST_ABOVE_ROOT: u8 = 1;

/// The stream versions the prefix offsets are validated against. A body with another
/// version still reads and writes unchanged, but its fields are refused, since the
/// offsets may not hold them.
pub const KNOWN_VERSIONS: &[u32] = &[Version::V5.stream() as u32, Version::V6.stream() as u32];

/// The two piano formats, which vendor libraries name by their content version: 5.x
/// and 6.x. A library states its format in the stream version at body `0x04`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Version {
    /// Stream `0x450`.
    V5,
    /// Stream `0x464`, which adds the long name and the description and states velocity
    /// on a finer scale.
    #[default]
    V6,
}

impl Version {
    pub const ALL: [Version; 2] = [Version::V5, Version::V6];

    pub const fn stream(self) -> u16 {
        match self {
            Version::V5 => 0x450,
            Version::V6 => 0x464,
        }
    }

    pub fn from_stream(stream: u16) -> Option<Version> {
        Self::ALL.into_iter().find(|v| v.stream() == stream)
    }

    /// The major version vendor libraries name the format by: 5 or 6.
    pub fn number(self) -> u8 {
        match self {
            Version::V5 => 5,
            Version::V6 => 6,
        }
    }

    /// Whether the prefix carries the long name at `0x3c` and the description at `0x5c`.
    fn split_name(self) -> bool {
        self == Version::V6
    }

    /// Units of the velocity scale [`ne5::velocity::top_velocity`] reads that one unit of
    /// [`Stroke::layer`] is worth: a [`Version::V6`] library states its layer values and
    /// thresholds on that scale, and a [`Version::V5`] library on one five times coarser.
    /// Confirmed on hardware.
    pub fn layer_scale(self) -> u16 {
        match self {
            Version::V5 => 5,
            Version::V6 => 1,
        }
    }

    /// The threshold on the velocity scale between a stroke of layer value `layer` and
    /// the next louder layer of its root and bank, of value `louder`: the midpoint of the
    /// two on that scale, rounded up, or of 0 and `layer` for the loudest layer.
    ///
    /// A [`Version::V5`] key selects by it, and ignores [`Stroke::threshold`]. A
    /// [`Version::V6`] key selects by [`Stroke::threshold`]. Confirmed on hardware.
    /// Vendor version 6 libraries state this there. Inferred from specimens; not
    /// confirmed on hardware.
    pub fn threshold(self, louder: Option<u8>, layer: u8) -> u16 {
        let scale = self.layer_scale();
        (u16::from(louder.unwrap_or(0)) * scale + u16::from(layer) * scale).div_ceil(2)
    }

    /// The largest [`Stroke::layer`] a note-on at velocity 1, the softest a key sends,
    /// reaches on an Electro 5 wherever the next louder layer sits: its threshold is at
    /// most the layer value on the velocity scale, and
    /// [`HIGHEST_THRESHOLD`](ne5::velocity::HIGHEST_THRESHOLD) is the most any velocity
    /// reaches there.
    pub fn highest_played_layer(self) -> u8 {
        (ne5::velocity::HIGHEST_THRESHOLD / self.layer_scale()) as u8
    }

    /// The layer value [`encode::layer_value`] gives the softest of a root's `layers`:
    /// 20 on the version 6 scale for each layer below the loudest, kept between 50 and
    /// 100, and a fifth of that in version 5. Vendor version 6 roots step about 20 a
    /// layer, span about 50 with two or three layers, and stop near 100 with many; their
    /// version 5 editions state a fifth of each value. Inferred from specimens; not
    /// confirmed on hardware.
    pub fn softest_layer(self, layers: usize) -> u8 {
        let v6 = (20 * layers.saturating_sub(1)).clamp(50, 100);
        (v6 / usize::from(self.layer_scale())) as u8
    }

    /// Decibels one unit of [`Stroke::trim`] attenuates a stroke by. Confirmed on
    /// hardware.
    pub fn trim_step(self) -> f64 {
        match self {
            Version::V5 => 1.0,
            Version::V6 => 0.1,
        }
    }

    /// The trims that play as [`Version::trim_step`] says. A negative trim silences a
    /// [`Version::V5`] stroke and boosts a [`Version::V6`] one, until the library gain
    /// and the boost together reach [`V6_MOST_BOOST`]. Confirmed on hardware.
    pub fn trims(self) -> RangeInclusive<i16> {
        match self {
            Version::V5 => 0..=i16::MAX,
            Version::V6 => i16::MIN..=i16::MAX,
        }
    }
}

/// The most a [`Version::V6`] stroke is boosted by, in tenths of a decibel: the library
/// gain ([`Library::gain`]) and a negative trim together boost no further. Confirmed on
/// hardware.
pub const V6_MOST_BOOST: i16 = 108;

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.x", self.number())
    }
}

const KEY_MAP_AT: usize = 0x8c;
const FINE_TUNE_AT: usize = 0x18c;
const VERSION_AT: usize = 0x04;
const VERSION_ECHO_AT: usize = 0x61c;
const CHANNELS_AT: usize = 0x61e;
const STROKE_COUNT_AT: usize = 0x620;
const ROOT_COUNTS_AT: usize = 0x622;

/// The kind of instrument the library states; [`encode::Kind`] names the codes.
const KIND_AT: usize = 0x18;

/// A gain over the whole library, in tenths of a decibel and signed. Confirmed on
/// hardware.
const GAIN_AT: usize = 0x40c;

/// The highest key the instrument damps at note-off; keys above it ring on. Confirmed
/// on hardware.
const DAMPER_TOP_AT: usize = 0x40d;

/// The per-key release level, [`NOTES`] bytes; [`Library::release_level`].
const RELEASE_LEVEL_AT: usize = 0x30c;

/// First byte of the stroke directory, and so the length of the prefix.
const DIRECTORY_AT: usize = 0x732;

/// Bytes per stroke record.
const RECORD: usize = 118;

const REC_START: usize = 0x00;
const REC_BANK: usize = 0x04;
const REC_LAYER: usize = 0x05;
const REC_FRAMES: usize = 0x06;
const REC_BLOCKS: usize = 0x0a;
const REC_SEEDS: usize = 0x0c;
/// The sustain loop, four u32 marks: its start and length in frames, then the first
/// frame of the block holding the start and of the block after it. Release strokes zero
/// all four. That a held note loops there: Confirmed on hardware. The block marks:
/// Inferred from specimens; not confirmed on hardware.
const REC_MARKS: usize = 0x1c;
/// u16 index of the block holding the loop start.
const REC_MARK_BLOCK: usize = 0x2c;
/// The fade a held note's loop plays under from the loop's start: [`LADDER_UNITY`] holds
/// its level, each unit below it fades the loop [`DECAY_PER_UNIT`] whatever key plays
/// it, and 0 silences the stroke at the loop's start. Confirmed on hardware. Release
/// strokes zero it.
const REC_DECAY: usize = 0x2e;
/// u16 holding the layer value again in vendor records. Sweeping it moved nothing
/// measurable, in either version. Confirmed on hardware.
const REC_WINDOW: usize = 0x32;
/// i16 the instrument attenuates the stroke by; [`Stroke::trim`] states its unit.
const REC_TRIM: usize = 0x34;
const REC_DECAYS: usize = 0x36;
const REC_ID: usize = 0x6e;
/// u8 fade the instrument applies to a sounding stroke at note-off. 0 cuts it about
/// 25 dB within 10 ms, heard as a crack; 33 fades it about 10 dB per 10 ms; 66 lets it
/// ring on. Confirmed on hardware.
const REC_NOTE_OFF: usize = 0x72;
/// u8 velocity threshold a [`Version::V6`] stroke is selected at; [`Stroke::threshold`].
const REC_THRESHOLD: usize = 0x74;

/// Predictor seeds a record carries per channel.
const SEEDS: usize = 4;

/// Marks a record carries at [`REC_MARKS`].
const MARKS: usize = 4;

/// One-pole decay coefficients a record carries after the one at `0x2e`, from `0x36`
/// up to the identifier. This ladder is decay the instrument applies on top of the
/// stroke's own, from note-on until the loop's start. A key `t` semitones above its root
/// plays entry `1 − t`: entry 0 a semitone up, entry 1 the root itself, and entry 13 an
/// octave down. Each unit an entry sits below [`LADDER_UNITY`] fades the stroke
/// [`DECAY_PER_UNIT`], at every root, stroke length and velocity, in both formats. Its
/// entries are non-decreasing, and strokes of every bank carry it, including release
/// strokes, which zero only the coefficient at `0x2e`. A [`Version::V5`] release stroke
/// fades about 35 dB/s under any entry below unity. Confirmed on hardware.
pub const DECAYS: usize = 14;
const _: () = assert!(REC_DECAYS + DECAYS * 4 == REC_ID);

/// A [`DECAYS`] ladder entry that applies no decay: 1.0 in the ladder's fixed point.
/// Vendor entries sit just below it.
pub const LADDER_UNITY: u32 = 0x0080_0000;

/// Decibels per second that each unit below [`LADDER_UNITY`] fades a stroke by, in the
/// coefficient at `0x2e` and in each entry of the [`DECAYS`] ladder. Confirmed on
/// hardware.
pub const DECAY_PER_UNIT: f64 = 0.024;

/// The audio grid's offset from a whole number of blocks.
///
/// Unexplained: every library holds it and nothing in the file derives it.
///
/// The instrument reads the grid it defines: a library laid out on it plays. Confirmed
/// on hardware.
pub const AUDIO_ALIGN_BIAS: usize = 192;

/// Cents one unit of [`Library::fine_tune`] is worth. Measured between 0.6 and
/// 0.8 cents per unit; this is the midpoint. Confirmed on hardware.
pub const FINE_TUNE_CENTS_PER_UNIT: f32 = 0.7;

/// What a stroke is played for, from the record's `+0x04`.
///
/// Confirmed on hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Bank {
    /// Played at note-on. Every library has these.
    Attack = 0,
    /// Played in place of the attack when the sustain pedal is down at note-on, which
    /// the panel's acoustics bit 0 enables. Only the larger libraries carry them.
    Resonance = 1,
    /// Played at note-off.
    Release = 2,
}

impl Bank {
    pub const ALL: [Bank; 3] = [Bank::Attack, Bank::Resonance, Bank::Release];

    pub fn from_code(code: u8) -> Option<Bank> {
        Self::ALL.into_iter().find(|bank| bank.code() == code)
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Bank::Attack => "attack",
            Bank::Resonance => "resonance",
            Bank::Release => "release",
        }
    }
}

impl fmt::Display for Bank {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Which velocity layers of a root to keep.
///
/// A root's layers are counted within one [`Bank`], since each bank indexes its own set.
/// Kept layers are not renumbered. The instrument selects a layer by what it states, not by
/// its rank ([`ne5::velocity::top_velocity`]), and the softest one left takes over the
/// velocities below it. A [`Version::V6`] survivor keeps the threshold it states, so the
/// louder neighbor of a dropped layer takes over its velocities; a [`Version::V5`] root
/// splits again midway between the values it keeps. Confirmed on hardware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layers {
    /// The loudest `n` of each root and bank: the `n` lowest layer values.
    Loudest(usize),
    /// These layer values, wherever they occur.
    Only(BTreeSet<u8>),
}

/// What a transform removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Change {
    pub strokes_removed: usize,
    pub roots_removed: usize,
    pub keys_uncovered: usize,
}

/// The character the `Name#Variant` field splits on. Neither half may hold it.
pub const NAME_SEPARATOR: char = '#';

/// The longest name, in bytes, a library with no variant holds: the `Name#Variant` field
/// less its separator.
const MOST_NAME_BYTES: usize = TextField::COMBINED.capacity() - NAME_SEPARATOR.len_utf8();

/// Why [`check_name`] refuses a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameRefusal {
    /// More bytes than the field holds beside the separator.
    TooLong { bytes: usize, most: usize },
    /// A character the field refuses: anything outside printable ASCII, or
    /// [`NAME_SEPARATOR`].
    Refuses(char),
}

/// Check `name` as the name of a library with no variant, by the rules
/// [`Library::set_name`] applies: printable ASCII without [`NAME_SEPARATOR`], in at most
/// the field's length less the separator.
pub fn check_name(name: &str) -> Result<(), NameRefusal> {
    if let Some(refused) = name.chars().find(|&c| !named_by(c)) {
        return Err(NameRefusal::Refuses(refused));
    }
    match name.len() {
        bytes if bytes > MOST_NAME_BYTES => Err(NameRefusal::TooLong {
            bytes,
            most: MOST_NAME_BYTES,
        }),
        _ => Ok(()),
    }
}

/// `text` as a name [`check_name`] accepts: each character it refuses dropped, then cut
/// to fit.
pub fn fitted_name(text: &str) -> String {
    let mut name: String = text.chars().filter(|&c| named_by(c)).collect();
    name.truncate(MOST_NAME_BYTES);
    name
}

/// Whether a library's name may hold `c`.
fn named_by(c: char) -> bool {
    printable(c) && c != NAME_SEPARATOR
}

/// Whether a text field reads `c` back as written.
fn printable(c: char) -> bool {
    c.is_ascii_graphic() || c == ' '
}

/// A fixed-width, NUL-padded text field in the prefix.
#[derive(Clone, Copy)]
struct TextField {
    at: usize,
    len: usize,
}

impl TextField {
    /// `Name#Variant`, on every stream version.
    const COMBINED: TextField = TextField {
        at: 0x1c,
        len: 0x20,
    };
    /// The long name, present only on [`Version::V6`] streams.
    const LONG_NAME: TextField = TextField {
        at: 0x3c,
        len: 0x20,
    };
    /// The description, present only on [`Version::V6`] streams.
    const DESCRIPTION: TextField = TextField {
        at: 0x5c,
        len: 0x20,
    };

    /// Longest string the field holds, the terminator excluded.
    const fn capacity(self) -> usize {
        self.len - 1
    }

    fn read(self, prefix: &[u8]) -> String {
        let field = &prefix[self.at..self.at + self.len];
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        String::from_utf8_lossy(&field[..end]).into_owned()
    }

    /// Accept only text these fields read back as written. A field is fixed-width,
    /// NUL-terminated and read lossily, so a NUL, a control character or anything
    /// outside printable ASCII is refused.
    fn check_text(text: &str) -> Result<(), Error> {
        match text.chars().find(|&c| !printable(c)) {
            None => Ok(()),
            Some(bad) => Err(ParseError::AssertFail(format!(
                "{text:?} holds {bad:?}, which the field would not read back as written; the \
                 field takes only printable ASCII"
            ))
            .into()),
        }
    }

    /// [`TextField::check_text`], plus a length that fits with the terminator.
    fn check(self, text: &str) -> Result<(), Error> {
        TextField::check_text(text)?;
        if text.len() > self.capacity() {
            return Err(ParseError::OutOfBounds {
                value: format!("{text:?} ({} bytes)", text.len()),
                bound: format!("at most {} bytes", self.capacity()),
            }
            .into());
        }
        Ok(())
    }

    fn write(self, prefix: &mut [u8], text: &str) -> Result<(), Error> {
        self.check(text)?;
        let field = &mut prefix[self.at..self.at + self.len];
        field.fill(0);
        field[..text.len()].copy_from_slice(text.as_bytes());
        Ok(())
    }
}

/// Check one half of `Name#Variant` as a caller supplies it. A separator inside a half
/// would move the split on the next read.
fn check_half(what: &str, text: &str) -> Result<(), Error> {
    if text.contains(NAME_SEPARATOR) {
        return Err(ParseError::AssertFail(format!(
            "the {what} {text:?} holds {NAME_SEPARATOR:?}, which separates the name from the \
             variant in the field they share"
        ))
        .into());
    }
    TextField::check_text(text)
}

/// A piano library (`npno`): the CBIN container with the `CNSP` body kept as read.
///
/// Reads and writes byte-exactly, with the checksum verified. [`Piano::library`] parses
/// the body into the model that the transforms and the writer work on.
pub struct Piano {
    pub file: Cbin<RawBody>,
}

impl Piano {
    pub fn new() -> Piano {
        Piano {
            file: Cbin {
                header: Header::new(FORMAT, (0, 0), 0),
                body: RawBody(Vec::new()),
            },
        }
    }

    pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Piano, Error> {
        Ok(Piano {
            file: cbin::read(reader, FORMAT)?,
        })
    }

    pub fn write_to(&self, writer: &mut (impl Write + Seek)) -> Result<(), Error> {
        self.file.write_to(writer)
    }

    /// The body bytes, after checking the magic and that the prefix offsets are
    /// validated for the stream version.
    fn mapped(&self) -> Result<&[u8], Error> {
        let body = &self.file.body.0;
        check_mapped(body)?;
        Ok(body)
    }

    /// The stream version at body `0x04`.
    pub fn stream_version(&self) -> Result<u16, Error> {
        version_of(&self.file.body.0)
    }

    /// The `(name, variant)` pair from the `Name#Variant` field, such as
    /// `("Electric Grand 1", "CP80")`. The variant is empty when the field has none.
    pub fn name(&self) -> Result<(String, String), Error> {
        let body = self.mapped()?;
        if body.len() < DIRECTORY_AT {
            return Err(short("the prefix"));
        }
        Ok(split_name(&TextField::COMBINED.read(body)))
    }

    /// The 128-entry key map: for each MIDI note, the root note whose strokes play
    /// it, or [`UNCOVERED`].
    pub fn key_map(&self) -> Result<&[u8], Error> {
        self.mapped()?
            .get(KEY_MAP_AT..KEY_MAP_AT + NOTES)
            .ok_or_else(|| short("the key map"))
    }

    /// The container parsed: the prefix, the stroke directory and each stroke's
    /// audio span.
    pub fn library(&self) -> Result<Library<'_>, Error> {
        Library::parse_body(self.file.header.clone(), &self.file.body.0)
    }
}

impl Default for Piano {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Piano {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("npno::Piano")
            .field("header", &self.file.header)
            .field("body_len", &self.file.body.0.len())
            .finish()
    }
}

/// `Name#Variant` split on its separator, as the field spells each half. A field
/// carrying no separator is all name.
fn raw_halves(field: &str) -> (&str, &str) {
    field.split_once(NAME_SEPARATOR).unwrap_or((field, ""))
}

/// `Name#Variant` split on its separator, each half trimmed of the padding vendor
/// libraries put around it.
fn split_name(field: &str) -> (String, String) {
    let (name, variant) = raw_halves(field);
    (name.trim().to_owned(), variant.trim().to_owned())
}

/// `key` as an index into a [`NOTES`]-entry table, or an error naming it.
///
/// Every accessor that reaches the key map or a per-note table goes through this: a
/// `u8` runs to 255, and past the table's last entry the byte belongs to the next
/// table.
fn midi_key(what: &str, key: u8) -> Result<usize, Error> {
    let index = usize::from(key);
    if index < NOTES {
        return Ok(index);
    }
    Err(ParseError::OutOfBounds {
        value: format!("{what} {key}"),
        bound: "a MIDI note from 0 through 127".into(),
    }
    .into())
}

fn short(what: &str) -> Error {
    ParseError::AssertFail(format!("the body ends inside {what}")).into()
}

/// The stream version at body `0x04`, the `CNSP` magic checked first.
fn version_of(body: &[u8]) -> Result<u16, Error> {
    if body.get(..4) != Some(CNSP_MAGIC.as_slice()) {
        return Err(ParseError::AssertFail(format!(
            "body opens {:02x?}, not the CNSP stream",
            body.get(..4).unwrap_or_default()
        ))
        .into());
    }
    let bytes = body
        .get(VERSION_AT..VERSION_AT + 2)
        .ok_or_else(|| ParseError::AssertFail("body ends inside the CNSP header".to_string()))?;
    Ok(u16::from_be_bytes(bytes.try_into().unwrap()))
}

/// Check the magic, and that the prefix offsets are validated for the stream version.
fn check_mapped(body: &[u8]) -> Result<(), Error> {
    let version = version_of(body)?;
    crate::formats::known_version(FORMAT, u32::from(version), KNOWN_VERSIONS)
}

fn overflow(what: &str) -> Error {
    ParseError::OutOfBounds {
        value: what.to_string(),
        bound: "an offset that fits this platform's address space".into(),
    }
    .into()
}

fn be16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// Where a directory of `count` stroke records ends.
fn directory_end(count: usize) -> Result<usize, Error> {
    RECORD
        .checked_mul(count)
        .and_then(|len| DIRECTORY_AT.checked_add(len))
        .ok_or_else(|| overflow("the stroke directory"))
}

/// The audio bytes `blocks` blocks of `block` bytes span.
fn audio_span(blocks: u16, block: usize) -> Result<usize, Error> {
    usize::from(blocks)
        .checked_mul(block)
        .ok_or_else(|| overflow("a stroke's audio span"))
}

/// Where the first audio span starts, given the directory's end and the block size.
///
/// The grid is whole blocks offset by [`AUDIO_ALIGN_BIAS`]. The bytes between the
/// directory and the first span are zero.
fn first_audio_offset(directory_end: usize, block: usize) -> Result<usize, Error> {
    directory_end
        .checked_add(AUDIO_ALIGN_BIAS)
        .map(|biased| biased.div_ceil(block))
        .and_then(|blocks| blocks.checked_mul(block))
        .and_then(|at| at.checked_sub(AUDIO_ALIGN_BIAS))
        .ok_or_else(|| overflow("the first audio offset"))
}

/// What the prefix says about the rest of the body.
struct Extent {
    channels: u16,
    /// Each stroke's root note, in directory order, from the per-root counts.
    roots: Vec<u8>,
    directory_end: usize,
    first_audio: usize,
}

impl Extent {
    /// Read from the first bytes of a body, which must hold the whole prefix.
    fn of(body: &[u8]) -> Result<Extent, Error> {
        check_mapped(body)?;
        let prefix = body
            .get(..DIRECTORY_AT)
            .ok_or_else(|| short("the prefix"))?;

        let version = be16(prefix, VERSION_AT);
        let echo = be16(prefix, VERSION_ECHO_AT);
        if echo != version {
            return Err(ParseError::AssertFail(format!(
                "the stream version {version:#06x} is echoed as {echo:#06x}"
            ))
            .into());
        }

        let channels = be16(prefix, CHANNELS_AT);
        if !(1..=2).contains(&channels) {
            return Err(ParseError::OutOfBounds {
                value: format!("{channels} channels"),
                bound: "1 or 2".into(),
            }
            .into());
        }

        let count = usize::from(be16(prefix, STROKE_COUNT_AT));
        let counts = (0..NOTES).map(|note| usize::from(be16(prefix, ROOT_COUNTS_AT + note * 2)));
        let summed: usize = counts.clone().sum();
        if summed != count {
            return Err(ParseError::AssertFail(format!(
                "the per-root counts sum to {summed} where the stroke count is {count}"
            ))
            .into());
        }
        let mut roots = Vec::new();
        roots
            .try_reserve_exact(count)
            .map_err(|_| overflow("the stroke list"))?;
        roots.extend(
            counts
                .enumerate()
                .flat_map(|(note, n)| std::iter::repeat_n(note as u8, n)),
        );

        let directory_end = directory_end(count)?;
        let first_audio = first_audio_offset(directory_end, block_bytes(channels))?;
        Ok(Extent {
            channels,
            roots,
            directory_end,
            first_audio,
        })
    }
}

/// A sustain loop: a held note that reaches [`Loop::end`] goes on from [`Loop::start`]
/// until the key is released.
///
/// The stroke past the loop's end repeats the audio from its start, up to the end of the
/// block holding the loop's end. Inferred from specimens; not confirmed on hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loop {
    start: u32,
    length: u32,
}

impl Loop {
    /// `None` for an empty loop, or one ending past the last frame a stroke can state.
    pub fn new(start: u32, length: u32) -> Option<Loop> {
        (length > 0 && start.checked_add(length).is_some()).then_some(Loop { start, length })
    }

    pub fn start(self) -> u32 {
        self.start
    }

    pub fn length(self) -> u32 {
        self.length
    }

    /// The first frame past the loop.
    pub fn end(self) -> u32 {
        self.start + self.length
    }
}

/// One recorded note: the directory record, and the audio bytes it owns.
///
/// The record is kept as read except for its audio offset, which is recomputed every
/// time a library is written.
#[derive(Clone, PartialEq, Eq)]
pub struct Stroke<'a> {
    /// The note the recording was made at. It comes from the record's position in
    /// the count table, not from a field of the record. Confirmed on hardware.
    pub root: u8,
    record: [u8; RECORD],
    audio: Cow<'a, [u8]>,
    /// Where the audio sits in the stream an [`Index`] was read from.
    from: Option<Range<u64>>,
}

impl<'a> Stroke<'a> {
    /// The `+0x04` bank byte. Specimens hold only the codes [`Bank`] names; any other
    /// code is preserved.
    pub fn bank_code(&self) -> u8 {
        self.record[REC_BANK]
    }

    pub fn bank(&self) -> Option<Bank> {
        Bank::from_code(self.bank_code())
    }

    /// Softness within the root's bank, where 0 is the loudest recording. A bank's
    /// values need not be contiguous or start at zero.
    ///
    /// A [`Version::V5`] key selects a layer by its value and the next louder one's
    /// ([`Version::threshold`]); a [`Version::V6`] key selects by [`Stroke::threshold`]
    /// alone, and there the layer value changes neither which stroke plays nor how loud.
    /// Either way the loudest layer plays at the top of the velocity range
    /// ([`ne5::velocity::top_velocity`]). Confirmed on hardware. Vendor libraries spread a
    /// root about as [`Version::softest_layer`] says.
    pub fn layer(&self) -> u8 {
        self.record[REC_LAYER]
    }

    /// The threshold at `+0x74` a [`Version::V6`] key selects the stroke by, on the
    /// velocity scale [`ne5::velocity::top_velocity`] reads. Strokes stating 0 throughout
    /// leave only the last of them sounding. Confirmed on hardware. Vendor libraries state
    /// [`Version::threshold`], and [`Version::V5`] libraries, whose keys ignore the byte,
    /// state 0. Inferred from specimens; not confirmed on hardware.
    pub fn threshold(&self) -> u8 {
        self.record[REC_THRESHOLD]
    }

    /// Frames the stroke owns, excluding the block overlap.
    pub fn frames(&self) -> u32 {
        be32(&self.record, REC_FRAMES)
    }

    pub fn blocks(&self) -> u16 {
        be16(&self.record, REC_BLOCKS)
    }

    /// The signed `+0x34` trim the instrument attenuates the stroke by, in units
    /// [`Version::trim_step`] says, over the range [`Version::trims`] says. Confirmed
    /// on hardware.
    pub fn trim(&self) -> i16 {
        be16(&self.record, REC_TRIM) as i16
    }

    /// The sustain loop the marks state, or `None` where they state an empty one.
    pub fn sustain(&self) -> Option<Loop> {
        Loop::new(
            be32(&self.record, REC_MARKS),
            be32(&self.record, REC_MARKS + 4),
        )
    }

    /// The `+0x2e` fade a held loop plays under, which a release stroke zeroes.
    pub fn decay(&self) -> u32 {
        be32(&self.record, REC_DECAY)
    }

    /// The `+0x72` note-off fade: 0 cuts the stroke at key-up, and larger values fade it
    /// out more slowly.
    pub fn note_off_fade(&self) -> u8 {
        self.record[REC_NOTE_OFF]
    }

    /// The [`DECAYS`]-entry decay ladder from `+0x36`.
    pub fn ladder(&self) -> [u32; DECAYS] {
        std::array::from_fn(|entry| be32(&self.record, REC_DECAYS + entry * 4))
    }

    /// The identifier at `+0x6e`. It distinguishes a recording across libraries; any
    /// other meaning is unknown. Inferred from specimens; not confirmed on hardware.
    pub fn id(&self) -> u32 {
        be32(&self.record, REC_ID)
    }

    /// The encoded audio, `blocks × 1022 × channels` bytes.
    pub fn audio(&self) -> &[u8] {
        &self.audio
    }

    /// The record as stored. Its audio offset means nothing here, because the writer
    /// replaces it.
    pub fn record(&self) -> &[u8; RECORD] {
        &self.record
    }
}

impl fmt::Debug for Stroke<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stroke")
            .field("root", &self.root)
            .field("bank", &self.bank_code())
            .field("layer", &self.layer())
            .field("frames", &self.frames())
            .field("blocks", &self.blocks())
            .finish()
    }
}

/// A piano library parsed: the prefix, and every stroke with its audio.
///
/// Strokes borrow their audio from the [`Piano`] they were parsed from, so a transform
/// that drops strokes copies nothing. The model does not store the fields the container
/// derives: the stroke count, the per-root counts and every audio offset.
/// [`Library::to_body`] computes them from the stroke list, so an unmodified library
/// rebuilds to the bytes it was read from.
///
/// Two libraries are equal where they hold the same header, prefix and records, and the
/// same audio, or, read through an [`Index`], the same ranges of their streams.
#[derive(Clone, PartialEq, Eq)]
pub struct Library<'a> {
    /// The container header, carried so a transform yields a whole file.
    pub header: Header,
    /// Body bytes before the directory. The setters edit it; the writer rewrites
    /// the counts within it.
    prefix: Vec<u8>,
    channels: u16,
    strokes: Vec<Stroke<'a>>,
}

impl<'a> Library<'a> {
    /// A whole `.npno` file parsed over a borrowed slice. Every stroke's audio points
    /// into `file`.
    ///
    /// ⚠️ The container's checksum is not verified here. The caller must have checked
    /// the container already.
    pub fn borrow(file: &'a [u8]) -> Result<Library<'a>, Error> {
        let mut head: &[u8] = file;
        let (header, _) = cbin::read_header(&mut head)?;
        if header.tag.as_slice() != FORMAT.as_bytes() {
            return Err(ParseError::WrongFormat {
                expected: FORMAT,
                got: String::from_utf8_lossy(&header.tag).into_owned(),
            }
            .into());
        }
        let start = usize::try_from(header.generation.body_start())
            .map_err(|_| overflow("the container's header"))?;
        let trailer = usize::try_from(header.generation.trailer_len())
            .map_err(|_| overflow("the container's checksum trailer"))?;
        let end = file
            .len()
            .checked_sub(trailer)
            .ok_or_else(|| short("the container's checksum trailer"))?;
        let body = file.get(start..end).ok_or_else(|| short("the header"))?;
        Library::parse_body(header, body)
    }

    fn parse_body(header: Header, body: &'a [u8]) -> Result<Library<'a>, Error> {
        let (skeleton, spans) = Library::skeleton(header, body, body.len())?;
        let strokes = skeleton
            .strokes
            .into_iter()
            .zip(spans)
            .map(|(stroke, span)| Stroke {
                audio: Cow::Borrowed(&body[span]),
                ..stroke
            })
            .collect();
        Ok(Library {
            strokes,
            ..skeleton
        })
    }

    /// Every key map entry names a root the directory holds.
    fn check_key_map(&self) -> Result<(), Error> {
        let roots = self.roots();
        for (key, &root) in self.key_map().iter().enumerate() {
            if root != UNCOVERED && !roots.contains(&root) {
                return Err(ParseError::AssertFail(format!(
                    "key {key} plays root {root}, which no stroke records"
                ))
                .into());
            }
        }
        Ok(())
    }

    pub fn stream_version(&self) -> u16 {
        be16(&self.prefix, VERSION_AT)
    }

    /// The format the stream version states.
    pub fn version(&self) -> Version {
        Version::from_stream(self.stream_version())
            .expect("a library is only parsed or built at a known stream version")
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Bytes in one encoded block, `1022 × channels`.
    pub fn block_bytes(&self) -> usize {
        block_bytes(self.channels)
    }

    pub fn strokes(&self) -> &[Stroke<'a>] {
        &self.strokes
    }

    /// Retrim the `index`-th stroke, in the unit [`Stroke::trim`] reads. An index past
    /// the directory is refused, and so is a trim outside [`Version::trims`], which
    /// would silence the stroke.
    pub fn set_trim(&mut self, index: usize, trim: i16) -> Result<(), Error> {
        let version = self.version();
        let trims = version.trims();
        if !trims.contains(&trim) {
            return Err(ParseError::OutOfBounds {
                value: format!("trim {trim}"),
                bound: format!("{} or more in a {version} library", trims.start()),
            }
            .into());
        }
        put16(&mut self.stroke_mut(index)?.record, REC_TRIM, trim as u16);
        Ok(())
    }

    /// Set the `index`-th stroke's fade, the value [`Stroke::note_off_fade`] reads.
    pub fn set_note_off_fade(&mut self, index: usize, fade: u8) -> Result<(), Error> {
        self.stroke_mut(index)?.record[REC_NOTE_OFF] = fade;
        Ok(())
    }

    fn stroke_mut(&mut self, index: usize) -> Result<&mut Stroke<'a>, Error> {
        let count = self.strokes.len();
        self.strokes.get_mut(index).ok_or_else(|| {
            ParseError::OutOfBounds {
                value: format!("stroke {index}"),
                bound: format!("the {count} strokes the directory holds"),
            }
            .into()
        })
    }

    /// The `(name, variant)` pair, from the same field [`Piano::name`] reads.
    pub fn name(&self) -> (String, String) {
        split_name(&TextField::COMBINED.read(&self.prefix))
    }

    /// The 128-entry key map: the root note that plays each key, or [`UNCOVERED`].
    pub fn key_map(&self) -> &[u8] {
        &self.prefix[KEY_MAP_AT..KEY_MAP_AT + NOTES]
    }

    fn key_map_mut(&mut self) -> &mut [u8] {
        &mut self.prefix[KEY_MAP_AT..KEY_MAP_AT + NOTES]
    }

    /// The root notes the directory records, ascending.
    pub fn roots(&self) -> BTreeSet<u8> {
        self.strokes.iter().map(|s| s.root).collect()
    }

    /// The root note whose strokes play `key`, or `None` where the map leaves the
    /// key uncovered.
    pub fn key_root(&self, key: u8) -> Result<Option<u8>, Error> {
        let root = self.key_map()[midi_key("key", key)?];
        Ok((root != UNCOVERED).then_some(root))
    }

    /// The keys the map routes to `root`, ascending. A root the map never names,
    /// including one outside the MIDI range, has no keys.
    pub fn keys_for(&self, root: u8) -> Vec<u8> {
        self.key_map()
            .iter()
            .enumerate()
            .filter(|&(_, &r)| r == root)
            .map(|(key, _)| key as u8)
            .collect()
    }

    /// The per-key fine tune at `0x18c + key`, in units worth
    /// [`FINE_TUNE_CENTS_PER_UNIT`] each. Confirmed on hardware.
    pub fn fine_tune(&self, key: u8) -> Result<i8, Error> {
        Ok(self.prefix[FINE_TUNE_AT + midi_key("key", key)?] as i8)
    }

    /// Retune one key, in the units [`Library::fine_tune`] reads.
    ///
    /// The unit's size and direction: Confirmed on hardware. That rewriting the byte
    /// retunes the key: Inferred from specimens; not confirmed on hardware.
    pub fn set_fine_tune(&mut self, key: u8, units: i8) -> Result<(), Error> {
        let at = FINE_TUNE_AT + midi_key("key", key)?;
        self.prefix[at] = units as u8;
        Ok(())
    }

    /// The level a [`Version::V5`] key plays its release stroke at, from the per-key
    /// table at `0x30c`. 0 plays no release at all; 43 plays it about 5 dB under where a
    /// [`Version::V6`] release of the same stroke plays, 32 about 13 dB under 43, and 21
    /// near silence. A release follows the note's level at key-up either way. A
    /// [`Version::V6`] key ignores the table. Confirmed on hardware. Vendor libraries
    /// state 38 to 47 at every key whose root has a release stroke, and 0 at every other
    /// key. Inferred from specimens; not confirmed on hardware.
    pub fn release_level(&self, key: u8) -> Result<u8, Error> {
        Ok(self.prefix[RELEASE_LEVEL_AT + midi_key("key", key)?])
    }

    pub fn set_release_level(&mut self, key: u8, level: u8) -> Result<(), Error> {
        self.prefix[RELEASE_LEVEL_AT + midi_key("key", key)?] = level;
        Ok(())
    }

    /// The gain over the whole library at `0x40c`, in tenths of a decibel.
    pub fn gain(&self) -> i8 {
        self.prefix[GAIN_AT] as i8
    }

    pub fn set_gain(&mut self, tenths: i8) {
        self.prefix[GAIN_AT] = tenths as u8;
    }

    /// The highest key the instrument damps at note-off, at `0x40d`.
    pub fn damper_top(&self) -> u8 {
        self.prefix[DAMPER_TOP_AT]
    }

    /// Move the damper limit. [`encode::ALL_KEYS_DAMPED`] leaves no key ringing; a
    /// key past the last MIDI note is refused.
    pub fn set_damper_top(&mut self, key: u8) -> Result<(), Error> {
        self.prefix[DAMPER_TOP_AT] = midi_key("damper limit", key)? as u8;
        Ok(())
    }

    /// The instrument kind the library states at `0x18`; [`encode::Kind::from_code`]
    /// names it.
    pub fn kind_code(&self) -> u8 {
        self.prefix[KIND_AT]
    }

    /// File the library under another kind of instrument.
    ///
    /// The byte does not change how the library sounds. Confirmed on hardware.
    pub fn set_kind(&mut self, kind: encode::Kind) {
        self.prefix[KIND_AT] = kind.code();
    }

    /// The long name at `0x3c` and the description at `0x5c`, which only [`Version::V6`]
    /// libraries carry. Both are `None` on [`Version::V5`].
    ///
    /// They are separate fields, not a split of `Name#Variant`: a library can
    /// spell the long name differently from the name before the `#`, and the description
    /// holds neither the padding nor the size suffix the variant does. Inferred from
    /// specimens; not confirmed on hardware.
    pub fn long_name(&self) -> Option<String> {
        self.split_field(TextField::LONG_NAME)
    }

    /// Vendor libraries name the sampled instrument here, such as "200A" or "Baldwin".
    /// Inferred from specimens; not confirmed on hardware.
    ///
    /// A Stage 4's Info page shows it on a line of its own under the name. Confirmed on
    /// hardware.
    pub fn description(&self) -> Option<String> {
        self.split_field(TextField::DESCRIPTION)
    }

    fn split_field(&self, field: TextField) -> Option<String> {
        self.version()
            .split_name()
            .then(|| field.read(&self.prefix))
    }

    /// Rename the library, leaving the variant alone.
    ///
    /// A name holding [`NAME_SEPARATOR`], or text the field would not read back, is
    /// refused; so is one too long for the field it shares with the variant. Nothing
    /// is written unless every field the rename touches accepts its text.
    ///
    /// On a stream with a long name, the long name is set to the same text. Both
    /// fields hold the library's name, and a rename that moved only one would leave the
    /// old name showing wherever the instrument reads the other. Which field the
    /// instrument reads: Inferred from specimens; not confirmed on hardware.
    pub fn set_name(&mut self, name: &str) -> Result<(), Error> {
        let field = TextField::COMBINED.read(&self.prefix);
        let variant = raw_halves(&field).1.to_owned();
        self.set_name_and_variant(name, &variant)
    }

    /// Replace the variant, the text after [`NAME_SEPARATOR`], leaving both names alone.
    /// A variant holding the separator is refused.
    ///
    /// A Stage 4 shows only the variant's last word, as the library's size, and lists
    /// `Sml`, `Med`, `Lrg` and `XL` as S, M, L and XL. Confirmed on hardware.
    pub fn set_variant(&mut self, variant: &str) -> Result<(), Error> {
        check_half("variant", variant)?;
        let field = TextField::COMBINED.read(&self.prefix);
        let combined = format!("{}{NAME_SEPARATOR}{variant}", raw_halves(&field).0);
        TextField::COMBINED.write(&mut self.prefix, &combined)
    }

    /// Write both halves of the `Name#Variant` field at once.
    ///
    /// The name is checked against the variant it will share the field with, not the
    /// one the prefix holds, so a name that fits beside its new variant is not refused
    /// because of a longer old one. The long name follows the name as it does in
    /// [`Library::set_name`].
    fn set_name_and_variant(&mut self, name: &str, variant: &str) -> Result<(), Error> {
        check_half("name", name)?;
        check_half("variant", variant)?;
        let combined = format!("{name}{NAME_SEPARATOR}{variant}");
        let long = self.version().split_name().then_some(name);
        TextField::COMBINED.check(&combined)?;
        if let Some(long) = long {
            TextField::LONG_NAME.check(long)?;
        }
        TextField::COMBINED.write(&mut self.prefix, &combined)?;
        if let Some(long) = long {
            TextField::LONG_NAME.write(&mut self.prefix, long)?;
        }
        Ok(())
    }

    /// Replace the description at `0x5c`. Refused on a stream with no such field.
    pub fn set_description(&mut self, description: &str) -> Result<(), Error> {
        if !self.version().split_name() {
            return Err(ParseError::AssertFail(format!(
                "a {} library carries no description field",
                self.version()
            ))
            .into());
        }
        TextField::DESCRIPTION.write(&mut self.prefix, description)
    }

    /// Route `key` to `root`, or to nothing when `root` is `None`.
    ///
    /// A root the directory does not record is refused: the instrument would have
    /// no stroke to play. So is a key more than [`MOST_ABOVE_ROOT`] semitones above
    /// its root. A map that already holds one still reads and writes unchanged.
    ///
    /// That the instrument follows a rewritten map: Confirmed on hardware. An Electro 5
    /// played keys routed one semitone above their root, and 6 and 12 below it. A key
    /// routed two above was silent, and the instrument stopped answering USB until it
    /// was power cycled. A key 15 below sounded once and was silent once, with no hang.
    /// No other model, and no distance past two above, was tried.
    ///
    /// That a key routed to nothing is silent: Inferred from specimens; not confirmed
    /// on hardware.
    pub fn set_key_root(&mut self, key: u8, root: Option<u8>) -> Result<(), Error> {
        let key = midi_key("key", key)?;
        if let Some(root) = root {
            midi_key("root", root)?;
            if !self.roots().contains(&root) {
                return Err(ParseError::OutOfBounds {
                    value: format!("root {root}"),
                    bound: "a root the directory records".into(),
                }
                .into());
            }
            if key > usize::from(root) + usize::from(MOST_ABOVE_ROOT) {
                return Err(ParseError::OutOfBounds {
                    value: format!("key {key}"),
                    bound: format!("the keys at most {MOST_ABOVE_ROOT} semitone above root {root}"),
                }
                .into());
            }
        }
        self.key_map_mut()[key] = root.unwrap_or(UNCOVERED);
        Ok(())
    }

    /// Drop every stroke of one bank. Dropping the resonance set turns a large library
    /// into a small one; dropping the release set silences the note-off sample.
    ///
    /// Without [`Bank::Release`] strokes, the instrument damps the note at note-off
    /// where the source library plays a release tail. Confirmed on hardware.
    pub fn drop_bank(&mut self, bank: Bank) -> Change {
        let code = bank.code();
        self.retain_strokes(|s| s.bank_code() != code)
    }

    /// Keep only the layers `keep` selects, per root and bank.
    ///
    /// Confirmed on hardware. A library with its softest layers dropped plays the
    /// softest one left at the velocities they had, and is unchanged at loud ones.
    pub fn keep_layers(&mut self, keep: &Layers) -> Change {
        match keep {
            Layers::Only(layers) => self.retain_strokes(|s| layers.contains(&s.layer())),
            Layers::Loudest(n) => {
                let mut groups: BTreeMap<(u8, u8), BTreeSet<u8>> = BTreeMap::new();
                for stroke in &self.strokes {
                    groups
                        .entry((stroke.root, stroke.bank_code()))
                        .or_default()
                        .insert(stroke.layer());
                }
                let kept: BTreeSet<(u8, u8, u8)> = groups
                    .into_iter()
                    .flat_map(|((root, bank), layers)| {
                        layers.into_iter().take(*n).map(move |l| (root, bank, l))
                    })
                    .collect();
                self.retain_strokes(|s| kept.contains(&(s.root, s.bank_code(), s.layer())))
            }
        }
    }

    /// Keep the strokes `keep` accepts and drop the rest, then uncover the keys whose
    /// root has gone.
    ///
    /// The other transforms here are named cases of this one. Use it for a selection
    /// they do not cover, such as one layer on one root. Each stroke carries its own
    /// predictor seeds and its blocks overlap only each other, so any subset lays out
    /// as a playable library.
    ///
    /// Inferred from specimens; not confirmed on hardware. The hardware results cover
    /// only [`Library::drop_bank`] and [`Library::keep_layers`].
    pub fn retain_strokes(&mut self, keep: impl FnMut(&Stroke<'a>) -> bool) -> Change {
        let strokes_before = self.strokes.len();
        let roots_before = self.roots().len();
        self.strokes.retain(keep);
        let roots = self.roots();
        let mut keys_uncovered = 0;
        for slot in self.key_map_mut() {
            if *slot != UNCOVERED && !roots.contains(slot) {
                *slot = UNCOVERED;
                keys_uncovered += 1;
            }
        }
        Change {
            strokes_removed: strokes_before - self.strokes.len(),
            roots_removed: roots_before - roots.len(),
            keys_uncovered,
        }
    }

    /// Uncover every key outside `range`, then drop the roots nothing plays anymore.
    /// Keys inside the range keep the roots they had.
    ///
    /// That an uncovered key falls silent instead of borrowing a neighboring root:
    /// Inferred from specimens; not confirmed on hardware.
    pub fn cut_range(&mut self, range: RangeInclusive<u8>) -> Result<Change, Error> {
        midi_key("the range's lowest key", *range.start())?;
        midi_key("the range's highest key", *range.end())?;
        Ok(self.restrict(|key| range.contains(&key)))
    }

    /// Two libraries, one covering the keys below `key` and one covering `key` and
    /// above, each cut the way [`Library::cut_range`] cuts.
    ///
    /// A root whose keys straddle `key` lands in both halves, since each half must play
    /// on its own, so the two together can hold more strokes than the original. Each half
    /// carries [`Library::cut_range`]'s provenance.
    pub fn split_at(&self, key: u8) -> Result<(Library<'a>, Library<'a>), Error> {
        midi_key("the split key", key)?;
        let mut low = self.clone();
        let mut high = self.clone();
        low.restrict(|k| k < key);
        high.restrict(|k| k >= key);
        Ok((low, high))
    }

    /// Uncover every key `keep` rejects, then drop the roots nothing plays.
    fn restrict(&mut self, keep: impl Fn(u8) -> bool) -> Change {
        let mut uncovered = 0;
        for (key, slot) in self.key_map_mut().iter_mut().enumerate() {
            if !keep(key as u8) && *slot != UNCOVERED {
                *slot = UNCOVERED;
                uncovered += 1;
            }
        }
        let live: BTreeSet<u8> = self.key_map().iter().copied().collect();
        let mut change = self.retain_strokes(|s| live.contains(&s.root));
        change.keys_uncovered += uncovered;
        change
    }

    /// Bytes the body would occupy.
    pub fn body_len(&self) -> Result<usize, Error> {
        let (_, len) = self.extent(|stroke| stroke.audio.len() as u64)?;
        Ok(len)
    }

    /// The first audio offset and the body length the current stroke list implies,
    /// once the list is one the directory can state.
    ///
    /// A stroke whose audio, `audio_len` bytes, is not the `blocks × block_bytes` its
    /// record states is refused, because a read of the resulting body would reject it.
    fn extent(&self, audio_len: impl Fn(&Stroke<'a>) -> u64) -> Result<(usize, usize), Error> {
        u16::try_from(self.strokes.len()).map_err(|_| ParseError::OutOfBounds {
            value: format!("{} strokes", self.strokes.len()),
            bound: "the u16 stroke count the directory holds".into(),
        })?;
        if self.strokes.windows(2).any(|w| w[0].root > w[1].root) {
            return Err(ParseError::AssertFail(
                "the strokes are not in ascending root order, which the per-root counts \
                 require"
                    .into(),
            )
            .into());
        }
        let block = self.block_bytes();
        let first = first_audio_offset(directory_end(self.strokes.len())?, block)?;
        let mut len = first;
        for (index, stroke) in self.strokes.iter().enumerate() {
            let span = audio_span(stroke.blocks(), block)?;
            let held = audio_len(stroke);
            if u64::try_from(span) != Ok(held) {
                return Err(ParseError::AssertFail(format!(
                    "stroke {index} holds {held} audio bytes where the {} block(s) its \
                     record states span {span}",
                    stroke.blocks()
                ))
                .into());
            }
            len = len.checked_add(span).ok_or_else(|| overflow("the audio"))?;
        }
        Ok((first, len))
    }

    /// Lay the body out: the prefix with its counts rewritten, the directory with
    /// every audio offset recomputed, the zero gap, then the audio spans in
    /// directory order.
    ///
    /// Confirmed on hardware. The instrument accepts a body laid out here, even with a
    /// directory the transforms shortened and every span moved, and plays it at the
    /// source library's level.
    pub fn to_body(&self) -> Result<Vec<u8>, Error> {
        let (first, len) = self.extent(|stroke| stroke.audio.len() as u64)?;
        let mut out = Vec::new();
        out.try_reserve_exact(len)
            .map_err(|_| overflow("the body"))?;
        self.write_body(&mut out, first, |stroke, out| {
            out.write_all(&stroke.audio)?;
            Ok(())
        })?;
        Ok(out)
    }

    /// Write the library as a file to `w`, each stroke's audio as the library holds it:
    /// the bytes [`Library::to_piano`] writes, without a copy of the library held beside
    /// them.
    pub fn write_to(&self, w: &mut (impl Write + Seek)) -> Result<(), Error> {
        let (first, _) = self.extent(|stroke| stroke.audio.len() as u64)?;
        cbin::write_with(&self.header, w, |body| {
            self.write_body(body, first, |stroke, body| {
                body.write_all(&stroke.audio)?;
                Ok(())
            })
        })?;
        Ok(())
    }

    /// Write the library as a file to `w`, reading each stroke's audio from `source`,
    /// the stream the [`Index`] its strokes came from was read from. The bytes are
    /// those [`Library::to_piano`] writes for the same library holding its audio.
    ///
    /// Memory is the prefix and the largest stroke: one stroke's audio is read and
    /// written before the next is read. The type-1 checksum ahead of the body is a
    /// placeholder until the body has streamed past, then one seek writes it.
    ///
    /// A stroke not read through an [`Index`] is refused before anything is written.
    pub fn write_from(
        &self,
        w: &mut (impl Write + Seek),
        source: &mut impl AudioSource,
    ) -> Result<(), Error> {
        if let Some(index) = self.strokes.iter().position(|stroke| stroke.from.is_none()) {
            return Err(ParseError::AssertFail(format!(
                "stroke {index} was not read through an index, so it has no range to read its \
                 audio from"
            ))
            .into());
        }
        let range = |stroke: &Stroke<'a>| stroke.from.clone().unwrap_or_default();
        let (first, _) = self.extent(|stroke| {
            let range = range(stroke);
            range.end.saturating_sub(range.start)
        })?;
        let mut audio = Vec::new();
        cbin::write_with(&self.header, w, |body| {
            self.write_body(body, first, |stroke, body| {
                let range = range(stroke);
                let len = usize::try_from(range.end - range.start)
                    .map_err(|_| overflow("a stroke's audio"))?;
                audio.clear();
                audio
                    .try_reserve_exact(len)
                    .map_err(|_| overflow("a stroke's audio"))?;
                audio.resize(len, 0);
                source.read_audio(range.start, &mut audio)?;
                body.write_all(&audio)?;
                Ok(())
            })
        })?;
        Ok(())
    }

    /// Write the body [`Library::to_body`] lays out to `w`, each stroke's audio by
    /// `audio`, with the first span at body offset `first`.
    fn write_body<W: Write>(
        &self,
        w: &mut W,
        first: usize,
        mut audio: impl FnMut(&Stroke<'a>, &mut W) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut prefix = self.prefix.clone();
        put16(&mut prefix, CHANNELS_AT, self.channels);
        let count = u16::try_from(self.strokes.len()).expect("extent checked the count");
        put16(&mut prefix, STROKE_COUNT_AT, count);
        for note in 0..NOTES {
            let n = self
                .strokes
                .iter()
                .filter(|s| usize::from(s.root) == note)
                .count();
            let n = u16::try_from(n).expect("a per-root count is at most the stroke count");
            put16(&mut prefix, ROOT_COUNTS_AT + note * 2, n);
        }
        w.write_all(&prefix)?;

        let mut at = first;
        for stroke in &self.strokes {
            let start = u32::try_from(at).map_err(|_| ParseError::OutOfBounds {
                value: format!("audio offset {at:#x}"),
                bound: "the u32 offset a stroke record holds".into(),
            })?;
            let mut record = stroke.record;
            put32(&mut record, REC_START, start);
            w.write_all(&record)?;
            at = at
                .checked_add(audio_span(stroke.blocks(), self.block_bytes())?)
                .ok_or_else(|| overflow("the audio"))?;
        }
        let gap = first
            .checked_sub(directory_end(self.strokes.len())?)
            .ok_or_else(|| overflow("the alignment gap"))?;
        w.write_all(&vec![0; gap])?;
        for stroke in &self.strokes {
            audio(stroke, w)?;
        }
        Ok(())
    }

    /// The library as a file, ready to write. The container recomputes its own
    /// checksum.
    ///
    /// The u32 at body `0x06` is unique per file and is not a checksum, a size or a
    /// hash of the contents. With nothing to recompute it from, an edit keeps the
    /// source's value. A library carrying its source's value loads and plays. Confirmed
    /// on hardware. What the word means is unknown.
    pub fn to_piano(&self) -> Result<Piano, Error> {
        Ok(Piano {
            file: Cbin {
                header: self.header.clone(),
                body: RawBody(self.to_body()?),
            },
        })
    }
}

impl Library<'static> {
    /// The prefix and the directory of a body `body_len` bytes long, with no audio, and
    /// each stroke's audio span as body offsets.
    ///
    /// `head` is the body from its first byte through the alignment gap, and may run
    /// on into the audio. Every check a parse makes is made here, and none reads audio.
    fn skeleton(
        header: Header,
        head: &[u8],
        body_len: usize,
    ) -> Result<(Library<'static>, Vec<Range<usize>>), Error> {
        let Extent {
            channels,
            roots,
            directory_end,
            first_audio,
        } = Extent::of(head)?;
        let records = head
            .get(DIRECTORY_AT..directory_end)
            .ok_or_else(|| short("the stroke directory"))?;
        let pad = head
            .get(directory_end..first_audio)
            .ok_or_else(|| short("the alignment gap before the audio"))?;
        if pad.iter().any(|&b| b != 0) {
            return Err(ParseError::AssertFail(
                "the alignment gap before the audio is not zero".into(),
            )
            .into());
        }

        let block = block_bytes(channels);
        let mut strokes = Vec::new();
        let mut spans = Vec::new();
        strokes
            .try_reserve_exact(roots.len())
            .and_then(|()| spans.try_reserve_exact(roots.len()))
            .map_err(|_| overflow("the stroke list"))?;
        let mut at = first_audio;
        for (i, (record, root)) in records.chunks_exact(RECORD).zip(roots).enumerate() {
            let record: [u8; RECORD] = record.try_into().expect("chunks are one record long");
            let start = be32(&record, REC_START);
            if usize::try_from(start) != Ok(at) {
                return Err(ParseError::AssertFail(format!(
                    "stroke {i} starts at {start:#x} where the spans before it end at {at:#x}"
                ))
                .into());
            }
            let span = audio_span(be16(&record, REC_BLOCKS), block)?;
            let end = at.checked_add(span).ok_or_else(|| overflow("the audio"))?;
            if end > body_len {
                return Err(short("a stroke's audio span"));
            }
            strokes.push(Stroke {
                root,
                record,
                audio: Cow::Owned(Vec::new()),
                from: None,
            });
            spans.push(at..end);
            at = end;
        }
        if at != body_len {
            return Err(ParseError::AssertFail(format!(
                "the audio ends at {at:#x} where the body ends at {body_len:#x}"
            ))
            .into());
        }

        let library = Library {
            header,
            prefix: head[..DIRECTORY_AT].to_vec(),
            channels,
            strokes,
        };
        library.check_key_map()?;
        Ok((library, spans))
    }
}

/// Where [`Library::write_from`] reads each stroke's audio: the stream an [`Index`]
/// was read from, one stroke's range at a time.
pub trait AudioSource {
    /// Fill `buf` with the bytes at stream position `at` onward.
    fn read_audio(&mut self, at: u64, buf: &mut [u8]) -> std::io::Result<()>;
}

impl<R: Read + Seek> AudioSource for R {
    fn read_audio(&mut self, at: u64, buf: &mut [u8]) -> std::io::Result<()> {
        cbin::read_at(self, at, buf)
    }
}

impl fmt::Debug for Library<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, variant) = self.name();
        f.debug_struct("npno::Library")
            .field("name", &name)
            .field("variant", &variant)
            .field(
                "stream_version",
                &format_args!("{:#06x}", self.stream_version()),
            )
            .field("channels", &self.channels)
            .field("strokes", &self.strokes.len())
            .field("roots", &self.roots().len())
            .finish()
    }
}

fn block_bytes(channels: u16) -> usize {
    codec::BLOCK_WORDS * 2 * usize::from(channels)
}

#[cfg(test)]
mod tests {
    use super::synthetic::{take, Build};
    use super::*;

    #[test]
    fn the_name_field_splits_on_the_separator() {
        let piano = Build::new().piano();
        assert_eq!(piano.stream_version().unwrap(), 0x450);
        assert_eq!(
            piano.name().unwrap(),
            ("Test Piano".to_string(), "Variant".to_string())
        );
    }

    #[test]
    fn an_unknown_stream_version_still_round_trips_but_does_not_decode() {
        let mut build = Build::new();
        build.version = 0x500;
        let piano = build.piano();
        assert_eq!(piano.stream_version().unwrap(), 0x500);
        assert!(
            piano.name().is_err(),
            "the name offset is validated only for known versions"
        );
        assert!(piano.key_map().is_err());
        assert!(piano.library().is_err());
    }

    #[test]
    fn a_body_without_the_magic_is_refused() {
        let mut piano = Build::new().piano();
        piano.file.body.0[0] = b'Q';
        assert!(piano.name().is_err(), "a non-CNSP body has no name to read");
    }

    #[test]
    fn a_library_rebuilds_to_the_bytes_it_was_read_from() {
        let piano = Build::new().piano();
        let rebuilt = piano.library().unwrap().to_body().unwrap();
        assert_eq!(rebuilt, piano.file.body.0);
    }

    #[test]
    fn the_directory_reports_each_strokes_root_bank_and_layer() {
        let piano = Build::new().piano();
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
                (60, Some(Bank::Release), 3),
                (72, Some(Bank::Attack), 0),
            ]
        );
        assert_eq!(library.keys_for(60), [60, 61]);
    }

    #[test]
    fn a_stroke_whose_start_does_not_abut_the_one_before_is_refused() {
        let mut piano = Build::new().piano();
        let second = DIRECTORY_AT + RECORD;
        let start = be32(&piano.file.body.0, second + REC_START);
        put32(&mut piano.file.body.0, second, start + 2);
        let error = piano.library().unwrap_err().to_string();
        assert!(error.contains("stroke 1 starts at"), "{error}");
    }

    #[test]
    fn a_key_routed_to_a_root_no_stroke_records_is_refused() {
        let mut build = Build::new();
        build.map.push((80, 80));
        let error = build.piano().library().unwrap_err().to_string();
        assert!(error.contains("key 80 plays root 80"), "{error}");
    }

    #[test]
    fn a_count_table_that_does_not_sum_to_the_stroke_count_is_refused() {
        let mut piano = Build::new().piano();
        let at = ROOT_COUNTS_AT + 60 * 2;
        put16(&mut piano.file.body.0, at, 5);
        let error = piano.library().unwrap_err().to_string();
        assert!(error.contains("per-root counts sum to"), "{error}");
    }

    #[test]
    fn dropping_a_bank_moves_the_audio_and_leaves_the_rest_unchanged() {
        let piano = Build::new().piano();
        let before = piano.library().unwrap();
        let mut after = piano.library().unwrap();
        let change = after.drop_bank(Bank::Release);
        assert_eq!(
            change,
            Change {
                strokes_removed: 1,
                roots_removed: 0,
                keys_uncovered: 0
            }
        );

        let body = after.to_body().unwrap();
        let trimmed = Piano {
            file: Cbin {
                header: after.header.clone(),
                body: RawBody(body),
            },
        };
        let reparsed = trimmed.library().unwrap();
        assert_eq!(reparsed.strokes().len(), 2);
        for (kept, moved) in before
            .strokes()
            .iter()
            .filter(|s| s.bank() != Some(Bank::Release))
            .zip(reparsed.strokes())
        {
            assert_eq!(
                kept.audio(),
                moved.audio(),
                "a kept span changed when it moved"
            );
            assert_eq!(kept.id(), moved.id());
            assert_eq!(&kept.record()[REC_BANK..], &moved.record()[REC_BANK..]);
        }
    }

    #[test]
    fn dropping_every_stroke_of_a_root_uncovers_the_keys_it_played() {
        let mut build = Build::new();
        build.takes = vec![
            take(60, Bank::Attack, 0, 1),
            take(72, Bank::Resonance, 0, 1),
        ];
        let piano = build.piano();
        let mut library = piano.library().unwrap();
        let change = library.drop_bank(Bank::Resonance);
        assert_eq!(change.strokes_removed, 1);
        assert_eq!(change.roots_removed, 1);
        assert_eq!(change.keys_uncovered, 1);
        assert_eq!(library.key_map()[72], UNCOVERED);
        library.to_body().unwrap();
    }

    #[test]
    fn keeping_the_loudest_layer_keeps_one_per_root_and_bank() {
        let mut build = Build::new();
        build.takes = vec![
            take(60, Bank::Attack, 0, 1),
            take(60, Bank::Attack, 5, 1),
            take(60, Bank::Release, 26, 1),
            take(60, Bank::Release, 30, 1),
            take(72, Bank::Attack, 1, 1),
        ];
        let piano = build.piano();
        let mut library = piano.library().unwrap();
        library.keep_layers(&Layers::Loudest(1));
        let kept: Vec<(u8, u8, u8)> = library
            .strokes()
            .iter()
            .map(|s| (s.root, s.bank_code(), s.layer()))
            .collect();
        assert_eq!(kept, [(60, 0, 0), (60, 2, 26), (72, 0, 1)]);
    }

    #[test]
    fn keeping_named_layers_takes_them_wherever_they_occur() {
        let mut build = Build::new();
        build.takes = vec![
            take(60, Bank::Attack, 0, 1),
            take(60, Bank::Attack, 5, 1),
            take(72, Bank::Attack, 5, 1),
        ];
        let piano = build.piano();
        let mut library = piano.library().unwrap();
        library.keep_layers(&Layers::Only([5].into_iter().collect()));
        let kept: Vec<(u8, u8)> = library
            .strokes()
            .iter()
            .map(|s| (s.root, s.layer()))
            .collect();
        assert_eq!(kept, [(60, 5), (72, 5)]);
    }

    /// One layer on one root, which no named transform expresses. Rejected strokes go,
    /// accepted ones stay unchanged, and a root left with no strokes uncovers its keys.
    #[test]
    fn retaining_strokes_drops_what_the_predicate_rejects_and_nothing_else() {
        let mut build = Build::new();
        build.takes = vec![
            take(60, Bank::Attack, 0, 1),
            take(60, Bank::Attack, 5, 1),
            take(72, Bank::Attack, 5, 2),
        ];
        let piano = build.piano();

        let mut kept_all = piano.library().unwrap();
        let unchanged = kept_all.retain_strokes(|_| true);
        assert_eq!(unchanged, Change::default());
        assert_eq!(
            kept_all.to_body().unwrap(),
            piano.file.body.0,
            "a predicate that rejects nothing re-lays the body it read"
        );

        let mut library = piano.library().unwrap();
        let change = library.retain_strokes(|s| !(s.root == 72 && s.layer() == 5));
        assert_eq!(
            change,
            Change {
                strokes_removed: 1,
                roots_removed: 1,
                keys_uncovered: 1,
            }
        );
        let left: Vec<(u8, u8)> = library
            .strokes()
            .iter()
            .map(|s| (s.root, s.layer()))
            .collect();
        assert_eq!(left, [(60, 0), (60, 5)]);
        assert_eq!(
            library.key_map()[72],
            UNCOVERED,
            "root 72 lost every stroke, so its key should be uncovered"
        );
        assert_eq!(library.key_map()[60], 60, "root 60 should be untouched");
        library.to_body().unwrap();
    }

    /// The builder returns a whole `.npno` file that another crate's tests can read
    /// through `from_stream`.
    #[test]
    fn a_synthetic_library_reads_back_as_the_file_it_was_built_as() {
        let bytes = Build::new().bytes().unwrap();
        let entity = crate::from_stream(&mut std::io::Cursor::new(&bytes)).unwrap();
        let crate::Entity::Piano(piano) = &entity else {
            panic!("{entity:?} is not a piano library");
        };
        assert_eq!(
            piano.name().unwrap(),
            ("Test Piano".to_string(), "Variant".to_string())
        );
        assert_eq!(piano.library().unwrap().strokes().len(), 3);
        assert_eq!(crate::to_bytes(&entity).unwrap(), bytes);
    }

    /// A borrowed library is a view over the caller's bytes, so its audio is never
    /// copied.
    #[test]
    fn borrowing_a_file_reads_it_without_copying_the_audio() {
        let bytes = Build::new().bytes().unwrap();
        let library = Library::borrow(&bytes).unwrap();

        let base = bytes.as_ptr() as usize;
        let within = base..base + bytes.len();
        for stroke in library.strokes() {
            let at = stroke.audio().as_ptr() as usize;
            assert!(
                within.contains(&at),
                "{stroke:?} holds a copy of its audio, not the caller's bytes"
            );
        }
        assert_eq!(library.name(), ("Test Piano".into(), "Variant".into()));
        assert_eq!(library.strokes().len(), 3);
        assert_eq!(library.to_body().unwrap(), Build::new().body());
    }

    #[test]
    fn borrowing_refuses_a_container_that_is_not_a_whole_piano_library() {
        let bytes = Build::new().bytes().unwrap();

        let mut other = bytes.clone();
        other[0x08..0x0c].copy_from_slice(b"nsmp");
        let error = Library::borrow(&other).unwrap_err().to_string();
        assert!(error.contains("expected a npno file, got nsmp"), "{error}");

        let error = Library::borrow(&bytes[..bytes.len() - 1])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("ends inside a stroke's audio span"),
            "{error}"
        );
    }

    #[test]
    fn cutting_the_range_drops_the_roots_nothing_plays_anymore() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        let change = library.cut_range(0..=70).unwrap();
        assert_eq!(change.keys_uncovered, 1);
        assert_eq!(change.roots_removed, 1);
        assert_eq!(library.roots(), [60].into_iter().collect());
        assert_eq!(library.key_map()[72], UNCOVERED);
        assert_eq!(library.key_map()[60], 60);
    }

    #[test]
    fn a_split_gives_each_half_the_roots_its_keys_play() {
        let piano = Build::new().piano();
        let (low, high) = piano.library().unwrap().split_at(70).unwrap();
        assert_eq!(low.roots(), [60].into_iter().collect());
        assert_eq!(high.roots(), [72].into_iter().collect());
        assert_eq!(low.keys_for(60), [60, 61]);
        assert_eq!(high.keys_for(72), [72]);
        let audio: usize = piano
            .library()
            .unwrap()
            .strokes()
            .iter()
            .map(|s| s.audio().len())
            .sum();
        let halves: usize = [&low, &high]
            .iter()
            .flat_map(|l| l.strokes())
            .map(|s| s.audio().len())
            .sum();
        assert_eq!(
            halves, audio,
            "with no straddling root, a split should hold every stroke once"
        );
    }

    #[test]
    fn a_rename_carries_the_long_name_with_it_and_leaves_the_description_alone() {
        let mut build = Build::new();
        build.version = Version::V6.stream();
        let piano = build.piano();
        let mut library = piano.library().unwrap();
        library.set_description("Nordiska").unwrap();
        library.set_name("Renamed").unwrap();
        library.set_variant("Nordiska  Sml").unwrap();
        assert_eq!(library.name(), ("Renamed".into(), "Nordiska  Sml".into()));
        assert_eq!(library.long_name().as_deref(), Some("Renamed"));
        assert_eq!(
            library.description().as_deref(),
            Some("Nordiska"),
            "the description is a separate field from the variant"
        );
    }

    #[test]
    fn the_older_stream_has_no_long_name_or_description_to_read_or_write() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        assert_eq!(library.stream_version(), 0x450);
        assert_eq!(library.long_name(), None);
        assert_eq!(library.description(), None);
        assert!(library.set_description("Nordiska").is_err());
    }

    #[test]
    fn a_name_past_the_field_is_refused_without_changing_it() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        let too_long = "x".repeat(TextField::COMBINED.capacity());
        assert!(library.set_name(&too_long).is_err());
        assert_eq!(library.name().0, "Test Piano");
    }

    #[test]
    fn a_remap_to_a_root_the_directory_does_not_record_is_refused() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        assert!(library.set_key_root(64, Some(61)).is_err());
        library.set_key_root(64, Some(72)).unwrap();
        assert_eq!(library.keys_for(72), [64, 72]);
        assert_eq!(library.key_root(64).unwrap(), Some(72));
        library.set_key_root(64, None).unwrap();
        assert_eq!(library.keys_for(72), [72]);
        assert_eq!(library.key_root(64).unwrap(), None);
    }

    #[test]
    fn a_key_more_than_a_semitone_above_its_root_is_refused() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        library.set_key_root(60, Some(60)).unwrap();
        library.set_key_root(61, Some(60)).unwrap();
        library.set_key_root(40, Some(72)).unwrap();
        assert_eq!(library.keys_for(60), [60, 61]);
        assert_eq!(library.keys_for(72), [40, 72]);

        let before = library.to_body().unwrap();
        let refused = library.set_key_root(62, Some(60)).unwrap_err().to_string();
        assert!(refused.contains("key 62"), "{refused}");
        assert!(library.set_key_root(127, Some(72)).is_err());
        assert_eq!(
            library.to_body().unwrap(),
            before,
            "a refused route changes nothing"
        );

        library.set_key_root(61, None).unwrap();
        assert_eq!(library.key_root(61).unwrap(), None);

        let mut highest = Build::new();
        highest.takes.push(take(127, Bank::Attack, 0, 1));
        let piano = highest.piano();
        let mut library = piano.library().unwrap();
        library.set_key_root(127, Some(127)).unwrap();
        library.set_key_root(126, Some(127)).unwrap();
        assert_eq!(library.keys_for(127), [126, 127]);
    }

    #[test]
    fn a_map_already_routing_a_key_two_above_its_root_reads_writes_and_edits() {
        let mut build = Build::new();
        build.map.push((62, 60));
        let bytes = build.bytes().unwrap();
        let entity = crate::from_stream(&mut std::io::Cursor::new(&bytes)).unwrap();
        assert_eq!(crate::to_bytes(&entity).unwrap(), bytes);

        let piano = build.piano();
        let mut library = piano.library().unwrap();
        assert_eq!(library.key_root(62).unwrap(), Some(60));
        let before = library.to_body().unwrap();
        library.set_fine_tune(62, 3).unwrap();
        library.set_key_root(72, None).unwrap();
        assert_eq!(
            changed(&before, &library.to_body().unwrap()),
            [KEY_MAP_AT + 72, FINE_TUNE_AT + 62],
            "edits beside the route write only their own bytes"
        );
        assert_eq!(library.key_root(62).unwrap(), Some(60));
    }

    #[test]
    fn fine_tune_reads_and_writes_the_per_key_byte() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        assert_eq!(library.fine_tune(60).unwrap(), 0);
        library.set_fine_tune(60, -4).unwrap();
        assert_eq!(library.fine_tune(60).unwrap(), -4);
        assert_eq!(library.to_body().unwrap()[FINE_TUNE_AT + 60], 0xfc);
    }

    /// Offsets at which two bodies of the same length differ: an edit's footprint.
    fn changed(before: &[u8], after: &[u8]) -> Vec<usize> {
        assert_eq!(before.len(), after.len(), "the body changed length");
        (0..before.len())
            .filter(|&at| before[at] != after[at])
            .collect()
    }

    #[test]
    fn the_gain_and_the_damper_limit_each_write_one_byte_of_the_prefix() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        let before = library.to_body().unwrap();

        library.set_gain(-20);
        let gained = library.to_body().unwrap();
        assert_eq!(library.gain(), -20);
        assert_eq!(gained[GAIN_AT], 0xec, "tenths of a decibel, signed");
        assert_eq!(changed(&before, &gained), [GAIN_AT]);

        library.set_damper_top(90).unwrap();
        let damped = library.to_body().unwrap();
        assert_eq!(library.damper_top(), 90);
        assert_eq!(changed(&gained, &damped), [DAMPER_TOP_AT]);
    }

    #[test]
    fn the_instrument_kind_writes_one_byte_and_reads_back_as_the_kind_it_was_given() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        let before = library.to_body().unwrap();

        library.set_kind(encode::Kind::Wurlitzer);
        let filed = library.to_body().unwrap();
        assert_eq!(
            encode::Kind::from_code(library.kind_code()),
            Some(encode::Kind::Wurlitzer)
        );
        assert_eq!(changed(&before, &filed), [KIND_AT]);
    }

    #[test]
    fn a_damper_limit_past_the_last_midi_note_is_refused_without_moving_the_one_held() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        library.set_damper_top(encode::ALL_KEYS_DAMPED).unwrap();
        let before = library.to_body().unwrap();
        assert!(library.set_damper_top(NOTES as u8).is_err());
        assert_eq!(library.damper_top(), encode::ALL_KEYS_DAMPED);
        assert_eq!(library.to_body().unwrap(), before);
    }

    /// The trim is two bytes: a one-byte value, a two-byte value and a negative value
    /// each write the whole field and nothing else.
    #[test]
    fn a_retrim_writes_both_bytes_of_one_strokes_own_field() {
        let piano = signed().piano();
        let mut library = piano.library().unwrap();
        assert!(library.strokes().iter().all(|s| s.trim() == 0));
        let before = library.to_body().unwrap();
        let at = DIRECTORY_AT + RECORD + REC_TRIM;

        library.set_trim(1, 7).unwrap();
        let low = library.to_body().unwrap();
        assert_eq!(library.strokes()[1].trim(), 7);
        assert_eq!(changed(&before, &low), [at + 1]);

        library.set_trim(1, 0x0107).unwrap();
        let high = library.to_body().unwrap();
        assert_eq!(library.strokes()[1].trim(), 0x0107);
        assert_eq!(changed(&low, &high), [at]);

        library.set_trim(1, -24).unwrap();
        let negative = library.to_body().unwrap();
        assert_eq!(library.strokes()[1].trim(), -24);
        assert_eq!(negative[at..at + 2], [0xff, 0xe8]);
        assert_eq!(changed(&high, &negative), [at, at + 1]);

        let error = library.set_trim(3, 4).unwrap_err().to_string();
        assert!(error.contains("stroke 3"), "{error}");
        assert_eq!(
            library.to_body().unwrap(),
            negative,
            "a refused retrim leaves the directory alone"
        );
    }

    /// A 6.x threshold sits midway between a layer's value and the louder one's; a 5.x key
    /// splits at the same midpoint of its values taken five times over.
    #[test]
    fn a_layer_plays_from_halfway_to_the_louder_one_on_its_versions_scale() {
        assert_eq!(Version::V6.threshold(None, 68), 34);
        assert_eq!(Version::V6.threshold(Some(30), 60), 45);
        assert_eq!(Version::V5.threshold(None, 0), 0);
        assert_eq!(Version::V5.threshold(Some(0), 6), 15);
        assert_eq!(Version::V5.threshold(Some(6), 12), 45);
        assert_eq!(Version::V5.highest_played_layer(), 40);
        assert_eq!(Version::V6.highest_played_layer(), 200);
    }

    /// A `0x464` build, the stream version that holds negative trims.
    fn signed() -> Build {
        Build {
            version: 0x464,
            ..Build::new()
        }
    }

    #[test]
    fn a_negative_retrim_of_a_0x450_library_is_refused_and_writes_nothing() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        assert_eq!(library.stream_version(), 0x450);
        let before = library.to_body().unwrap();

        let error = library.set_trim(1, -1).unwrap_err().to_string();
        assert!(error.contains("trim -1"), "{error}");
        assert_eq!(library.to_body().unwrap(), before);

        library.set_trim(1, 0).unwrap();
        assert_eq!(library.to_body().unwrap(), before, "0 is the trim it held");
    }

    #[test]
    fn a_trim_stored_as_0xffe8_reads_as_minus_24() {
        let mut body = signed().body();
        let at = DIRECTORY_AT + RECORD + REC_TRIM;
        body[at..at + 2].copy_from_slice(&[0xff, 0xe8]);
        let piano = Piano {
            file: Cbin {
                header: Header::new(FORMAT, (0, 0), 530),
                body: RawBody(body),
            },
        };
        let library = piano.library().unwrap();
        let trims: Vec<i16> = library.strokes().iter().map(Stroke::trim).collect();
        assert_eq!(trims, [0, -24, 0]);
    }

    #[test]
    fn an_edit_that_leaves_the_trim_alone_keeps_a_negative_trim_byte_for_byte() {
        let mut build = signed();
        build.takes[0] = build.takes[0].trim(-24);
        build.takes[2] = build.takes[2].trim(-162);
        let piano = build.piano();
        let mut library = piano.library().unwrap();
        let before = library.to_body().unwrap();
        assert_eq!(
            before,
            build.body(),
            "an unedited library rebuilds verbatim"
        );

        library.set_gain(-20);
        library.set_fine_tune(60, -4).unwrap();
        library.set_name("Renamed").unwrap();
        let after = library.to_body().unwrap();
        for index in [0, 2] {
            let at = DIRECTORY_AT + index * RECORD + REC_TRIM;
            assert_eq!(
                after[at..at + 2],
                before[at..at + 2],
                "stroke {index}'s trim"
            );
        }
        let trims: Vec<i16> = library.strokes().iter().map(Stroke::trim).collect();
        assert_eq!(trims, [-24, 0, -162]);
    }

    #[test]
    fn a_note_off_fade_writes_one_strokes_own_byte() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        let before = library.to_body().unwrap();

        library.set_note_off_fade(1, 32).unwrap();
        let after = library.to_body().unwrap();
        assert_eq!(library.strokes()[1].note_off_fade(), 32);
        assert_eq!(
            changed(&before, &after),
            [DIRECTORY_AT + RECORD + REC_NOTE_OFF]
        );

        let error = library.set_note_off_fade(3, 60).unwrap_err().to_string();
        assert!(error.contains("stroke 3"), "{error}");
        assert_eq!(
            library.to_body().unwrap(),
            after,
            "a refused fade leaves the directory alone"
        );
    }

    #[test]
    fn a_key_above_the_last_midi_note_is_refused_by_every_entry_point() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        let last = (NOTES - 1) as u8;
        let past = NOTES as u8;

        assert!(library.fine_tune(last).is_ok());
        assert!(library.key_root(last).is_ok());
        assert!(library.set_fine_tune(last, 1).is_ok());
        assert!(library.set_key_root(last, None).is_ok());
        assert!(library.cut_range(0..=last).is_ok());
        assert!(library.split_at(last).is_ok());

        let before = library.to_body().unwrap();
        assert!(library.fine_tune(past).is_err());
        assert!(library.key_root(past).is_err());
        assert!(library.set_fine_tune(past, 1).is_err());
        assert!(library.set_key_root(past, None).is_err());
        assert!(library.set_key_root(0, Some(past)).is_err());
        assert!(library.cut_range(0..=past).is_err());
        assert!(library.cut_range(past..=past).is_err());
        assert!(library.split_at(past).is_err());
        assert_eq!(
            library.to_body().unwrap(),
            before,
            "a refused key wrote to the body"
        );
    }

    #[test]
    fn a_separator_in_a_name_or_a_variant_is_refused() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        assert!(library.set_name("Upright#2").is_err());
        assert!(library.set_variant("Sml#XL").is_err());
        assert_eq!(library.name(), ("Test Piano".into(), "Variant".into()));
    }

    /// Laying out a stroke without its audio would write block counts that no audio
    /// backs.
    #[test]
    fn a_stroke_holding_other_than_the_blocks_its_record_states_is_not_laid_out() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        assert!(library.to_body().is_ok());

        library.strokes[0].audio = Cow::Owned(Vec::new());
        let error = library
            .to_body()
            .expect_err("expected a refusal")
            .to_string();
        assert!(error.contains("stroke 0 holds 0 audio bytes"), "{error}");
        assert!(library.body_len().is_err());
    }

    /// Setting one half of the field leaves the other half's bytes as stored, padding
    /// included.
    #[test]
    fn setting_one_half_of_the_name_field_leaves_the_other_as_it_was_written() {
        let mut piano = Build::new().piano();
        let at = TextField::COMBINED.at;
        let padded = b"Grand Imperial # Bdorf XL";
        piano.file.body.0[at..at + TextField::COMBINED.len].fill(0);
        piano.file.body.0[at..at + padded.len()].copy_from_slice(padded);

        assert_eq!(
            piano.library().unwrap().name(),
            ("Grand Imperial".into(), "Bdorf XL".into())
        );

        let mut renamed = piano.library().unwrap();
        renamed.set_name("Upright").unwrap();
        assert_eq!(
            TextField::COMBINED.read(&renamed.prefix),
            "Upright# Bdorf XL"
        );

        let mut revoiced = piano.library().unwrap();
        revoiced.set_variant("Sml").unwrap();
        assert_eq!(
            TextField::COMBINED.read(&revoiced.prefix),
            "Grand Imperial #Sml"
        );
    }

    #[test]
    fn text_the_field_would_not_read_back_is_refused() {
        let piano = Build::new().piano();
        let mut library = piano.library().unwrap();
        assert!(
            library.set_name("Flügel").is_err(),
            "the field is read as ASCII"
        );
        assert!(
            library.set_variant("Sml\0XL").is_err(),
            "a NUL ends the field, hiding everything after it"
        );
        assert_eq!(library.name(), ("Test Piano".into(), "Variant".into()));
    }

    #[test]
    fn the_first_audio_offset_sits_on_the_block_grid_less_the_bias() {
        for block in [1022, 2044] {
            for count in [0usize, 1, 38, 2196] {
                let end = DIRECTORY_AT + count * RECORD;
                let at = first_audio_offset(end, block).unwrap();
                assert!(at >= end, "the audio never overlaps the directory");
                assert_eq!((at + AUDIO_ALIGN_BIAS) % block, 0);
                assert!(at - end < block, "no whole spare block in the gap");
            }
        }
    }
}
