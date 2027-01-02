//! Typed values shared across models.
//!
//! A component owns its encoding, its validation and its `Display`. It knows nothing
//! about which panel or offset holds it, so the same impl serves every `#[bits(...)]`
//! placement of that value.
//!
//! Only values that more than one model uses belong here. A component with a single
//! consumer lives in the panel module that uses it.

use std::fmt::{self, Debug, Display, Formatter};

use crate::bits::{bits_for, Packed};
use crate::error::ParseError;
use crate::fields::{ControlKind, Library, PackedOrder, Unit};
use crate::types::RangedI8;

/// Octave shift. Each model fixes its own range and storage bias and names its own
/// alias.
pub type OctaveShift<const OFFSET: u8, const MIN: i8, const MAX: i8> = RangedI8<OFFSET, MIN, MAX>;

/// Half-step transposition. As with [`OctaveShift`], the model fixes the parameters.
pub type Transpose<const OFFSET: u8, const MIN: i8, const MAX: i8> = RangedI8<OFFSET, MIN, MAX>;

/// A continuous knob: a stored `0..=MAX` read in the unit whose code is `UNIT`.
///
/// `MAX` also fixes the slot's width. Name the type through its aliases: [`Level`] and
/// [`Level6`] on the panel's own `0..10`, and [`Time`], [`Frequency`] and [`Rate`] in
/// their units. `Display` prints the panel reading only on `0..10`, where the
/// transform is known. The other units read over a curve no manual publishes, so those
/// print the stored byte. The unit still lets an interface label the control and pick a
/// taper without its own table of field names.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KnobOf<const MAX: u8, const UNIT: u8> {
    inner: u8,
}

impl<const MAX: u8, const UNIT: u8> KnobOf<MAX, UNIT> {
    const VALID: () = assert!(MAX > 0, "a knob needs a nonzero full-scale value");

    pub const MAX: u8 = {
        let () = Self::VALID;
        MAX
    };

    pub fn new(value: u8) -> Result<Self, ParseError> {
        value.try_into()
    }

    /// The stored value, `0..=MAX`.
    pub fn as_u8(&self) -> u8 {
        let () = Self::VALID;
        self.inner
    }
}

/// The panel's 0..10 reading of a stored value on a knob whose full scale is `max`.
fn panel_reading(value: u8, max: u8) -> f32 {
    f32::from(value) / f32::from(max) * 10.0
}

impl<const FULL: u8> KnobOf<FULL, { Unit::Panel10.code() }> {
    /// The panel's 0..10 reading.
    ///
    /// Confirmed on hardware. Reverb wet stores `43` and the panel shows 3.4:
    /// `43 / 127 * 10 = 3.39`.
    pub fn as_panel(&self) -> f32 {
        let () = Self::VALID;
        panel_reading(self.inner, FULL)
    }
}

impl<const MAX: u8, const UNIT: u8> Default for KnobOf<MAX, UNIT> {
    fn default() -> Self {
        let () = Self::VALID;
        Self { inner: 0 }
    }
}

impl<const MAX: u8, const UNIT: u8> TryFrom<u8> for KnobOf<MAX, UNIT> {
    type Error = ParseError;

    fn try_from(value: u8) -> Result<Self, ParseError> {
        let () = Self::VALID;
        if value > MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: format!("0..={MAX}"),
            });
        }
        Ok(KnobOf { inner: value })
    }
}

impl<const MAX: u8, const UNIT: u8> Packed for KnobOf<MAX, UNIT> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        bits_for(MAX as u64)
    };
    const DECODE_BITS: u32 = u8::BITS;
    const CONTROL: ControlKind = ControlKind::Knob(Unit::expect_code(UNIT));
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        (bits as u8).try_into()
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

impl<const MAX: u8, const UNIT: u8> Display for KnobOf<MAX, UNIT> {
    /// The stored byte, then the panel reading where the transform is known: `96 (7.6)`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)?;
        if UNIT == Unit::Panel10.code() {
            write!(f, " ({:.1})", panel_reading(self.inner, MAX))?;
        }
        Ok(())
    }
}

impl<const MAX: u8, const UNIT: u8> Debug for KnobOf<MAX, UNIT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const MAX: u8, const UNIT: u8> PartialEq<u8> for KnobOf<MAX, UNIT> {
    fn eq(&self, other: &u8) -> bool {
        self.inner == *other
    }
}

/// A continuous control on the panel's own `0..10`: level, compression, gain, tone.
///
/// `FULL` is the stored value the panel reads as 10. Use the [`Level`] and [`Level6`]
/// aliases. Nearly every one of these is the seven-bit `0..=127`, and the Stage 4 puts a
/// few of the same knobs in six bits.
///
/// ⚠️ A `0..=127` slot is not automatically one of these. An envelope stage reads in
/// milliseconds, a filter cutoff in hertz, and an equalizer band in decibels either side
/// of a center; see [`Time`], [`Frequency`], [`Rate`] and [`Bipolar`]. Typing one of
/// those as a `Level` makes the panel reading wrong, where the right type would leave it
/// absent.
pub type LevelOf<const FULL: u8> = KnobOf<FULL, { Unit::Panel10.code() }>;

/// The seven-bit panel knob, which is nearly every one of them.
pub type Level = LevelOf<127>;

/// The same knob in a six-bit slot, as a few Stage 4 parameters store it.
pub type Level6 = LevelOf<63>;

/// An envelope stage or a delay time. The panel reads it in milliseconds through
/// seconds, over a curve no manual publishes.
pub type Time = KnobOf<127, { Unit::Milliseconds.code() }>;

/// A filter cutoff or an equalizer sweep. The panel reads it in hertz. The Stage
/// manuals give the endpoints of the mid sweep (200 Hz to 8 kHz) but not the taper.
pub type Frequency = KnobOf<127, { Unit::Hertz.code() }>;

/// A modulation or LFO rate, read in hertz.
///
/// ⚠️ Under a live master clock the same slot reads as a subdivision; see
/// [`ClockDivision`]. The flag that switches it is a sibling field, so neither field
/// answers alone.
pub type Rate = KnobOf<127, { Unit::Hertz.code() }>;

/// A pitch offset in semitones.
///
/// The Stage 3 manual gives its synth pitch as "semitone steps, ranging from 0 to 48".
/// ⚠️ The Stage 4's is signed: see [`PitchCoarseStage4`].
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Interval {
    inner: u8,
}

impl Interval {
    pub const MAX: u8 = 63;

    pub fn new(value: u8) -> Result<Self, ParseError> {
        value.try_into()
    }

    /// The stored value, 0..=63.
    pub fn as_u8(&self) -> u8 {
        self.inner
    }
}

impl TryFrom<u8> for Interval {
    type Error = ParseError;

    fn try_from(value: u8) -> Result<Self, ParseError> {
        if value > Self::MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: format!("0..={}", Self::MAX),
            });
        }
        Ok(Interval { inner: value })
    }
}

impl Packed for Interval {
    const MAX_BITS: u32 = 6;
    const DECODE_BITS: u32 = u8::BITS;
    const CONTROL: ControlKind = ControlKind::Shift(Unit::Semitones);
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        (bits as u8).try_into()
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

/// The stored byte. No published transform gives the semitones, so printing them would
/// invent precision the file does not carry.
impl Debug for Interval {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl Display for Interval {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl PartialEq<u8> for Interval {
    fn eq(&self, other: &u8) -> bool {
        self.inner == *other
    }
}

/// A 0..=127 slot whose musical zero is the stored `CENTER`, reading `±LIMIT` either side
/// in the unit whose code is `UNIT`.
///
/// The Stage equalizer bands are the clearest case: the manuals give "the boost/cut range
/// is +/- 15 dB" for all three models, and rendering those on [`Level`]'s `0..10` reads a
/// cut as a small boost.
///
/// ⚠️ The unit comes from the declaration, not the shape: a `±10` modulation amount is
/// not in decibels just because an equalizer band is. Name the type through [`EqBand`],
/// [`EqBand3`] or [`Bipolar`] instead of writing the code out.
///
/// ⚠️ The center is inferred from specimens; not confirmed on hardware. A reading is
/// accurate at the endpoints and approximate in between.
///
/// A center with nothing either side of it in the slot does not compile:
///
/// ```compile_fail,E0080
/// use drawbar_format::components::BipolarOf;
/// let _ = BipolarOf::<15, 0, 0>::default();
/// ```
///
/// ```compile_fail,E0080
/// use drawbar_format::components::BipolarOf;
/// let _ = BipolarOf::<15, 0, 127>::default();
/// ```
///
/// ```compile_fail,E0080
/// use drawbar_format::{bits::Packed, components::BipolarOf};
/// let _ = BipolarOf::<15, 0, 255>::from_bits(0);
/// ```
///
/// ```
/// use drawbar_format::components::BipolarOf;
/// assert_eq!(BipolarOf::<15, 0, 1>::default().reading(), 0.0);
/// assert_eq!(BipolarOf::<15, 0, 126>::new(127).unwrap().reading(), 15.0);
/// ```
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BipolarOf<const LIMIT: i16, const UNIT: u8, const CENTER: u8 = 64> {
    inner: u8,
}

/// The center.
impl<const LIMIT: i16, const UNIT: u8, const CENTER: u8> Default
    for BipolarOf<LIMIT, UNIT, CENTER>
{
    fn default() -> Self {
        BipolarOf {
            inner: Self::CENTER,
        }
    }
}

impl<const LIMIT: i16, const UNIT: u8, const CENTER: u8> BipolarOf<LIMIT, UNIT, CENTER> {
    const VALID: () = assert!(
        0 < CENTER && CENTER < Self::MAX,
        "a center needs room either side of it in the slot"
    );

    pub const MAX: u8 = 127;
    /// The stored value that reads as zero.
    pub const CENTER: u8 = {
        let () = Self::VALID;
        CENTER
    };
    /// The stored value that reads as `+LIMIT`: as far above the center as 0 is below it,
    /// or the slot's end. ⚠️ A stored value past it reads past `LIMIT`.
    pub const TOP: u8 = if CENTER > Self::MAX / 2 {
        Self::MAX
    } else {
        CENTER * 2
    };
    /// What the reading is in.
    pub const UNIT: Unit = Unit::expect_code(UNIT);

    pub fn new(value: u8) -> Result<Self, ParseError> {
        value.try_into()
    }

    /// The stored value, 0..=127.
    pub fn as_u8(&self) -> u8 {
        self.inner
    }

