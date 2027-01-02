//! The Stage 4 program body (`.ns4p`, `.ns4l`): 824 bytes, every parameter placed.
//!
//! All three sections and the globals that route them. The [module docs](super) cover
//! placements, naming and provenance.

use super::fx::FxChain;
use super::organ_layers::OrganLayer;
use super::piano_layers::PianoLayer;
use super::synth_performance::SynthPerformance;
use super::synth_voice::SynthVoice;
use crate::bits::Packed;
use crate::cbin::Cbin;
use crate::components::{
    AuxKbCurveStage4, FxFocusStage4, Level, MorphTarget, OscTypeStage4, OutputBusFollowStage4,
    OutputBusRotaryStage4, OutputBusStage4, PanStage4, RotorSpeed, Selector, SplitNote4,
};
use crate::error::Error;
use crate::fields::{legal_of, parse_field, Field, FieldError, FieldValue, Registry};
use crate::types::RangedU8;
use std::io::{Read, Seek};

pub use super::program_panel::PANEL;

pub const FORMAT: &str = "ns4p";
/// Schema versions whose field offsets have been validated, stored ×100. Specimens
/// hold 3.13; ns4decode reports the same offsets back to 3.04.
///
/// ⚠️ It also reports that the organ's vibrato and chorus type, the synth's oscillator
/// type and the vibrato delay read differently in older versions. The oscillator type is
/// the only one of them with names, and those are 3.13's: the field registry of an older
/// file gives and takes its stored number. ⚠️ The typed field, and so `Debug`, names it in
/// every version.
pub const KNOWN_VERSIONS: &[u32] = &[304, 305, 306, 307, 308, 309, 310, 311, 312, 313];
pub const BODY_LEN: usize = 824;
/// The version whose oscillator types the names are for.
const OSC_TYPE_VERSION: u32 = 313;

