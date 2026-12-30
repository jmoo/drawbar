//! The synth section of an Electro 7 program: its header chunk and its data chunk.

use super::{OctaveShift, TwosComplement};
use crate::components::{
    AnalogWaveAElectro7, AnalogWaveBElectro7, Frequency, Level, PitchBendRangeElectro7, Rate,
    SampleRef, Selector, Time,
};
use crate::fields::Unit;
use crate::types::{RangedU16, RangedU8};

#[drawbar_bits_derive::bitbody(17)]
pub struct SynthHeader {
    // Confirmed on hardware.
    #[bits(8..=8)]
    pub enabled: bool,
    // Confirmed on hardware.
    #[bits(9..=15)]
    pub level: Level,
    // The wheel controls the synth's level. Confirmed on hardware by comparing stored
    // programs.
    #[bits(17..=17)]
    pub level_on_wheel_enabled: bool,
    // Inferred from specimens; not confirmed on hardware.
    #[bits(18..=19)]
    pub kb_zone: Selector<2>,
    // Confirmed on hardware: the controller's ends store -6 and +6.
    #[bits(20..=23)]
    pub octave_shift: OctaveShift,
    // Confirmed on hardware.
    #[bits(24..=24)]
    pub sustain_pedal_enabled: bool,
    // Confirmed on hardware by comparing stored programs.
    #[bits(25..=25)]
    pub pitch_stick_enabled: bool,
    /// In semitones. Confirmed on hardware at 2 and 12 by comparing stored programs; the
    /// other ranges are inferred from the order the manual lists them in.
    #[bits(26..=29)]
    pub pitch_bend_range: PitchBendRangeElectro7,
}

/// The synth's 67-byte data chunk.
///
/// The sample, analog and FM engines each keep their own fields here, and a mode change
/// leaves the other engines' values in place.
#[drawbar_bits_derive::bitbody(67)]
pub struct SynthData {
    // Confirmed on hardware for the low bit; the high bit is inferred from specimens.
    #[bits(8..=9)]
    pub mode: Selector<2>,
    // Confirmed on hardware.
    #[bits(10..=11)]
    pub voice_mode: RangedU8<2>,
    // Confirmed on hardware.
    #[bits(12..=13)]
    pub glide: RangedU8<3>,
    // Confirmed on hardware.
    #[bits(15..=15)]
    pub vibrato_enabled: bool,
    // Confirmed on hardware.
    #[bits(16..=22)]
    pub vibrato_rate: Rate,
    // Confirmed on hardware: the control's full scale stores 50.
    #[bits(23..=28)]
    pub vibrato_amount: RangedU8<50>,
    // Confirmed on hardware: the control's full scale stores 30.
    #[bits(31..=35)]
    pub vibrato_delay: RangedU8<30>,
    // Confirmed on hardware.
    #[bits(36..=37)]
    pub unison: RangedU8<3>,
    /// A position in the instrument's sample library, not an identity: use
    /// [`sample_id`](Self::sample_id) to resolve the dependency.
    // Confirmed on hardware for values 0 and 1; the width is inferred from specimens.
    #[bits(42..=53)]
    #[read_only("sample_id names the sample at this position, and the two must agree")]
    pub sample_number: RangedU16<4095>,
    /// The sample (`.nsmp`) this program depends on: the
    /// [`library_id`](crate::components::library_id) of its name.
    // Confirmed on hardware.
    #[bits(54..=85)]
    #[read_only("sample_number is this sample's position, and the two must agree")]
    pub sample_id: SampleRef,
    // Confirmed on hardware for the low bit; the other two are inferred from specimens.
    #[bits(89..=91)]
    pub analog_a_waveform: AnalogWaveAElectro7,
    // Confirmed on hardware: the control's full scale stores 30.
    #[bits(94..=98)]
    pub analog_b_detune: RangedU8<30>,
    // Confirmed on hardware at the control's ends and center, -24 and +24.
    #[bits(99..=105)]
    pub analog_b_semi: TwosComplement<7, { Unit::Semitones.code() }, -24, 24>,
    // Confirmed on hardware for the middle bit; the other two are inferred from specimens.
    #[bits(109..=111)]
    pub analog_b_waveform: AnalogWaveBElectro7,
    // Confirmed on hardware.
    #[bits(119..=119)]
    pub filter_enabled: bool,
    // Confirmed on hardware.
    #[bits(120..=126)]
    pub filter_freq: Frequency,
    // Confirmed on hardware.
    #[bits(129..=135)]
    pub filter_resonance: Level,
    // Confirmed on hardware for the low bit; the high bit is inferred from specimens.
    #[bits(137..=138)]
    pub filter_track: Selector<2>,
    // Confirmed on hardware.
    #[bits(144..=145)]
    pub filter_drive: Selector<2>,
    // Confirmed on hardware. The control's ends are -15 and +15.
    #[bits(152..=156)]
    pub fm_balance: TwosComplement<5, { Unit::None.code() }, -15, 15>,
    // Confirmed on hardware.
    #[bits(164..=170)]
    pub fm_body_env_amount: Level,
    // Confirmed on hardware: the control's full scale stores 14.
    #[bits(187..=190)]
    pub fm_feedback: RangedU8<14>,
    // Confirmed on hardware.
    #[bits(196..=202)]
    pub amp_env_attack: Time,
    // Confirmed on hardware.
    #[bits(203..=209)]
    pub amp_env_decay: Time,
    // Confirmed on hardware.
    #[bits(210..=216)]
    pub amp_env_sustain: Level,
    // Confirmed on hardware.
    #[bits(217..=223)]
    pub amp_env_release: Time,
    // Confirmed on hardware.
    #[bits(224..=225)]
    pub dynamics: RangedU8<3>,
    // Confirmed on hardware.
    #[bits(226..=232)]
    pub filter_fm_env_attack: Time,
    // Confirmed on hardware.
    #[bits(233..=239)]
    pub filter_fm_env_decay: Time,
    // Confirmed on hardware.
    #[bits(240..=246)]
    pub filter_fm_env_sustain: Level,
    // Confirmed on hardware.
    #[bits(247..=253)]
    pub filter_fm_env_release: Time,
    // Confirmed on hardware.
    #[bits(254..=260)]
    pub filter_env_amount: Level,
    // Confirmed on hardware.
    #[bits(262..=262)]
    pub filter_fm_env_velocity_enabled: bool,
    // Confirmed on hardware for the low two bits; the high two are inferred from specimens.
    #[bits(273..=276)]
    pub fm_body_partial: Selector<4>,
    // Confirmed on hardware for the low two bits; the high four are inferred from specimens.
    #[bits(278..=283)]
    pub fm_spectra_partial: Selector<6>,
    // Confirmed on hardware at the control's ends and center, -20 and +20.
    #[bits(304..=310)]
    pub analog_b_level: TwosComplement<7, { Unit::None.code() }, -20, 20>,
}

