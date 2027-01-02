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

use crate::cbin::{Body, Cbin};
use crate::error::{Error, ParseError};
use crate::fields::Unit;
use crate::types::{OrUnknown, TwosComplement};
use std::io::{Read, Seek};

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

/// An octave shift. A controller's ends store -6 and +6, which is further than the panel
/// reaches: it offers one octave either way for the organ and piano and two for the
/// synth, and more only inside a split.
pub type OctaveShift = OrUnknown<TwosComplement<4, { Unit::Octaves.code() }, -6, 6>>;