    /// The panel's signed reading, `-LIMIT..=+LIMIT`.
    pub fn reading(&self) -> f32 {
        let from_center = f32::from(self.inner) - f32::from(Self::CENTER);
        let span = if from_center < 0.0 {
            f32::from(Self::CENTER)
        } else {
            f32::from(Self::TOP - Self::CENTER)
        };
        from_center / span * f32::from(LIMIT)
    }
}

impl<const LIMIT: i16, const UNIT: u8, const CENTER: u8> TryFrom<u8>
    for BipolarOf<LIMIT, UNIT, CENTER>
{
    type Error = ParseError;

    fn try_from(value: u8) -> Result<Self, ParseError> {
        let () = Self::VALID;
        if value > Self::MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: format!("0..={}", Self::MAX),
            });
        }
        Ok(BipolarOf { inner: value })
    }
}

impl<const LIMIT: i16, const UNIT: u8, const CENTER: u8> Packed for BipolarOf<LIMIT, UNIT, CENTER> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        bits_for(Self::MAX as u64)
    };
    const DECODE_BITS: u32 = u8::BITS;
    const CONTROL: ControlKind = ControlKind::Bipolar(Unit::expect_code(UNIT));
    const RESTING: Option<u64> = Some(Self::CENTER as u64);
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        (bits as u8).try_into()
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

/// The stored byte, so retyping a field from a plain integer leaves field dumps alone.
impl<const LIMIT: i16, const UNIT: u8, const CENTER: u8> Debug for BipolarOf<LIMIT, UNIT, CENTER> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const LIMIT: i16, const UNIT: u8, const CENTER: u8> Display
    for BipolarOf<LIMIT, UNIT, CENTER>
{
    /// Stored byte and signed reading: `96 (+7.5)`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({:+.1})", self.inner, self.reading())
    }
}

impl<const LIMIT: i16, const UNIT: u8, const CENTER: u8> PartialEq<u8>
    for BipolarOf<LIMIT, UNIT, CENTER>
{
    fn eq(&self, other: &u8) -> bool {
        self.inner == *other
    }
}

/// An equalizer band, `±15 dB`, the range all three Stage manuals give. Flat at 64:
/// inferred from specimens; not confirmed on hardware.
pub type EqBand = BipolarOf<15, { Unit::Decibels.code() }>;

/// A Stage 3 equalizer band: `±15 dB` over stored 0 to 120, flat at 60.
///
/// Reported by public documentation; not confirmed on hardware.
pub type EqBand3 = BipolarOf<15, { Unit::Decibels.code() }, 60>;

/// A bipolar amount with no unit: a modulation depth the panel reads as a bare
/// `±LIMIT`, such as the Stage 2's filter modulation.
pub type Bipolar<const LIMIT: i16> = BipolarOf<LIMIT, { Unit::None.code() }>;

/// The value a performance control morphs its parent parameter to.
///
/// Every morphable parameter has three of these beside it (`_wheel`, `_aftertouch` and
/// `_ctrl_pedal`), and together they make up half of every Stage body's fields. They are
/// not controls of their own. [`ControlKind::Morph`] tells an interface to show them on
/// the parent's knob, as a second handle.
///
/// `BITS` is the slot's width, which tracks the parent's: eight beside a `0..=127` knob,
/// five beside a drawbar, three beside a switch. `REST` is the value the slot holds when it
/// does not morph its parent. ⚠️ It does not follow from the width: a Stage 2 slot of any
/// width rests at 0. Name the type through its aliases, which say what supports each value.
///
/// `START` is what a new file holds: `REST`, unless the alias says otherwise.
///
/// ⚠️ What a slot away from `REST` stands for is not established, so
/// [`Self::is_neutral`] is the only interpretation exposed.
///
/// To settle it, assign one morph at a known depth, store, and diff the slot against its
/// parent's value.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MorphOf<const BITS: u32, const REST: u8, const START: u8 = REST> {
    inner: u8,
}

impl<const BITS: u32, const REST: u8, const START: u8> MorphOf<BITS, REST, START> {
    const VALID: () = {
        assert!(BITS > 0 && BITS <= 8, "a morph must fit in a byte");
        assert!((REST as u32) < 1 << BITS, "the slot must hold its rest");
        assert!((START as u32) < 1 << BITS, "the slot must hold its start");
    };

    /// The value a slot that morphs nothing holds.
    pub const NEUTRAL: u8 = REST;

    pub fn as_u8(&self) -> u8 {
        let () = Self::VALID;
        self.inner
    }

    /// Whether the slot holds [`NEUTRAL`](Self::NEUTRAL).
    pub fn is_neutral(&self) -> bool {
        self.inner == Self::NEUTRAL
    }
}

impl<const BITS: u32, const REST: u8, const START: u8> Default for MorphOf<BITS, REST, START> {
    fn default() -> Self {
        let () = Self::VALID;
        Self { inner: START }
    }
}

impl<const BITS: u32, const REST: u8, const START: u8> Packed for MorphOf<BITS, REST, START> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    const DECODE_BITS: u32 = u8::BITS;
    /// Every morph slot shares this type, so `#[bitbody]` fills in the parent from the
    /// field's name.
    const CONTROL: ControlKind = ControlKind::Morph { of: None };
    const RESTING: Option<u64> = Some(REST as u64);
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        let () = Self::VALID;
        Ok(MorphOf { inner: bits as u8 })
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

/// The stored value, since the encoding is unconfirmed.
impl<const BITS: u32, const REST: u8, const START: u8> Debug for MorphOf<BITS, REST, START> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const BITS: u32, const REST: u8, const START: u8> Display for MorphOf<BITS, REST, START> {
    /// A neutral slot as `—`, anything else as the stored value.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.is_neutral() {
            f.write_str("—")
        } else {
            write!(f, "{}", self.inner)
        }
    }
}

impl<const BITS: u32, const REST: u8, const START: u8> PartialEq<u8>
    for MorphOf<BITS, REST, START>
{
    fn eq(&self, other: &u8) -> bool {
        self.inner == *other
    }
}

/// The Stage 3 and 4 morph slot beside a `0..=127` knob. 127 is no morph.
///
/// On the Stage 3: Reported by public documentation; not confirmed on hardware.
/// On the Stage 4: Inferred from specimens; not confirmed on hardware.
pub type MorphTarget = MorphOf<8, 127>;

/// The Stage 3 and 4 morph slot beside an oscillator's modulation amount. 120 is no morph,
/// not a [`MorphTarget`]'s 127. Inferred from specimens; not confirmed on hardware.
pub type OscModMorph = MorphOf<8, 120>;

/// A Stage 4 delay tempo's morph slot. ⚠️ Where it starts and ends is not established, so a
/// new file holds 0 in it, not a [`MorphTarget`]'s 127.
pub type DelayTempoMorphStage4 = MorphOf<8, 127, 0>;

/// The Stage 3 and 4 morph slot beside a drawbar. 8 is no morph.
///
/// On the Stage 3: Reported by public documentation; not confirmed on hardware.
/// On the Stage 4: Inferred from specimens; not confirmed on hardware.
pub type DrawbarMorph = MorphOf<5, 8>;

/// The morph slot beside a three-position switch, such as the Stage 3's rotary speed. 3 is
/// no morph. Reported by public documentation; not confirmed on hardware.
pub type SwitchMorph = MorphOf<3, 3>;

/// A Stage 2 morph slot of any width. 0 is no morph. Inferred from specimens; not
/// confirmed on hardware.
pub type MorphStage2<const BITS: u32> = MorphOf<BITS, 0>;

/// One drawbar, in the four-bit slot the Stage models give it.
///
/// Positions are physical, `0..=8`. The slot holds four bits, so decoding is total: a
/// nibble above 8 is preserved, and [`Self::position`] reports it as `None`. This follows
/// the rule of [`crate::types::RangedU8`]: decoding is bounded by the slot, not the
/// instrument.
///
/// ⚠️ The two constructors therefore disagree. [`Self::new`] takes a position and
/// refuses 9 and above. `from_bits`, and so `set_field`, which goes through the type's
/// own parse, takes a nibble and accepts all sixteen, because a file holding one has to
/// round-trip. A caller offering a bar to a player wants [`Self::new`].
///
/// ⚠️ On the Stage 2's Farfisa the register is a tab, and the file stores a bit per tab,
/// so those fields are `bool`.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Drawbar {
    inner: u8,
}

impl Drawbar {
    /// The highest position a drawbar can be pulled to.
    pub const MAX: u8 = 8;

    /// A bar at `position`, `0..=8`. A higher position is refused.
    pub fn new(position: u8) -> Result<Self, ParseError> {
        if position > Self::MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{position}"),
                bound: format!("0..={}", Self::MAX),
            });
        }
        Ok(Drawbar { inner: position })
    }

    /// The stored nibble, whatever it holds.
    pub fn raw(&self) -> u8 {
        self.inner
    }

    /// The position, or `None` for a nibble past the drawbar's travel.
    pub fn position(&self) -> Option<u8> {
        (self.inner <= Self::MAX).then_some(self.inner)
    }
}

impl Packed for Drawbar {
    const MAX_BITS: u32 = 4;
    const DECODE_BITS: u32 = u8::BITS;
    /// Every bar shares this type, so `#[bitbody]` fills in the rank from a `…_N` field
    /// name.
    const CONTROL: ControlKind = ControlKind::Drawbar {
        bars: 1,
        rank: None,
        bits_per_bar: Self::MAX_BITS as u8,
        // One bar: there is no second value for the order to place.
        order: PackedOrder::HighFirst,
    };
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        Ok(Drawbar { inner: bits as u8 })
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

impl Debug for Drawbar {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl Display for Drawbar {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl PartialEq<u8> for Drawbar {
    fn eq(&self, other: &u8) -> bool {
        self.inner == *other
    }
}

/// A four-bit octave shift stored in two's complement, as the Stage 4 stores it.
///
/// Confirmed on hardware: driven over MIDI, a Stage 4 stores 10 at the lowest setting, 0
/// at the middle and 6 at the highest. The Stage 2 and 3 center on a stored 7 and 6 and
/// use [`OctaveShift`] aliases.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OctaveShiftNibble {
    /// The signed reading, -8..=7.
    inner: i8,
}

impl OctaveShiftNibble {
    /// The shift in octaves, `-8..=7`.
    pub fn octaves(&self) -> i8 {
        self.inner
    }
}

impl Packed for OctaveShiftNibble {
    const MAX_BITS: u32 = 4;
    const DECODE_BITS: u32 = 4;
    const CONTROL: ControlKind = ControlKind::Shift(Unit::Octaves);
    const RESTING: Option<u64> = Some(0);
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        let nibble = (bits & 0xf) as i8;
        Ok(OctaveShiftNibble {
            inner: if nibble >= 8 { nibble - 16 } else { nibble },
        })
    }

    fn to_bits(&self) -> u64 {
        (self.inner as u8 & 0xf) as u64
    }
}

impl Debug for OctaveShiftNibble {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl Display for OctaveShiftNibble {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:+}", self.inner)
    }
}

