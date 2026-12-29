//! The piano section's header chunk of an Electro 7 program: 17 bytes.

use super::OctaveShift;
use crate::components::{Level, PianoRef, Selector};
use crate::types::RangedU8;

#[drawbar_bits_derive::bitbody(17)]
pub struct PianoHeader {
    // Confirmed on hardware.
    #[bits(8..=8)]
    pub enabled: bool,
    // Confirmed on hardware.
    #[bits(9..=15)]
    pub level: Level,
    // Confirmed on hardware for the upper three bits; the low bit is inferred from
    // specimens. A controller reaches -6..=6; librarian exports hold -1..=1.
    #[bits(20..=23)]
    pub octave_shift: OctaveShift,
    // Confirmed on hardware.
    #[bits(24..=24)]
    pub sustain_pedal_enabled: bool,
    /// The piano this program plays: the [`library_id`](crate::components::library_id)
    /// of its name. ⚠️ The bits before it hold the piano's position in the library,
    /// which no field claims; the instrument rewrites this id when that position moves.
    /// Confirmed on hardware.
    #[bits(36..=67)]
    #[read_only(
        "the piano's position in the library is stored beside it, and no field holds that"
    )]
    pub model_id: PianoRef,
    // Confirmed on hardware.
    #[bits(68..=68)]
    pub string_res_enabled: bool,
    // Confirmed on hardware.
    #[bits(69..=70)]
    pub touch: RangedU8<2>,
    // Confirmed on hardware.
    #[bits(71..=72)]
    pub unison_level: Selector<2>,
    // Confirmed on hardware. A controller reaches 3; librarian exports hold 0..=2.
    #[bits(73..=74)]
    pub dyn_comp: Selector<2>,
    // Confirmed on hardware. A controller reaches 15; librarian exports hold 0..=5.
    #[bits(75..=78)]
    pub timbre: Selector<4>,
}

// Binary literals are grouped at field boundaries.
#[cfg(test)]
#[allow(clippy::unusual_byte_groupings)]
mod tests {
    use super::*;

    fn chunk(set: &[(usize, u8)]) -> PianoHeader {
        let mut bytes = [0u8; 17];
        for &(at, byte) in set {
            bytes[at] = byte;
        }
        PianoHeader::try_from(bytes).unwrap()
    }

    #[test]
    fn the_first_field_starts_after_the_length_byte() {
        let piano = chunk(&[(0, 0xff)]);
        assert!(!piano.enabled);
        assert_eq!(piano.level, 0);

        let piano = chunk(&[(1, 0xff)]);
        assert!(piano.enabled);
        assert_eq!(piano.level, 127);
    }

    #[test]
    fn a_stored_nibble_of_ten_is_six_octaves_down() {
        let piano = chunk(&[(2, 0x0a)]);
        assert_eq!(piano.octave_shift, -6i8);
        assert!(!piano.sustain_pedal_enabled);

        let piano = chunk(&[(2, 0x06)]);
        assert_eq!(piano.octave_shift, 6i8);
    }

    #[test]
    fn the_model_id_is_the_32_bits_from_bit_36() {
        let piano = chunk(&[(4, 0x0d), (5, 0xea), (6, 0xdb), (7, 0xee), (8, 0xf0)]);
        assert_eq!(piano.model_id, 0xdead_beef);
        assert!(!piano.string_res_enabled);
    }

    #[test]
    fn the_playing_options_read_their_position_numbers() {
        // Bits 69..=70 holding 2, then bits 75..=78 holding 15.
        let piano = chunk(&[(8, 0b0000_0100), (9, 0b0001_1110)]);
        assert_eq!(piano.touch, 2);
        assert_eq!(piano.unison_level, 0);
        assert_eq!(piano.dyn_comp, 0);
        assert_eq!(piano.timbre, 15);
    }

    #[test]
    fn touch_3_and_an_octave_shift_of_7_are_refused() {
        let mut raw = [0u8; 17];
        raw[8] = 0b0000_0110;
        assert!(PianoHeader::try_from(raw).is_err(), "touch 3");
        let mut raw = [0u8; 17];
        raw[2] = 0x07;
        assert!(PianoHeader::try_from(raw).is_err(), "+7 octaves");
    }

    #[test]
    fn an_edit_changes_only_its_own_bits() {
        // Every bit set but touch, which holds its highest position.
        let mut raw = [0xff; 17];
        raw[8] = 0b11111_10_1;
        let mut piano = PianoHeader::try_from(raw).unwrap();
        piano.level = Level::new(0).unwrap();
        let mut expected = raw;
        expected[1] = 0x80;
        assert_eq!(<[u8; 17]>::from(&piano), expected);
    }
}