/// The 824-byte program body: all three sections and the globals that route them.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates
/// on [`KNOWN_VERSIONS`], and range-checks every field; unclaimed bits survive a
/// re-encode. The module documentation says which placements were measured on an
/// instrument and which were not.
///
/// The header's [`slot`](crate::cbin::Header::slot) holds bank 0..=5 for the six
/// program banks and location 0..=63 on current exports. A read does not validate it.
#[drawbar_bits_derive::bitbody(824)]
pub struct Program {
    #[bits(40..=40)]
    pub split_enabled: bool,
    #[bits(41..=41)]
    pub kb_zones_1_2_split_point_enabled: bool,
    #[bits(42..=42)]
    pub kb_zones_2_3_split_point_enabled: bool,
    #[bits(43..=43)]
    pub kb_zones_3_4_split_point_enabled: bool,
    #[bits(44..=47)]
    pub kb_zones_1_2_split_point: SplitNote4,
    #[bits(48..=51)]
    pub kb_zones_2_3_split_point: SplitNote4,
    #[bits(52..=55)]
    pub kb_zones_3_4_split_point: SplitNote4,
    #[bits(56..=57)]
    pub kb_zones_1_2_split_point_xfade: Selector<2>,
    #[bits(58..=59)]
    pub kb_zones_2_3_split_point_xfade: Selector<2>,
    #[bits(60..=61)]
    pub kb_zones_3_4_split_point_xfade: Selector<2>,
    #[bits(62..=62)]
    pub program_transpose_enabled: bool,
    #[bits(63..=66)]
    pub program_transpose_amount: RangedU8<15>,
    #[bits(77..=78)]
    pub fx_focus: FxFocusStage4,
    #[bits(79..=79)]
    pub fx_comp_global_enabled: bool,
    #[bits(80..=80)]
    pub fx_delay_global_enabled: bool,
    #[bits(81..=81)]
    pub fx_reverb_global_enabled: bool,
    #[bits(316..=316)]
    pub organ_section_enabled: bool,
    #[bits(317..=317)]
    pub piano_section_enabled: bool,
    #[bits(318..=318)]
    pub synth_section_enabled: bool,
    #[bits(319..=319)]
    pub organ_section_enabled_scene_2: bool,
    #[bits(320..=320)]
    pub piano_section_enabled_scene_2: bool,
    #[bits(321..=321)]
    pub synth_section_enabled_scene_2: bool,
    #[bits(322..=322)]
    pub active_layer_scene: bool,
    #[bits(323..=324)]
    pub aux_kb_curve: AuxKbCurveStage4,
    #[bits(325..=325)]
    pub aux_kb_enabled: bool,
    #[bits(326..=327)]
    pub organ_output: OutputBusStage4,
    #[bits(328..=330)]
    pub rotary_speaker_output: OutputBusRotaryStage4,
    #[bits(331..=332)]
    pub piano_a_output: OutputBusStage4,
    #[bits(333..=335)]
    pub piano_b_output: OutputBusFollowStage4,
    #[bits(336..=337)]
    pub synth_a_output: OutputBusStage4,
    #[bits(338..=340)]
    pub synth_b_output: OutputBusFollowStage4,
    #[bits(341..=343)]
    pub synth_c_output: OutputBusFollowStage4,
    /// Which organ layer the panel is editing, in scene I.
    ///
    /// ⚠️ 0 is taken to be layer A; the two values were moved, not read off the panel.
    /// The same holds for the piano's and the synth's focus fields.
    #[bits(400..=400)]
    pub organ_layer_focus: Selector<1>,
    #[bits(347..=347)]
    pub fx_enabled: bool,
    #[bits(401..=401)]
    pub organ_b_layer_enabled: bool,
    #[bits(402..=402)]
    pub organ_a_layer_enabled: bool,
    #[bits(403..=403)]
    pub organ_layer_focus_scene_2: Selector<1>,
    #[bits(404..=404)]
    pub organ_b_layer_enabled_scene_2: bool,
    #[bits(405..=405)]
    pub organ_a_layer_enabled_scene_2: bool,
    #[bits(406..=412)]
    pub organ_a_volume: Level,
    #[bits(413..=420)]
    pub organ_a_volume_wheel: MorphTarget,
    #[bits(421..=428)]
    pub organ_a_volume_aftertouch: MorphTarget,
    #[bits(429..=436)]
    pub organ_a_volume_ctrl_pedal: MorphTarget,
    #[bits(437..=443)]
    pub organ_b_volume: Level,
    #[bits(444..=451)]
    pub organ_b_volume_wheel: MorphTarget,
    #[bits(452..=459)]
    pub organ_b_volume_aftertouch: MorphTarget,
    #[bits(460..=467)]
    pub organ_b_volume_ctrl_pedal: MorphTarget,
    #[bits(468..=468)]
    pub organ_pitch_stick_enabled: bool,
    #[bits(472..=472)]
    pub organ_rotary_speaker_enabled: bool,
    #[bits(484..=490)]
    pub rotary_speaker_drive: Level,
    /// Whether organ layer B plays from the auxiliary keyboard. `aux_kb_organ_a` is layer
    /// A's.
    #[bits(505..=505)]
    pub aux_kb_organ_b: bool,
    #[bits(506..=506)]
    pub aux_kb_organ_a: bool,
    #[bits(508..=510)]
    pub rotary_speaker_stop_position: Selector<3>,
    #[bits(514..=514)]
    pub rotary_speaker_stop_enabled: bool,
    #[bits(515..=515)]
    pub rotary_speaker_slow_fast: RotorSpeed,
    /// Set over MIDI, V1, C1, V2, C2, V3 and C3 store 0, 16, 32, 48, 64 and 80.
    /// Confirmed on hardware.
    ///
    /// ⚠️ Not a six-way index: specimens also hold values between those, up to 91.
    #[bits(522..=528)]
    pub organ_vib_chorus_type: Level,
    #[bits(1480..=1480)]
    pub piano_layer_focus: Selector<1>,
    #[bits(1481..=1481)]
    pub piano_b_layer_enabled: bool,
    #[bits(1482..=1482)]
    pub piano_a_layer_enabled: bool,
    #[bits(1483..=1483)]
    pub piano_layer_focus_scene_2: Selector<1>,
    #[bits(1484..=1484)]
    pub piano_b_layer_enabled_scene_2: bool,
    #[bits(1485..=1485)]
    pub piano_a_layer_enabled_scene_2: bool,
    #[bits(1486..=1492)]
    pub piano_a_volume: Level,
    #[bits(1493..=1500)]
    pub piano_a_volume_wheel: MorphTarget,
    #[bits(1501..=1508)]
    pub piano_a_volume_aftertouch: MorphTarget,
    #[bits(1509..=1516)]
    pub piano_a_volume_ctrl_pedal: MorphTarget,
    #[bits(1517..=1523)]
    pub piano_b_volume: Level,
    #[bits(1524..=1531)]
    pub piano_b_volume_wheel: MorphTarget,
    #[bits(1532..=1539)]
    pub piano_b_volume_aftertouch: MorphTarget,
    #[bits(1540..=1547)]
    pub piano_b_volume_ctrl_pedal: MorphTarget,
    /// Whether piano layer B plays from the auxiliary keyboard.
    #[bits(1551..=1551)]
    pub aux_kb_piano_b: bool,
    #[bits(2656..=2657)]
    pub synth_layer_focus: Selector<2>,
    #[bits(2658..=2658)]
    pub synth_c_layer_enabled: bool,
    #[bits(2659..=2659)]
    pub synth_b_layer_enabled: bool,
    #[bits(2660..=2660)]
    pub synth_a_layer_enabled: bool,
    #[bits(2661..=2662)]
    pub synth_layer_focus_scene_2: Selector<2>,
    #[bits(2663..=2663)]
    pub synth_c_layer_enabled_scene_2: bool,
    #[bits(2664..=2664)]
    pub synth_b_layer_enabled_scene_2: bool,
    #[bits(2665..=2665)]
    pub synth_a_layer_enabled_scene_2: bool,
    #[bits(2666..=2672)]
    pub synth_a_volume: Level,
    #[bits(2673..=2680)]
    pub synth_a_volume_wheel: MorphTarget,
    #[bits(2681..=2688)]
    pub synth_a_volume_aftertouch: MorphTarget,
    #[bits(2689..=2696)]
    pub synth_a_volume_ctrl_pedal: MorphTarget,
    #[bits(2697..=2703)]
    pub synth_b_volume: Level,
    #[bits(2704..=2711)]
    pub synth_b_volume_wheel: MorphTarget,
    #[bits(2712..=2719)]
    pub synth_b_volume_aftertouch: MorphTarget,
    #[bits(2720..=2727)]
    pub synth_b_volume_ctrl_pedal: MorphTarget,
    #[bits(2728..=2734)]
    pub synth_c_volume: Level,
    #[bits(2735..=2742)]
    pub synth_c_volume_wheel: MorphTarget,
    #[bits(2743..=2750)]
    pub synth_c_volume_aftertouch: MorphTarget,
    #[bits(2751..=2758)]
    pub synth_c_volume_ctrl_pedal: MorphTarget,
    #[bits(2759..=2764)]
    pub synth_a_pan: PanStage4,
    #[bits(2790..=2795)]
    pub synth_b_pan: PanStage4,
    #[bits(2821..=2826)]
    pub synth_c_pan: PanStage4,
    /// Whether the three synth layers share one filter. Switching it on copies one
    /// layer's filter settings onto the others.
    #[bits(2852..=2852)]
    pub synth_filter_group_enabled: bool,
    #[bits(2853..=2853)]
    pub synth_arp_group_enabled: bool,
    #[bits(2855..=2855)]
    pub synth_kb_hold_enabled: bool,
    /// Whether synth layer B plays from the auxiliary keyboard.
    ///
    /// ⚠️ Layers A and C have a bit each either side of this one. Which is which is not
    /// known, so neither is declared.
    #[bits(2857..=2857)]
    pub aux_kb_synth_b: bool,

