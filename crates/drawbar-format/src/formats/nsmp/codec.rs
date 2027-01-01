//! The stroke stream format: how one zone's audio is stored.
//!
//! A stroke payload is a fixed header followed by a stream of words. The words carry
//! fields: the source resampled onto a uniform lattice of [`PITCH_DEN`] fields per
//! [`PITCH_NUM`] input samples, quantized by truncation and by one arithmetic shift
//! the header records. The fields are grouped into records, and a record may store
//! differences of its fields instead of the fields.
//!
//! Three generations share this format, and every function here takes the [`Layout`]
//! naming one. They differ mostly in units (word width, cell size, header size); the
//! lattice, the kernel, the quantizer and the grammar's bit layout are shared. The one
//! behavioral difference is how a stereo stroke carries its two channels: v2 and v3
//! alternate fields, v4 alternates words.
//!
//! The lattice is absolute: field 0 is the start of the source, and the stream's
//! length gives the duration. The resampling kernel's DC gain is unity to within the
//! source's quantization, so a field is already a sample in the source's 16-bit units
//! and the quantizer is undone by a shift alone.
//!
//! ⚠️ The slack in front of a stream can hold stale words that look like records, so
//! the chain's start comes from the header's word directory, never from the first
//! non-zero word. That is why resolving a pointer needs the stroke's offset in the body.
//!
//! A record may store the Nth backward difference of its fields, so a field is
//! `V(f) = e(f) − Σ(−1)^j C(N,j)·V(f−j)` over a running history carried across every
//! record boundary and through every skip. Nothing needs seeding: a stroke opens with
//! a 1:1 ramp-in that settles on the content's opening value, and the history continues
//! from there. A stereo stroke keeps one history per channel; the channels are two
//! signals sharing a header, and predicting one from the other's samples diverges.
//!
//! ⚠️ A record's fields are left-anchored: they start at the first bit after the
//! header word, and the alignment tail ends the segment. Read from the far end, content
//! records still read correctly, since their counts leave no tail, but every 1:1 record
//! (the warmup and the resyncs) shifts by whole field slots, or rotates inside its width
//! when the tail is not a multiple of it.
//!
//! For [`Layout::V2`], the Electro 5 plays both this crate's encodes and vendor content
//! as this format reads them, a transposed note plays as exact `2^(n/12)` resampling,
//! and a stereo stroke's two channels reach the outputs in stream order, the first on
//! the left. Confirmed on hardware. The Electro 5 plays only v2. Instruments play this
//! crate's V3 and V4 encodes. Reported by an owner; not confirmed on this project's
//! hardware. The V3 and V4 constants: Inferred from specimens; not confirmed on hardware.

/// Stream units for one sample generation.
/// V4 alone alternates stereo channel words instead of fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `.nsmp`: 3-byte words, 24-field cells, a 51-byte stroke header.
    V2,
    /// `.nsmp3`: 4-byte words, 32-field cells, a 68-byte stroke header.
    V3,
    /// `.nsmp4`: [`Layout::V3`]'s units, and a word stream per channel on stereo.
    V4,
}

/// The first content version past the generations this codec describes. A version
/// at or above it has unknown stream units and is refused, not read as
/// [`Layout::V4`].
pub const V5_FROM_VERSION: u32 = 500;

impl Layout {
    /// Every generation, oldest first.
    pub const ALL: [Layout; 3] = [Layout::V2, Layout::V3, Layout::V4];

    /// The layout implied by a `format × 100 + revision` content version, or `None`
    /// for a version at or above [`V5_FROM_VERSION`].
    pub fn from_version(version: u32) -> Option<Layout> {
        match version {
            v if v >= V5_FROM_VERSION => None,
            v if v >= super::V4_FROM_VERSION => Some(Layout::V4),
            v if v >= super::V3_FROM_VERSION => Some(Layout::V3),
            _ => Some(Layout::V2),
        }
    }

