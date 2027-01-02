//! The Electro 7 settings body (`.ne7t`): 212 bytes, the schema version and two chunks.
//!
//! The first chunk is a length byte and three bytes whose content is not known. The
//! second is a length byte and 203 bytes; the menu settings fill its first 17 and the
//! rest is zero.
//!
//! Placements come from one menu setting changed on the panel of one Electro 7 at OS
//! 1.14, then the settings read back. A menu choice is stored as a number, and the
//! fields keep that number: no position is named here.

use crate::cbin::Cbin;
use crate::components::Selector;
use crate::error::Error;
use crate::fields::Unit;
use crate::types::{OrUnknown, RangedU8, TwosComplement};
use std::io::{Read, Seek};

pub const FORMAT: &str = "ne7t";
/// Schema versions whose field offsets have been validated, stored ×100.
pub const KNOWN_VERSIONS: &[u32] = &[301];
pub const BODY_LEN: usize = 212;
/// Each chunk's payload length, in body order. A file with any other is refused.
pub(super) const CHUNKS: [u8; 2] = [3, 203];

/// Half-step global transposition, `-6..=6`, with 0 shown as Off.
///
/// The panel sets both ends and Off. Confirmed on hardware. That it goes no further:
/// Reported by public documentation; not confirmed on hardware.
pub type GlobalTranspose = OrUnknown<TwosComplement<4, { Unit::Semitones.code() }, -6, 6>>;

/// Master tuning offset in cents, `-50..=50`.
///
/// The panel sets both ends and 0. Confirmed on hardware. That it goes no further:
/// Reported by public documentation; not confirmed on hardware.
pub type FineTune = OrUnknown<TwosComplement<8, { Unit::None.code() }, -50, 50>>;

/// A piano level offset in dB, `-6..=6`.
///
/// The panel sets both ends of each level. Confirmed on hardware. That it goes no
/// further: Reported by public documentation; not confirmed on hardware.
pub type ResonanceLevel = OrUnknown<TwosComplement<4, { Unit::Decibels.code() }, -6, 6>>;

/// A MIDI channel as the panel numbers it, `1..=16`, with 0 for off.
///
/// The global channel stores 1, 2, 16 and off so, and the aux keyboard channel 2 and off.
/// Confirmed on hardware. That both take every channel to 16 and none past it: Reported by
/// public documentation; not confirmed on hardware.
pub type MidiChannel = OrUnknown<RangedU8<16>>;

/// The 212-byte settings body.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates on
/// [`KNOWN_VERSIONS`] and refuses a chunk whose length byte is not the layout's. A stored
/// value past the panel's range is kept, and unclaimed bits survive a re-encode.
/// Changing one setting on the panel moves only the bits its field claims. Confirmed on
/// hardware.
#[drawbar_bits_derive::bitbody(212)]
pub struct Settings {
    /// The header's schema version again.
    /// Inferred from specimens; not confirmed on hardware.
    #[bits(0..=31)]
    #[read_only("the header holds this version too, and the two must agree")]
    pub version_echo: u32,

    // Confirmed on hardware.
    #[bits(72..=72)]
    pub memory_protect_enabled: bool,
    // Confirmed on hardware.
    #[bits(73..=76)]
    pub global_transpose: GlobalTranspose,
    // Confirmed on hardware.
    #[bits(77..=84)]
    pub fine_tune: FineTune,
    // Confirmed on hardware.
    #[bits(85..=86)]
    pub display_brightness: Selector<2>,
    // Confirmed on hardware.
    #[bits(87..=87)]
    pub led_brightness: Selector<1>,

