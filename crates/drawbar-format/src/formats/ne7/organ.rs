//! The organ section of an Electro 7 program: its header chunk and the two octave and two drawbar chunks.
//!
//! The drawbars are not stored per organ model: every model plays the same two sets.

use super::OctaveShift;
use crate::components::{
    Drawbar, Level, PercussionDecayElectro7, PercussionHarmonicElectro7, PercussionVolumeElectro7,
    Selector,
};
use crate::types::{OrUnknown, RangedU8};

#[drawbar_bits_derive::bitbody(17)]
pub struct OrganHeader {
    // Confirmed on hardware.
    #[bits(8..=8)]
    pub enabled: bool,
    // Confirmed on hardware.
    #[bits(9..=11)]
    pub model: OrUnknown<RangedU8<5>>,
    // Confirmed on hardware.
    #[bits(12..=18)]
    pub level: Level,
    // Inferred from specimens; not confirmed on hardware. The two bits before it never
    // vary and may belong to it.
    #[bits(21..=22)]
    pub kb_zone: Selector<2>,
    // Confirmed on hardware.
    #[bits(23..=23)]
    pub sustain_pedal_enabled: bool,
    // Confirmed on hardware.
    #[bits(24..=24)]
    pub swell_pedal_enabled: bool,
    /// One control writes the three vibrato types together, each scaled to its own
    /// count of positions: six, three and four. Confirmed on hardware. Which model
    /// plays which is inferred from specimens: `model` 0, 1 and 2 in this order.
    #[bits(28..=30)]
    pub b3_vib_type: OrUnknown<RangedU8<5>>,
    // Confirmed on hardware.
    #[bits(31..=33)]
    pub vox_vib_type: OrUnknown<RangedU8<2>>,
    // Confirmed on hardware.
    #[bits(34..=36)]
    pub farfisa_vib_type: OrUnknown<RangedU8<3>>,
    // Confirmed on hardware. The bit after it is unexplained, and the two may be one
    // selector.
    #[bits(37..=37)]
    pub vib_deep_enabled: bool,
    // Confirmed on hardware. The bits after it never vary and may belong to it.
    #[bits(42..=42)]
    pub percussion_poly_enabled: bool,
}

/// The 12-byte chunk that follows the organ's effects, placed twice: one per drawbar set.
///
/// Confirmed on hardware for the first set; the second is inferred from specimens to
/// repeat the layout.
#[drawbar_bits_derive::bitbody(12)]
pub struct OrganOctaves {
    // Two's complement. Confirmed on hardware for the upper three bits; the low bit is
    // inferred from specimens.
    #[bits(8..=11)]
    pub octave_shift: OctaveShift,
}

/// The 17-byte drawbar chunk, placed twice: the panel holds two drawbar sets.
///
/// Confirmed on hardware for the first set; the second is inferred from specimens to
/// repeat the layout.
#[drawbar_bits_derive::bitbody(17)]
pub struct OrganDrawbars {
    // Confirmed on hardware.
    #[bits(8..=11)]
    pub drawbar_1: Drawbar,
    // Confirmed on hardware.
    #[bits(12..=15)]
    pub drawbar_2: Drawbar,
    // Confirmed on hardware.
    #[bits(16..=19)]
    pub drawbar_3: Drawbar,
    // Confirmed on hardware.
    #[bits(20..=23)]
    pub drawbar_4: Drawbar,
    // Confirmed on hardware.
    #[bits(24..=27)]
    pub drawbar_5: Drawbar,
    // Confirmed on hardware.
    #[bits(28..=31)]
    pub drawbar_6: Drawbar,
    // Confirmed on hardware.
    #[bits(32..=35)]
    pub drawbar_7: Drawbar,
    // Confirmed on hardware.
    #[bits(36..=39)]
    pub drawbar_8: Drawbar,
    // Confirmed on hardware.
    #[bits(40..=43)]
    pub drawbar_9: Drawbar,
    // Confirmed on hardware.
    #[bits(44..=44)]
    pub vib_chorus_enabled: bool,
    // Confirmed on hardware.
    #[bits(45..=45)]
    pub percussion_enabled: bool,
    // Confirmed on hardware.
    #[bits(46..=46)]
    pub percussion_harmonic: PercussionHarmonicElectro7,
    // Confirmed on hardware.
    #[bits(47..=47)]
    pub percussion_decay: PercussionDecayElectro7,
    // Confirmed on hardware. The bits after it never vary and may belong to it.
    #[bits(48..=48)]
    pub percussion_volume: PercussionVolumeElectro7,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(payload: &[(usize, u8)]) -> OrganHeader {
        let mut raw = [0u8; 17];
        raw[0] = 0x10;
        for &(byte, value) in payload {
            raw[byte] = value;
        }
        OrganHeader::try_from(raw).expect("every field holds a value in its range")
    }