    /// The generation's name in a report: `v2`, `v3` or `v4`.
    pub const fn generation(self) -> &'static str {
        match self {
            Layout::V2 => "v2",
            Layout::V3 => "v3",
            Layout::V4 => "v4",
        }
    }

    /// The file extension a generation's instruments carry, without the dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Layout::V2 => "nsmp",
            Layout::V3 => "nsmp3",
            Layout::V4 => "nsmp4",
        }
    }

    /// Whether stereo channels occupy alternating, independently padded word streams.
    /// True only for V4; only 1:1 records gain padding because content tiles whole words.
    pub const fn splits_wide_openings(self) -> bool {
        matches!(self, Layout::V4)
    }

    /// Bytes per stream word. A header occupies one word's low 24 bits.
    pub const fn word(self) -> usize {
        match self {
            Layout::V2 => 3,
            Layout::V3 | Layout::V4 => 4,
        }
    }

    /// Bytes in the fixed stroke header before the word stream.
    pub const fn header_len(self) -> usize {
        match self {
            Layout::V2 => 51,
            Layout::V3 | Layout::V4 => 68,
        }
    }

    /// Fields per mono cell. Content counts are multiples; stereo terminators double it.
    pub const fn cell(self) -> usize {
        match self {
            Layout::V2 => 24,
            Layout::V3 | Layout::V4 => 32,
        }
    }

    /// Fields one 1:1 record covers at most, per channel (RMAX). A run is split into
    /// whole records of at least [`Layout::cell`] fields and at most this many, so the
    /// reachable run lengths come in windows with gaps between them.
    pub const fn rmax(self) -> usize {
        match self {
            Layout::V2 => 32,
            Layout::V3 | Layout::V4 => 48,
        }
    }

    /// Whether statistic B carries the extreme content field's sign. V2 stores its
    /// magnitude, so `ffffff` is a peak of 16,777,215 there and −1 in the wide chain.
    pub const fn signed_peak(self) -> bool {
        !matches!(self, Layout::V2)
    }

    const fn word_bits(self) -> usize {
        self.word() * 8
    }

    /// Words one channel's half of a split record occupies.
    pub(super) const fn half_span(self, count: usize, width: u8) -> usize {
        (count / 2 * width as usize).div_ceil(self.word_bits())
    }

    /// Words a record of `count` fields `width` bits wide occupies, header included.
    ///
    /// A `split` record gives each channel its own words and pads them apart. Otherwise
    /// the fields run on from the first bit after the header.
    pub(super) const fn record_span(self, count: usize, width: u8, split: bool) -> usize {
        if split {
            1 + 2 * self.half_span(count, width)
        } else {
            (self.word_bits() + count * width as usize).div_ceil(self.word_bits())
        }
    }
}

/// Statistic A's mantissa: a 24-bit big-endian value in front of its exponent byte.
pub(super) const MANTISSA_AT: usize = 9;

/// Statistic A's exponent byte; [`shift_against`] recovers the quantizer scale from it.
pub(super) const STAT_A_EXP_AT: usize = 12;

/// Statistic B: the content peak as a 24-bit big-endian value.
pub(super) const PEAK_AT: usize = 13;

/// Where the wide stroke header's two float32s sit: the zone's playing gain in
/// decibels, then the stroke's loop decay amount. Both big-endian.
pub(super) const TAIL_FLOATS_AT: [usize; 2] = [57, 62];

/// What statistic A's exponent is offset by. `A = gain · 2^(41+s) / PEAK` with a 20-bit
/// mantissa at unity gain, so the exponent lands `22 − bits(PEAK) + s` above zero; the
/// zone's gain scales the mantissa alone.
const EXPONENT_BIAS: i32 = 22;

/// A shift beyond this is a misread header, not a scale.
pub(crate) const SHIFT_LIMIT: i32 = 32;

/// Word directory: `u16` big-endian at this offset, on a 9-byte stride.
pub(super) const SEEK_AT: usize = 20;
pub(super) const SEEK_STRIDE: usize = 9;

/// Period of a 16-bit directory pointer, in words.
/// Openings use the first alias; terminators use the last in-range alias.
pub const WRAP: usize = 1 << 16;