impl PartialEq<i8> for OctaveShiftNibble {
    fn eq(&self, other: &i8) -> bool {
        self.inner == *other
    }
}

/// A selector whose positions are known to be a fixed set, but whose table is not.
///
/// This preserves the control shape without inventing labels for positions that are not
/// yet identified. Use `sparse_enum!` once the value table is known. `BITS` reaches 16
/// for a list too long for a byte, such as a waveform or a sample slot.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Selector<const BITS: u32> {
    inner: u16,
}

impl<const BITS: u32> Selector<BITS> {
    const VALID: () = assert!(BITS > 0 && BITS <= 16, "a selector must fit in a u16");

    /// The stored index.
    pub fn raw(&self) -> u16 {
        let () = Self::VALID;
        self.inner
    }
}

impl<const BITS: u32> Default for Selector<BITS> {
    fn default() -> Self {
        let () = Self::VALID;
        Self { inner: 0 }
    }
}

impl<const BITS: u32> Packed for Selector<BITS> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    // A selector that fits a byte decodes only a byte, so a field wider than that is
    // still refused at compile time.
    const DECODE_BITS: u32 = if BITS <= u8::BITS {
        u8::BITS
    } else {
        u16::BITS
    };
    const CONTROL: ControlKind = ControlKind::Selector;
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        let () = Self::VALID;
        Ok(Selector { inner: bits as u16 })
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

/// The stored index, since no names are known.
impl<const BITS: u32> Debug for Selector<BITS> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const BITS: u32> Display for Selector<BITS> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const BITS: u32> PartialEq<u16> for Selector<BITS> {
    fn eq(&self, other: &u16) -> bool {
        self.inner == *other
    }
}

/// A subdivision of the master clock, as a rate slot reads when its clock flag is set.
///
/// The manuals describe "subdivisions of the Master Clock tempo, ranging from 1/2 to
/// 1/32 notes", with swing, triplet and dotted variants. That makes sixteen readings for
/// a four-bit slot.
///
/// ⚠️ Which index carries which subdivision is not established, so this names none of
/// them. To settle it, store one specimen per detent of a clocked rate knob.
pub type ClockDivision = Selector<4>;

/// The balance between a split's lower and upper parts, as a 0..=127 crossfade.
///
/// ⚠️ Each side is clamped at 50, so the pair does not sum to 100: a stored 16 reads
/// as `50.0/12.6`.
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct PartMix {
    inner: u8,
}

/// The balance: both parts at 50, as near as the slot comes.
impl Default for PartMix {
    fn default() -> Self {
        PartMix {
            inner: Self::CENTER,
        }
    }
}

impl PartMix {
    /// The stored value that favors neither part. Inferred from specimens; not confirmed
    /// on hardware.
    pub const CENTER: u8 = 64;

    pub fn inner(&self) -> u8 {
        self.inner
    }

    pub fn lower(&self) -> f32 {
        let lower = 100_f32 - ((self.inner() as f32) / 127.0) * 100_f32;

        if lower > 50_f32 {
            50_f32
        } else {
            lower
        }
    }

    pub fn upper(&self) -> f32 {
        let upper = ((self.inner() as f32) / 127.0) * 100_f32;

        if upper > 50_f32 {
            50_f32
        } else {
            upper
        }
    }
}

impl Display for PartMix {
    /// The two sides as the panel reads them: `50.0/12.6`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:.1}/{:.1}", self.lower(), self.upper())
    }
}

impl Debug for PartMix {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl Packed for PartMix {
    const MAX_BITS: u32 = 7;
    const DECODE_BITS: u32 = u8::BITS;
    const CONTROL: ControlKind = ControlKind::Bipolar(Unit::None);
    const RESTING: Option<u64> = Some(Self::CENTER as u64);
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        (bits as u8).try_into()
    }

    fn to_bits(&self) -> u64 {
        self.inner() as u64
    }
}

impl TryFrom<u8> for PartMix {
    type Error = ParseError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value > 127 {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: "0..=127".to_string(),
            });
        }

        Ok(PartMix { inner: value })
    }
}

/// Percussion decay speed. How it is stored is per-model; the Electro 5's B3 does not
/// store it in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PercSpeed {
    Off,
    Soft,
    Fast,
    Both,
}

/// A vibrato (`V`) or chorus (`C`) organ modulation at one of three depths.
///
/// Each model sets which subset its organ offers and the index each one sits at; see
/// the per-model tables beside the organ panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VibChorus {
    V1,
    C1,
    V2,
    C2,
    V3,
    C3,
}

/// A Stage program's transpose slot: stored `0..=12`, biased by 6, reading
/// `-6..=+6` semitones.
///
/// ⚠️ Not a [`RangedI8`]: the Stage 2 EX factory live buffers hold 15 in this slot, so
/// an untouched buffer stores an out-of-table pattern. Unknown patterns are preserved,
/// not refused.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StageTranspose {
    raw: u8,
}

/// 0 semitones.
impl Default for StageTranspose {
    fn default() -> Self {
        StageTranspose { raw: Self::BIAS }
    }
}

impl StageTranspose {
    /// The stored pattern that reads as 0 semitones.
    const BIAS: u8 = 6;

    /// The stored 4-bit pattern.
    pub fn raw(&self) -> u8 {
        self.raw
    }

    /// The semitone reading, or `None` for a pattern past the panel's `+6`.
    pub fn semitones(&self) -> Option<i8> {
        (self.raw <= 12).then(|| self.raw as i8 - Self::BIAS as i8)
    }
}

impl Packed for StageTranspose {
    const MAX_BITS: u32 = 4;
    const DECODE_BITS: u32 = u8::BITS;
    const CONTROL: ControlKind = ControlKind::Shift(Unit::Semitones);
    const RESTING: Option<u64> = Some(Self::BIAS as u64);
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        Ok(StageTranspose { raw: bits as u8 })
    }

    fn to_bits(&self) -> u64 {
        self.raw as u64
    }
}

impl Debug for StageTranspose {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.semitones() {
            Some(s) => write!(f, "{s}"),
            None => write!(f, "unknown ({})", self.raw),
        }
    }
}

/// The master clock rate the Stage 2 and 3 store in a program: `stored + 30` BPM.
///
/// Reported by public documentation; not confirmed on hardware.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MasterTempo {
    inner: u8,
}

impl MasterTempo {
    /// The stored byte.
    pub fn as_u8(&self) -> u8 {
        self.inner
    }

    /// The panel's BPM reading.
    pub fn bpm(&self) -> u16 {
        self.inner as u16 + 30
    }
}

impl Packed for MasterTempo {
    const MAX_BITS: u32 = 8;
    const DECODE_BITS: u32 = u8::BITS;
    const CONTROL: ControlKind = ControlKind::Knob(Unit::Bpm);
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        Ok(MasterTempo { inner: bits as u8 })
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

impl Debug for MasterTempo {
    /// The BPM reading. The stored byte is `bpm - 30`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.bpm())
    }
}

/// Declare a sparse enumeration: known values, plus `Unknown` for the rest of the slot.
///
/// The slot is wider than the set of named values. Anything unrecognized decodes to
/// `Unknown`, round-trips byte-exactly, and displays as `unknown (9)`. It is never
/// coerced to the nearest label. Match on it, or call `is_unknown()`, to find them.
///
/// `Debug` is how a field is listed and set: the variant's name, or the label for a type
/// declared `@labeled`. ⚠️ Labels then have to differ in more than case.
///
/// `resting = N` after the width names the value that leaves the setting alone, which is
/// what a new file holds. Without it a new file holds 0.
macro_rules! sparse_enum {
    (@resting) => { None };
    (@resting $resting:expr) => { Some($resting) };
    (
        $(#[$meta:meta])*
        $name:ident, $bits:expr $(, resting = $resting:expr)?,
        { $($value:expr => $variant:ident, $label:expr;)+ }
    ) => {
        sparse_enum!(@table $(#[$meta])* $name, $bits $(, resting = $resting)?, {
            $($value => $variant, $label;)+
        });

        /// Named variants as their names; an unknown as `unknown (raw)`. ⚠️ The corpus
        /// tripwires match the lowercase spelling, so a derived `Unknown(raw)` would slip
        /// past them.
        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match self {
                    $($name::$variant => f.write_str(stringify!($variant)),)+
                    $name::Unknown(raw) => write!(f, "unknown ({raw})"),
                }
            }
        }
    };
    (@labeled
        $(#[$meta:meta])*
        $name:ident, $bits:expr $(, resting = $resting:expr)?,
        { $($value:expr => $variant:ident, $label:expr;)+ }
    ) => {
        sparse_enum!(@table $(#[$meta])* $name, $bits $(, resting = $resting)?, {
            $($value => $variant, $label;)+
        });

        /// The label, as `Display` writes it.
        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                ::core::fmt::Display::fmt(self, f)
            }
        }
    };
    (@table
        $(#[$meta:meta])*
        $name:ident, $bits:expr $(, resting = $resting:expr)?,
        { $($value:expr => $variant:ident, $label:expr;)+ }
    ) => {
        $(#[$meta])*
        #[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $($variant,)+
            /// A stored value with no known meaning.
            Unknown(u8),
        }

        impl $name {
            /// The label, or `None` for a value with no known meaning.
            pub fn label(&self) -> Option<&'static str> {
                match self {
                    $($name::$variant => Some($label),)+
                    $name::Unknown(_) => None,
                }
            }

            /// Whether the stored value has no known meaning.
            pub fn is_unknown(&self) -> bool {
                matches!(self, $name::Unknown(_))
            }

            /// The stored value, named or not.
            pub fn raw(&self) -> u8 {
                <Self as $crate::bits::Packed>::to_bits(self) as u8
            }
        }

        impl Default for $name {
            fn default() -> Self {
                let resting = <Self as $crate::bits::Packed>::RESTING.unwrap_or(0);
                match <Self as $crate::bits::Packed>::from_bits(resting) {
                    Ok(v) => v,
                    Err(never) => match never {},
                }
            }
        }

        impl $crate::bits::Packed for $name {
            const MAX_BITS: u32 = $bits;
            const DECODE_BITS: u32 = u8::BITS;
            const CONTROL: $crate::fields::ControlKind = $crate::fields::ControlKind::Selector;
            const RESTING: Option<u64> = sparse_enum!(@resting $($resting)?);
            type Error = ::core::convert::Infallible;

            fn from_bits(bits: u64) -> Result<Self, Self::Error> {
                Ok(match bits as u8 {
                    $($value => $name::$variant,)+
                    other => $name::Unknown(other),
                })
            }

            fn to_bits(&self) -> u64 {
                match self {
                    $($name::$variant => $value as u64,)+
                    $name::Unknown(raw) => *raw as u64,
                }
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match self.label() {
                    Some(label) => f.write_str(label),
                    None => write!(f, "unknown ({})", self.raw()),
                }
            }
        }
    };
}

