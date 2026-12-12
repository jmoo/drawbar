//! One synth layer's performance half: keyboard zone, octave, voicing, glide, the
//! arpeggiator and the extern controls.
//!
//! ⚠️ A layer's enable and volume are not in this block. The file packs them with the
//! other layers' (a bit apart and 31 bits apart), so they stay on the owning body. This
//! block is the part that repeats at a whole-byte stride.

use crate::components::{
    ArpDirectionStage4, ArpModeStage4, ArpPattern, ExternVelocityStage4, KbZoneStage4, Level,
    MorphTarget, NoneTo3, OctaveShiftNibble, SampleRef, Selector, Time, VibratoModeStage4,
    VoiceModeStage4, VoicePriorityStage4,
};
use crate::types::{RangedU16, RangedU8};
#[drawbar_bits_derive::bitbody(47)]
pub struct SynthPerformance {
    #[bits(0..=0)]
    pub samples_analog: bool,
    #[bits(6..=17)]
    pub sample_slot: RangedU16<4095>,
    #[bits(18..=49)]
    pub sample_id: SampleRef,
    #[bits(50..=53)]
    pub kb_zones: KbZoneStage4,
    #[bits(54..=57)]
    pub octave_shift: OctaveShiftNibble,
    #[bits(58..=58)]
    pub pitch_stick_enabled: bool,
    #[bits(59..=62)]
    pub pitch_stick_range: Selector<4>,
    #[bits(63..=63)]
    pub sustain_pedal_enabled: bool,
    #[bits(64..=66)]
    pub vibrato_mode: VibratoModeStage4,
    #[bits(69..=70)]
    pub voice_mode: VoiceModeStage4,
    #[bits(71..=72)]
    pub voice_priority: VoicePriorityStage4,
    #[bits(73..=79)]
    pub glide: Time,
    #[bits(80..=80)]
    pub extern_enabled: bool,
    #[bits(81..=82)]
    pub extern_kb_velocity: ExternVelocityStage4,
    /// Whether the wheel is sent to the external instrument. The three after it are the
    /// same switch for aftertouch, the control pedal and the swell pedal.
    #[bits(83..=83)]
    pub extern_wheel_enabled: bool,
    #[bits(84..=84)]
    pub extern_aftertouch_enabled: bool,
    #[bits(85..=85)]
    pub extern_ctrl_pedal_enabled: bool,
    #[bits(86..=86)]
    pub extern_swell_enabled: bool,
    /// The controller number `extern_cc_val1` is sent on, plus one: 8 is CC 7.
    ///
    /// ⚠️ What the panel shows for 0 has not been read.
    #[bits(87..=93)]
    pub extern_cc_number1: RangedU8<127>,
    /// Whether the bank, program and controller values are sent when the program loads.
    #[bits(94..=94)]
    pub extern_send_on_load: bool,
    /// The bank select LSB, plus one: 6 sends 5. A new program holds 0.
    #[bits(95..=102)]
    pub extern_bank_lsb: u8,
    /// The bank select MSB, plus one, as `extern_bank_lsb`.
    #[bits(103..=110)]
    pub extern_bank_msb: u8,
    #[bits(111..=117)]
    pub extern_program: Level,
    /// Whether volume is sent to the external instrument.
    #[bits(118..=118)]
    pub extern_volume_enabled: bool,
    /// The controller number `extern_cc_val2` is sent on, plus one.
    #[bits(119..=125)]
    pub extern_cc_number2: RangedU8<127>,
    #[bits(126..=126)]
    pub kb_hold: bool,
    #[bits(127..=127)]
    pub arpeggiator_run_enabled: bool,
    #[bits(128..=129)]
    pub arpeggiator_mode: ArpModeStage4,
    #[bits(130..=130)]
    pub arp_pattern_enabled: bool,
    #[bits(131..=131)]
    pub kb_sync_enabled: bool,
    #[bits(132..=138)]
    pub arp_range_env: Level,
    #[bits(139..=146)]
    pub arp_range_env_wheel: MorphTarget,
    #[bits(147..=154)]
    pub arp_range_env_aftertouch: MorphTarget,
    #[bits(155..=162)]
    pub arp_range_env_ctrl_pedal: MorphTarget,
    #[bits(163..=164)]
    pub arp_direction: ArpDirectionStage4,
    #[bits(165..=165)]
    pub arp_zigzag_enabled: bool,
    #[bits(166..=166)]
    pub arp_master_clock_enabled: bool,
    #[bits(167..=173)]
    pub arp_rate_time: Time,
    #[bits(174..=181)]
    pub arp_rate_time_wheel: MorphTarget,
    #[bits(182..=189)]
    pub arp_rate_time_aftertouch: MorphTarget,
    #[bits(190..=197)]
    pub arp_rate_time_ctrl_pedal: MorphTarget,
    #[bits(198..=201)]
    pub arp_pattern_length: RangedU8<15>,
    #[bits(202..=233)]
    pub arpeggiator_accent: ArpPattern,
    #[bits(234..=265)]
    pub arpeggiator_gate: ArpPattern,
    #[bits(266..=297)]
    pub arpeggiator_pan: ArpPattern,
    #[bits(298..=299)]
    pub unison_level: NoneTo3,
    #[bits(300..=306)]
    pub extern_cc_val1: Level,
    #[bits(307..=314)]
    pub extern_cc_val1_wheel: MorphTarget,
    #[bits(315..=322)]
    pub extern_cc_val1_aftertouch: MorphTarget,
    #[bits(323..=330)]
    pub extern_cc_val1_ctrl_pedal: MorphTarget,
    #[bits(331..=337)]
    pub extern_cc_val2: Level,
    #[bits(338..=345)]
    pub extern_cc_val2_wheel: MorphTarget,
    #[bits(346..=353)]
    pub extern_cc_val2_aftertouch: MorphTarget,
    #[bits(354..=361)]
    pub extern_cc_val2_ctrl_pedal: MorphTarget,
    #[bits(364..=368)]
    pub vibrato_delay: Selector<5>,
}
