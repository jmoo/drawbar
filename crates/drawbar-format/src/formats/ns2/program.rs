//! The Stage 2 program body (`.ns2p`, `.ns2l`): 521 bytes, every documented
//! parameter placed.
//!
//! The program-wide globals are decoded by hand. Everything else (the organ's B3, Vox
//! and Farfisa drawbar banks, the piano, synth, extern and the effects chain) comes
//! from the byte maps in
//! [Chris55/nord-documentation](https://github.com/Chris55/nord-documentation), the
//! public documentation this module's provenance comments refer to.
//!
//! ⚠️ Stage 2 files are type-0 containers, and the Stage 3's are type-1. The byte maps
//! number both in the type-1 layout. Type 0 differs only by omitting `0x18..0x2b`, so
//! the body is the same either way and a documented offset is `doc - 0x2c` in both.
//!
//! The body is 23 bytes of globals followed by two [`Slot`]s, the program's two
//! complete setups, so the slot is declared once and placed twice. Registry paths
//! follow, as in `slot_a.organ_volume`.
//!
//! Values are raw except where the documentation enumerates them.

use super::slot::Slot;
use crate::cbin::Cbin;
use crate::components::{
    Level, MasterTempo, MorphOf, ReverbType, RotorSpeed, Selector, SplitNote, StageTranspose,
};
use crate::error::Error;
use std::io::{Read, Seek};

pub const FORMAT: &str = "ns2p";
/// Schema versions whose field offsets have been validated. The factory banks hold 6
/// and 7; the ns3-program-viewer accepts 2 through 7 with the same offsets.
pub const KNOWN_VERSIONS: &[u32] = &[2, 3, 4, 5, 6, 7];
pub const BODY_LEN: usize = 521;

/// The 521-byte program body: the program-wide globals, then Slot A and Slot B. Bits
/// are MSB-first from body byte 0 (`0x2c` in a type-1 file), so byte 0x02 bit 5 is
/// bit 18.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates
/// on [`KNOWN_VERSIONS`], and range-checks every field; unclaimed bits survive a
/// re-encode. Placements come from the community byte maps, and values are raw except
/// where those maps enumerate them. Inferred from specimens; not confirmed on
/// hardware.
///
/// The header's [`slot`](crate::cbin::Header::slot) holds bank 0..=3 and location
/// 0..=99 on current exports. A read does not validate it.
#[drawbar_bits_derive::bitbody(521)]
pub struct Program {
    #[bits(16..=17)]
    pub slot_selection: Selector<2>,
    #[bits(18..=18)]
    pub dual_keyboard: bool,
    #[bits(20..=23)]
    pub split_low_note: SplitNote,
    #[bits(24..=27)]
    pub split_high_note: SplitNote,
    #[bits(28..=28)]
    pub split_three_zones: bool,
    #[bits(29..=29)]
    pub split_two_zones: bool,
    #[bits(33..=33)]
    pub organ_pitch_stick: bool,
    #[bits(34..=34)]
    pub transpose_enabled: bool,
    #[bits(35..=38)]
    pub transpose: StageTranspose,
    #[bits(43..=50)]
    pub master_clock: MasterTempo,
    #[bits(64..=65)]
    pub organ_model: Selector<2>,
    #[bits(72..=74)]
    pub organ_b3_vibrato_mode: Selector<3>,
    #[bits(75..=75)]
    pub organ_b3_harmonic_third: bool,
    #[bits(76..=76)]
    pub organ_b3_decay_fast: bool,
    #[bits(77..=77)]
    pub organ_b3_volume_soft: bool,
    #[bits(89..=90)]
    pub organ_vox_vibrato_mode: Selector<2>,
    #[bits(91..=91)]
    pub organ_vox_vibrato_on: bool,
    #[bits(105..=106)]
    pub organ_farfisa_vibrato_mode: Selector<2>,
    #[bits(107..=107)]
    pub organ_farfisa_vibrato_on: bool,
    #[bits(120..=122)]
    pub piano_slot_detune: Selector<3>,
    #[bits(136..=136)]
    pub reverb_on: bool,
    #[bits(137..=139)]
    pub reverb_type: ReverbType,
    #[bits(140..=146)]
    pub reverb_amount: Level,
    #[bits(147..=147)]
    pub compressor_on: bool,
    #[bits(148..=154)]
    pub compressor_amount: Level,
    #[bits(155..=155)]
    pub rotary_speaker_on: bool,
    #[bits(156..=157)]
    pub rotary_speaker_source: Selector<2>,
    #[bits(158..=164)]
    pub rotary_speaker_drive: Level,
    #[bits(165..=165)]
    pub rotary_speaker_stop_mode: bool,
    #[bits(166..=166)]
    pub rotary_speaker_speed: RotorSpeed,
    #[bits(167..=167)]
    pub rotary_speaker_speed_wheel: MorphOf<1>,
    #[bits(168..=168)]
    pub rotary_speaker_speed_aftertouch: MorphOf<1>,
    #[bits(169..=169)]
    pub rotary_speaker_speed_ctrl_pedal: MorphOf<1>,

    /// Slot A, the first of the program's two complete setups.
    #[at(23..272)]
    pub slot_a: Slot,

    /// Slot B, with the same layout as Slot A and independent values.
    /// `slot_selection` says which sounds.
    #[at(272..521)]
    pub slot_b: Slot,
}

impl Program {
    /// Whether any split is active.
    pub fn split_enabled(&self) -> bool {
        self.split_two_zones || self.split_three_zones
    }
}

/// The decode of zeroed bytes, except the transpose and the octave shifts, which start
/// at 0 semitones and 0 octaves.
impl Default for Program {
    fn default() -> Self {
        let mut program =
            Program::try_from([0; BODY_LEN]).expect("every program field decodes zero");
        program.transpose = StageTranspose::default();
        program.slot_a = Slot::default();
        program.slot_b = Slot::default();
        program
    }
}

/// A new program: the default body, addressed to bank 0 slot 0.
pub fn new() -> Cbin<Program> {
    crate::formats::blank(FORMAT, KNOWN_VERSIONS)
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Program>, Error> {
    crate::formats::read_known(reader, FORMAT, KNOWN_VERSIONS)
}

/// The Stage 2's octave shift: a nibble biased by 7.
///
/// In the factory banks the slot holds 5..=10, with a clear mode at 7, where an
/// untransposed program must sit. The Stage 3 centers on 6 and the Stage 4 stores two's
/// complement, so each model names its own. Inferred from specimens; not confirmed on
/// hardware.
///
/// Total over the nibble: the widest value is `8 + 7 = 15`, so no stored pattern is
/// refused.
pub type OctaveShift = crate::components::OctaveShift<7, -7, 8>;