pub(crate) use sparse_enum;

/// Declare a model's index into a shared enumeration.
///
/// The slot holds an index into a table of its own, because the modes an organ offers,
/// and their order, differ by model and by instrument. An index the table does not use
/// decodes to `None` and round-trips unchanged.
macro_rules! model_index {
    ($(#[$meta:meta])* $name:ident, $bits:expr, $of:ty, [$($variant:ident),+ $(,)?]) => {
        $(#[$meta])*
        #[derive(Copy, Clone, Default, PartialEq, Eq)]
        pub struct $name(u8);

        impl $name {
            /// What this model offers at the stored index, or `None` if it offers
            /// nothing there.
            pub fn get(&self) -> Option<$of> {
                Self::TABLE.get(self.0 as usize).copied()
            }

            /// The index this model stores `value` at, or `None` if it does not offer it.
            pub fn select(value: $of) -> Option<Self> {
                Self::TABLE.iter().position(|&v| v == value).map(|i| $name(i as u8))
            }

            /// The stored index, named or not.
            pub fn raw(&self) -> u8 {
                self.0
            }

            const TABLE: &'static [$of] = &[$(<$of>::$variant),+];
        }

        impl $crate::bits::Packed for $name {
            const MAX_BITS: u32 = $bits;
            const DECODE_BITS: u32 = u8::BITS;
            const CONTROL: $crate::fields::ControlKind = $crate::fields::ControlKind::Selector;
            type Error = ::core::convert::Infallible;

            fn from_bits(bits: u64) -> Result<Self, Self::Error> {
                Ok($name(bits as u8))
            }

            fn to_bits(&self) -> u64 {
                self.0 as u64
            }
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match self.get() {
                    Some(value) => write!(f, "{value:?}"),
                    None => write!(f, "unknown ({})", self.0),
                }
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                write!(f, "{self:?}")
            }
        }
    };
}

pub(crate) use model_index;

/// Declare a one-bit field whose two states have names.
///
/// A `bool` suits on/off. For a switch between two named positions, such as Normal and
/// Analog, `false` is not a reading anyone can act on. This keeps the single bit and
/// gives both states their word.
macro_rules! switch {
    (
        $(#[$meta:meta])*
        $name:ident, $clear:ident = $clear_label:expr, $set:ident = $set_label:expr
    ) => {
        $(#[$meta])*
        #[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            /// The state stored as a clear bit.
            #[default]
            $clear,
            /// The state stored as a set bit.
            $set,
        }

        impl $name {
            /// The panel's word for this state.
            pub fn label(&self) -> &'static str {
                match self {
                    $name::$clear => $clear_label,
                    $name::$set => $set_label,
                }
            }

            /// Whether the bit is set.
            pub fn is_set(&self) -> bool {
                matches!(self, $name::$set)
            }
        }

        impl $crate::bits::Packed for $name {
            const MAX_BITS: u32 = 1;
            const DECODE_BITS: u32 = 1;
            const CONTROL: $crate::fields::ControlKind = $crate::fields::ControlKind::Toggle;
            type Error = ::core::convert::Infallible;

            fn from_bits(bits: u64) -> Result<Self, Self::Error> {
                Ok(if bits != 0 { $name::$set } else { $name::$clear })
            }

            fn to_bits(&self) -> u64 {
                self.is_set() as u64
            }
        }

        /// The variant name, which is what `--set` takes. ⚠️ [`Display`] gives the
        /// panel's own word for the state, which may differ.
        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match self {
                    $name::$clear => f.write_str(stringify!($clear)),
                    $name::$set => f.write_str(stringify!($set)),
                }
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.label())
            }
        }
    };
}

/// Sixteen pattern steps, two bits each: the Stage 4 arpeggiator's accent, gate and pan
/// rows.
///
/// The panel edits these as a grid. The manual's Pattern Edit page moves a cursor with a
/// Position dial and sets the step under it, and the Pattern Pan page moves a step
/// "between Left, Center and Right". Three values per step fit in two bits, and sixteen
/// steps fill the 32-bit slot.
///
/// ⚠️ Step order is inferred. Read low bits first, the corpus values make musical sense:
/// `0x01010101` is an accent every fourth step, and `0x55aa5500` is four left, four
/// right, then four left. But the highest nonzero step does not correlate with the
/// sibling `arp_pattern_length` in either direction. Either the word keeps all sixteen
/// steps regardless of the active length, or that field is not a step count. Inferred
/// from specimens; not confirmed on hardware.
///
/// The slot is wider than [`crate::fields::ENUMERABLE_BITS`], so `--set` takes its stored
/// bits, such as `0x55aa5500`.
#[derive(Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct ArpPattern {
    inner: u32,
}

impl ArpPattern {
    /// Steps a pattern can hold.
    pub const STEPS: usize = 16;

    /// The stored word.
    pub fn raw(&self) -> u32 {
        self.inner
    }

    /// The sixteen steps, `0..=3` each, lowest bits first.
    pub fn steps(&self) -> [u8; Self::STEPS] {
        std::array::from_fn(|n| ((self.inner >> (2 * n)) & 0b11) as u8)
    }

    /// Whether every step is zero, as in an unset row.
    pub fn is_empty(&self) -> bool {
        self.inner == 0
    }
}

impl Packed for ArpPattern {
    const MAX_BITS: u32 = 32;
    const DECODE_BITS: u32 = u32::BITS;
    const CONTROL: ControlKind = ControlKind::Pattern {
        steps: Self::STEPS as u8,
        // The slot divided by its steps, so the two cannot drift apart.
        bits_per_step: (Self::MAX_BITS / Self::STEPS as u32) as u8,
        order: PackedOrder::LowFirst,
    };
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        Ok(ArpPattern { inner: bits as u32 })
    }

    fn to_bits(&self) -> u64 {
        self.inner as u64
    }
}

impl Debug for ArpPattern {
    /// The stored word in hex, which is what `--set` takes back.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}", self.inner)
    }
}

impl Display for ArpPattern {
    /// The steps as a row, with a dot for a zero step: `1.1. 1.1. ....`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (n, step) in self.steps().into_iter().enumerate() {
            if n > 0 && n % 4 == 0 {
                f.write_str(" ")?;
            }
            match step {
                0 => f.write_str(".")?,
                s => write!(f, "{s}")?,
            }
        }
        Ok(())
    }
}

impl PartialEq<u32> for ArpPattern {
    fn eq(&self, other: &u32) -> bool {
        self.inner == *other
    }
}

/// An opaque id into one of the instrument's libraries, such as a piano model or a
/// sample.
///
/// The id is only meaningful against the library that holds it, so the type names that
/// library: `LIBRARY` is a [`Library`] code. Use the [`PianoRef`] and [`SampleRef`]
/// aliases, or [`PianoRef3`] and [`SampleRef3`] in a Stage 3 body. The file carries only
/// the id, which [`ControlKind::Reference`] tells a caller.
///
/// The file stores the id plus `OFFSET`, wrapping. Every stored value decodes, and
/// encodes back to the same bits.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LibraryRefOf<const LIBRARY: u8, const OFFSET: u32 = 0> {
    inner: u32,
}

impl<const LIBRARY: u8, const OFFSET: u32> LibraryRefOf<LIBRARY, OFFSET> {
    /// Which catalog resolves this id.
    pub const LIBRARY: Library = Library::expect_code(LIBRARY);

    /// The [`library_id`] of the name referenced: the stored value less `OFFSET`. Zero is
    /// "nothing referenced".
    pub fn id(&self) -> u32 {
        self.inner
    }

    pub fn is_none(&self) -> bool {
        self.inner == 0
    }
}

impl<const LIBRARY: u8, const OFFSET: u32> Packed for LibraryRefOf<LIBRARY, OFFSET> {
    const MAX_BITS: u32 = 32;
    const DECODE_BITS: u32 = u32::BITS;
    const CONTROL: ControlKind = ControlKind::Reference(Library::expect_code(LIBRARY));
    const RESTING: Option<u64> = Some(OFFSET as u64);
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        Ok(LibraryRefOf {
            inner: (bits as u32).wrapping_sub(OFFSET),
        })
    }

    fn to_bits(&self) -> u64 {
        self.inner.wrapping_add(OFFSET) as u64
    }
}

impl<const LIBRARY: u8, const OFFSET: u32> Debug for LibraryRefOf<LIBRARY, OFFSET> {
    /// The id in hex, matching how `drawbar-cli program deps` reports it.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}", self.inner)
    }
}

impl<const LIBRARY: u8, const OFFSET: u32> Display for LibraryRefOf<LIBRARY, OFFSET> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.is_none() {
            f.write_str("none")
        } else {
            write!(f, "{:#010x}", self.inner)
        }
    }
}

impl<const LIBRARY: u8, const OFFSET: u32> PartialEq<u32> for LibraryRefOf<LIBRARY, OFFSET> {
    fn eq(&self, other: &u32) -> bool {
        self.inner == *other
    }
}

/// A [`LibraryRefOf`] with its library as a value: an id, and the library that
/// resolves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LibraryRef {
    pub library: Library,
    /// The id, as [`LibraryRefOf::id`] gives it. Zero is "nothing referenced".
    pub id: u32,
}

impl<const LIBRARY: u8, const OFFSET: u32> From<LibraryRefOf<LIBRARY, OFFSET>> for LibraryRef {
    fn from(reference: LibraryRefOf<LIBRARY, OFFSET>) -> LibraryRef {
        LibraryRef {
            library: LibraryRefOf::<LIBRARY, OFFSET>::LIBRARY,
            id: reference.id(),
        }
    }
}

