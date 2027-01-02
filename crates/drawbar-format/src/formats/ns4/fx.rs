//! The Nord Stage 4 effects chain: one section's modulation, amp sim and EQ,
//! compressor, delay and reverb, in 52 bytes.
//!
//! Every section carries its own. A program holds six (one for the organ, which its two
//! layers share, and one per piano and synth layer), and the presets hold theirs, so
//! this declaration is placed twelve times across the Stage 4 formats.
//!
//! [The Stage 4 modules](super) say which placements and names were read off an
//! instrument.

use crate::components::{
    AmpEqStage4, CompressorResponse, DelayCharacter, DelayEffectStage4, DelayFilterStage4,
    EqBandStage4, FineMorph, Frequency, Level, Mod1Stage4, Mod2Stage4, MorphTarget, Rate,
    ReverbToneStage4, ReverbTypeStage4, Time,
};
use crate::types::RangedU8;
#[drawbar_bits_derive::bitbody(52)]
pub struct FxChain {
    #[bits(0..=0)]
    pub mod_1_enabled: bool,
    #[bits(1..=1)]
    pub mod_1_master_clock_enabled: bool,
    #[bits(2..=8)]
    pub mod_1_rate: Rate,
    #[bits(9..=16)]
    pub mod_1_rate_wheel: MorphTarget,
    #[bits(17..=24)]
    pub mod_1_rate_aftertouch: MorphTarget,
    #[bits(25..=32)]
    pub mod_1_rate_ctrl_pedal: MorphTarget,
    #[bits(33..=39)]
    pub mod_1_amount: Level,
    #[bits(40..=47)]
    pub mod_1_amount_wheel: MorphTarget,
    #[bits(48..=55)]
    pub mod_1_amount_aftertouch: MorphTarget,
    #[bits(56..=63)]
    pub mod_1_amount_ctrl_pedal: MorphTarget,
    #[bits(64..=67)]
    pub mod_1_mode: Mod1Stage4,
    #[bits(68..=68)]
    pub mod_2_enabled: bool,
    #[bits(69..=75)]
    pub mod_2_rate: Rate,
    #[bits(76..=83)]
    pub mod_2_rate_wheel: MorphTarget,
    #[bits(84..=91)]
    pub mod_2_rate_aftertouch: MorphTarget,
    #[bits(92..=99)]
    pub mod_2_rate_ctrl_pedal: MorphTarget,
    #[bits(100..=106)]
    pub mod_2_amount: Level,
    #[bits(107..=114)]
    pub mod_2_amount_wheel: MorphTarget,
    #[bits(115..=122)]
    pub mod_2_amount_aftertouch: MorphTarget,
    #[bits(123..=130)]
    pub mod_2_amount_ctrl_pedal: MorphTarget,
    #[bits(131..=134)]
    pub mod_2_mode: Mod2Stage4,
    #[bits(135..=135)]
    pub amp_sim_eq_enabled: bool,
    #[bits(136..=142)]
    pub amp_sim_eq_treb: EqBandStage4,
    #[bits(143..=149)]
    pub amp_sim_eq_mid: EqBandStage4,
    #[bits(150..=156)]
    pub amp_sim_eq_bass: EqBandStage4,
    #[bits(157..=163)]
    pub amp_sim_eq_freq: Frequency,
    #[bits(164..=171)]
    pub amp_sim_eq_freq_wheel: MorphTarget,
    #[bits(172..=179)]
    pub amp_sim_eq_freq_aftertouch: MorphTarget,
    #[bits(180..=187)]
    pub amp_sim_eq_freq_ctrl_pedal: MorphTarget,
    #[bits(188..=194)]
    pub amp_sim_eq_drive: Level,
    #[bits(195..=202)]
    pub amp_sim_eq_drive_wheel: MorphTarget,
    #[bits(203..=210)]
    pub amp_sim_eq_drive_aftertouch: MorphTarget,
    #[bits(211..=218)]
    pub amp_sim_eq_drive_ctrl_pedal: MorphTarget,
    #[bits(223..=223)]
    pub comp_enabled: bool,
    #[bits(224..=230)]
    pub comp_amount: Level,
    #[bits(231..=231)]
    pub comp_response: CompressorResponse,
    #[bits(232..=232)]
    pub delay_enabled: bool,
    #[bits(233..=233)]
    pub delay_tempo_master_clock_enabled: bool,
    #[bits(234..=240)]
    pub delay_tempo: Time,
    /// The low half of the delay tempo, below `delay_tempo`'s seven bits. Inferred from
    /// specimens; not confirmed on hardware.
    ///
    /// ⚠️ MIDI sets only `delay_tempo` and leaves this as it was.
    #[bits(241..=247)]
    pub delay_tempo_fine: RangedU8<127>,
    // Each morph of the 14-bit tempo takes 15 bits: eight beside its high half, then seven
    // beside its low. Inferred from specimens; not confirmed on hardware.
    #[bits(248..=255)]
    pub delay_tempo_wheel: MorphTarget,
    #[bits(256..=262)]
    pub delay_tempo_fine_wheel: FineMorph,
    #[bits(263..=270)]
    pub delay_tempo_aftertouch: MorphTarget,
    #[bits(271..=277)]
    pub delay_tempo_fine_aftertouch: FineMorph,
    #[bits(278..=285)]
    pub delay_tempo_ctrl_pedal: MorphTarget,
    #[bits(286..=292)]
    pub delay_tempo_fine_ctrl_pedal: FineMorph,
    #[bits(293..=299)]
    pub delay_mix: Level,
    #[bits(300..=307)]
    pub delay_mix_wheel: MorphTarget,
    #[bits(308..=315)]
    pub delay_mix_aftertouch: MorphTarget,
    #[bits(316..=323)]
    pub delay_mix_ctrl_pedal: MorphTarget,
    #[bits(324..=324)]
    pub delay_normal_analog: DelayCharacter,
    #[bits(325..=325)]
    pub delay_ping_pong_enabled: bool,
    #[bits(326..=327)]
    pub delay_filter_type: DelayFilterStage4,
    #[bits(328..=334)]
    pub delay_feedback: Level,
    #[bits(335..=342)]
    pub delay_feedback_wheel: MorphTarget,
    #[bits(343..=350)]
    pub delay_feedback_aftertouch: MorphTarget,
    #[bits(351..=358)]
    pub delay_feedback_ctrl_pedal: MorphTarget,
    #[bits(359..=362)]
    pub delay_effects: DelayEffectStage4,
    #[bits(363..=363)]
    pub reverb_enabled: bool,
    #[bits(364..=370)]
    pub reverb_amount: Level,
    #[bits(371..=378)]
    pub reverb_amount_wheel: MorphTarget,
    #[bits(379..=386)]
    pub reverb_amount_aftertouch: MorphTarget,
    #[bits(387..=394)]
    pub reverb_amount_ctrl_pedal: MorphTarget,
    #[bits(395..=396)]
    pub reverb_dark_bright: ReverbToneStage4,
    #[bits(397..=400)]
    pub reverb_type: ReverbTypeStage4,
    #[bits(405..=408)]
    pub amp_sim_eq_mode: AmpEqStage4,
}
