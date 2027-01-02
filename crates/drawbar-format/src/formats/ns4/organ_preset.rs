//! The Stage 4 organ preset body (`.ns4o`): 139 bytes.
//!
//! One organ section as a program stores it, 45 bytes earlier. Both layers keep their
//! keyboard zone, although a preset has no use for it; layer A's varies across specimens
//! as a zone does. The two layers share one effects chain, so its fields carry no layer.

use super::fx::FxChain;
use super::organ_layers::OrganLayer;
use crate::cbin::Cbin;
use crate::components::{Level, MorphTarget};
use crate::error::Error;
use std::io::{Read, Seek};

pub const FORMAT: &str = "ns4o";
/// Stored ×100. ns4decode was tested on 2.01.
pub const KNOWN_VERSIONS: &[u32] = &[201, 202, 203, 204, 205];
pub const BODY_LEN: usize = 139;

/// The 139-byte preset body: one organ section as a program stores it.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates
/// on [`KNOWN_VERSIONS`], and range-checks every field; unclaimed bits survive a
/// re-encode. Placements are derived from ns4decode's published tables. Inferred from
/// specimens; not confirmed on hardware.
///
/// A field reads as the same field of a [`Program`](super::Program) does: a list whose
/// positions are known reads as their names, and one nobody has read stays a number.
#[drawbar_bits_derive::bitbody(139)]
pub struct OrganPreset {
    #[bits(41..=41)]
    pub organ_b_layer_enabled: bool,
    #[bits(42..=42)]
    pub organ_a_layer_enabled: bool,
    #[bits(44..=44)]
    pub organ_b_layer_enabled_scene_2: bool,
    #[bits(45..=45)]
    pub organ_a_layer_enabled_scene_2: bool,
    #[bits(46..=52)]
    pub organ_a_volume: Level,
    #[bits(53..=60)]
    pub organ_a_volume_wheel: MorphTarget,
    #[bits(61..=68)]
    pub organ_a_volume_aftertouch: MorphTarget,
    #[bits(69..=76)]
    pub organ_a_volume_ctrl_pedal: MorphTarget,
    #[bits(77..=83)]
    pub organ_b_volume: Level,
    #[bits(84..=91)]
    pub organ_b_volume_wheel: MorphTarget,
    #[bits(92..=99)]
    pub organ_b_volume_aftertouch: MorphTarget,
    #[bits(100..=107)]
    pub organ_b_volume_ctrl_pedal: MorphTarget,

    #[at(23..52)]
    pub organ_a: OrganLayer,
    #[at(54..83)]
    pub organ_b: OrganLayer,
    #[at(85..137)]
    pub organ_fx: FxChain,
}

/// The decode of zeroed bytes.
impl Default for OrganPreset {
    fn default() -> Self {
        OrganPreset::try_from([0; BODY_LEN]).expect("every organ preset field decodes zero")
    }
}

/// A new organ preset: the default body, addressed to bank 0 slot 0.
pub fn new() -> Cbin<OrganPreset> {
    crate::formats::blank(FORMAT, KNOWN_VERSIONS)
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<OrganPreset>, Error> {
    crate::formats::read_known(reader, FORMAT, KNOWN_VERSIONS)
}