/// The id a program names a piano or sample by: MurmurHash2 (32-bit, seed 0) of the name
/// the instrument keeps for it, so an object written under one name always gets one id,
/// whatever its bytes or slot.
///
/// The hash reads each four-byte block of the name big-endian, where the reference
/// algorithm reads little-endian; the tail and the final mix are the reference's.
///
/// Confirmed on hardware, on an Electro 5. Only ASCII names were observed; how the
/// instrument encodes other characters is unknown, and this hashes the UTF-8 bytes.
pub fn library_id(name: &str) -> u32 {
    const M: u32 = 0x5bd1_e995;
    const R: u32 = 24;
    let bytes = name.as_bytes();
    // The seed is 0, and the reference mixes in the length modulo 2^32.
    let mut h = bytes.len() as u32;
    let mut blocks = bytes.chunks_exact(4);
    for block in &mut blocks {
        let mut k = u32::from_be_bytes([block[0], block[1], block[2], block[3]]);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M) ^ k;
    }
    let tail = blocks.remainder();
    if !tail.is_empty() {
        for (at, byte) in tail.iter().enumerate() {
            h ^= u32::from(*byte) << (8 * at);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

/// An id into the piano library (`.npno`).
pub type PianoRef = LibraryRefOf<{ Library::Piano.code() }>;

/// An id into the sample library (`.nsmp`).
pub type SampleRef = LibraryRefOf<{ Library::Sample.code() }>;

/// What a Stage 3 adds to a library id to store it.
const STAGE_3_OFFSET: u32 = 0x7FFF_FFFF;

/// An id into the piano library, as a Stage 3 stores it: plus `0x7FFF_FFFF`, wrapping, so
/// nothing referenced stores `0x7FFF_FFFF`. Inferred from specimens; not confirmed on
/// hardware.
pub type PianoRef3 = LibraryRefOf<{ Library::Piano.code() }, STAGE_3_OFFSET>;

/// An id into the sample library, stored as [`PianoRef3`] is.
pub type SampleRef3 = LibraryRefOf<{ Library::Sample.code() }, STAGE_3_OFFSET>;

switch!(
    /// Which of the two delay lines is running.
    ///
    /// Both Stage manuals name the two delay modes, normal and Analog. In Analog Mode,
    /// changing the tempo alters the pitch of any sounding repeats.
    DelayCharacter, Normal = "normal", Analog = "analog"
);

switch!(
    /// How quickly the compressor recovers. Manual: "The FAST mode … makes the Compressor
    /// recover quicker after being triggered."
    CompressorResponse, Normal = "normal", Fast = "fast"
);

switch!(
    /// The rotary speaker's rotor speed. Manual: "Switch between fast and slow rotor
    /// speeds."
    ///
    /// ⚠️ Stopped is a separate flag, so neither field answers on its own.
    RotorSpeed, Slow = "slow", Fast = "fast"
);

sparse_enum!(
    /// Which of the four keyboard zones a section occupies, as the Stage 3 stores it.
    ///
    /// The Stage 3 byte-map docs give the table as an occupancy picture: `o---` is the
    /// leftmost zone alone, `oooo` the whole keyboard. The Stage 3's piano and synth
    /// zone slots hold only values inside this table, with `oooo` dominating, so all
    /// three sections share it. Inferred from specimens; not confirmed on hardware.
    ///
    /// ⚠️ The Stage 4 numbers the same pictures differently: see [`KbZoneStage4`].
    KbZone4, 4, {
        0 => V0, "o---";
        1 => V1, "-o--";
        2 => V2, "--o-";
        3 => V3, "---o";
        4 => V4, "oo--";
        5 => V5, "-oo-";
        6 => V6, "--oo";
        7 => V7, "ooo-";
        8 => V8, "-ooo";
        9 => V9, "oooo";
    }
);

sparse_enum!(@labeled
    /// Which of the four keyboard zones a layer occupies, as the Stage 4 stores it.
    ///
    /// Confirmed on hardware, with all three split points on. ⚠️ The numbering is the
    /// Stage 4's own: only 0 and 1 agree with [`KbZone4`].
    ///
    /// ⚠️ A split point that is off merges the zones either side of it, so one picture
    /// can light different keys in two programs. With every split point off the value
    /// stays as it was and the whole keyboard plays. 7 was never seen on the panel.
    KbZoneStage4, 4, {
        0 => V0, "o---";
        1 => V1, "-o--";
        2 => V2, "oo--";
        3 => V3, "-oo-";
        4 => V4, "ooo-";
        5 => V5, "oooo";
        6 => V6, "-ooo";
        8 => V8, "--oo";
        9 => V9, "--o-";
        10 => V10, "---o";
    }
);

sparse_enum!(
    /// Which of the three keyboard zones a section occupies, as the Stage 2 stores it.
    ///
    /// The Stage 2 splits into two or three zones, and its panel spells them in words.
    /// From the `ns2-*-kb-zone` tables in the Stage byte-map docs.
    KbZone3, 3, {
        0 => Lo, "LO";
        1 => LoUp, "LO UP";
        2 => Up, "UP";
        3 => UpHi, "UP HI";
        4 => Hi, "HI";
        5 => LoUpHi, "LO UP HI";
    }
);

sparse_enum!(
    /// A Stage split boundary, one of the ten notes the panel offers.
    ///
    /// The Stage 2 and 3 store the same ten-note table. Reported by public
    /// documentation; not confirmed on hardware.
    SplitNote, 4, {
        0 => F2, "F2";
        1 => C3, "C3";
        2 => F3, "F3";
        3 => C4, "C4";
        4 => F4, "F4";
        5 => C5, "C5";
        6 => F5, "F5";
        7 => C6, "C6";
        8 => F6, "F6";
        9 => C7, "C7";
    }
);

sparse_enum!(
    /// A Stage 4 split point, the note the upper zone starts on: one of eleven, C2 to C7.
    ///
    /// Confirmed on hardware, but for 9, which follows from the notes either side.
    /// ⚠️ This is not [`SplitNote`]: the Stage 4 has one more position, and stores the same
    /// note one higher.
    SplitNote4, 4, {
        0 => C2, "C2";
        1 => F2, "F2";
        2 => C3, "C3";
        3 => F3, "F3";
        4 => C4, "C4";
        5 => F4, "F4";
        6 => C5, "C5";
        7 => F5, "F5";
        8 => C6, "C6";
        9 => F6, "F6";
        10 => C7, "C7";
    }
);

sparse_enum!(
    /// A keyboard split point as the 73-key models store it: one of six keys, or
    /// the whole keyboard as Upper / Lower.
    SplitPoint73, 3, {
        0 => C3, "C3";
        1 => F3, "F3";
        2 => C4, "C4";
        3 => F4, "F4";
        4 => C5, "C5";
        5 => F5, "F5";
        6 => Upper, "Upper";
        7 => Lower, "Lower";
    }
);

sparse_enum!(
    /// A Stage 3 split crossfade width, in semitones.
    ///
    /// Reported by public documentation; not confirmed on hardware.
    SplitWidth, 2, {
        0 => One, "1";
        1 => Six, "6";
        2 => Twelve, "12";
    }
);

sparse_enum!(
    /// The program category byte the Stage 2 and 3 keep in the header's `aux` word.
    ///
    /// Reported by public documentation; not confirmed on hardware.
    /// The gaps are real: no name is known for the values between these.
    ProgramCategory, 8, {
        0x00 => Acoustic, "Acoustic";
        0x01 => Bass, "Bass";
        0x02 => Wind, "Wind";
        0x04 => Fantasy, "Fantasy";
        0x05 => Fx, "FX";
        0x06 => Lead, "Lead";
        0x07 => Organ, "Organ";
        0x08 => Pad, "Pad";
        0x0a => Pluck, "Pluck";
        0x0b => String, "String";
        0x0c => Synth, "Synth";
        0x0d => Vocal, "Vocal";
        0x0e => User, "User";
        0x11 => None_, "None";
        0x15 => Grand, "Grand";
        0x16 => Upright, "Upright";
        0x17 => EPiano1, "EPiano1";
        0x18 => EPiano2, "EPiano2";
        0x1b => Clavinet, "Clavinet";
        0x1c => Harpsi, "Harpsi";
        0x1e => Arpeggio, "Arpeggio";
        0xff => Undefined, "Undefined";
    }
);

impl ProgramCategory {
    /// The category a Stage 2 or 3 header names, or `None` where the `aux` word carries
    /// no category id or one too wide for this byte-sized table.
    ///
    /// ⚠️ A value above `0xff` names no category. It is not truncated into one.
    pub fn of(header: &crate::cbin::Header) -> Option<ProgramCategory> {
        let id = u8::try_from(header.category()?).ok()?;
        match Self::from_bits(id as u64) {
            Ok(category) => Some(category),
            Err(never) => match never {},
        }
    }
}

sparse_enum!(
    /// From the `ns2-effect-1-type` table in the Stage byte-map docs.
    Effect1Type, 3, {
        0 => APan, "A-Pan";
        1 => Trem, "Trem";
        2 => Rm, "RM";
        3 => WaWa, "WA-WA";
        4 => AWa1, "A-WA1";
        5 => AWa2, "A-WA2";
    }
);

sparse_enum!(
    /// From the `ns2-effect-2-type` table in the Stage byte-map docs.
    Effect2Type, 3, {
        0 => Phas1, "PHAS1";
        1 => Phas2, "PHAS2";
        2 => Flang, "FLANG";
        3 => Vibe, "VIBE";
        4 => Chor1, "CHOR1";
        5 => Chor2, "CHOR2";
    }
);

sparse_enum!(
    /// From the `ns2-reverb-type` table in the Stage byte-map docs.
    ReverbType, 3, {
        0 => Room1, "Room 1";
        1 => Room2, "Room 2";
        2 => Stage1, "Stage 1";
        3 => Stage2, "Stage 2";
        4 => Hall1, "Hall 1";
        5 => Hall2, "Hall 2";
    }
);

// Electro 7 value tables.

sparse_enum!(
    /// Which harmonic an Electro 7's organ percussion sounds.
    PercussionHarmonicElectro7, 1, {
        0 => Second, "2nd";
        1 => Third, "3rd";
    }
);

sparse_enum!(
    /// How fast an Electro 7's organ percussion dies away.
    PercussionDecayElectro7, 1, {
        0 => Slow, "Slow";
        1 => Fast, "Fast";
    }
);

sparse_enum!(
    /// How loud an Electro 7's organ percussion is.
    PercussionVolumeElectro7, 1, {
        0 => Normal, "Normal";
        1 => Soft, "Soft";
    }
);

sparse_enum!(
    /// The waveform of an Electro 7's first analog oscillator.
    ///
    /// ⚠️ Only Triangle was read against its stored value. The rest are the knob's
    /// order on the panel, counted from it.
    ///
    /// Super Saw: stored programs hold its value, and no panel was read showing it.
    /// Inferred from specimens; not confirmed on hardware.
    AnalogWaveAElectro7, 3, {
        0 => Triangle, "Triangle";
        1 => Saw, "Saw";
        2 => Square, "Square";
        3 => Pulse33, "Pulse 33";
        4 => Pulse10, "Pulse 10";
        5 => SuperSaw, "Super Saw";
    }
);

sparse_enum!(
    /// The waveform of an Electro 7's second analog oscillator, which can also be off.
    ///
    /// ⚠️ Only Off was read against its stored value. The rest are the knob's order on
    /// the panel, counted from it.
    AnalogWaveBElectro7, 3, {
        0 => Off, "Off";
        1 => Triangle, "Triangle";
        2 => Saw, "Saw";
        3 => Square, "Square";
        4 => Pulse33, "Pulse 33";
        5 => Pulse10, "Pulse 10";
        6 => Noise, "Noise";
    }
);

sparse_enum!(
    /// Where an Electro 7 splits its keyboard: nine positions, F2 to F6.
    SplitNoteElectro7, 4, {
        0 => F2, "F2";
        1 => C3, "C3";
        2 => F3, "F3";
        3 => C4, "C4";
        4 => F4, "F4";
        5 => C5, "C5";
        6 => F5, "F5";
        7 => C6, "C6";
        8 => F6, "F6";
    }
);

sparse_enum!(@labeled
    /// How far an Electro 7's pitch stick bends the synth, in semitones. One number is the
    /// reach both ways; a pair is the reach down and the reach up.
    ///
    /// ⚠️ Only 2 and 12 were read against their stored values. The rest are the manual's
    /// list of ranges, counted in order.
    PitchBendRangeElectro7, 4, {
        0 => One, "1";
        1 => Two, "2";
        2 => Three, "3";
        3 => Four, "4";
        4 => Five, "5";
        5 => Seven, "7";
        6 => Ten, "10";
        7 => Twelve, "12";
        8 => Down12Up2, "-12/+2";
        9 => Down24Up2, "-24/+2";
    }
);

// Stage 4 value tables. Names are as the panel or the manual gives them.
// Confirmed on hardware, except where a table says otherwise.

sparse_enum!(@labeled
    /// The organ model.
    OrganModelStage4, 3, {
        0 => B3, "B3";
        1 => Vox, "Vox";
        2 => Farf, "Farf";
        3 => Pipe1, "Pipe 1";
        4 => Pipe2, "Pipe 2";
        5 => B3Bass, "B3 Bass";
    }
);

sparse_enum!(@labeled
    /// The piano type, the bank a piano layer's model is picked from.
    PianoTypeStage4, 3, {
        0 => Grand, "Grand";
        1 => Upright, "Upright";
        2 => Electric, "Electric";
        3 => Clav, "Clav";
        4 => Digital, "Digital";
        5 => Misc, "Misc";
    }
);

sparse_enum!(@labeled
    /// A piano layer's keyboard touch.
    KbTouchStage4, 2, {
        0 => Heavy, "Heavy";
        1 => Medium, "Medium";
        2 => Light, "Light";
    }
);

sparse_enum!(@labeled
    /// A four-step amount the panel shows as None, 1, 2, 3: a unison or a piano's dynamic compression.
    NoneTo3, 2, {
        0 => None, "None";
        1 => V1, "1";
        2 => V2, "2";
        3 => V3, "3";
    }
);

sparse_enum!(@labeled
    /// What brings in a synth layer's vibrato.
    VibratoModeStage4, 3, {
        0 => None, "None";
        1 => On, "On";
        2 => Delay, "Delay";
        3 => Wheel, "Wheel";
        4 => Aftertouch, "Aftertouch";
        5 => Pedal, "Pedal";
    }
);

sparse_enum!(@labeled
    /// Which note a mono or legato synth layer plays when several are held.
    VoicePriorityStage4, 2, {
        0 => None, "None";
        1 => Lo, "Lo";
        2 => Hi, "Hi";
    }
);

sparse_enum!(@labeled
    /// What a synth layer's arpeggiator section does.
    ArpModeStage4, 2, {
        0 => Arp, "Arp";
        1 => Poly, "Poly";
        2 => Gate, "Gate";
    }
);

sparse_enum!(@labeled
    /// The order an arpeggio plays its notes in.
    ArpDirectionStage4, 2, {
        0 => Up, "Up";
        1 => Down, "Down";
        2 => UpSlashDown, "Up/Down";
        3 => Random, "Random";
    }
);

sparse_enum!(@labeled
    /// A synth layer's oscillator type. ⚠️ What the category and waveform beside it mean depends on this.
    OscTypeStage4, 2, {
        0 => Analog, "Analog";
        1 => FmHarmonic, "FM Harmonic";
        2 => FmInharmonic, "FM Inharmonic";
        3 => Wave, "Wave";
    }
);

sparse_enum!(@labeled
    /// What a synth layer's LFO modulates.
    LfoTargetStage4, 2, {
        0 => None, "None";
        1 => OscCtrl, "Osc Ctrl";
        2 => OscPitch, "Osc Pitch";
        3 => Filter, "Filter";
    }
);

sparse_enum!(@labeled
    /// A synth layer's LFO waveform. Sawtooth 1 ramps down and Sawtooth 2 up.
    LfoShapeStage4, 3, {
        0 => Triangle, "Triangle";
        1 => Sawtooth1, "Sawtooth 1";
        2 => Sawtooth2, "Sawtooth 2";
        3 => Square, "Square";
        4 => SampleAndHold, "Sample & Hold";
    }
);

sparse_enum!(@labeled
    /// How velocity acts on a synth layer's amplifier envelope.
    EnvVelocityStage4, 2, {
        0 => None, "None";
        1 => V1, "1";
        2 => V2, "2";
        3 => V1And2, "1 & 2";
    }
);

sparse_enum!(@labeled
    /// A synth layer's filter type.
    FilterTypeStage4, 3, {
        0 => Lp12, "LP12";
        1 => Lp24, "LP24";
        2 => LpM, "LP M";
        3 => LpPlusHp, "LP+HP";
        4 => Bp, "BP";
        5 => Hp, "HP";
    }
);

sparse_enum!(@labeled
    /// How far a synth layer's filter follows the keyboard.
    FilterTrackStage4, 2, {
        0 => Off, "Off";
        1 => V1Slash3, "1/3";
        2 => V2Slash3, "2/3";
        3 => V1, "1";
    }
);

sparse_enum!(@labeled
    /// The Mod 1 effect. Wah and Pump have a pedal position where the others have a variation.
    Mod1Stage4, 4, {
        0 => APan, "A-Pan";
        1 => APanPlusVariation, "A-Pan + Variation";
        2 => Trem, "Trem";
        3 => TremPlusVariation, "Trem + Variation";
        4 => Rm, "RM";
        5 => RmPlusVariation, "RM + Variation";
        6 => AWah, "A-Wah";
        7 => AWahPlusVariation, "A-Wah + Variation";
        8 => Wah, "Wah";
        9 => WahPed, "Wah Ped";
        10 => Pump, "Pump";
        11 => PumpPed, "Pump Ped";
    }
);

sparse_enum!(@labeled
    /// The Mod 2 effect.
    Mod2Stage4, 4, {
        0 => Phaser, "Phaser";
        1 => PhaserPlusVariation, "Phaser + Variation";
        2 => Flanger, "Flanger";
        3 => FlangerPlusVariation, "Flanger + Variation";
        4 => Chorus, "Chorus";
        5 => ChorusPlusVariation, "Chorus + Variation";
        6 => Vibe, "Vibe";
        7 => VibePlusVariation, "Vibe + Variation";
        8 => Ensemble, "Ensemble";
        9 => EnsemblePlusVariation, "Ensemble + Variation";
        10 => Spin, "Spin";
        11 => SpinPlusVariation, "Spin + Variation";
    }
);

sparse_enum!(@labeled
    /// The Amp/EQ model. To Rotary sends the section to the organ's rotary speaker and uses no amp of its own.
    AmpEqStage4, 4, {
        0 => None, "None";
        1 => Twin, "Twin";
        2 => TwinPlusVariation, "Twin + Variation";
        3 => Jc, "JC";
        4 => JcPlusVariation, "JC + Variation";
        5 => Small, "Small";
        6 => SmallPlusVariation, "Small + Variation";
        7 => ToRotary, "To Rotary";
        8 => Lp24Filter, "LP24 Filter";
        9 => Hp24Filter, "HP24 Filter";
    }
);

sparse_enum!(@labeled
    /// The reverb type. The three largest rooms have a chorale where the others have a variation.
    ReverbTypeStage4, 4, {
        0 => Spring, "Spring";
        1 => SpringPlusVariation, "Spring + Variation";
        2 => Booth, "Booth";
        3 => BoothPlusVariation, "Booth + Variation";
        4 => Room, "Room";
        5 => RoomPlusVariation, "Room + Variation";
        6 => Stage, "Stage";
        7 => StageChorale, "Stage Chorale";
        8 => Hall, "Hall";
        9 => HallChorale, "Hall Chorale";
        10 => Cathedral, "Cathedral";
        11 => CathedralChorale, "Cathedral Chorale";
    }
);

sparse_enum!(@labeled
    /// The reverb's Dark and Bright switch.
    ReverbToneStage4, 2, {
        0 => None, "None";
        1 => Dark, "Dark";
        2 => Bright, "Bright";
    }
);

sparse_enum!(@labeled
    /// The filter in a delay's feedback path.
    DelayFilterStage4, 2, {
        0 => Off, "Off";
        1 => Lp, "LP";
        2 => Hp, "HP";
        3 => Bp, "BP";
    }
);

sparse_enum!(@labeled
    /// The section the effect controls act on.
    ///
    /// ⚠️ The section only. Which of its layers is focused is not in this field.
    FxFocusStage4, 2, {
        0 => Organ, "Organ";
        1 => Piano, "Piano";
        2 => Synth, "Synth";
    }
);

sparse_enum!(@labeled
    /// The output a layer A or the organ is routed to.
    OutputBusStage4, 2, {
        0 => Main, "Main";
        1 => SubI, "Sub I";
        2 => SubII, "Sub II";
        3 => SubIII, "Sub III";
    }
);

sparse_enum!(@labeled
    /// The velocity curve applied to an auxiliary keyboard.
    AuxKbCurveStage4, 2, {
        0 => Soft, "Soft";
        1 => Medium, "Medium";
        2 => Hard, "Hard";
    }
);

sparse_enum!(@labeled
    /// The delay's built-in effect. Odd values add the variation to the effect below them.
    ///
    /// ⚠️ 1 is stored too and the panel shows it the same as Off. It decodes as
    /// `Unknown(1)` and is preserved.
    DelayEffectStage4, 4, {
        0 => Off, "Off";
        2 => Ensemble, "Ensemble";
        3 => EnsemblePlusVariation, "Ensemble + Variation";
        4 => Vibe, "Vibe";
        5 => VibePlusVariation, "Vibe + Variation";
        6 => Chorus, "Chorus";
        7 => ChorusPlusVariation, "Chorus + Variation";
        8 => Flam, "Flam";
        9 => FlamPlusVariation, "Flam + Variation";
        10 => Space, "Space";
        11 => SpacePlusVariation, "Space + Variation";
    }
);

sparse_enum!(@labeled
    /// The output a layer B or C is routed to.
    ///
    /// `Follow` is the arrow the panel shows: the layer goes where another layer of its
    /// section goes. ⚠️ Which layer synth C follows has not been read off an instrument.
    OutputBusFollowStage4, 3, {
        0 => Main, "Main";
        1 => SubI, "Sub I";
        2 => SubII, "Sub II";
        3 => SubIII, "Sub III";
        4 => Follow, "Follow";
    }
);

sparse_enum!(@labeled
    /// The output the rotary speaker is routed to.
    OutputBusRotaryStage4, 3, {
        0 => Main, "Main";
        1 => SubI, "Sub I";
        2 => SubII, "Sub II";
        3 => SubIII, "Sub III";
        5 => Auto, "Auto";
    }
);

sparse_enum!(@labeled
    /// Whether a synth layer plays one note at a time, and whether a held note retriggers.
    VoiceModeStage4, 2, {
        0 => Poly, "Poly";
        1 => Mono, "Mono";
        2 => Legato, "Legato";
    }
);

sparse_enum!(@labeled
    /// The velocity curve a layer sends to an external instrument.
    ///
    /// ⚠️ `Normal` is named by elimination: it is the value a new program holds, and only
    /// Soft and Hard were read off the panel.
    ExternVelocityStage4, 2, resting = 1, {
        0 => Soft, "Soft";
        1 => Normal, "Normal";
        2 => Hard, "Hard";
    }
);

/// A bank or controller number of the Stage 4's Extern menu, in `BITS` bits, stored plus
/// one. Name the type through [`ExternBankStage4`] and [`ExternCcStage4`].
///
/// Confirmed on hardware for the numbers. A stored 0 holds no number and reads as `none`.
/// ⚠️ What the menu shows for it has not been read.
///
/// ⚠️ A bank's slot is wider than a MIDI number. A stored value past 128 reads as
/// `unknown (raw)` and is kept.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExternNumberStage4<const BITS: u32> {
    stored: u8,
}

impl<const BITS: u32> ExternNumberStage4<BITS> {
    const VALID: () = assert!(BITS == 7 || BITS == 8, "a MIDI number plus one");

    /// The highest number the slot holds.
    pub const MAX: u8 = {
        let () = Self::VALID;
        if BITS == 7 {
            126
        } else {
            127
        }
    };

    /// The slot holding `number`, or no number. One past [`MAX`](Self::MAX) is refused.
    pub fn new(number: Option<u8>) -> Result<Self, ParseError> {
        match number {
            None => Ok(Self { stored: 0 }),
            Some(number) if number <= Self::MAX => Ok(Self { stored: number + 1 }),
            Some(number) => Err(ParseError::OutOfBounds {
                value: format!("{number}"),
                bound: format!("0..={}", Self::MAX),
            }),
        }
    }

    /// The number the instrument sends or sends on. `None` for a slot holding none, and
    /// for a stored value past the last number.
    pub fn number(&self) -> Option<u8> {
        self.stored
            .checked_sub(1)
            .filter(|number| *number <= Self::MAX)
    }

    /// Whether the stored value is past the last number.
    pub fn is_unknown(&self) -> bool {
        self.stored != 0 && self.number().is_none()
    }
}

impl<const BITS: u32> Packed for ExternNumberStage4<BITS> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        Ok(Self { stored: bits as u8 })
    }

    fn to_bits(&self) -> u64 {
        u64::from(self.stored)
    }
}

