//! Nord Electro 7 (`.ne7p`, `.ne7l`, `.ne7t`).
//!
//! A program body is its schema version, then twelve chunks, each a length byte and
//! that many bytes of payload: one program-wide chunk, then for the organ, piano and
//! synth a header chunk, an effects chunk and the section's own data. The three effects
//! chunks share one layout. The live slot is a program body under its own tag.
//!
//! Placements come from differential captures of one Electro 7 at OS 1.14: a MIDI
//! controller value sent, then the live slot read back. Those fields say
//! `Confirmed on hardware`. A capture shows which bits a control owns and the raw value
//! it stores, not what the panel displays, so values are raw and a selector's positions
//! are numbers. Fields no capture reached are placed from files exported by the vendor's
//! librarian and say so. Bits no field claims survive a re-encode unchanged.

pub mod fx;
pub mod global;
pub mod organ;
pub mod piano;
pub mod program;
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
