//! Range-checked integers for bit-packed fields. An out-of-range stored value is a
//! decode error, never a silent wrap, unless the field is an [`OrUnknown`], which keeps it.

use std::convert::Infallible;
use std::fmt::{self, Debug, Display, Formatter};
use std::marker::PhantomData;

use crate::bank::Location;
use crate::bits::{bits_for, Packed};
use crate::error::ParseError;
use crate::fields::{ControlKind, Unit};

/// An `i8` bounded by `MIN..=MAX`, stored as a `u8` by adding `OFFSET`.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct RangedI8<const OFFSET: u8, const MIN: i8, const MAX: i8> {
    inner: i8,
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> RangedI8<OFFSET, MIN, MAX> {
    const VALID: () = {
        assert!(MIN <= MAX, "MIN must not exceed MAX");
        assert!(
            MIN as i16 + OFFSET as i16 >= 0,
            "MIN + OFFSET must fit in u8",
        );
        assert!(
            MAX as i16 + OFFSET as i16 <= u8::MAX as i16,
            "MAX + OFFSET must fit in u8",
        );
    };
    const DEFAULT_VALID: () = {
        let () = Self::VALID;
        assert!(MIN <= 0 && 0 <= MAX, "the default value must be in range");
    };

    pub fn as_u8(&self) -> u8 {
        let () = Self::VALID;
        (i16::from(self.inner) + i16::from(OFFSET)) as u8
    }

    pub fn inner(&self) -> i8 {
        self.inner
    }
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> Default for RangedI8<OFFSET, MIN, MAX> {
    fn default() -> Self {
        let () = Self::DEFAULT_VALID;
        Self { inner: 0 }
    }
}

/// Stored biased by `OFFSET`, so the widest encoding is `MAX + OFFSET`.
impl<const OFFSET: u8, const MIN: i8, const MAX: i8> Packed for RangedI8<OFFSET, MIN, MAX> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        bits_for((MAX as i16 + OFFSET as i16) as u64)
    };
    const DECODE_BITS: u32 = u8::BITS;
    /// A signed shift. ⚠️ The unit depends on the field (octaves for an octave shift,
    /// semitones for a transpose) and the alias does not carry it, so the kind says only
    /// that the control is signed.
    const CONTROL: ControlKind = ControlKind::Shift(Unit::None);
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        (bits as u8).try_into()
    }

    fn to_bits(&self) -> u64 {
        self.as_u8() as u64
    }
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> Debug for RangedI8<OFFSET, MIN, MAX> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> TryFrom<u8> for RangedI8<OFFSET, MIN, MAX> {
    type Error = ParseError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        let () = Self::VALID;
        // Widened first: a stored byte above `i8::MAX` would otherwise wrap before the
        // range check sees it.
        let unbiased = i16::from(value) - i16::from(OFFSET);
        match i8::try_from(unbiased) {
            Ok(value) => value.try_into(),
            Err(_) => Err(ParseError::OutOfBounds {
                value: format!("{unbiased}"),
                bound: format!("{MIN}..={MAX}"),
            }),
        }
    }
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> TryFrom<i8> for RangedI8<OFFSET, MIN, MAX> {
    type Error = ParseError;

    fn try_from(value: i8) -> Result<Self, Self::Error> {
        let () = Self::VALID;
        if value < MIN || value > MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: format!("{MIN}..={MAX}"),
            });
        }

        Ok(RangedI8 { inner: value })
    }
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> PartialEq<u8> for RangedI8<OFFSET, MIN, MAX> {
    fn eq(&self, other: &u8) -> bool {
        self.as_u8() == *other
    }
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> PartialEq<i8> for RangedI8<OFFSET, MIN, MAX> {
    fn eq(&self, other: &i8) -> bool {
        self.inner == *other
    }
}

impl<const OFFSET: u8, const MIN: i8, const MAX: i8> PartialEq<i32> for RangedI8<OFFSET, MIN, MAX> {
    fn eq(&self, other: &i32) -> bool {
        (self.inner as i32) == *other
    }
}

/// An unsigned `0..=MAX` value over `$inner`, named `$as_inner` where a caller wants the
/// plain integer back.
macro_rules! ranged_unsigned {
    ($(#[$doc:meta])* $name:ident, $inner:ident, $as_inner:ident $(,)?) => {
        $(#[$doc])*
        #[derive(Copy, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name<const MAX: $inner> {
            inner: $inner,
        }

        impl<const MAX: $inner> $name<MAX> {
            /// The largest value this type can hold.
            pub const MAX: $inner = MAX;

            pub fn new(value: $inner) -> Result<Self, ParseError> {
                value.try_into()
            }

            pub fn $as_inner(&self) -> $inner {
                self.inner
            }

            pub fn inner(&self) -> $inner {
                self.inner
            }
        }

        impl<const MAX: $inner> Packed for $name<MAX> {
            const MAX_BITS: u32 = bits_for(MAX as u64);
            const DECODE_BITS: u32 = $inner::BITS;
            type Error = ParseError;

            fn from_bits(bits: u64) -> Result<Self, ParseError> {
                (bits as $inner).try_into()
            }

            fn to_bits(&self) -> u64 {
                self.inner as u64
            }
        }

        impl<const MAX: $inner> TryFrom<$inner> for $name<MAX> {
            type Error = ParseError;

            fn try_from(value: $inner) -> Result<Self, ParseError> {
                if value > MAX {
                    return Err(ParseError::OutOfBounds {
                        value: format!("{value}"),
                        bound: format!("0..={MAX}"),
                    });
                }
                Ok($name { inner: value })
            }
        }

        impl<const MAX: $inner> From<$name<MAX>> for $inner {
            fn from(value: $name<MAX>) -> $inner {
                value.inner
            }
        }

        impl<const MAX: $inner> Debug for $name<MAX> {
            fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.inner)
            }
        }

        impl<const MAX: $inner> std::fmt::Display for $name<MAX> {
            fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.inner)
            }
        }

        impl<const MAX: $inner> PartialEq<$inner> for $name<MAX> {
            fn eq(&self, other: &$inner) -> bool {
                self.inner == *other
            }
        }
    };
}