impl<const BITS: u32> Debug for ExternNumberStage4<BITS> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match (self.stored, self.number()) {
            (_, Some(number)) => write!(f, "{number}"),
            (0, None) => f.write_str("none"),
            (stored, None) => write!(f, "unknown ({stored})"),
        }
    }
}

impl<const BITS: u32> Display for ExternNumberStage4<BITS> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        Debug::fmt(self, f)
    }
}

/// A bank select number, 0 to 127.
pub type ExternBankStage4 = ExternNumberStage4<8>;

/// A MIDI controller number. ⚠️ The slot has no room for 127.
pub type ExternCcStage4 = ExternNumberStage4<7>;

/// A Stage 4 control with a center: `BITS` bits in two's complement, 0 at the center, and
/// `LIMIT` steps either side of it, in the unit whose code is `UNIT`.
///
/// Name the type through its aliases: [`EqBandStage4`], [`PanStage4`],
/// [`PitchCoarseStage4`] and [`PitchFineStage4`]. The limits are what a Stage 4 stores at
/// the two ends of each control. Confirmed on hardware.
///
/// ⚠️ The slot holds more than the control reaches. A stored value past `LIMIT` reads as
/// `unknown (raw)` and is kept.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignedStage4<const BITS: u32, const LIMIT: i8, const UNIT: u8> {
    inner: i8,
}

