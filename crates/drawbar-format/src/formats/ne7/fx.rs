//! One section's effects chunk of an Electro 7 program: 41 bytes, placed once per section.

use super::TwosComplement;
use crate::components::{Frequency, Level, Rate, Selector, Time};
use crate::fields::Unit;
use crate::types::RangedU8;

/// An equalizer band's gain, in the control's own steps.
pub type EqGain = TwosComplement<7, { Unit::None.code() }, -60, 60>;

/// The effects of one section: two modulations, amp and equalizer, delay, compressor and
/// the section's reverb amount.
///
/// A program places this layout three times: after the organ's header, the piano's header
/// and the synth's data. Each field is confirmed on hardware in the organ's placement. In the
/// piano's and the synth's the layout is inferred, not confirmed on hardware: librarian
/// exports hold the same structure there, and a switch that shares the delay, the
/// compressor or the reverb amount between the sections copied those bits to the same
/// positions in the other two placements.
#[drawbar_bits_derive::bitbody(41)]
pub struct Effects {
    // Confirmed on hardware.
    #[bits(8..=8)]
    pub mod_1_enabled: bool,
    // Confirmed on hardware.
    #[bits(9..=15)]
    pub mod_1_rate: Rate,
    // Confirmed on hardware.
    #[bits(18..=24)]
    pub mod_1_amount: Level,
    // Confirmed on hardware for the upper two bits; the low bit is inferred from specimens.
    #[bits(27..=29)]
    pub mod_1_type: RangedU8<4>,
    // Confirmed on hardware.
    #[bits(31..=31)]
    pub mod_2_enabled: bool,
    // Confirmed on hardware.
    #[bits(32..=38)]
    pub mod_2_rate: Rate,
    // Confirmed on hardware.
    #[bits(41..=47)]
    pub mod_2_amount: Level,
    // Confirmed on hardware for the upper two bits; the low bit is inferred from specimens.
    #[bits(50..=52)]
    pub mod_2_type: RangedU8<4>,
    // Confirmed on hardware.
    #[bits(53..=53)]
    pub mod_2_wide_enabled: bool,
    // Confirmed on hardware.
    #[bits(54..=54)]
    pub amp_sim_eq_enabled: bool,
    // Confirmed on hardware.
    #[bits(55..=61)]
    pub amp_sim_eq_drive: Level,
    // Confirmed on hardware.
    #[bits(64..=66)]
    pub amp_sim_eq_type: RangedU8<5>,
    // Confirmed on hardware. The control's ends are -60 and +60.
    #[bits(67..=73)]
    pub amp_sim_eq_treb: EqGain,
    // Confirmed on hardware. The control's ends are -60 and +60.
    #[bits(74..=80)]
    pub amp_sim_eq_mid: EqGain,
    // Confirmed on hardware. The control's ends are -60 and +60.
    #[bits(81..=87)]
    pub amp_sim_eq_bass: EqGain,
    // Confirmed on hardware.
    #[bits(88..=94)]
    pub amp_sim_eq_freq: Frequency,
    // Confirmed on hardware.
    #[bits(95..=95)]
    pub delay_enabled: bool,
    // Confirmed on hardware.
    #[bits(96..=102)]
    pub delay_tempo: Time,
    // Confirmed on hardware.
    #[bits(112..=118)]
    pub delay_mix: Level,
    // Confirmed on hardware.
    #[bits(121..=122)]
    pub delay_ping_pong: Selector<2>,
    // Confirmed on hardware.
    #[bits(123..=124)]
    pub delay_filter_type: Selector<2>,
    // Confirmed on hardware.
    #[bits(125..=131)]
    pub delay_feedback: Level,
    // Confirmed on hardware.
    #[bits(134..=134)]
    pub delay_analog_enabled: bool,
    // Confirmed on hardware.
    #[bits(135..=135)]
    pub comp_enabled: bool,
    // Confirmed on hardware.
    #[bits(136..=142)]
    pub comp_amount: Level,
    // Confirmed on hardware.
    #[bits(143..=149)]
    pub reverb_amount: Level,
}