/// Input samples per [`PITCH_DEN`] fields: field `f` samples the source at
/// `PITCH_NUM·f / PITCH_DEN`. The ratio is exact; its penultimate continued-fraction
/// convergent, `349/277`, drifts one field per 17,501.
pub const PITCH_NUM: u32 = 22_050;
/// Fields per [`PITCH_NUM`] input samples.
pub const PITCH_DEN: u32 = 17_501;

/// Rate the editor resamples every import to before encoding. Neither the source
/// rate nor its bit depth survives anywhere in the file.
pub const SOURCE_RATE: u32 = 44_100;

/// Field rate in Hz. Exactly 35,002: `44100 × 17501/22050` is a whole number.
pub const FIELD_RATE: u32 = SOURCE_RATE * PITCH_DEN / PITCH_NUM;
const _: () = assert!((SOURCE_RATE * PITCH_DEN).is_multiple_of(PITCH_NUM));

/// A record's header, the low 24 bits of its first word: from the top bit down,
/// `[flag][width−1 ×4][mark][reserved][order ×3][count ×14]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Head {
    /// The flag: the record states its fields outright, whatever its order.
    pub one_to_one: bool,
    /// Bits per field, 1 to 16.
    pub width: u8,
    /// Set on the record a loop starts at.
    pub mark: bool,
    pub reserved: bool,
    pub order: u8,
    pub count: usize,
}

impl Head {
    #[cfg(test)]
    pub(super) const fn from_word(raw: u32) -> Head {
        Head {
            one_to_one: (raw >> 23) & 1 != 0,
            width: ((raw >> 19) & 0xf) as u8 + 1,
            mark: (raw >> 18) & 1 != 0,
            reserved: (raw >> 17) & 1 != 0,
            order: ((raw >> 14) & 0x7) as u8,
            count: (raw & 0x3fff) as usize,
        }
    }

    /// The header word. The fields must be in range: `width` 1 to 16, `order` below 8
    /// and `count` below `2^14`.
    pub(super) const fn to_word(self) -> u32 {
        (self.one_to_one as u32) << 23
            | ((self.width - 1) as u32) << 19
            | (self.mark as u32) << 18
            | (self.reserved as u32) << 17
            | (self.order as u32) << 14
            | self.count as u32
    }

    /// The header that ends a chain: a 1:1 record of width 1 whose count is the cell
    /// size, and with it the channel count.
    pub(super) const fn terminator(count: usize) -> Head {
        Head {
            one_to_one: true,
            width: 1,
            mark: false,
            reserved: false,
            order: 0,
            count,
        }
    }
}

/// Header content peak. Wide layouts store it signed; V2 stores its magnitude.
pub fn peak(stroke: &[u8], layout: Layout) -> Option<i32> {
    let b = stroke.get(PEAK_AT..PEAK_AT + 3)?;
    let v = u32::from_be_bytes([0, b[0], b[1], b[2]]);
    Some(match layout.signed_peak() && v >= 1 << 23 {
        true => v as i32 - (1 << 24),
        false => v as i32,
    })
}

/// The largest magnitude of statistic B over `strokes`, which must be every stroke of
/// one file. Each stroke's statistic A states its shift against this, not against the
/// stroke's own statistic B; see [`shift_against`]. A stroke too short to hold the
/// field adds nothing.
///
/// Inferred from specimens; not confirmed on hardware.
pub fn file_peak<'a>(strokes: impl IntoIterator<Item = &'a [u8]>, layout: Layout) -> u32 {
    strokes
        .into_iter()
        .filter_map(|stroke| peak(stroke, layout))
        .map(i32::unsigned_abs)
        .max()
        .unwrap_or(0)
}

/// Signed quantizer shift recovered from statistic A's exponent against `file_peak`,
/// the largest magnitude of statistic B over every stroke in the file ([`file_peak`]).
/// The fields are scaled by the shift alone: statistic A's mantissa carries the zone's
/// gain, which the instrument applies at playback.
///
/// ⚠️ A stroke's own statistic B gives the same shift only when it is as wide as the
/// file's. On a multi-zone instrument a narrower zone read against its own gets a shift
/// one or more bits too small.
///
/// Inferred from specimens; not confirmed on hardware.
pub fn shift_against(stroke: &[u8], file_peak: u32) -> Option<i32> {
    let peak = file_peak.max(1);
    let exponent = i32::from(*stroke.get(STAT_A_EXP_AT)?);
    let bits = peak.ilog2() as i32 + 1;
    let exact_power = i32::from(peak.is_power_of_two());
    Some(exponent + bits - EXPONENT_BIAS - exact_power)
}