ranged_unsigned! {
    /// An unsigned value constrained to `0..=MAX`.
    ///
    /// The counterpart to [`RangedI8`] for fields that are still plain integers: knob
    /// positions, model slots, selectors. With the bound in the type, a value cannot be
    /// built too wide for its slot, so encoding it cannot fail.
    ///
    /// Alone in a body, `MAX` is what the slot holds: a stored value past it refuses the
    /// file. Where the control reaches less than its slot, place it as [`OrUnknown`].
    RangedU8, u8, as_u8
}

ranged_unsigned! {
    /// An unsigned value constrained to `0..=MAX`, for a slot wider than a byte.
    ///
    /// [`RangedU8`] with a wider inner type, and the same rule about `MAX`: it is the
    /// slot's bound, not the instrument's.
    RangedU16, u16, as_u16
}

/// A signed value stored in `BITS`-bit two's complement, reading in `UNIT` and bounded by
/// `MIN..=MAX`. `DIAL` makes its control a dial around zero, and its absence a stepper.
///
/// A stored value outside the bound is a decode error: place the type in a body as
/// [`OrUnknown`] where the slot holds more than the bound.
///
/// A bound that does not fit `BITS` cannot be built, its default included:
///
/// ```compile_fail,E0080
/// use drawbar_format::types::TwosComplement;
/// let _ = TwosComplement::<4, 0, -6, 8>::default();
/// ```
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TwosComplement<
    const BITS: u32,
    const UNIT: u8,
    const MIN: i8,
    const MAX: i8,
    const DIAL: bool = false,
