//! One Nord Stage 2 slot: a complete organ, piano, synth, extern and effects setup in
//! 249 bytes.
//!
//! A program holds two, Slot A and Slot B, switched or layered by the Slot buttons.
//! They share one layout, so this type is placed twice; see
//! [`super::program::Program`].

use super::program::*;
use crate::components::{
    Bipolar, ClockDivision, Drawbar, Effect1Type, Effect2Type, EqBand, Frequency, KbZone3, Level,
    MorphStage2, PianoRef, Rate, SampleRef, Selector, Time,
};
use crate::types::{RangedU16, RangedU8};

/// The slot's parameters. Bits are MSB-first from slot byte 0,
/// which is body byte 0x17 for A and 0x110 for B.
#[drawbar_bits_derive::bitbody(249)]
pub struct Slot {
    #[bits(0..=0)]
    pub organ_on: bool,
    #[bits(1..=8)]
    pub organ_volume_wheel: MorphStage2<8>,
    #[bits(9..=16)]
    pub organ_volume_aftertouch: MorphStage2<8>,
    #[bits(17..=24)]
    pub organ_volume_ctrl_pedal: MorphStage2<8>,
    #[bits(25..=31)]
    pub organ_volume: Level,
    #[bits(32..=34)]
    pub organ_kb_zone: KbZone3,
    #[bits(35..=38)]
    pub organ_octave_shift: OctaveShift,
    #[bits(39..=39)]
    pub organ_sustain_pedal: bool,
    #[bits(40..=40)]
    pub piano_on: bool,
    #[bits(41..=48)]
    pub piano_volume_wheel: MorphStage2<8>,
    #[bits(49..=56)]
    pub piano_volume_aftertouch: MorphStage2<8>,
    #[bits(57..=64)]
    pub piano_volume_ctrl_pedal: MorphStage2<8>,
    #[bits(65..=71)]
    pub piano_volume: Level,
    #[bits(72..=74)]
    pub piano_kb_zone: KbZone3,
    #[bits(75..=78)]
    pub piano_octave_shift: OctaveShift,
    #[bits(79..=79)]
    pub piano_pitch_stick: bool,
    #[bits(80..=80)]
    pub piano_sustain_pedal: bool,
    #[bits(81..=81)]
    pub synth_on: bool,
    #[bits(82..=89)]
    pub synth_volume_wheel: MorphStage2<8>,
    #[bits(90..=97)]
    pub synth_volume_aftertouch: MorphStage2<8>,
    #[bits(98..=105)]
    pub synth_volume_ctrl_pedal: MorphStage2<8>,
    #[bits(106..=112)]
    pub synth_volume: Level,
    #[bits(113..=115)]
    pub synth_kb_zone: KbZone3,
    #[bits(116..=119)]
    pub synth_octave_shift: OctaveShift,
    #[bits(120..=120)]
    pub synth_pitch_stick: bool,
    #[bits(121..=121)]
    pub synth_sustain_pedal: bool,
    #[bits(122..=122)]
    pub extern_on: bool,
    #[bits(154..=156)]
    pub extern_kb_zone: KbZone3,
    #[bits(157..=160)]
    pub extern_octave_shift: OctaveShift,
    #[bits(161..=161)]
    pub extern_pitch_stick: bool,
    #[bits(162..=162)]
    pub extern_sustain_pedal: bool,
    #[bits(174..=175)]
    pub piano_program_output: Selector<2>,
    #[bits(177..=178)]
    pub synth_program_output: Selector<2>,
    #[bits(180..=181)]
    pub organ_program_output: Selector<2>,
    #[bits(182..=182)]
    pub organ_latch_pedal: bool,
    #[bits(183..=183)]
    pub organ_kb_gate: bool,
    #[bits(184..=184)]
    pub piano_latch_pedal: bool,
    #[bits(185..=185)]
    pub piano_kb_gate: bool,
    #[bits(186..=186)]
    pub synth_latch_pedal: bool,
    #[bits(187..=187)]
    pub synth_kb_gate: bool,
    #[bits(200..=200)]
    pub organ_b3_preset_2: bool,
    #[bits(208..=208)]
    pub organ_vox_vox_ii: bool,
    #[bits(216..=216)]
    pub organ_farfisa_preset_2: bool,
    #[at(28..83)]
    pub organ_preset_1: OrganPreset,
    #[at(83..138)]
    pub organ_preset_2: OrganPreset,
    #[bits(1104..=1106)]
    pub piano_type: Selector<3>,
    #[bits(1119..=1120)]
    pub piano_clavinet_model: Selector<2>,
    #[bits(1121..=1121)]
    pub piano_long_release: bool,
    #[bits(1122..=1122)]
    pub piano_string_resonance: bool,
    #[bits(1123..=1123)]
    pub piano_pedal_noise: bool,
    #[bits(1124..=1125)]
    pub piano_dynamics: Selector<2>,
    #[bits(1126..=1127)]
    pub piano_clav_eq_hi: Selector<2>,
    #[bits(1128..=1129)]
    pub piano_clav_eq: Selector<2>,
    #[bits(1130..=1161)]
    pub piano_sample_id: PianoRef,
    #[bits(1207..=1207)]
    pub synth_arp_on: bool,
    #[bits(1208..=1208)]
    pub synth_arp_master_clock: bool,
    #[bits(1209..=1212)]
    pub synth_arp_master_clock_divisor: ClockDivision,
    #[bits(1214..=1220)]
    pub synth_arp_rate: Time,
    #[bits(1221..=1222)]
    pub synth_arp_pattern: Selector<2>,
    #[bits(1223..=1224)]
    pub synth_arp_master_range: Selector<2>,
    #[bits(1225..=1225)]
    pub synth_lfo_master_clock: bool,
    #[bits(1226..=1229)]
    pub synth_lfo_rate_clock_divisor: ClockDivision,
    #[bits(1230..=1230)]
    pub synth_kb_hold: bool,
    #[bits(1248..=1254)]
    pub synth_mod_env_attack: Time,
    #[bits(1255..=1261)]
    pub synth_mod_env_decay: Time,
    #[bits(1262..=1268)]
    pub synth_mod_env_release: Time,
    #[bits(1269..=1269)]
    pub synth_mod_env_velocity: bool,
    #[bits(1270..=1272)]
    pub synth_osc_mode: Selector<3>,
    #[bits(1273..=1282)]
    pub synth_osc_waveform: Selector<10>,
    #[bits(1283..=1290)]
    pub synth_shape_wheel: MorphStage2<8>,
    #[bits(1291..=1298)]
    pub synth_shape_aftertouch: MorphStage2<8>,
    #[bits(1299..=1306)]
    pub synth_shape_ctrl_pedal: MorphStage2<8>,
    #[bits(1307..=1313)]
    pub synth_shape: Level,
    #[bits(1314..=1320)]
    pub synth_shape_mod: Level,
    #[bits(1321..=1328)]
    pub synth_shape_detune_wheel: MorphStage2<8>,
    #[bits(1329..=1336)]
    pub synth_shape_detune_aftertouch: MorphStage2<8>,
    #[bits(1337..=1344)]
    pub synth_shape_detune_ctrl_pedal: MorphStage2<8>,
    #[bits(1345..=1351)]
    pub synth_shape_detune: Level,
    #[bits(1352..=1353)]
    pub synth_skip_sample_attack_wheel: MorphStage2<2>,
    #[bits(1354..=1355)]
    pub synth_skip_sample_attack_aftertouch: MorphStage2<2>,
    #[bits(1356..=1357)]
    pub synth_skip_sample_attack_ctrl_pedal: MorphStage2<2>,
    #[bits(1358..=1358)]
    pub synth_skip_sample_attack: bool,
    #[bits(1359..=1366)]
    pub synth_filter_freq_wheel: MorphStage2<8>,
    #[bits(1367..=1374)]
    pub synth_filter_freq_aftertouch: MorphStage2<8>,
    #[bits(1375..=1382)]
    pub synth_filter_freq_ctrl_pedal: MorphStage2<8>,
    #[bits(1383..=1389)]
    pub synth_filter_freq: Frequency,
    #[bits(1390..=1396)]
    pub synth_filter_resonance: Level,
    #[bits(1397..=1403)]
    pub synth_filter_mod_2: Bipolar<10>,
    /// 0 to 10 with no center, unlike `synth_filter_mod_2` beside it. Reported by public
    /// documentation; not confirmed on hardware.
    #[bits(1404..=1410)]
    pub synth_filter_mod_1: Level,
    #[bits(1411..=1411)]
    pub synth_filter_kb_track: bool,
    #[bits(1412..=1414)]
    pub synth_filter_type: Selector<3>,
    #[bits(1415..=1421)]
    pub synth_amp_env_attack: Time,
    #[bits(1422..=1428)]
    pub synth_amp_env_decay: Time,
    #[bits(1429..=1435)]
    pub synth_amp_env_release: Time,
    #[bits(1436..=1436)]
    pub synth_amp_env_velocity: bool,
    #[bits(1437..=1443)]
    pub synth_lfo_rate: Rate,
    #[bits(1444..=1445)]
    pub synth_lfo_waveform: Selector<2>,
    #[bits(1446..=1477)]
    pub synth_sample_id: SampleRef,
    #[bits(1478..=1484)]
    pub synth_glide_rate: Time,
    #[bits(1485..=1486)]
    pub synth_glide_voice_mode: Selector<2>,
    #[bits(1487..=1489)]
    pub synth_unison: Selector<3>,
    #[bits(1490..=1492)]
    pub synth_vibrato: Selector<3>,
    #[bits(1504..=1505)]
    pub extern_midi_control: Selector<2>,
    #[bits(1506..=1512)]
    pub extern_midi_cc_number: RangedU8<127>,
    #[bits(1513..=1520)]
    pub extern_midi_cc_wheel: MorphStage2<8>,
    #[bits(1521..=1528)]
    pub extern_midi_cc_aftertouch: MorphStage2<8>,
    #[bits(1529..=1536)]
    pub extern_midi_cc_ctrl_pedal: MorphStage2<8>,
    #[bits(1537..=1543)]
    pub extern_midi_cc: Level,
    #[bits(1544..=1544)]
    pub extern_midi_cc_on: bool,
    #[bits(1545..=1551)]
    pub extern_midi_bank_select_cc32: RangedU8<127>,
    #[bits(1552..=1552)]
    pub extern_midi_bank_select_cc32_enabled: bool,
    #[bits(1553..=1559)]
    pub extern_midi_bank_select_cc00: RangedU8<127>,
    #[bits(1560..=1560)]
    pub extern_midi_bank_select_cc00_enabled: bool,
    #[bits(1561..=1567)]
    pub extern_midi_program: RangedU8<127>,
    #[bits(1568..=1568)]
    pub extern_midi_program_on: bool,
    #[bits(1569..=1572)]
    pub extern_midi_channel: Selector<4>,
    #[bits(1574..=1574)]
    pub extern_midi_channel_type: bool,
    #[bits(1575..=1582)]
    pub extern_volume_wheel: MorphStage2<8>,
    #[bits(1583..=1590)]
    pub extern_volume_aftertouch: MorphStage2<8>,
    #[bits(1591..=1598)]
    pub extern_volume_ctrl_pedal: MorphStage2<8>,
    #[bits(1599..=1605)]
    pub extern_volume: Level,
    #[bits(1606..=1606)]
    pub extern_midi_volume_on: bool,
    #[bits(1607..=1607)]
    pub extern_midi_send_wheel: bool,
    #[bits(1608..=1608)]
    pub extern_midi_send_aftertouch: bool,
    #[bits(1609..=1609)]
    pub extern_midi_send_control_pedal: bool,
    #[bits(1611..=1612)]
    pub extern_midi_velocity_curve: Selector<2>,
    #[bits(1613..=1613)]
    pub extern_midi_send_swell: bool,
    #[bits(1632..=1633)]
    pub effect_focus: Selector<2>,
    #[bits(1634..=1634)]
    pub effect_1_on: bool,
    #[bits(1635..=1636)]
    pub effect_1_source: Selector<2>,
    #[bits(1637..=1639)]
    pub effect_1_type: Effect1Type,
    #[bits(1640..=1640)]
    pub effect_1_master_clock: bool,
    #[bits(1641..=1645)]
    pub effect_1_rate_master_clock_divisor_wheel: MorphStage2<5>,
    #[bits(1646..=1650)]
    pub effect_1_rate_master_clock_divisor_aftertouch: MorphStage2<5>,
    #[bits(1651..=1655)]
    pub effect_1_rate_master_clock_divisor_ctrl_pedal: MorphStage2<5>,
    #[bits(1656..=1659)]
    pub effect_1_rate_master_clock_divisor: ClockDivision,
    #[bits(1660..=1667)]
    pub effect_1_rate_wheel: MorphStage2<8>,
    #[bits(1668..=1675)]
    pub effect_1_rate_aftertouch: MorphStage2<8>,
    #[bits(1676..=1683)]
    pub effect_1_rate_ctrl_pedal: MorphStage2<8>,
    #[bits(1684..=1690)]
    pub effect_1_rate: Rate,
    #[bits(1691..=1698)]
    pub effect_1_amount_wheel: MorphStage2<8>,
    #[bits(1699..=1706)]
    pub effect_1_amount_aftertouch: MorphStage2<8>,
    #[bits(1707..=1714)]
    pub effect_1_amount_ctrl_pedal: MorphStage2<8>,
    #[bits(1715..=1721)]
    pub effect_1_amount: Level,
    #[bits(1722..=1722)]
    pub effect_2_on: bool,
    #[bits(1723..=1724)]
    pub effect_2_source: Selector<2>,
    #[bits(1725..=1727)]
    pub effect_2_type: Effect2Type,
    #[bits(1728..=1728)]
    pub effect_2_master_clock: bool,
    #[bits(1729..=1733)]
    pub effect_2_rate_master_clock_divisor_wheel: MorphStage2<5>,
    #[bits(1734..=1738)]
    pub effect_2_rate_master_clock_divisor_aftertouch: MorphStage2<5>,
    #[bits(1739..=1743)]
    pub effect_2_rate_master_clock_divisor_ctrl_pedal: MorphStage2<5>,
    #[bits(1744..=1747)]
    pub effect_2_rate_master_clock_divisor: ClockDivision,
    #[bits(1748..=1755)]
    pub effect_2_rate_wheel: MorphStage2<8>,
    #[bits(1756..=1763)]
    pub effect_2_rate_aftertouch: MorphStage2<8>,
    #[bits(1764..=1771)]
    pub effect_2_rate_ctrl_pedal: MorphStage2<8>,
    #[bits(1772..=1778)]
    pub effect_2_rate: Rate,
    #[bits(1779..=1786)]
    pub effect_2_amount_wheel: MorphStage2<8>,
    #[bits(1787..=1794)]
    pub effect_2_amount_aftertouch: MorphStage2<8>,
    #[bits(1795..=1802)]
    pub effect_2_amount_ctrl_pedal: MorphStage2<8>,
    #[bits(1803..=1809)]
    pub effect_2_amount: Level,
    #[bits(1810..=1810)]
    pub delay_on: bool,
    #[bits(1811..=1812)]
    pub delay_source: Selector<2>,
    #[bits(1813..=1813)]
    pub delay_ping_pong: bool,
    #[bits(1814..=1814)]
    pub delay_master_clock: bool,
    /// ⚠️ This run is inconsistent with the rest of the format: three of its morph slots
    /// are thirteen bits where every other Stage 2 morph slot is five or eight, and the
    /// stored `delay_tempo` does not read as the manual's 20-750 ms. Re-derive it against
    /// the byte map before relying on it.
    #[bits(1815..=1819)]
    pub delay_tempo_master_clock_divisor_wheel: MorphStage2<5>,
    #[bits(1820..=1824)]
    pub delay_tempo_master_clock_divisor_aftertouch: MorphStage2<5>,
    #[bits(1825..=1829)]
    pub delay_tempo_master_clock_divisor_ctrl_pedal: MorphStage2<5>,
    #[bits(1830..=1833)]
    pub delay_tempo_master_clock_divisor: ClockDivision,
    #[bits(1834..=1846)]
    pub delay_tempo_wheel: RangedU16<8191>,
    #[bits(1847..=1859)]
    pub delay_tempo_aftertouch: RangedU16<8191>,
    #[bits(1860..=1872)]
    pub delay_tempo_ctrl_pedal: RangedU16<8191>,
    #[bits(1873..=1884)]
    pub delay_tempo: RangedU16<4095>,
    #[bits(1885..=1892)]
    pub delay_amount_wheel: MorphStage2<8>,
    #[bits(1893..=1900)]
    pub delay_amount_aftertouch: MorphStage2<8>,
    #[bits(1901..=1908)]
    pub delay_amount_ctrl_pedal: MorphStage2<8>,
    #[bits(1909..=1915)]
    pub delay_amount: Level,
    #[bits(1916..=1922)]
    pub delay_feedback: Level,
    #[bits(1923..=1923)]
    pub amp_sim_eq_on: bool,
    #[bits(1924..=1925)]
    pub amp_sim_eq_source: Selector<2>,
    #[bits(1926..=1927)]
    pub amp_type: Selector<2>,
    #[bits(1928..=1934)]
    pub amp_sim_drive: Level,
    #[bits(1935..=1941)]
    pub eq_treble: EqBand,
    #[bits(1942..=1948)]
    pub eq_mid: EqBand,
    #[bits(1949..=1955)]
    pub eq_bass: EqBand,
    #[bits(1956..=1962)]
    pub eq_mid_flt_freq: Frequency,
}