    #[test]
    fn the_header_opens_with_enable_model_and_level() {
        let organ = header(&[(1, 0b1101_1111), (2, 0b1110_0000)]);
        assert!(organ.enabled);
        assert_eq!(organ.model, 5);
        assert_eq!(organ.level, 127);

        let organ = header(&[(1, 0b0001_1000)]);
        assert!(!organ.enabled);
        assert_eq!(organ.model, 1);
        assert_eq!(organ.level, 64);
    }

    #[test]
    fn the_pedal_switches_straddle_a_byte_boundary() {
        let organ = header(&[(2, 0b0000_0101)]);
        assert_eq!(organ.kb_zone.raw(), 2);
        assert!(organ.sustain_pedal_enabled);
        assert!(!organ.swell_pedal_enabled);

        let organ = header(&[(2, 0b0000_0010), (3, 0b1000_0000)]);
        assert_eq!(organ.kb_zone.raw(), 1);
        assert!(!organ.sustain_pedal_enabled);
        assert!(organ.swell_pedal_enabled);
    }

    #[test]
    fn each_vibrato_type_keeps_its_own_three_bits() {
        let organ = header(&[(3, 0b0000_1010), (4, 0b1001_1000)]);
        assert_eq!(organ.b3_vib_type, 5);
        assert_eq!(organ.vox_vib_type, 2);
        assert_eq!(organ.farfisa_vib_type, 3);
        assert!(!organ.vib_deep_enabled);
        assert!(!organ.percussion_poly_enabled);

        let organ = header(&[(4, 0b0000_0100), (5, 0b0010_0000)]);
        assert!(organ.vib_deep_enabled);
        assert!(organ.percussion_poly_enabled);
    }

    #[test]
    fn a_position_past_its_controls_count_reads_as_unknown() {
        // Model 6 in bits 9..=11, then the three vibrato types at 6, 3 and 4.
        let organ = header(&[(1, 0b0110_0000), (3, 0b0000_1100), (4, 0b1110_0000)]);
        assert_eq!(organ.model.to_string(), "unknown (6)");
        assert_eq!(organ.level, 0);
        assert_eq!(organ.b3_vib_type.to_string(), "unknown (6)");
        assert_eq!(organ.vox_vib_type.to_string(), "unknown (3)");
        assert_eq!(organ.farfisa_vib_type.to_string(), "unknown (4)");
    }

    #[test]
    fn an_octave_shift_is_a_twos_complement_nibble_within_six_octaves() {
        let shift = |nibble: u8| {
            let mut raw = [0u8; 12];
            raw[0] = 0x0b;
            raw[1] = nibble << 4;
            OrganOctaves::try_from(raw).unwrap().octave_shift
        };
        for (nibble, octaves) in [(0x0, 0i8), (0x1, 1), (0x6, 6), (0xa, -6), (0xf, -1)] {
            assert_eq!(shift(nibble), octaves, "stored {nibble}");
        }
        for nibble in [0x7, 0x8, 0x9] {
            assert_eq!(shift(nibble).to_string(), format!("unknown ({nibble})"));
        }
    }

    #[test]
    fn nine_drawbars_fill_nine_nibbles_then_the_switches() {
        let mut raw = [0u8; 17];
        raw[0] = 0x10;
        raw[1..7].copy_from_slice(&[0x88, 0x80, 0x04, 0x00, 0x35, 0x80]);
        let set = OrganDrawbars::try_from(raw).unwrap();
        let bars = [
            set.drawbar_1,
            set.drawbar_2,
            set.drawbar_3,
            set.drawbar_4,
            set.drawbar_5,
            set.drawbar_6,
            set.drawbar_7,
            set.drawbar_8,
            set.drawbar_9,
        ]
        .map(|bar| bar.raw());
        assert_eq!(bars, [8, 8, 8, 0, 0, 4, 0, 0, 3]);
        assert!(!set.vib_chorus_enabled);
        assert!(set.percussion_enabled);
        assert_eq!(set.percussion_harmonic.raw(), 0);
        assert_eq!(set.percussion_decay.raw(), 1);
        assert_eq!(set.percussion_volume.raw(), 1);
    }

    #[test]
    fn pulling_a_drawbar_changes_only_its_nibble() {
        let mut raw = [0xffu8; 17];
        raw[3] = 0xf0;
        let mut set = OrganDrawbars::try_from(raw).unwrap();
        set.drawbar_6 = Drawbar::new(8).unwrap();
        raw[3] = 0xf8;
        assert_eq!(<[u8; 17]>::from(&set), raw);
    }
}