fn tail_float(stroke: &[u8], layout: Layout, at: usize) -> Option<f32> {
    if layout == Layout::V2 {
        return None;
    }
    let b = stroke.get(at..at + 4)?;
    Some(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// The zone's playing gain in decibels. `None` on the narrow header, which has no
/// such field; v2 keeps the gain as a linear u24 in the zone record.
///
/// ⚠️ Silence is `-inf` here, which the linear field cannot express, and the value is
/// neither clamped nor rounded to a grid: the editor writes `20·log10(g)` as
/// computed, past +24 dB and below -40 dB alike.
///
/// Inferred from specimens; not confirmed on hardware.
pub fn zone_gain_db(stroke: &[u8], layout: Layout) -> Option<f32> {
    tail_float(stroke, layout, TAIL_FLOATS_AT[0])
}

/// The stroke's loop decay amount in the project's own units. `None` on the narrow
/// header, which drops the field.
///
/// ⚠️ It is stored whether or not the decay is switched on: nothing in the file says
/// which, so a reader cannot tell an active decay from a default that was never used.
///
/// Inferred from specimens; not confirmed on hardware.
pub fn loop_decay(stroke: &[u8], layout: Layout) -> Option<f32> {
    tail_float(stroke, layout, TAIL_FLOATS_AT[1])
}

/// Four word pointers into a stroke chain, relative to the sample body.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Directory {
    /// Where the chain starts.
    pub first_record: u16,
    /// The stroke's resync record.
    pub resync: u16,
    /// Marked record, or the terminator when no record is marked.
    pub mark: u16,
    /// Where the chain ends.
    pub terminator: u16,
}

#[cfg(test)]
impl Directory {
    /// Reads the directory out of a stroke header.
    pub fn read(stroke: &[u8]) -> Option<Directory> {
        let at = |i: usize| -> Option<u16> {
            let o = SEEK_AT + SEEK_STRIDE * i;
            let b = stroke.get(o..o + 2)?;
            Some(u16::from_be_bytes([b[0], b[1]]))
        };
        Some(Directory {
            first_record: at(0)?,
            resync: at(1)?,
            mark: at(2)?,
            terminator: at(3)?,
        })
    }

    /// Resolve a pointer to its first alias within the stream; callers must range-check.
    pub fn resolve(pointer: u16, stroke_at: usize, layout: Layout) -> usize {
        let base = (stroke_at + layout.header_len()) / layout.word() % WRAP;
        (usize::from(pointer) + WRAP - base) % WRAP
    }

    /// Resolve a pointer to its last alias within a stream of `words`.
    pub fn resolve_end(pointer: u16, stroke_at: usize, layout: Layout, words: usize) -> usize {
        let mut at = Directory::resolve(pointer, stroke_at, layout);
        while at + WRAP < words {
            at += WRAP;
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [Layout; 2] = [Layout::V2, Layout::V3];

    /// Every content version below the generations this codec does not describe has a
    /// layout among the generations, and no two generations share a name or extension.
    #[test]
    fn every_generation_is_listed_once_under_its_own_names() {
        for version in [0, 299, 300, 399, 400, V5_FROM_VERSION - 1] {
            let layout = Layout::from_version(version).unwrap();
            assert!(Layout::ALL.contains(&layout), "{version}");
        }
        for (at, layout) in Layout::ALL.iter().enumerate() {
            for other in &Layout::ALL[at + 1..] {
                assert_ne!(layout.generation(), other.generation());
                assert_ne!(layout.extension(), other.extension());
            }
        }
    }

    /// The file peak of a file holding `stroke` alone.
    fn alone(stroke: &[u8], layout: Layout) -> u32 {
        file_peak([stroke], layout)
    }

    /// A stroke header stating `peak` as statistic B and `exponent` as statistic A's
    /// exponent byte.
    fn header(layout: Layout, peak: i32, exponent: u8) -> Vec<u8> {
        let mut s = vec![0u8; layout.header_len()];
        s[STAT_A_EXP_AT] = exponent;
        s[PEAK_AT..PEAK_AT + 3].copy_from_slice(&(peak as u32 & 0xff_ffff).to_be_bytes()[1..]);
        s
    }

    /// The exponent byte the encoder writes for a given shift and peak:
    /// `A8 = 22 + s − bits(PEAK) + (PEAK a power of two)`.
    fn exponent_for(peak: i32, shift: i32) -> u8 {
        let peak = peak.unsigned_abs().max(1);
        let bits = peak.ilog2() as i32 + 1;
        (EXPONENT_BIAS + shift - bits + i32::from(peak.is_power_of_two())) as u8
    }

    #[test]
    fn the_shift_comes_off_the_exponent_byte_and_is_signed() {
        for layout in BOTH {
            // A negative shift only arises on quiet content, which is the only case
            // whose exponent byte stays in range.
            for (peak, want) in [(8191i32, 2i32), (1, 0), (4096, 7), (255, -8), (12345, 3)] {
                let s = header(layout, peak, exponent_for(peak, want));
                assert_eq!(
                    shift_against(&s, alone(&s, layout)),
                    Some(want),
                    "{layout:?} peak {peak}"
                );
            }
            // A peak of zero reads as one.
            let s = header(layout, 0, exponent_for(1, 5));
            assert_eq!(shift_against(&s, alone(&s, layout)), Some(5), "{layout:?}");
        }
    }

    #[test]
    fn every_stroke_reads_its_shift_against_the_widest_statistic_b_in_the_file() {
        for layout in BOTH {
            let loud = header(layout, 8191, exponent_for(8191, 2));
            let quiet = header(layout, 255, exponent_for(8191, 2));
            let file = file_peak([loud.as_slice(), &quiet], layout);
            assert_eq!(file, 8191, "{layout:?}");
            assert_eq!(shift_against(&quiet, file), Some(2), "{layout:?}");
            assert_eq!(shift_against(&quiet, alone(&quiet, layout)), Some(-3));
        }
        let negative = header(Layout::V3, -8191, exponent_for(8191, 2));
        let quiet = header(Layout::V3, 255, exponent_for(8191, 2));
        assert_eq!(file_peak([quiet.as_slice(), &negative], Layout::V3), 8191);
        assert_eq!(file_peak([&[0u8; PEAK_AT][..]], Layout::V3), 0);
    }

    #[test]
    fn statistic_b_is_signed_in_the_wide_layout() {
        let s = header(Layout::V3, -8191, exponent_for(8191, 2));
        assert_eq!(peak(&s, Layout::V3), Some(-8191));
        assert_eq!(shift_against(&s, alone(&s, Layout::V3)), Some(2));
        let silent = header(Layout::V3, -1, exponent_for(1, 0));
        assert_eq!(peak(&silent, Layout::V3), Some(-1));
        assert_eq!(shift_against(&silent, alone(&silent, Layout::V3)), Some(0));
        // The same bytes are a large positive peak in the narrow layout, which does
        // not sign the field.
        assert_eq!(peak(&silent, Layout::V2), Some(0xff_ffff));
    }

    #[test]
    fn the_wide_header_carries_a_zone_gain_and_a_loop_decay() {
        let mut s = header(Layout::V3, 1, 22);
        s[TAIL_FLOATS_AT[0]..][..4].copy_from_slice(&(-6.0206f32).to_be_bytes());
        s[TAIL_FLOATS_AT[1]..][..4].copy_from_slice(&20.0f32.to_be_bytes());
        assert_eq!(zone_gain_db(&s, Layout::V3), Some(-6.0206));
        assert_eq!(loop_decay(&s, Layout::V3), Some(20.0));
        assert_eq!(zone_gain_db(&s, Layout::V2), None);
        assert_eq!(loop_decay(&s, Layout::V2), None);
    }

    #[test]
    fn the_directory_resolves_against_the_strokes_own_offset() {
        let mut s = vec![0u8; Layout::V2.header_len()];
        for (i, p) in [444u16, 483, 762, 762].iter().enumerate() {
            let at = SEEK_AT + SEEK_STRIDE * i;
            s[at..at + 2].copy_from_slice(&p.to_be_bytes());
        }
        let dir = Directory::read(&s).unwrap();
        assert_eq!(dir.first_record, 444);
        assert_eq!(dir.resync, 483);
        assert_eq!(dir.mark, 762);
        assert_eq!(dir.terminator, 762);
        // A single-zone instrument puts its one stroke 981 bytes into the body, so
        // its stream starts at word 344 and the pointers count on from there.
        assert_eq!(Directory::resolve(dir.first_record, 981, Layout::V2), 100);
        assert_eq!(Directory::resolve(dir.terminator, 981, Layout::V2), 418);
        // A pointer below the base belongs to an earlier stroke and lands past the
        // wrap, not before zero, so a caller range-checks.
        assert_eq!(Directory::resolve(1, 981, Layout::V2), WRAP - 343);
        // A stroke far enough into a big instrument has a base past the wrap, and
        // its pointers count on from there modulo it.
        let far = 3 * (344 + 3 * WRAP) - Layout::V2.header_len();
        assert_eq!(Directory::resolve(dir.first_record, far, Layout::V2), 100);
        // The unit is the layout's word, so the same pointer at the same byte offset
        // names a different word in the wide chain.
        assert_eq!(Directory::resolve(444, 4 * 100 - 68, Layout::V3), 344);
    }

    #[test]
    fn the_layout_follows_the_content_version() {
        assert_eq!(Layout::from_version(8), Some(Layout::V2));
        assert_eq!(Layout::from_version(200), Some(Layout::V2));
        assert_eq!(Layout::from_version(300), Some(Layout::V3));
        assert_eq!(Layout::from_version(310), Some(Layout::V3));
        assert_eq!(Layout::from_version(400), Some(Layout::V4));
        assert_eq!(Layout::from_version(420), Some(Layout::V4));
    }

    #[test]
    fn a_content_version_past_the_last_modeled_generation_is_refused() {
        assert_eq!(
            Layout::from_version(V5_FROM_VERSION - 1),
            Some(Layout::V4),
            "the ceiling is exclusive"
        );
        assert_eq!(Layout::from_version(V5_FROM_VERSION), None);
        assert_eq!(Layout::from_version(u32::MAX), None);
    }

    #[test]
    fn each_record_header_field_owns_its_own_bits() {
        let head = Head {
            one_to_one: true,
            width: 5,
            mark: true,
            reserved: false,
            order: 3,
            count: 100,
        };
        // 0x800000 flag, 4 << 19 width, 0x40000 mark, 3 << 14 order, 100 count.
        assert_eq!(head.to_word(), 0x00a4_c064);
        assert_eq!(Head::from_word(0x00a4_c064), head);
        assert!(Head::from_word(0x0002_0000).reserved);
        assert_eq!(Head::from_word(0xff00_0000), Head::from_word(0));
    }

    #[test]
    fn a_terminator_is_a_width_one_word_stating_the_cell_size() {
        // Mono and stereo terminators, in both word sizes.
        assert_eq!(Head::terminator(24).to_word(), 0x0080_0018);
        assert_eq!(Head::terminator(48).to_word(), 0x0080_0030);
        assert_eq!(Head::terminator(32).to_word(), 0x0080_0020);
        assert_eq!(Head::terminator(64).to_word(), 0x0080_0040);
    }

    #[test]
    fn the_terminator_pointer_rises_past_the_period_and_the_opening_does_not() {
        let first = Directory::resolve(5_999, 0, Layout::V2);
        // A stroke inside one period has one alias, so both readings agree.
        assert_eq!(
            Directory::resolve_end(5_999, 0, Layout::V2, first + 1),
            first
        );
        // Past it the terminator takes the last alias inside the stream, while
        // `resolve`, which the opening pointer uses, stays at the first.
        for periods in 1..4 {
            let words = first + periods * WRAP + 1;
            assert_eq!(
                Directory::resolve_end(5_999, 0, Layout::V2, words),
                first + periods * WRAP
            );
        }
    }
}