    // Confirmed on hardware.
    #[bits(88..=92)]
    pub global_channel: MidiChannel,
    // Confirmed on hardware at channel 2 and off. That other channels store as
    // `global_channel` does: Inferred from specimens; not confirmed on hardware.
    #[bits(93..=97)]
    pub aux_kb_channel: MidiChannel,
    // Confirmed on hardware.
    #[bits(98..=99)]
    pub control_change_mode: Selector<2>,
    // Confirmed on hardware.
    #[bits(100..=101)]
    pub program_change_mode: Selector<2>,
    // Confirmed on hardware.
    #[bits(102..=103)]
    pub device_change_mode: Selector<2>,
    // Confirmed on hardware.
    #[bits(104..=104)]
    pub transpose_at: Selector<1>,
    // Confirmed on hardware.
    #[bits(106..=107)]
    pub output_velocity: Selector<2>,

    // Confirmed on hardware. ⚠️ Bit 108 may be this field's high bit; no menu value
    // captured set it.
    #[bits(109..=110)]
    pub sustain_pedal_type: Selector<2>,
    // Confirmed on hardware. ⚠️ Bit 114 may be this field's low bit; no menu value
    // captured set it.
    #[bits(111..=113)]
    pub foot_switch_type: Selector<3>,
    // Confirmed on hardware. ⚠️ Bit 114 may be this field's high bit; no menu value
    // captured set it.
    #[bits(115..=117)]
    pub switch_a: Selector<3>,
    // Confirmed on hardware for bit 121. ⚠️ Bit 120 was set in every capture, and bits
    // 118..=119 may be high bits no menu value captured set.
    #[bits(120..=121)]
    pub switch_b: Selector<2>,
    // Confirmed on hardware. ⚠️ Bit 122 may be this field's high bit; no menu value
    // captured set it.
    #[bits(123..=124)]
    pub expression_pedal_type: Selector<2>,
    // Confirmed on hardware. Panel gains 2 and 10 store 1 and 9.
    #[bits(125..=128)]
    pub expression_pedal_gain: RangedU8<15>,
    // Confirmed on hardware at one menu value, which set this bit. ⚠️ The field's
    // higher bits, up to bit 129, are not placed.
    #[bits(132..=132)]
    #[read_only("the file holds more of this setting than drawbar reads")]
    pub sustain_left_pedal: Selector<1>,
    // Confirmed on hardware at one menu value, which set this bit. ⚠️ The field's
    // higher bits, up to bit 137, are not placed.
    #[bits(140..=140)]
    #[read_only("the file holds more of this setting than drawbar reads")]
    pub sustain_right_pedal: Selector<1>,

    // Confirmed on hardware at the panel's +6 and -6 dB.
    #[bits(141..=144)]
    pub piano_pedal_noise_level: ResonanceLevel,
    // Confirmed on hardware.
    #[bits(145..=148)]
    pub piano_string_resonance: ResonanceLevel,
    // Confirmed on hardware.
    #[bits(195..=195)]
    pub piano_pedal_noise_enabled: bool,

    // Confirmed on hardware.
    #[bits(149..=149)]
    pub organ_trigger_point: Selector<1>,
    // Confirmed on hardware.
    #[bits(152..=153)]
    pub b3_perc_decay_slow: Selector<2>,
    // Confirmed on hardware.
    #[bits(154..=155)]
    pub b3_perc_decay_fast: Selector<2>,
    // Confirmed on hardware.
    #[bits(156..=157)]
    pub b3_perc_volume_normal: Selector<2>,
    // Confirmed on hardware.
    #[bits(158..=159)]
    pub b3_perc_volume_soft: Selector<2>,
    // Confirmed on hardware.
    #[bits(196..=197)]
    pub b3_key_click_level: Selector<2>,
    // Confirmed on hardware.
    #[bits(198..=198)]
    pub b3_key_bounce: bool,
    // Confirmed on hardware. ⚠️ Bits 204 and 207 may belong to this field; no menu
    // value captured set them.
    #[bits(205..=206)]
    pub b3_tonewheel_mode: Selector<2>,