// Binary literals are grouped at field boundaries.
#[cfg(test)]
#[allow(clippy::unusual_byte_groupings)]
mod tests {
    use super::*;

    fn header(edit: impl FnOnce(&mut [u8; 17])) -> SynthHeader {
        let mut raw = [0u8; 17];
        raw[0] = 16;
        edit(&mut raw);
        SynthHeader::try_from(raw).expect("every header field holds a value in its range")
    }

    fn data(edit: impl FnOnce(&mut [u8; 67])) -> SynthData {
        let mut raw = [0u8; 67];
        raw[0] = 66;
        edit(&mut raw);
        SynthData::try_from(raw).expect("every data field holds a value in its range")
    }

    #[test]
    fn the_header_byte_after_the_length_holds_the_switch_then_the_level() {
        let synth = header(|raw| raw[1] = 0b1_1000000);
        assert!(synth.enabled);
        assert_eq!(synth.level, 64);

        let synth = header(|raw| raw[1] = 0b0_1111111);
        assert!(!synth.enabled);
        assert_eq!(synth.level, 127);
    }

    #[test]
    fn the_octave_shift_reads_its_nibble_as_twos_complement() {
        // Zone 1 beside it, as the instrument held while it stored -6 and +6.
        assert_eq!(header(|raw| raw[2] = 0b00_01_1010).octave_shift, -6i8);
        assert_eq!(header(|raw| raw[2] = 0b00_01_0110).octave_shift, 6i8);
        assert_eq!(header(|raw| raw[2] = 0b00_01_1010).kb_zone, 1);
        assert_eq!(header(|raw| raw[2] = 0b00_10_1111).kb_zone, 2);
    }

    #[test]
    fn the_sustain_pedal_switch_is_the_top_bit_of_the_fourth_byte() {
        assert!(header(|raw| raw[3] = 0x80).sustain_pedal_enabled);
        assert!(!header(|raw| raw[3] = 0x00).sustain_pedal_enabled);
    }

