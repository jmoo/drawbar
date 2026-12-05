//! Nord Electro 7 (`.ne7p`, `.ne7l`, `.ne7t`).
//!
//! A program body is its schema version, then twelve chunks, each a length byte and
//! that many bytes of payload: one program-wide chunk, then for the organ, piano and
//! synth a header chunk, an effects chunk and the section's own data. The three effects
//! chunks share one layout, confirmed in the organ's placement and inferred in the
//! other two. The live slot is a program body under its own tag.
//!
//! Placements come from differential captures of one Electro 7 at OS 1.14: a MIDI
//! controller value sent, then the live slot read back. Those fields say
//! `Confirmed on hardware`. A capture shows which bits a control owns and the raw value
//! it stores, not what the panel displays, so values are raw and a selector's positions
//! are numbers. Fields no capture reached are placed from files exported by the vendor's
//! librarian and say so. Bits no field claims survive a re-encode unchanged.

use crate::bits::Packed;
use crate::error::ParseError;
use crate::fields::{ControlKind, Unit};
use std::convert::Infallible;
use std::fmt::{self, Debug, Display, Formatter};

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
        crate::formats::read_known(reader, FORMAT, program::KNOWN_VERSIONS)
    }
}

/// A signed value stored in `BITS`-bit two's complement, reading in `UNIT`.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TwosComplement<const BITS: u32, const UNIT: u8> {
    inner: i8,
}

impl<const BITS: u32, const UNIT: u8> TwosComplement<BITS, UNIT> {
    const VALID: () = assert!(BITS > 0 && BITS <= 8, "the value must fit in an i8");
    pub const MIN: i8 = {
        let () = Self::VALID;
        (-1i16 << (BITS - 1)) as i8
    };
    pub const MAX: i8 = -(Self::MIN + 1);

    pub fn new(value: i8) -> Result<Self, ParseError> {
        if value < Self::MIN || value > Self::MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: format!("{}..={}", Self::MIN, Self::MAX),
            });
        }
        Ok(TwosComplement { inner: value })
    }

    pub fn inner(&self) -> i8 {
        self.inner
    }
}

impl<const BITS: u32, const UNIT: u8> Packed for TwosComplement<BITS, UNIT> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    const CONTROL: ControlKind = ControlKind::Shift(Unit::expect_code(UNIT));
    type Error = Infallible;

    fn from_bits(bits: u64) -> Result<Self, Infallible> {
        let unused = u8::BITS - BITS;
        Ok(TwosComplement {
            inner: ((bits as u8) << unused) as i8 >> unused,
        })
    }

    fn to_bits(&self) -> u64 {
        u64::from(self.inner as u8 & (u8::MAX >> (u8::BITS - BITS)))
    }
}

impl<const BITS: u32, const UNIT: u8> Debug for TwosComplement<BITS, UNIT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8> Display for TwosComplement<BITS, UNIT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:+}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8> PartialEq<i8> for TwosComplement<BITS, UNIT> {
    fn eq(&self, other: &i8) -> bool {
        self.inner == *other
    }
}
