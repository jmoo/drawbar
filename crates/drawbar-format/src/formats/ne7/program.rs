//! The Electro 7 program body (`.ne7p`, `.ne7l`): 336 bytes in twelve chunks.

use super::fx::Effects;
use super::global::Global;
use super::organ::{OrganDrawbars, OrganHeader, OrganOctaves};
use super::piano::PianoHeader;
use super::synth::{SynthData, SynthHeader};
use crate::cbin::Cbin;
use crate::error::Error;
use std::io::{Read, Seek};

pub use super::program_panel::PANEL;

pub const FORMAT: &str = "ne7p";
/// Schema versions whose field offsets have been validated, stored ×100: 1.07 is what
/// an instrument at OS 1.14 reports, 1.10 what the vendor's librarian exports.
pub const KNOWN_VERSIONS: &[u32] = &[107, 110];
pub const BODY_LEN: usize = 336;
/// Each chunk's payload length, in body order. A file with any other is refused.
pub(super) const CHUNKS: [u8; 12] = [32, 16, 40, 11, 11, 16, 16, 16, 40, 16, 66, 40];

/// The 336-byte program body.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates on
/// [`KNOWN_VERSIONS`], refuses a chunk whose length byte is not the layout's, and
/// range-checks every field; unclaimed bits survive a re-encode.
#[drawbar_bits_derive::bitbody(336)]
pub struct Program {
    /// The header's schema version again. ⚠️ Keep it equal to the header's: an
    /// instrument reports 107 and the librarian exports 110, in both places.
    /// Inferred from specimens; not confirmed on hardware.
    #[bits(0..=31)]
    pub version_echo: u32,

    #[at(4..37)]
    pub global: Global,
    #[at(37..54)]
    pub organ: OrganHeader,
    #[at(54..95)]
    pub organ_fx: Effects,
    #[at(95..107)]
    pub organ_octaves_1: OrganOctaves,
    #[at(107..119)]
    pub organ_octaves_2: OrganOctaves,
    #[at(119..136)]
    pub organ_drawbars_1: OrganDrawbars,
    #[at(136..153)]
    pub organ_drawbars_2: OrganDrawbars,
    #[at(153..170)]
    pub piano: PianoHeader,
    #[at(170..211)]
    pub piano_fx: Effects,
    #[at(211..228)]
    pub synth: SynthHeader,
    #[at(228..295)]
    pub synth_data: SynthData,
    #[at(295..336)]
    pub synth_fx: Effects,
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Program>, Error> {
    super::read_chunked(reader, FORMAT, KNOWN_VERSIONS, &CHUNKS)
}