    #[test]
    fn the_pitch_stick_switch_and_bend_range_follow_the_sustain_switch() {
        let synth = header(|raw| raw[3] = 0b0_1_0111_00);
        assert!(synth.pitch_stick_enabled);
        assert_eq!(synth.pitch_bend_range.to_string(), "12");
        assert!(!header(|raw| raw[3] = 0b0_0_0001_00).pitch_stick_enabled);
    }

    #[test]
    fn the_bend_range_reads_and_sets_in_semitones_and_keeps_every_stored_position() {
        let semitones = ["1", "2", "3", "4", "5", "7", "10", "12", "-12/+2", "-24/+2"];
        for stored in 0u8..16 {
            let synth = header(|raw| raw[3] = stored << 2);
            let raw: [u8; 17] = (&synth).into();
            assert_eq!(raw[3], stored << 2);
            let value = synth
                .fields()
                .into_iter()
                .find(|field| field.path == "pitch_bend_range")
                .unwrap()
                .value;
            match semitones.get(usize::from(stored)) {
                Some(named) => assert_eq!(value, *named),
                None => assert_eq!(value, format!("unknown ({stored})")),
            }
            let mut set = header(|_| ());
            set.set_field("pitch_bend_range", &value).unwrap();
            let raw: [u8; 17] = (&set).into();
            assert_eq!(raw[3], stored << 2, "{value}");
        }
        assert!(header(|_| ()).set_field("pitch_bend_range", "6").is_err());
    }

    #[test]
    fn the_wheel_switch_sits_before_the_zone() {
        assert!(header(|raw| raw[2] = 0b0_1_00_0000).level_on_wheel_enabled);
        assert!(!header(|raw| raw[2] = 0b0_0_11_0000).level_on_wheel_enabled);
    }

    #[test]
    fn mode_voice_mode_glide_and_the_vibrato_switch_share_one_byte() {
        let synth = data(|raw| raw[1] = 0b10_01_11_0_1);
        assert_eq!(synth.mode, 2);
        assert_eq!(synth.voice_mode, 1);
        assert_eq!(synth.glide, 3);
        assert!(synth.vibrato_enabled);
    }

    #[test]
    fn the_vibrato_fields_pack_across_three_bytes() {
        // Rate 127, amount 50, two clear bits, delay 30, unison 2, two clear bits.
        let synth =
            data(|raw| raw[2..5].copy_from_slice(&[0b1111111_1, 0b10010_00_1, 0b1110_10_00]));
        assert_eq!(synth.vibrato_rate, 127);
        assert_eq!(synth.vibrato_amount, 50);
        assert_eq!(synth.vibrato_delay, 30);
        assert_eq!(synth.unison, 2);
    }

    #[test]
    fn the_sample_number_and_id_are_split_at_the_twelfth_bit() {
        // Number 1600 = 0x640 in bits 42..=53, then the id 0x1234_5678.
        let synth = data(|raw| {
            raw[5..11].copy_from_slice(&[
                0b00_011001,
                0b000000_00,
                0b01001000,
                0b11010001,
                0b01011001,
                0b111000_00,
            ]);
        });
        assert_eq!(synth.sample_number, 1600);
        assert_eq!(synth.sample_id, 0x1234_5678);
    }

    #[test]
    fn a_first_oscillator_waveform_past_pulse_10_has_no_name_and_is_kept() {
        for stored in 5u8..8 {
            let mut synth = data(|raw| raw[11] = stored << 4);
            let value = format!("unknown ({stored})");
            assert_eq!(synth.analog_a_waveform.to_string(), value);
            synth.set_field("analog_b_detune", "30").unwrap();
            assert_eq!(synth.analog_a_waveform.raw(), stored);

            let mut set = data(|_| ());
            set.set_field("analog_a_waveform", &value).unwrap();
            let raw: [u8; 67] = (&set).into();
            assert_eq!(raw[11], stored << 4);
        }
        for name in ["Super Saw", "SuperSaw"] {
            let why = data(|_| ()).set_field("analog_a_waveform", name);
            assert!(why.is_err(), "{name} was accepted");
        }
    }

    #[test]
    fn a_negative_semitone_offset_stays_the_raw_twos_complement_value() {
        // Detune 30 in bits 94..=98, then -24 as 0b1101000 in bits 99..=105.
        let synth =
            data(|raw| raw[11..14].copy_from_slice(&[0b000000_11, 0b110_11010, 0b00_000000]));
        assert_eq!(synth.analog_b_detune, 30);
        assert_eq!(synth.analog_b_semi, -24);
    }