    #[at(68..97)]
    pub organ_a: OrganLayer,
    #[at(99..128)]
    pub organ_b: OrganLayer,
    #[at(130..182)]
    pub organ_fx: FxChain,
    #[at(198..207)]
    pub piano_a: PianoLayer,
    #[at(210..219)]
    pub piano_b: PianoLayer,
    #[at(222..274)]
    pub piano_a_fx: FxChain,
    #[at(277..329)]
    pub piano_b_fx: FxChain,
    #[at(363..410)]
    pub synth_a_performance: SynthPerformance,
    #[at(414..461)]
    pub synth_b_performance: SynthPerformance,
    #[at(465..512)]
    pub synth_c_performance: SynthPerformance,
    #[at(516..560)]
    pub synth_a_voice: SynthVoice,
    #[at(564..608)]
    pub synth_b_voice: SynthVoice,
    #[at(612..656)]
    pub synth_c_voice: SynthVoice,
    #[at(660..712)]
    pub synth_a_fx: FxChain,
    #[at(715..767)]
    pub synth_b_fx: FxChain,
    #[at(770..822)]
    pub synth_c_fx: FxChain,
}

impl Program {
    /// The header's version word, as the body repeats it in its first four bytes. Equal to
    /// the header's own in every specimen; a read does not check that.
    ///
    /// ⚠️ No field claims these bytes, so an edit cannot make the two disagree.
    pub fn version_echo(&self) -> u32 {
        let [a, b, c, d, ..] = self.raw;
        u32::from_be_bytes([a, b, c, d])
    }
}

