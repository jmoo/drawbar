//! The Stage 4 synth preset body (`.ns4y`): 497 bytes.
//!
//! One synth section as a program stores it, 327 bytes earlier. Every layer keeps its
//! keyboard zone and extern CC values, although a preset has no use for them. Layers are
//! 408 bits apart. Layer A's zone varies across specimens as B's and C's do; its extern
//! CC block is placed by the stride alone, since no specimen sets any layer's.

use super::fx::FxChain;
use super::synth_performance::SynthPerformance;
use super::synth_voice::SynthVoice;
use crate::cbin::Cbin;
use crate::components::{Level, MorphTarget, PanStage4};
use crate::error::Error;
use std::io::{Read, Seek};

pub const FORMAT: &str = "ns4y";
/// Stored ×100. ns4decode was tested from 2.03.
///
/// ⚠️ An oscillator type is named in every version. Specimens hold 2.08; whether an older
/// preset reads it differently, as an older program does, is not known.
pub const KNOWN_VERSIONS: &[u32] = &[203, 204, 205, 206, 207, 208];
pub const BODY_LEN: usize = 497;

/// The 497-byte preset body: one synth section as a program stores it.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates
/// on [`KNOWN_VERSIONS`], and range-checks every field; unclaimed bits survive a
/// re-encode. Placements are derived from ns4decode's published tables. Inferred from
/// specimens; not confirmed on hardware.
///
/// A field reads as the same field of a [`Program`](super::Program) does: a list whose
/// positions are known reads as their names, and one nobody has read stays a number.
#[drawbar_bits_derive::bitbody(497)]
pub struct SynthPreset {
    #[bits(42..=42)]
    pub synth_c_layer_enabled: bool,
    #[bits(43..=43)]
    pub synth_b_layer_enabled: bool,
    #[bits(44..=44)]
    pub synth_a_layer_enabled: bool,
    #[bits(47..=47)]
    pub synth_c_layer_enabled_scene_2: bool,
    #[bits(48..=48)]
    pub synth_b_layer_enabled_scene_2: bool,
    #[bits(49..=49)]
    pub synth_a_layer_enabled_scene_2: bool,
    #[bits(50..=56)]
    pub synth_a_volume: Level,
    #[bits(57..=64)]
    pub synth_a_volume_wheel: MorphTarget,
    #[bits(65..=72)]
    pub synth_a_volume_aftertouch: MorphTarget,
    #[bits(73..=80)]
    pub synth_a_volume_ctrl_pedal: MorphTarget,
    #[bits(81..=87)]
    pub synth_b_volume: Level,
    #[bits(88..=95)]
    pub synth_b_volume_wheel: MorphTarget,
    #[bits(96..=103)]
    pub synth_b_volume_aftertouch: MorphTarget,
    #[bits(104..=111)]
    pub synth_b_volume_ctrl_pedal: MorphTarget,
    #[bits(112..=118)]
    pub synth_c_volume: Level,
    #[bits(119..=126)]
    pub synth_c_volume_wheel: MorphTarget,
    #[bits(127..=134)]
    pub synth_c_volume_aftertouch: MorphTarget,
    #[bits(135..=142)]
    pub synth_c_volume_ctrl_pedal: MorphTarget,
    #[bits(143..=148)]
    pub synth_a_pan: PanStage4,
    #[bits(174..=179)]
    pub synth_b_pan: PanStage4,
    #[bits(205..=210)]
    pub synth_c_pan: PanStage4,

    #[at(36..83)]
    pub synth_a_performance: SynthPerformance,
    #[at(87..134)]
    pub synth_b_performance: SynthPerformance,
    #[at(138..185)]
    pub synth_c_performance: SynthPerformance,
    #[at(189..233)]
    pub synth_a_voice: SynthVoice,
    #[at(237..281)]
    pub synth_b_voice: SynthVoice,
    #[at(285..329)]
    pub synth_c_voice: SynthVoice,
    #[at(333..385)]
    pub synth_a_fx: FxChain,
    #[at(388..440)]
    pub synth_b_fx: FxChain,
    #[at(443..495)]
    pub synth_c_fx: FxChain,
}

/// The decode of zeroed bytes.
impl Default for SynthPreset {
    fn default() -> Self {
        SynthPreset::try_from([0; BODY_LEN]).expect("every synth preset field decodes zero")
    }
}

/// A new synth preset: the default body, addressed to bank 0 slot 0.
pub fn new() -> Cbin<SynthPreset> {
    crate::formats::blank(FORMAT, KNOWN_VERSIONS)
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<SynthPreset>, Error> {
    crate::formats::read_known(reader, FORMAT, KNOWN_VERSIONS)
}