    #[test]
    fn a_negative_fm_balance_reads_signed() {
        // -15 as 0b10001 in bits 152..=156.
        assert_eq!(data(|raw| raw[19] = 0b10001_000).fm_balance, -15);
        assert_eq!(data(|raw| raw[19] = 0b01111_000).fm_balance, 15);
    }

    #[test]
    fn a_negative_oscillator_b_level_stays_the_raw_twos_complement_value() {
        // -20 as 0b1101100 in bits 304..=310; the bit after it is not the field's.
        assert_eq!(data(|raw| raw[38] = 0b1101100_1).analog_b_level, -20);
        assert_eq!(data(|raw| raw[38] = 0b0010100_0).analog_b_level, 20);
    }

    #[test]
    fn a_value_past_the_controls_full_scale_is_refused() {
        let refused = |edit: fn(&mut [u8; 67])| {
            let mut raw = [0u8; 67];
            edit(&mut raw);
            SynthData::try_from(raw).is_err()
        };
        assert!(refused(|raw| raw[1] = 0b00_11_00_0_0), "voice mode 3");
        assert!(
            refused(|raw| raw[2..4].copy_from_slice(&[0b0000000_1, 0b10011_000])),
            "vibrato amount 51"
        );
        assert!(
            refused(|raw| raw[3..5].copy_from_slice(&[0b0000000_1, 0b1111_0000])),
            "vibrato delay 31"
        );
        assert!(
            refused(|raw| raw[11..13].copy_from_slice(&[0b000000_11, 0b111_00000])),
            "B detune 31"
        );
        assert!(refused(|raw| raw[19] = 0b10000_000), "FM balance -16");
        assert!(refused(|raw| raw[23] = 0b000_1111_0), "FM feedback 15");
        assert!(refused(|raw| raw[38] = 0b0010101_0), "B level 21");
        assert!(TwosComplement::<7, { Unit::Semitones.code() }, -24, 24>::new(25).is_err());
    }

    #[test]
    fn the_filter_switch_leads_its_frequency() {
        let synth =
            data(|raw| raw[14..17].copy_from_slice(&[0b0000000_1, 0b1000010_0, 0b0_1111111]));
        assert!(synth.filter_enabled);
        assert_eq!(synth.filter_freq, 66);
        assert_eq!(synth.filter_resonance, 127);
    }

    #[test]
    fn the_two_envelopes_sit_either_side_of_dynamics() {
        // Bits 196..=260: amp 35/67/127/55, dynamics 1, filter-FM 31/86/107/60, amount 24.
        let synth = data(|raw| {
            raw[24..33].copy_from_slice(&[
                0b0000_0100,
                0b011_10000,
                0b11_111111,
                0b1_0110111,
                0b01_001111,
                0b1_1010110,
                0b1101011_0,
                0b111100_00,
                0b11000_000,
            ]);
        });
        assert_eq!(synth.amp_env_attack, 35);
        assert_eq!(synth.amp_env_decay, 67);
        assert_eq!(synth.amp_env_sustain, 127);
        assert_eq!(synth.amp_env_release, 55);
        assert_eq!(synth.dynamics, 1);
        assert_eq!(synth.filter_fm_env_attack, 31);
        assert_eq!(synth.filter_fm_env_decay, 86);
        assert_eq!(synth.filter_fm_env_sustain, 107);
        assert_eq!(synth.filter_fm_env_release, 60);
        assert_eq!(synth.filter_env_amount, 24);
    }

    #[test]
    fn the_fm_partials_are_the_later_pair_not_the_copies_before_the_envelopes() {
        // Body partial 15 in bits 273..=276, a clear bit, spectra partial 37 in 278..=283.
        let synth = data(|raw| raw[34..36].copy_from_slice(&[0b0_1111_0_10, 0b0101_0000]));
        assert_eq!(synth.fm_body_partial, 15);
        assert_eq!(synth.fm_spectra_partial, 37);
        let copies = data(|raw| raw[20] = 0b1111_0000);
        assert_eq!(copies.fm_body_partial, 0);
    }

    #[test]
    fn writing_a_field_leaves_the_bits_around_it_alone() {
        // Feedback 14 in bits 187..=190, between unclaimed bits that are all set.
        let mut raw = [0u8; 67];
        raw[0] = 66;
        raw[22] = 0xff;
        raw[23] = 0b111_1110_1;
        raw[24] = 0b1111_0000;
        let mut synth = SynthData::try_from(raw).unwrap();
        synth.fm_feedback = RangedU8::new(0).unwrap();
        let mut expected = raw;
        expected[23] = 0b111_0000_1;
        assert_eq!(<[u8; 67]>::from(&synth), expected);
    }
}
