//! The program-wide chunk of an Electro 7 program: 33 bytes, a length byte and 32 of payload.

use crate::components::{Level, Selector};

#[drawbar_bits_derive::bitbody(33)]
pub struct Global {
    /// Which section's effects chunk the panel's effect controls edit. Position 0 edits
    /// the organ's. Confirmed on hardware.
    #[bits(24..=25)]
    pub fx_focus: Selector<2>,
    // Confirmed on hardware.
    #[bits(26..=26)]
    pub delay_global_enabled: bool,
    // Confirmed on hardware.
    #[bits(27..=27)]
    pub compressor_global_enabled: bool,
    // Confirmed on hardware.
    #[bits(28..=28)]
    pub reverb_enabled: bool,
    // Confirmed on hardware for the upper two bits; the low bit is inferred from specimens.
    #[bits(29..=31)]
    pub reverb_type: Selector<3>,
    // Confirmed on hardware.
    #[bits(32..=33)]
    pub reverb_dark_bright: Selector<2>,
    // Confirmed on hardware.
    #[bits(34..=34)]
    pub reverb_chorale_enabled: bool,
    // Confirmed on hardware.
    #[bits(35..=35)]
    pub reverb_layer_send_enabled: bool,
    // Confirmed on hardware.
    #[bits(36..=36)]
    pub rotary_enabled: bool,
    // Confirmed on hardware. The two bits before it are unexplained and may belong to it.
    #[bits(42..=43)]
    pub rotary_source: Selector<2>,
    // Confirmed on hardware.
    #[bits(44..=50)]
    pub rotary_drive: Level,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(payload: &[(usize, u8)]) -> Global {
        let mut raw = [0u8; 33];
        raw[0] = 0x20;
        for &(byte, value) in payload {
            raw[byte] = value;
        }
        Global::try_from(raw).expect("every pattern decodes")
    }

    #[test]
    fn the_effect_switches_are_single_bits_of_the_fourth_and_fifth_bytes() {
        let global = chunk(&[(3, 0b0010_1000), (4, 0b0001_1000)]);
        assert!(global.delay_global_enabled);
        assert!(!global.compressor_global_enabled);
        assert!(global.reverb_enabled);
        assert!(!global.reverb_chorale_enabled);
        assert!(global.reverb_layer_send_enabled);
        assert!(global.rotary_enabled);
    }

    #[test]
    fn the_selectors_read_their_stored_positions() {
        let global = chunk(&[(3, 0b1000_0100), (4, 0b0100_0000), (5, 0b0010_0000)]);
        assert_eq!(global.fx_focus.raw(), 2);
        assert_eq!(global.reverb_type.raw(), 4);
        assert_eq!(global.reverb_dark_bright.raw(), 1);
        assert_eq!(global.rotary_source.raw(), 2);
    }

    #[test]
    fn rotary_drive_127_fills_seven_bits_across_two_bytes() {
        let global = chunk(&[(5, 0b0000_1111), (6, 0b1110_0000)]);
        assert_eq!(global.rotary_drive, 127);
        assert_eq!(global.rotary_source.raw(), 0);
    }

    #[test]
    fn setting_a_field_leaves_the_unclaimed_bits_alone() {
        let mut raw = [0xffu8; 33];
        raw[5] = 0b1111_0000;
        raw[6] = 0b0001_1111;
        let mut global = Global::try_from(raw).unwrap();
        assert_eq!(global.rotary_drive, 0);
        global.rotary_drive = Level::try_from(64).unwrap();
        raw[5] = 0b1111_1000;
        assert_eq!(<[u8; 33]>::from(&global), raw);
    }
}