> {
    inner: i8,
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8, const DIAL: bool>
    TwosComplement<BITS, UNIT, MIN, MAX, DIAL>
{
    const VALID: () = {
        assert!(BITS > 0 && BITS <= 8, "the value must fit in an i8");
        assert!(MIN <= 0 && 0 <= MAX, "the bound must hold zero");
        assert!(
            MIN as i16 >= -1i16 << (BITS - 1),
            "MIN must fit in the field's two's complement"
        );
        assert!(
            (MAX as i16) < 1i16 << (BITS - 1),
            "MAX must fit in the field's two's complement"
        );
    };
    pub const MIN: i8 = {
        let () = Self::VALID;
        MIN
    };
    pub const MAX: i8 = {
        let () = Self::VALID;
        MAX
    };

    pub fn new(value: i8) -> Result<Self, ParseError> {
        if value < Self::MIN || value > Self::MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: format!("{MIN}..={MAX}"),
            });
        }
        Ok(TwosComplement { inner: value })
    }

    pub fn inner(&self) -> i8 {
        self.inner
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8, const DIAL: bool> Default
    for TwosComplement<BITS, UNIT, MIN, MAX, DIAL>
{
    fn default() -> Self {
        let () = Self::VALID;
        TwosComplement { inner: 0 }
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8, const DIAL: bool> Packed
    for TwosComplement<BITS, UNIT, MIN, MAX, DIAL>
{
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    const CONTROL: ControlKind = match DIAL {
        true => ControlKind::Bipolar(Unit::expect_code(UNIT)),
        false => ControlKind::Shift(Unit::expect_code(UNIT)),
    };
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        let unused = u8::BITS - BITS;
        Self::new(((bits as u8) << unused) as i8 >> unused)
    }

    fn to_bits(&self) -> u64 {
        u64::from(self.inner as u8 & (u8::MAX >> (u8::BITS - BITS)))
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8, const DIAL: bool> Debug
    for TwosComplement<BITS, UNIT, MIN, MAX, DIAL>
{
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8, const DIAL: bool> Display
    for TwosComplement<BITS, UNIT, MIN, MAX, DIAL>
{
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:+}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8, const DIAL: bool> PartialEq<i8>
    for TwosComplement<BITS, UNIT, MIN, MAX, DIAL>
{
    fn eq(&self, other: &i8) -> bool {
        self.inner == *other
    }
}

/// A `T`, or a stored pattern that `T` refuses, which reads as `unknown (raw)` and is kept.
///
/// For a slot that holds more than its control reaches: only a `T` can be built, and no
/// stored value stops the body from decoding.
///
/// A `T` wider than a byte cannot be decoded:
///
/// ```compile_fail,E0080
/// use drawbar_format::bits::Packed;
/// use drawbar_format::types::{OrUnknown, RangedU16};
/// let _ = OrUnknown::<RangedU16<511>>::from_bits(0);
/// ```
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct OrUnknown<T> {
    stored: u8,
    value: PhantomData<T>,
}

impl<T: Packed> OrUnknown<T> {
    const VALID: () = assert!(T::MAX_BITS <= u8::BITS, "the slot must fit a byte");

    /// The value, or `None` for a stored pattern outside `T`.
    pub fn known(&self) -> Option<T> {
        T::from_bits(u64::from(self.stored)).ok()
    }

    pub fn is_unknown(&self) -> bool {
        self.known().is_none()
    }
}

impl<T: Packed + Default> Default for OrUnknown<T> {
    fn default() -> Self {
        T::default().into()
    }
}

impl<T: Packed> From<T> for OrUnknown<T> {
    fn from(value: T) -> Self {
        let () = Self::VALID;
        OrUnknown {
            stored: value.to_bits() as u8,
            value: PhantomData,
        }
    }
}

impl<T: Packed> Packed for OrUnknown<T> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        T::MAX_BITS
    };
    const DECODE_BITS: u32 = match T::DECODE_BITS < u8::BITS {
        true => T::DECODE_BITS,
        false => u8::BITS,
    };
    const CONTROL: ControlKind = T::CONTROL;
    type Error = Infallible;

    fn from_bits(bits: u64) -> Result<Self, Infallible> {
        let () = Self::VALID;
        Ok(OrUnknown {
            stored: bits as u8,
            value: PhantomData,
        })
    }

    fn to_bits(&self) -> u64 {
        u64::from(self.stored)
    }
}

impl<T: Packed + Debug> Debug for OrUnknown<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.known() {
            Some(value) => value.fmt(f),
            None => write!(f, "unknown ({})", self.stored),
        }
    }
}

impl<T: Packed + Display> Display for OrUnknown<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.known() {
            Some(value) => value.fmt(f),
            None => write!(f, "unknown ({})", self.stored),
        }
    }
}

/// An unknown stored pattern equals no number.
impl<T: Packed + PartialEq<u8>> PartialEq<u8> for OrUnknown<T> {
    fn eq(&self, other: &u8) -> bool {
        self.known().is_some_and(|value| value == *other)
    }
}

/// An unknown stored pattern equals no number.
impl<T: Packed + PartialEq<i8>> PartialEq<i8> for OrUnknown<T> {
    fn eq(&self, other: &i8) -> bool {
        self.known().is_some_and(|value| value == *other)
    }
}

/// A pair of u16 coordinates over an `X_COUNT` × `Y_COUNT` space.
///
/// Both parameters are counts, so the valid coordinates are `0..X_COUNT` and
/// `0..Y_COUNT`. The pair packs into a single u16 as `x * Y_COUNT + y`, which is a
/// bijection onto `0..X_COUNT * Y_COUNT` because `Y_COUNT` is the stride.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangedU16Pair<const X_COUNT: u16, const Y_COUNT: u16> {
    inner: (u16, u16),
}

impl<const X_COUNT: u16, const Y_COUNT: u16> RangedU16Pair<X_COUNT, Y_COUNT> {
    const VALID: () = {
        assert!(
            X_COUNT > 0 && Y_COUNT > 0,
            "coordinate counts must be nonzero"
        );
        assert!(
            X_COUNT as u32 * Y_COUNT as u32 <= u16::MAX as u32 + 1,
            "coordinate space must fit in u16",
        );
    };

    pub fn new(x: u16, y: u16) -> Result<Self, ParseError> {
        let () = Self::VALID;
        if x >= X_COUNT {
            return Err(ParseError::OutOfBounds {
                value: format!("{x}"),
                bound: format!("0..{X_COUNT}"),
            });
        }

        if y >= Y_COUNT {
            return Err(ParseError::OutOfBounds {
                value: format!("{y}"),
                bound: format!("0..{Y_COUNT}"),
            });
        }

        Ok(RangedU16Pair { inner: (x, y) })
    }