    // Confirmed on hardware.
    #[bits(182..=183)]
    pub rotary_horn_speed: Selector<2>,
    // Confirmed on hardware.
    #[bits(184..=185)]
    pub rotary_rotor_speed: Selector<2>,
    // Confirmed on hardware.
    #[bits(186..=187)]
    pub rotary_horn_acceleration: Selector<2>,
    // Confirmed on hardware.
    #[bits(188..=189)]
    pub rotary_rotor_acceleration: Selector<2>,
    // Confirmed on hardware. ⚠️ The field has lower bits, from bit 192, that no menu
    // value captured set; their count is not known.
    #[bits(190..=191)]
    #[read_only("the file holds more of this setting than drawbar reads")]
    pub rotary_balance: Selector<2>,

    // Confirmed on hardware.
    #[bits(199..=199)]
    pub midi_type: Selector<1>,
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Settings>, Error> {
    super::read_chunked(reader, FORMAT, KNOWN_VERSIONS, &CHUNKS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::Packed;

    /// A settings body that is zero but for `(body byte, value)` pairs.
    fn settings(bytes: &[(usize, u8)]) -> Settings {
        let mut raw = [0u8; BODY_LEN];
        for &(at, byte) in bytes {
            raw[at] = byte;
        }
        Settings::try_from(raw).expect("every settings field decodes totally")
    }

    fn raw(settings: &Settings) -> [u8; BODY_LEN] {
        settings.into()
    }

    #[test]
    fn a_transpose_of_minus_six_stores_ten() {
        let down = settings(&[(9, 0b0101_0000)]);
        assert_eq!(down.global_transpose.known().unwrap(), -6);

        let mut up = settings(&[]);
        up.global_transpose = TwosComplement::new(6).unwrap().into();
        assert_eq!(raw(&up)[9], 0b0011_0000);
    }

    #[test]
    fn a_fine_tune_of_minus_fifty_cents_stores_206_across_two_bytes() {
        let flat = settings(&[(9, 0b0000_0110), (10, 0b0111_0000)]);
        assert_eq!(flat.fine_tune.known().unwrap(), -50);

        let mut sharp = settings(&[]);
        sharp.fine_tune = TwosComplement::new(50).unwrap().into();
        assert_eq!(raw(&sharp)[9..=10], [0b0000_0001, 0b1001_0000]);
    }

    #[test]
    fn a_string_resonance_of_minus_six_db_stores_ten() {
        let quiet = settings(&[(18, 0b0101_0000)]);
        assert_eq!(quiet.piano_string_resonance.known().unwrap(), -6);
        assert_eq!(quiet.piano_string_resonance.to_string(), "-6");
    }

    #[test]
    fn a_channel_stores_its_panel_number_and_off_stores_zero() {
        let sixteen = settings(&[(11, 0b1000_0000)]);
        assert_eq!(sixteen.global_channel.known().unwrap(), 16);
        assert_eq!(sixteen.aux_kb_channel.known().unwrap(), 0);

        let aux_two = settings(&[(12, 0b1000_0000)]);
        assert_eq!(aux_two.global_channel.known().unwrap(), 0);
        assert_eq!(aux_two.aux_kb_channel.known().unwrap(), 2);
    }

    /// Each bounded field with the ends of the panel's range.
    const BOUNDED: [(&str, i64, i64); 6] = [
        ("global_transpose", -6, 6),
        ("fine_tune", -50, 50),
        ("global_channel", 0, 16),
        ("aux_kb_channel", 0, 16),
        ("piano_pedal_noise_level", -6, 6),
        ("piano_string_resonance", -6, 6),
    ];

    fn shown(settings: &Settings, path: &str) -> String {
        let mut fields = settings.field_values().into_iter();
        fields.find(|field| field.name == path).unwrap().value
    }

    #[test]
    fn the_version_echo_reads_but_is_not_set() {
        let mut settings = settings(&[(3, 45)]);
        let before = raw(&settings);
        assert_eq!(shown(&settings, "version_echo"), "45");
        let why = settings.set_field("version_echo", "57").unwrap_err();
        assert!(why.to_string().contains("is read only"), "{why}");
        assert_eq!(raw(&settings), before);
    }

    /// Every bit set, those of the fields' unread parts among them.
    #[test]
    fn a_setting_drawbar_reads_part_of_is_not_set() {
        let raw_in = [0xffu8; BODY_LEN];
        let mut settings = Settings::try_from(raw_in).unwrap();
        for (path, held) in [
            ("sustain_left_pedal", "1"),
            ("sustain_right_pedal", "1"),
            ("rotary_balance", "3"),
        ] {
            assert_eq!(shown(&settings, path), held, "{path}");
            let why = settings.set_field(path, "0").expect_err(path);
            assert!(why.to_string().contains("is read only"), "{why}");
        }
        assert_eq!(raw(&settings), raw_in);
    }

    #[test]
    fn a_setting_takes_the_panels_range_and_refuses_one_step_past_it() {
        for (path, low, high) in BOUNDED {
            let mut settings = settings(&[]);
            for end in [low, high] {
                settings.set_field(path, &end.to_string()).unwrap();
                assert_eq!(shown(&settings, path), end.to_string(), "{path}");
            }
            for past in [low - 1, high + 1] {
                let refused = settings.set_field(path, &past.to_string()).unwrap_err();
                assert_eq!(
                    refused.to_string(),
                    format!("\"{past}\" is not a value of {path} (accepts {low} .. {high})"),
                );
                assert_eq!(shown(&settings, path), high.to_string(), "{path}");
            }
        }
    }

    #[test]
    fn a_stored_value_past_the_panels_range_is_shown_and_survives_an_unrelated_edit() {
        let raw_in = raw(&settings(&[
            (9, 0b0011_1001),
            (10, 0b1001_1000),
            (11, 0b1000_1111),
            (12, 0b1100_0000),
            (17, 0b0000_0100),
            (18, 0b0100_0000),
        ]));
        let mut held = Settings::try_from(raw_in).unwrap();
        for (path, value) in [
            ("global_transpose", "unknown (7)"),
            ("fine_tune", "unknown (51)"),
            ("global_channel", "unknown (17)"),
            ("aux_kb_channel", "unknown (31)"),
            ("piano_pedal_noise_level", "unknown (8)"),
            ("piano_string_resonance", "unknown (8)"),
        ] {
            assert_eq!(shown(&held, path), value, "{path}");
            held.set_field(path, value).unwrap();
        }
        assert!(held.global_channel.is_unknown());
        assert_eq!(held.global_channel.known(), None);

        held.set_field("memory_protect_enabled", "true").unwrap();
        let mut expected = raw_in;
        expected[9] |= 0b1000_0000;
        assert_eq!(raw(&held), expected);
    }

    #[test]
    fn every_stored_pattern_of_a_bounded_setting_re_encodes_to_itself() {
        for bits in 0..16 {
            let value = GlobalTranspose::from_bits(bits).unwrap();
            assert_eq!(value.to_bits(), bits, "{value:?}");
        }
        for bits in 0..32 {
            let value = MidiChannel::from_bits(bits).unwrap();
            assert_eq!(value.to_bits(), bits, "{value:?}");
        }
        for bits in 0..256 {
            let value = FineTune::from_bits(bits).unwrap();
            assert_eq!(value.to_bits(), bits, "{value:?}");
        }
    }

    #[test]
    fn an_edit_leaves_the_chunk_lengths_and_unclaimed_bits_alone() {
        let raw_in = [0xffu8; BODY_LEN];
        let mut edited = Settings::try_from(raw_in).unwrap();
        edited.switch_b = Selector::from_bits(0).unwrap();

        let mut expected = raw_in;
        expected[15] = 0b0011_1111;
        assert_eq!(raw(&edited), expected);
    }
}
