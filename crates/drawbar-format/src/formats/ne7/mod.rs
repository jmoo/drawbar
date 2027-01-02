//! Nord Electro 7 (`.ne7p`, `.ne7l`, `.ne7t`).
//!
//! A program body is its schema version, then twelve chunks, each a length byte and that
//! many bytes of payload: one program-wide chunk; the organ's header, effects, two octave
//! and two drawbar chunks; the piano's header and effects; and the synth's header, data
//! and effects. The three effects chunks share one layout, confirmed in the organ's
//! placement and inferred in the other two. The live slot is a program body under its own
//! tag.
//!
//! Placements come from differential captures of one Electro 7 at OS 1.14: a MIDI
//! controller value sent, then the live slot read back. Those fields say `Confirmed on
//! hardware`. A capture shows which bits a control owns and the raw value it stores, not
//! what the panel displays, so values are raw and most selectors' positions are numbers;
//! a few have names read off the panel. Fields no capture reached are placed from files
//! exported by the vendor's librarian and say so. A few were placed on OS 1.40 by storing
//! a program at each panel setting and comparing the files; they say that too. Bits no
//! field claims survive a re-encode unchanged.

use crate::bits::Packed;
use crate::cbin::{Body, Cbin};
use crate::error::{Error, ParseError};
use crate::fields::{ControlKind, Unit};
use std::convert::Infallible;
use std::fmt::{self, Debug, Display, Formatter};
use std::io::{Read, Seek};
use std::marker::PhantomData;

pub mod fresh;
pub mod fx;
pub mod global;
pub mod organ;
pub mod piano;
pub mod program;
mod program_panel;
pub mod settings;
pub mod synth;

pub use program::Program;
pub use settings::Settings;

pub mod live {
    //! The live slot (`.ne7l`): the current panel state, as a program body under its
    //! own tag.

    use super::program::{self, Program};
    use crate::cbin::Cbin;
    use crate::error::Error;
    use std::io::{Read, Seek};

    pub const FORMAT: &str = "ne7l";
    pub const BODY_LEN: usize = program::BODY_LEN;

    pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Program>, Error> {
        super::read_chunked(reader, FORMAT, program::KNOWN_VERSIONS, &program::CHUNKS)
    }
}

/// [`read_known`](crate::formats::read_known), refusing a body whose chunks are not the
/// `chunks` payload lengths its fields are placed by.
fn read_chunked<B: Body, const N: usize>(
    reader: &mut (impl Read + Seek),
    format: &'static str,
    supported: &'static [u32],
    chunks: &[u8],
) -> Result<Cbin<B>, Error>
where
    for<'a> [u8; N]: From<&'a B>,
{
    let file: Cbin<B> = crate::formats::read_known(reader, format, supported)?;
    let raw: [u8; N] = (&file.body).into();
    let mut at = size_of::<u32>();
    for &len in chunks {
        if raw[at] != len {
            return Err(ParseError::AssertFail(format!(
                "{format}: the chunk at body byte {at} is {} bytes long, not {len}",
                raw[at],
            ))
            .into());
        }
        at += 1 + usize::from(len);
    }
    Ok(file)
}

/// A signed value stored in `BITS`-bit two's complement, reading in `UNIT` and bounded by
/// `MIN..=MAX`. A stored value outside the bound is a decode error.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TwosComplement<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8> {
    inner: i8,
}

/// An octave shift. A controller's ends store -6 and +6, which is further than the panel
/// reaches: it offers one octave either way for the organ and piano and two for the
/// synth, and more only inside a split.
pub type OctaveShift = TwosComplement<4, { Unit::Octaves.code() }, -6, 6>;

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8>
    TwosComplement<BITS, UNIT, MIN, MAX>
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

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8> Packed
    for TwosComplement<BITS, UNIT, MIN, MAX>
{
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    const CONTROL: ControlKind = ControlKind::Shift(Unit::expect_code(UNIT));
    const RESTING: Option<u64> = Some(0);
    type Error = ParseError;

    fn from_bits(bits: u64) -> Result<Self, ParseError> {
        let unused = u8::BITS - BITS;
        Self::new(((bits as u8) << unused) as i8 >> unused)
    }

    fn to_bits(&self) -> u64 {
        u64::from(self.inner as u8 & (u8::MAX >> (u8::BITS - BITS)))
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8> Debug
    for TwosComplement<BITS, UNIT, MIN, MAX>
{
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8> Display
    for TwosComplement<BITS, UNIT, MIN, MAX>
{
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:+}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8, const MIN: i8, const MAX: i8> PartialEq<i8>
    for TwosComplement<BITS, UNIT, MIN, MAX>
{
    fn eq(&self, other: &i8) -> bool {
        self.inner == *other
    }
}

/// A `T`, or a stored pattern that `T` refuses, which reads as `unknown (raw)` and is kept.
///
/// For a slot that holds more than its control reaches: only a `T` can be built, and no
/// stored value stops the body from decoding.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct OrUnknown<T> {
    stored: u8,
    value: PhantomData<T>,
}

impl<T: Packed + Default> Default for OrUnknown<T> {
    fn default() -> Self {
        T::default().into()
    }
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
    const CONTROL: ControlKind = T::CONTROL;
    const RESTING: Option<u64> = T::RESTING;
    type Error = Infallible;

    fn from_bits(bits: u64) -> Result<Self, Infallible> {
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