    pub fn from_u16(value: u16) -> Result<Self, ParseError> {
        let () = Self::VALID;
        (value / Y_COUNT, value % Y_COUNT).try_into()
    }

    pub fn inner(&self) -> (u16, u16) {
        self.inner
    }

    pub fn as_u16(&self) -> u16 {
        let () = Self::VALID;
        (self.inner.0 * Y_COUNT) + self.inner.1
    }

    pub fn x(&self) -> u16 {
        self.inner.0
    }

    pub fn y(&self) -> u16 {
        self.inner.1
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> Default for RangedU16Pair<X_COUNT, Y_COUNT> {
    fn default() -> Self {
        let () = Self::VALID;
        Self { inner: (0, 0) }
    }
}

/// The widest encoding is the last location, `X_COUNT * Y_COUNT - 1`.
impl<const X_COUNT: u16, const Y_COUNT: u16> Packed for RangedU16Pair<X_COUNT, Y_COUNT> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        bits_for(X_COUNT as u64 * Y_COUNT as u64 - 1)
    };
    const DECODE_BITS: u32 = u16::BITS;
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        Self::from_u16(bits as u16)
    }

    fn to_bits(&self) -> u64 {
        self.as_u16() as u64
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> Debug for RangedU16Pair<X_COUNT, Y_COUNT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "({}, {})", self.inner.0, self.inner.1)
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> Location for RangedU16Pair<X_COUNT, Y_COUNT> {
    fn inner(&self) -> (u16, u16) {
        self.inner()
    }

    fn as_u16(&self) -> u16 {
        self.as_u16()
    }

    fn x(&self) -> u16 {
        self.x()
    }

    fn y(&self) -> u16 {
        self.y()
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> TryFrom<(u16, u16)>
    for RangedU16Pair<X_COUNT, Y_COUNT>
{
    type Error = ParseError;

    fn try_from(value: (u16, u16)) -> Result<Self, Self::Error> {
        RangedU16Pair::new(value.0, value.1)
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> TryFrom<u16> for RangedU16Pair<X_COUNT, Y_COUNT> {
    type Error = ParseError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        RangedU16Pair::from_u16(value)
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> PartialEq<u16> for RangedU16Pair<X_COUNT, Y_COUNT> {
    fn eq(&self, other: &u16) -> bool {
        self.as_u16() == *other
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> PartialEq<(u16, u16)>
    for RangedU16Pair<X_COUNT, Y_COUNT>
{
    fn eq(&self, other: &(u16, u16)) -> bool {
        self.inner == *other
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> From<RangedU16Pair<X_COUNT, Y_COUNT>> for u16 {
    fn from(value: RangedU16Pair<X_COUNT, Y_COUNT>) -> u16 {
        value.as_u16()
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> From<RangedU16Pair<X_COUNT, Y_COUNT>> for u32 {
    fn from(value: RangedU16Pair<X_COUNT, Y_COUNT>) -> u32 {
        value.as_u16() as u32
    }
}

impl<const X_COUNT: u16, const Y_COUNT: u16> From<RangedU16Pair<X_COUNT, Y_COUNT>> for u64 {
    fn from(value: RangedU16Pair<X_COUNT, Y_COUNT>) -> u64 {
        value.as_u16() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::RangedU16Pair;

    /// Both parameters are counts: the last location of an 8×50 space is `(7, 49)`, and
    /// a coordinate equal to its count is one past the end.
    #[test]
    fn the_pair_parameters_are_counts_not_maxima() {
        type Location = RangedU16Pair<8, 50>;

        assert!(Location::try_from((7, 49)).is_ok());
        assert!(Location::try_from((8, 0)).is_err());
        assert!(Location::try_from((0, 50)).is_err());
    }

    /// Packing at the `Y_COUNT` stride is a bijection, so no two locations share a u16.
    #[test]
    fn packing_round_trips_without_collision() {
        type Location = RangedU16Pair<8, 50>;

        assert_eq!(Location::try_from((1, 0)).unwrap().as_u16(), 50);
        assert_eq!(Location::from_u16(50).unwrap(), (1, 0));
        assert_eq!(Location::try_from((7, 49)).unwrap().as_u16(), 399);
        assert!(Location::from_u16(400).is_err());

        let mut seen = std::collections::HashSet::new();
        for x in 0..8 {
            for y in 0..50 {
                let packed = Location::try_from((x, y)).unwrap().as_u16();
                assert!(seen.insert(packed), "({x}, {y}) collides at {packed}");
                assert_eq!(Location::from_u16(packed).unwrap(), (x, y));
            }
        }
    }
}