/// How a file older than [`OSC_TYPE_VERSION`] spells its oscillator types.
type StoredOscType = Selector<2>;

/// Whether `path` holds an oscillator type that a file of `version` has no name for.
fn unnamed_osc_type(version: u32, path: &str) -> bool {
    version < OSC_TYPE_VERSION && path.ends_with("_voice.analog_type_knob_1")
}

/// The body's registry, with an oscillator type as its stored number in a file older than
/// 3.13.
impl Registry for Cbin<Program> {
    fn fields(&self) -> Vec<Field> {
        let values = self.field_values();
        let mut fields = self.body.fields();
        for (field, stored) in fields.iter_mut().zip(values) {
            if unnamed_osc_type(self.header.version, &field.path) {
                field.spec.legal = legal_of::<StoredOscType, { StoredOscType::MAX_BITS }>;
                field.value = stored.value.clone();
                field.display = stored.value;
            }
        }
        fields
    }

    fn field_values(&self) -> Vec<FieldValue> {
        let mut values = self.body.field_values();
        for value in &mut values {
            if unnamed_osc_type(self.header.version, &value.name) {
                value.value = value.bits.to_string();
            }
        }
        values
    }

    fn set_field(&mut self, path: &str, value: &str) -> Result<(), FieldError> {
        if !unnamed_osc_type(self.header.version, path) {
            return self.body.set_field(path, value);
        }
        let width = StoredOscType::MAX_BITS;
        let stored: StoredOscType = parse_field("analog_type_knob_1", width, value)?;
        match OscTypeStage4::from_bits(stored.to_bits()) {
            Ok(named) => self.body.set_field(path, &named.to_string()),
            Err(never) => match never {},
        }
    }
}

/// The decode of zeroed bytes.
impl Default for Program {
    fn default() -> Self {
        Program::try_from([0; BODY_LEN]).expect("every program field decodes zero")
    }
}

/// A new program: the default body, addressed to bank 0 slot 0.
///
/// ⚠️ Its [`Program::version_echo`] is 0, not the header's version.
pub fn new() -> Cbin<Program> {
    crate::formats::blank(FORMAT, KNOWN_VERSIONS)
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Program>, Error> {
    crate::formats::read_known(reader, FORMAT, KNOWN_VERSIONS)
}
