//! The Electro 7 settings body (`.ne7t`): 212 bytes, the schema version and two chunks.

use crate::cbin::Cbin;
use crate::error::Error;
use std::io::{Read, Seek};

pub const FORMAT: &str = "ne7t";
/// Schema versions whose field offsets have been validated, stored ×100.
pub const KNOWN_VERSIONS: &[u32] = &[301];
pub const BODY_LEN: usize = 212;

/// The 212-byte settings body.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates on
/// [`KNOWN_VERSIONS`], and range-checks every field; unclaimed bits survive a re-encode.
#[drawbar_bits_derive::bitbody(212)]
pub struct Settings {
    /// The header's schema version again.
    /// Inferred from specimens; not confirmed on hardware.
    #[bits(0..=31)]
    pub version_echo: u32,
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Settings>, Error> {
    crate::formats::read_known(reader, FORMAT, KNOWN_VERSIONS)
}