// Binary literals are grouped at field boundaries.
#[cfg(test)]
#[allow(clippy::unusual_byte_groupings)]
mod tests {
    use super::*;

    fn chunk(set: &[(usize, u8)]) -> Effects {
        let mut bytes = [0u8; 41];
        for &(at, byte) in set {
            bytes[at] = byte;
        }
        Effects::try_from(bytes).unwrap()
    }

    #[test]
    fn the_first_field_starts_after_the_length_byte() {
        let fx = chunk(&[(0, 0xff)]);
        assert!(!fx.mod_1_enabled);
        assert_eq!(fx.mod_1_rate, 0);

        let fx = chunk(&[(1, 0x80)]);
        assert!(fx.mod_1_enabled);
        assert_eq!(fx.mod_1_rate, 0);
    }

    #[test]
    fn a_full_scale_knob_reads_127_and_leaves_its_neighbors_clear() {
        let fx = chunk(&[(1, 0x7f)]);
        assert_eq!(fx.mod_1_rate, 127);
        assert!(!fx.mod_1_enabled);
        assert_eq!(fx.mod_1_amount, 0);

        // Bits 143..=149: the last bit of byte 17 and the first six of byte 18.
        let fx = chunk(&[(17, 0x01), (18, 0xfc)]);
        assert_eq!(fx.reverb_amount, 127);
        assert_eq!(fx.comp_amount, 0);
    }

    #[test]
    fn an_equalizer_gain_reads_as_its_stored_twos_complement() {
        // Bits 67..=73 holding 0b100_0100, which is -60 in seven bits.
        let fx = chunk(&[(8, 0b0001_0001)]);
        assert_eq!(fx.amp_sim_eq_treb, -60);
        assert_eq!(fx.amp_sim_eq_type, 0);
        assert_eq!(fx.amp_sim_eq_mid, 0);
    }

    #[test]
    fn values_past_the_controllers_ends_are_refused() {
        // Treble -61 as 0b100_0011 in bits 67..=73.
        let mut bytes = [0u8; 41];
        bytes[8] = 0b0001_0000;
        bytes[9] = 0b1100_0000;
        assert!(Effects::try_from(bytes).is_err(), "treble -61");
        // Modulation 1 type 5 in bits 27..=29.
        let mut bytes = [0u8; 41];
        bytes[3] = 0b0001_0100;
        assert!(Effects::try_from(bytes).is_err(), "mod 1 type 5");
        // Amp type 6 in bits 64..=66.
        let mut bytes = [0u8; 41];
        bytes[8] = 0b1100_0000;
        assert!(Effects::try_from(bytes).is_err(), "amp type 6");
        assert!(EqGain::new(60).is_ok());
        assert!(EqGain::new(61).is_err());
    }

    #[test]
    fn a_selector_reads_its_position_number() {
        // Bits 27..=29 holding 4, and bits 121..=122 holding 3.
        let fx = chunk(&[(3, 0b0001_0000), (15, 0b0110_0000)]);
        assert_eq!(fx.mod_1_type, 4);
        assert_eq!(fx.delay_ping_pong, 3);
        assert_eq!(fx.delay_filter_type, 0);
    }

    #[test]
    fn an_edit_changes_only_its_own_bits() {
        // Every bit set but the type selectors, which hold their highest positions.
        let mut raw = [0xff; 41];
        raw[3] = 0b111_100_11;
        raw[6] = 0b11_100_111;
        raw[8] = 0b101_11111;
        let mut fx = Effects::try_from(raw).unwrap();
        fx.reverb_amount = Level::new(0).unwrap();
        let mut expected = raw;
        expected[17] = 0xfe;
        expected[18] = 0x03;
        assert_eq!(<[u8; 41]>::from(&fx), expected);
    }
}