impl<const BITS: u32, const LIMIT: i8, const UNIT: u8> SignedStage4<BITS, LIMIT, UNIT> {
    const VALID: () = assert!(
        BITS > 1 && BITS < 8 && LIMIT > 0 && (LIMIT as u32) < 1 << (BITS - 1),
        "the limit must fit the slot"
    );

    /// The furthest the control goes either side of its center.
    pub const LIMIT: i8 = {
        let () = Self::VALID;
        LIMIT
    };

    /// `steps` from the center, `-LIMIT..=LIMIT`. Anything past that is refused.
    pub fn new(steps: i8) -> Result<Self, ParseError> {
        let set = Self { inner: steps };
        match set.is_unknown() {
            true => Err(ParseError::OutOfBounds {
                value: format!("{steps}"),
                bound: format!("-{LIMIT}..={LIMIT}"),
            }),
            false => Ok(set),
        }
    }

    /// The setting in stored steps from the center. ⚠️ Past `±LIMIT` where [`is_unknown`](Self::is_unknown).
    pub fn steps(&self) -> i8 {
        self.inner
    }

    /// Whether the stored value is past the control's ends.
    pub fn is_unknown(&self) -> bool {
        !(-Self::LIMIT..=Self::LIMIT).contains(&self.inner)
    }
}

impl<const BITS: u32, const LIMIT: i8, const UNIT: u8> Packed for SignedStage4<BITS, LIMIT, UNIT> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    const DECODE_BITS: u32 = BITS;
    /// A pitch in semitones is stepped; every other control is a dial.
    const CONTROL: ControlKind = match Unit::expect_code(UNIT) {
        Unit::Semitones => ControlKind::Shift(Unit::Semitones),
        unit => ControlKind::Bipolar(unit),
    };
    const RESTING: Option<u64> = Some(0);
    type Error = ::core::convert::Infallible;

    fn from_bits(bits: u64) -> Result<Self, Self::Error> {
        let above = i8::BITS - BITS;
        Ok(Self {
            inner: ((bits as u8) << above) as i8 >> above,
        })
    }

    fn to_bits(&self) -> u64 {
        u64::from(self.inner as u8) & ((1 << BITS) - 1)
    }
}

impl<const BITS: u32, const LIMIT: i8, const UNIT: u8> Debug for SignedStage4<BITS, LIMIT, UNIT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.is_unknown() {
            true => write!(f, "unknown ({})", self.to_bits()),
            false => write!(f, "{}", self.inner),
        }
    }
}

impl<const BITS: u32, const LIMIT: i8, const UNIT: u8> Display for SignedStage4<BITS, LIMIT, UNIT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.is_unknown() {
            true => Debug::fmt(self, f),
            false => write!(f, "{:+}", self.inner),
        }
    }
}

impl<const BITS: u32, const LIMIT: i8, const UNIT: u8> PartialEq<i8>
    for SignedStage4<BITS, LIMIT, UNIT>
{
    fn eq(&self, other: &i8) -> bool {
        self.inner == *other
    }
}

/// A Stage 4 equalizer band, with 0 flat.
///
/// ⚠️ Not [`EqBand`]: a flat band stores 0 here, not 64, and a cut stores 68..=127.
pub type EqBandStage4 = SignedStage4<7, 60, { Unit::None.code() }>;

/// A Stage 4 stereo position. MIDI pan 0, which is left, stores -30 and 127 stores 30.
/// ⚠️ How the panel words the steps has not been read.
pub type PanStage4 = SignedStage4<6, 30, { Unit::Pan.code() }>;

/// A Stage 4 oscillator's coarse pitch, in semitones.
pub type PitchCoarseStage4 = SignedStage4<6, 24, { Unit::Semitones.code() }>;

