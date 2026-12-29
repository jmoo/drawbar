//! The program-wide chunk of an Electro 7 program: 33 bytes, a length byte and 32 of payload.

use crate::components::{Level, SplitNoteElectro7};
use crate::types::RangedU8;

#[drawbar_bits_derive::bitbody(33)]
pub struct Global {
    // Confirmed on hardware.
    #[bits(8..=8)]
    pub split_enabled: bool,
    /// Where the keyboard splits. Confirmed on hardware for C3 to C5 and C6; the ends
    /// are the lowest and highest notes the panel reaches.
    #[bits(9..=12)]
    pub split_point: SplitNoteElectro7,
    /// Which section's effects chunk the panel's effect controls edit. Position 0 edits
    /// the organ's. Confirmed on hardware.
    #[bits(24..=25)]
    pub fx_focus: RangedU8<2>,
    /// The three sections share one delay. ⚠️ While this is on, the instrument holds the
    /// same delay in all three effects chunks. The registry's `set_field` keeps them
    /// equal; assigning a chunk's Rust field does not. Confirmed on hardware.
    #[bits(26..=26)]
    pub delay_global_enabled: bool,
    /// The three sections share one compressor, held as
    /// [`delay_global_enabled`](Self::delay_global_enabled) holds the delay. Confirmed on
    /// hardware.
    #[bits(27..=27)]
    pub compressor_global_enabled: bool,
    // Confirmed on hardware.
    #[bits(28..=28)]
    pub reverb_enabled: bool,
    // Confirmed on hardware for the upper two bits; the low bit is inferred from specimens.
    #[bits(29..=31)]
    pub reverb_type: RangedU8<4>,
    // Confirmed on hardware.
    #[bits(32..=33)]
    pub reverb_dark_bright: RangedU8<2>,
    // Confirmed on hardware.
    #[bits(34..=34)]
    pub reverb_chorale_enabled: bool,
    /// Each section sends its own reverb amount. ⚠️ While this is off, the instrument
    /// holds the same amount in all three effects chunks, kept equal as
    /// [`delay_global_enabled`](Self::delay_global_enabled) says. Confirmed on hardware.
    #[bits(35..=35)]
    pub reverb_layer_send_enabled: bool,
    // Confirmed on hardware.
    #[bits(36..=36)]
    pub rotary_enabled: bool,
    // Confirmed on hardware by comparing stored programs: 0 stop, 1 slow, 2 fast.
    #[bits(40..=41)]
    pub rotary_speed: RangedU8<2>,
    // Confirmed on hardware.
    #[bits(42..=43)]
    pub rotary_source: RangedU8<2>,
    // Confirmed on hardware.
    #[bits(44..=50)]
    pub rotary_drive: Level,
}

// Binary literals are grouped at field boundaries.
#[cfg(test)]
#[allow(clippy::unusual_byte_groupings)]
mod tests {
    use super::*;

    fn chunk(payload: &[(usize, u8)]) -> Global {
        let mut raw = [0u8; 33];
        raw[0] = 0x20;
        for &(byte, value) in payload {
            raw[byte] = value;
        }
        Global::try_from(raw).expect("every field holds a value in its range")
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
        assert_eq!(global.fx_focus, 2);
        assert_eq!(global.reverb_type, 4);
        assert_eq!(global.reverb_dark_bright, 1);
        assert_eq!(global.rotary_source, 2);
    }

    #[test]
    fn a_selector_past_the_controllers_full_scale_is_refused() {
        let mut raw = [0u8; 33];
        raw[3] = 0b11_000_000;
        assert!(Global::try_from(raw).is_err(), "focus 3");
        raw[3] = 0b00_000_101;
        assert!(Global::try_from(raw).is_err(), "reverb type 5");
        raw[3] = 0b10_000_100;
        assert!(Global::try_from(raw).is_ok(), "focus 2, reverb type 4");
    }

    #[test]
    fn rotary_drive_127_fills_seven_bits_across_two_bytes() {
        let global = chunk(&[(5, 0b0000_1111), (6, 0b1110_0000)]);
        assert_eq!(global.rotary_drive, 127);
        assert_eq!(global.rotary_source, 0);
    }

    #[test]
    fn setting_a_field_leaves_the_unclaimed_bits_alone() {
        // Every bit set but the selectors, which hold their highest positions, and the
        // drive, which is clear.
        let mut raw = [0xffu8; 33];
        raw[3] = 0b10_111_100;
        raw[4] = 0b10_111111;
        raw[5] = 0b10_10_0000;
        raw[6] = 0b000_11111;
        let mut global = Global::try_from(raw).unwrap();
        assert_eq!(global.rotary_drive, 0);
        global.rotary_drive = Level::try_from(64).unwrap();
        raw[5] = 0b10_10_1000;
        assert_eq!(<[u8; 33]>::from(&global), raw);
    }
}