/// One organ preset: a B3, a Vox and a Farfisa registration, each bar with its morph
/// slots. Bits are MSB-first from preset byte 0, which is slot byte 28 for preset 1 and
/// 83 for preset 2.
#[drawbar_bits_derive::bitbody(55)]
pub struct OrganPreset {
    #[bits(0..=4)]
    pub b3_drawbar_1_wheel: MorphStage2<5>,
    #[bits(5..=9)]
    pub b3_drawbar_1_aftertouch: MorphStage2<5>,
    #[bits(10..=14)]
    pub b3_drawbar_1_ctrl_pedal: MorphStage2<5>,
    #[bits(15..=18)]
    pub b3_drawbar_1: Drawbar,
    #[bits(19..=23)]
    pub b3_drawbar_2_wheel: MorphStage2<5>,
    #[bits(24..=28)]
    pub b3_drawbar_2_aftertouch: MorphStage2<5>,
    #[bits(29..=33)]
    pub b3_drawbar_2_ctrl_pedal: MorphStage2<5>,
    #[bits(34..=37)]
    pub b3_drawbar_2: Drawbar,
    #[bits(38..=42)]
    pub b3_drawbar_3_wheel: MorphStage2<5>,
    #[bits(43..=47)]
    pub b3_drawbar_3_aftertouch: MorphStage2<5>,
    #[bits(48..=52)]
    pub b3_drawbar_3_ctrl_pedal: MorphStage2<5>,
    #[bits(53..=56)]
    pub b3_drawbar_3: Drawbar,
    #[bits(57..=61)]
    pub b3_drawbar_4_wheel: MorphStage2<5>,
    #[bits(62..=66)]
    pub b3_drawbar_4_aftertouch: MorphStage2<5>,
    #[bits(67..=71)]
    pub b3_drawbar_4_ctrl_pedal: MorphStage2<5>,
    #[bits(72..=75)]
    pub b3_drawbar_4: Drawbar,
    #[bits(76..=80)]
    pub b3_drawbar_5_wheel: MorphStage2<5>,
    #[bits(81..=85)]
    pub b3_drawbar_5_aftertouch: MorphStage2<5>,
    #[bits(86..=90)]
    pub b3_drawbar_5_ctrl_pedal: MorphStage2<5>,
    #[bits(91..=94)]
    pub b3_drawbar_5: Drawbar,
    #[bits(95..=99)]
    pub b3_drawbar_6_wheel: MorphStage2<5>,
    #[bits(100..=104)]
    pub b3_drawbar_6_aftertouch: MorphStage2<5>,
    #[bits(105..=109)]
    pub b3_drawbar_6_ctrl_pedal: MorphStage2<5>,
    #[bits(110..=113)]
    pub b3_drawbar_6: Drawbar,
    #[bits(114..=118)]
    pub b3_drawbar_7_wheel: MorphStage2<5>,
    #[bits(119..=123)]
    pub b3_drawbar_7_aftertouch: MorphStage2<5>,
    #[bits(124..=128)]
    pub b3_drawbar_7_ctrl_pedal: MorphStage2<5>,
    #[bits(129..=132)]
    pub b3_drawbar_7: Drawbar,
    #[bits(133..=137)]
    pub b3_drawbar_8_wheel: MorphStage2<5>,
    #[bits(138..=142)]
    pub b3_drawbar_8_aftertouch: MorphStage2<5>,
    #[bits(143..=147)]
    pub b3_drawbar_8_ctrl_pedal: MorphStage2<5>,
    #[bits(148..=151)]
    pub b3_drawbar_8: Drawbar,
    #[bits(152..=156)]
    pub b3_drawbar_9_wheel: MorphStage2<5>,
    #[bits(157..=161)]
    pub b3_drawbar_9_aftertouch: MorphStage2<5>,
    #[bits(162..=166)]
    pub b3_drawbar_9_ctrl_pedal: MorphStage2<5>,
    #[bits(167..=170)]
    pub b3_drawbar_9: Drawbar,
    #[bits(171..=171)]
    pub b3_vibrato_chorus: bool,
    #[bits(172..=172)]
    pub b3_percussion: bool,
    #[bits(184..=188)]
    pub vox_drawbar_1_wheel: MorphStage2<5>,
    #[bits(189..=193)]
    pub vox_drawbar_1_aftertouch: MorphStage2<5>,
    #[bits(194..=198)]
    pub vox_drawbar_1_ctrl_pedal: MorphStage2<5>,
    #[bits(199..=202)]
    pub vox_drawbar_1: Drawbar,
    #[bits(203..=207)]
    pub vox_drawbar_2_wheel: MorphStage2<5>,
    #[bits(208..=212)]
    pub vox_drawbar_2_aftertouch: MorphStage2<5>,
    #[bits(213..=217)]
    pub vox_drawbar_2_ctrl_pedal: MorphStage2<5>,
    #[bits(218..=221)]
    pub vox_drawbar_2: Drawbar,
    #[bits(222..=226)]
    pub vox_drawbar_3_wheel: MorphStage2<5>,
    #[bits(227..=231)]
    pub vox_drawbar_3_aftertouch: MorphStage2<5>,
    #[bits(232..=236)]
    pub vox_drawbar_3_ctrl_pedal: MorphStage2<5>,
    #[bits(237..=240)]
    pub vox_drawbar_3: Drawbar,
    #[bits(241..=245)]
    pub vox_drawbar_4_wheel: MorphStage2<5>,
    #[bits(246..=250)]
    pub vox_drawbar_4_aftertouch: MorphStage2<5>,
    #[bits(251..=255)]
    pub vox_drawbar_4_ctrl_pedal: MorphStage2<5>,
    #[bits(256..=259)]
    pub vox_drawbar_4: Drawbar,
    #[bits(260..=264)]
    pub vox_drawbar_5_wheel: MorphStage2<5>,
    #[bits(265..=269)]
    pub vox_drawbar_5_aftertouch: MorphStage2<5>,
    #[bits(270..=274)]
    pub vox_drawbar_5_ctrl_pedal: MorphStage2<5>,
    #[bits(275..=278)]
    pub vox_drawbar_5: Drawbar,
    #[bits(279..=283)]
    pub vox_drawbar_6_wheel: MorphStage2<5>,
    #[bits(284..=288)]
    pub vox_drawbar_6_aftertouch: MorphStage2<5>,
    #[bits(289..=293)]
    pub vox_drawbar_6_ctrl_pedal: MorphStage2<5>,
    #[bits(294..=297)]
    pub vox_drawbar_6: Drawbar,
    #[bits(298..=302)]
    pub vox_drawbar_7_wheel: MorphStage2<5>,
    #[bits(303..=307)]
    pub vox_drawbar_7_aftertouch: MorphStage2<5>,
    #[bits(308..=312)]
    pub vox_drawbar_7_ctrl_pedal: MorphStage2<5>,
    #[bits(313..=316)]
    pub vox_drawbar_7: Drawbar,
    #[bits(317..=321)]
    pub vox_drawbar_8_wheel: MorphStage2<5>,
    #[bits(322..=326)]
    pub vox_drawbar_8_aftertouch: MorphStage2<5>,
    #[bits(327..=331)]
    pub vox_drawbar_8_ctrl_pedal: MorphStage2<5>,
    #[bits(332..=335)]
    pub vox_drawbar_8: Drawbar,
    #[bits(336..=340)]
    pub vox_drawbar_9_wheel: MorphStage2<5>,
    #[bits(341..=345)]
    pub vox_drawbar_9_aftertouch: MorphStage2<5>,
    #[bits(346..=350)]
    pub vox_drawbar_9_ctrl_pedal: MorphStage2<5>,
    #[bits(351..=354)]
    pub vox_drawbar_9: Drawbar,
    #[bits(368..=369)]
    pub farfisa_drawbar_1_wheel: MorphStage2<2>,
    #[bits(370..=371)]
    pub farfisa_drawbar_1_aftertouch: MorphStage2<2>,
    #[bits(372..=373)]
    pub farfisa_drawbar_1_ctrl_pedal: MorphStage2<2>,
    #[bits(374..=374)]
    pub farfisa_drawbar_1: bool,
    #[bits(375..=376)]
    pub farfisa_drawbar_2_wheel: MorphStage2<2>,
    #[bits(377..=378)]
    pub farfisa_drawbar_2_aftertouch: MorphStage2<2>,
    #[bits(379..=380)]
    pub farfisa_drawbar_2_ctrl_pedal: MorphStage2<2>,
    #[bits(381..=381)]
    pub farfisa_drawbar_2: bool,
    #[bits(382..=383)]
    pub farfisa_drawbar_3_wheel: MorphStage2<2>,
    #[bits(384..=385)]
    pub farfisa_drawbar_3_aftertouch: MorphStage2<2>,
    #[bits(386..=387)]
    pub farfisa_drawbar_3_ctrl_pedal: MorphStage2<2>,
    #[bits(388..=388)]
    pub farfisa_drawbar_3: bool,
    #[bits(389..=390)]
    pub farfisa_drawbar_4_wheel: MorphStage2<2>,
    #[bits(391..=392)]
    pub farfisa_drawbar_4_aftertouch: MorphStage2<2>,
    #[bits(393..=394)]
    pub farfisa_drawbar_4_ctrl_pedal: MorphStage2<2>,
    #[bits(395..=395)]
    pub farfisa_drawbar_4: bool,
    #[bits(396..=397)]
    pub farfisa_drawbar_5_wheel: MorphStage2<2>,
    #[bits(398..=399)]
    pub farfisa_drawbar_5_aftertouch: MorphStage2<2>,
    #[bits(400..=401)]
    pub farfisa_drawbar_5_ctrl_pedal: MorphStage2<2>,
    #[bits(402..=402)]
    pub farfisa_drawbar_5: bool,
    #[bits(403..=404)]
    pub farfisa_drawbar_6_wheel: MorphStage2<2>,
    #[bits(405..=406)]
    pub farfisa_drawbar_6_aftertouch: MorphStage2<2>,
    #[bits(407..=408)]
    pub farfisa_drawbar_6_ctrl_pedal: MorphStage2<2>,
    #[bits(409..=409)]
    pub farfisa_drawbar_6: bool,
    #[bits(410..=411)]
    pub farfisa_drawbar_7_wheel: MorphStage2<2>,
    #[bits(412..=413)]
    pub farfisa_drawbar_7_aftertouch: MorphStage2<2>,
    #[bits(414..=415)]
    pub farfisa_drawbar_7_ctrl_pedal: MorphStage2<2>,
    #[bits(416..=416)]
    pub farfisa_drawbar_7: bool,
    #[bits(417..=418)]
    pub farfisa_drawbar_8_wheel: MorphStage2<2>,
    #[bits(419..=420)]
    pub farfisa_drawbar_8_aftertouch: MorphStage2<2>,
    #[bits(421..=422)]
    pub farfisa_drawbar_8_ctrl_pedal: MorphStage2<2>,
    #[bits(423..=423)]
    pub farfisa_drawbar_8: bool,
    #[bits(424..=425)]
    pub farfisa_drawbar_9_wheel: MorphStage2<2>,
    #[bits(426..=427)]
    pub farfisa_drawbar_9_aftertouch: MorphStage2<2>,
    #[bits(428..=429)]
    pub farfisa_drawbar_9_ctrl_pedal: MorphStage2<2>,
    #[bits(430..=430)]
    pub farfisa_drawbar_9: bool,
}