/// A Stage 4 oscillator's fine pitch.
pub type PitchFineStage4 = SignedStage4<7, 50, { Unit::None.code() }>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{ControlKind, Library, Unit};

    /// The id an Electro 5 reported for a sample written under each name. Confirmed on
    /// hardware.
    #[test]
    fn a_library_id_is_the_id_the_instrument_gives_that_name() {
        let observed = [
            ("a", 0x9268_5f5e),
            ("b", 0x86b7_b9f4),
            ("aa", 0x175d_9226),
            ("ab", 0x1aa1_4063),
            ("ba", 0x5aee_6595),
            ("aaa", 0x2256_48c5),
            ("aab", 0xf810_5ba2),
            ("aaaa", 0x993e_c4ec),
            ("aaaaaaaa", 0x9454_2f17),
            ("A", 0x25f3_1569),
            ("1", 0x4934_2faf),
            ("tine-other", 0xaeb3_5621),
            ("drawbar-tine", 0x92e0_cba2),
        ];
        for (name, id) in observed {
            assert_eq!(library_id(name), id, "{name:?}: {:#010x}", library_id(name));
        }
    }

    /// A Stage 3 reference stores the name's id plus 0x7FFF_FFFF. The stored values are
    /// those reported from Stage 3 programs that play each name.
    #[test]
    fn a_stage_3_reference_reads_the_id_of_the_name_it_stores() {
        let piano = PianoRef3::from_bits(0xc814_254e).unwrap();
        assert_eq!(piano.id(), library_id("White Grand XL 6.3"));
        assert_eq!(piano.id(), 0x4814_254f);
        assert_eq!(format!("{piano:?}"), "0x4814254f");

        let sample = SampleRef3::from_bits(0x598a_9e11).unwrap();
        assert_eq!(sample.id(), library_id("Small Chimes_ST 3.0"));
        assert_eq!(LibraryRef::from(sample).id, 0xd98a_9e12);
    }

    #[test]
    fn a_stage_3_reference_to_nothing_stores_0x7fffffff() {
        let empty = SampleRef3::from_bits(0x7fff_ffff).unwrap();
        assert!(empty.is_none());
        assert_eq!(empty.to_string(), "none");
        assert_eq!(SampleRef3::default().to_bits(), 0x7fff_ffff);

        let zero = SampleRef3::from_bits(0).unwrap();
        assert!(!zero.is_none(), "a stored zero is the id 0x80000001");
        assert_eq!(zero.id(), 0x8000_0001);
    }

    /// An id no library holds still writes back the bits it was read from.
    #[test]
    fn a_stage_3_reference_writes_back_every_stored_value() {
        for stored in [
            0,
            1,
            0x7fff_fffe,
            0x7fff_ffff,
            0x8000_0000,
            0xdead_beef,
            u32::MAX,
        ] {
            let bits = u64::from(stored);
            assert_eq!(
                PianoRef3::from_bits(bits).unwrap().to_bits(),
                bits,
                "{stored:#x}"
            );
            assert_eq!(
                SampleRef3::from_bits(bits).unwrap().to_bits(),
                bits,
                "{stored:#x}"
            );
        }
    }

    /// Stage 4 octave shift is two's complement; Stage 2 and 3 use biased values.
    #[test]
    fn the_stage4_octave_shift_wraps_where_the_others_bias() {
        let read = |bits| OctaveShiftNibble::from_bits(bits).unwrap().octaves();
        assert_eq!(read(0), 0);
        assert_eq!(read(1), 1);
        assert_eq!(read(2), 2);
        assert_eq!(read(15), -1);
        assert_eq!(read(14), -2);
        // Every pattern round-trips, including values no specimen holds.
        for bits in 0..16u64 {
            assert_eq!(OctaveShiftNibble::from_bits(bits).unwrap().to_bits(), bits);
        }
    }

    /// The stored value each codec calls resting is its default and reads as nothing
    /// done, in the codec's own words.
    #[test]
    fn a_resting_value_is_the_default_and_reads_as_nothing_done() {
        fn rests<T: Packed + Default + Display>(stored: u64, reading: &str) {
            assert_eq!(
                T::RESTING,
                Some(stored),
                "the stored value reading {reading}"
            );
            let read = T::from_bits(stored).unwrap_or_else(|_| panic!("{stored} decodes"));
            assert_eq!(read.to_string(), reading);
            assert_eq!(
                T::default().to_bits(),
                stored,
                "the default reading {reading}"
            );
        }
        rests::<EqBand>(64, "64 (+0.0)");
        rests::<EqBand3>(60, "60 (+0.0)");
        rests::<Bipolar<10>>(64, "64 (+0.0)");
        rests::<PartMix>(64, "49.6/50.0");
        rests::<EqBandStage4>(0, "+0");
        rests::<PanStage4>(0, "+0");
        rests::<PitchCoarseStage4>(0, "+0");
        rests::<OctaveShiftNibble>(0, "+0");
        rests::<PianoRef>(0, "none");
        rests::<SampleRef>(0, "none");
        rests::<PianoRef3>(0x7fff_ffff, "none");
        rests::<SampleRef3>(0x7fff_ffff, "none");
        rests::<MorphTarget>(127, "—");
        rests::<OscModMorph>(120, "—");
        rests::<DrawbarMorph>(8, "—");
        rests::<SwitchMorph>(3, "—");
        rests::<MorphStage2<8>>(0, "—");
        rests::<MorphStage2<5>>(0, "—");
        rests::<MorphStage2<2>>(0, "—");
        rests::<MorphStage2<1>>(0, "—");
        rests::<ExternVelocityStage4>(1, "Normal");
        assert_eq!(StageTranspose::default().semitones(), Some(0));
        assert_eq!(StageTranspose::RESTING, Some(6));
    }

    /// Every pattern survives; the specimen mode at 127 is displayed as neutral.
    #[test]
    fn a_morph_slot_names_its_neutral_and_keeps_the_rest() {
        assert_eq!(MorphTarget::NEUTRAL, 127);
        let neutral = MorphTarget::from_bits(127).unwrap();
        assert!(neutral.is_neutral());
        assert_eq!(neutral.to_string(), "—");
        assert_eq!(format!("{neutral:?}"), "127");

        let moved = MorphTarget::from_bits(254).unwrap();
        assert!(!moved.is_neutral());
        assert_eq!(moved.to_string(), "254");
        for bits in 0..256u64 {
            assert_eq!(MorphTarget::from_bits(bits).unwrap().to_bits(), bits);
        }
    }

    /// Sixteen two-bit steps decode lowest bits first.
    #[test]
    fn an_arp_pattern_reads_as_steps() {
        // Accent on every fourth step.
        let accent = ArpPattern::from_bits(0x0101_0101).unwrap();
        assert_eq!(
            accent.steps(),
            [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]
        );
        assert_eq!(accent.to_string(), "1... 1... 1... 1...");

        // A pan row: four left, four right, four left.
        let pan = ArpPattern::from_bits(0x55aa_5500).unwrap();
        assert_eq!(&pan.steps()[4..12], &[1, 1, 1, 1, 2, 2, 2, 2]);

        assert!(ArpPattern::default().is_empty());
        // The slot is wider than `ENUMERABLE_BITS`, so `--set` spells it in hex.
        assert_eq!(format!("{pan:?}"), "0x55aa5500");
    }

    /// An equalizer band reads ±15 dB either side of the slot's center.
    #[test]
    fn a_bipolar_band_reads_signed() {
        assert_eq!(EqBand::new(64).unwrap().reading(), 0.0);
        assert_eq!(EqBand::new(0).unwrap().to_string(), "0 (-15.0)");
        assert_eq!(EqBand::new(127).unwrap().to_string(), "127 (+15.0)");
        assert_eq!(format!("{:?}", EqBand::new(96).unwrap()), "96");

        assert_eq!(EqBand3::new(0).unwrap().to_string(), "0 (-15.0)");
        assert_eq!(EqBand3::new(120).unwrap().to_string(), "120 (+15.0)");
    }

    /// The unit comes from the declaration, so a bipolar slot that is not a decibel
    /// reading does not claim to be one. A reference's catalog arrives the same way.
    #[test]
    fn a_bipolar_slot_carries_the_unit_it_was_declared_with() {
        assert_eq!(
            <EqBand as Packed>::CONTROL,
            ControlKind::Bipolar(Unit::Decibels)
        );
        assert_eq!(
            <Bipolar<10> as Packed>::CONTROL,
            ControlKind::Bipolar(Unit::None)
        );
        // ±10 of nothing is still ±10.
        assert_eq!(Bipolar::<10>::new(127).unwrap().reading(), 10.0);
        assert_eq!(
            <PianoRef as Packed>::CONTROL,
            ControlKind::Reference(Library::Piano)
        );
        assert_eq!(
            <SampleRef as Packed>::CONTROL,
            ControlKind::Reference(Library::Sample)
        );
    }

    /// The bits are two's complement, so the negative half stores above the positive.
    #[test]
    fn a_stage4_control_with_a_center_is_signed_around_zero() {
        for (bits, steps) in [(0, 0), (1, 1), (30, 30), (34, -30), (63, -1)] {
            let pan = PanStage4::from_bits(bits).unwrap();
            assert_eq!(pan, PanStage4::new(steps).unwrap(), "stored {bits}");
            assert_eq!((pan.steps(), pan.to_bits()), (steps, bits));
        }
        for (bits, steps) in [(60, 60), (68, -60), (127, -1)] {
            let band = EqBandStage4::from_bits(bits).unwrap();
            assert_eq!((band.steps(), band.to_bits()), (steps, bits));
        }
    }

    #[test]
    fn a_stage4_extern_number_is_stored_plus_one() {
        for (bits, number) in [(0, None), (1, Some(0)), (6, Some(5)), (128, Some(127))] {
            let bank = ExternBankStage4::from_bits(bits).unwrap();
            assert_eq!(bank, ExternBankStage4::new(number).unwrap());
            assert_eq!((bank.number(), bank.is_unknown()), (number, false));
            assert_eq!(bank.to_bits(), bits);
        }
        let past = ExternBankStage4::from_bits(129).unwrap();
        assert_eq!((past.number(), past.is_unknown()), (None, true));
        assert_eq!(
            (past.to_string().as_str(), past.to_bits()),
            ("unknown (129)", 129)
        );
        assert!(ExternBankStage4::new(Some(128)).is_err());
        assert!(ExternCcStage4::new(Some(127)).is_err());
    }

    /// A stored value past the control's ends survives, and no caller can ask for one.
    #[test]
    fn a_stage4_control_with_a_center_stops_at_its_ends() {
        for bits in [31, 32, 33] {
            let pan = PanStage4::from_bits(bits).unwrap();
            assert!(pan.is_unknown());
            assert_eq!(pan.to_string(), format!("unknown ({bits})"));
            assert_eq!(pan.to_bits(), bits);
        }
        assert!(PanStage4::new(31).is_err());
        assert!(PanStage4::new(i8::MIN).is_err());
    }

    /// A unit's code carries it through a const generic and must decode back to the same
    /// unit.
    #[test]
    fn a_unit_survives_the_code_that_carries_it() {
        for unit in [
            Unit::Panel10,
            Unit::Decibels,
            Unit::Milliseconds,
            Unit::Hertz,
            Unit::Bpm,
            Unit::ClockDivision,
            Unit::Semitones,
            Unit::Octaves,
            Unit::Pan,
            Unit::None,
        ] {
            assert_eq!(Unit::expect_code(unit.code()), unit, "{unit:?}");
        }
    }

    /// A switch keeps its single bit and gives both states a word. `Debug` is the
    /// variant, which is what `--set` takes; `Display` is the panel's own wording.
    #[test]
    fn a_switch_names_both_of_its_states() {
        let normal = DelayCharacter::from_bits(0).unwrap();
        let analog = DelayCharacter::from_bits(1).unwrap();
        assert_eq!(format!("{normal:?}"), "Normal");
        assert_eq!(analog.to_string(), "analog");
        assert_eq!(analog.to_bits(), 1);
        assert!(analog.is_set());
        assert_eq!(<DelayCharacter as Packed>::MAX_BITS, 1);
    }

    /// A drawbar decodes every nibble: a value past the bar's travel is preserved and
    /// has no position.
    #[test]
    fn a_drawbar_keeps_a_nibble_past_its_travel() {
        assert_eq!(Drawbar::from_bits(8).unwrap().position(), Some(8));
        assert_eq!(Drawbar::from_bits(9).unwrap().position(), None);
        assert_eq!(Drawbar::from_bits(9).unwrap().raw(), 9);
        for bits in 0..16u64 {
            assert_eq!(Drawbar::from_bits(bits).unwrap().to_bits(), bits);
        }
    }

    #[test]
    fn a_level_carries_the_panel_transform() {
        assert_eq!(Level::new(0).unwrap().to_string(), "0 (0.0)");
        assert_eq!(Level::new(127).unwrap().to_string(), "127 (10.0)");
        assert_eq!(Level::new(96).unwrap().to_string(), "96 (7.6)");
        assert!(Level::new(128).is_err(), "128 does not fit seven bits");
        // No manual publishes the time curve, so a time prints only the stored byte.
        assert_eq!(Time::new(96).unwrap().to_string(), "96");
    }
}
