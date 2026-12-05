//! The Electro 7 settings body (`.ne7t`): 212 bytes, the schema version and two chunks.
//!
//! The first chunk is a length byte and three bytes whose content is not known. The
//! second is a length byte and 203 bytes; the menu settings fill its first 17 and the
//! rest is zero.
//!
//! Placements come from one menu setting changed on the panel of one Electro 7 at OS
//! 1.14, then the settings read back. A menu choice is stored as a number, and the
//! fields keep that number: no position is named here.

use crate::bits::Packed;
use crate::cbin::Cbin;
use crate::components::Selector;
use crate::error::{Error, ParseError};
use crate::fields::{ControlKind, Unit};
use crate::types::RangedU8;
use std::convert::Infallible;
use std::fmt::{self, Debug, Display, Formatter};
use std::io::{Read, Seek};

pub const FORMAT: &str = "ne7t";
/// Schema versions whose field offsets have been validated, stored ×100.
pub const KNOWN_VERSIONS: &[u32] = &[301];
pub const BODY_LEN: usize = 212;

/// A signed value stored in `BITS`-bit two's complement, reading in `UNIT`.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TwosComplement<const BITS: u32, const UNIT: u8> {
    inner: i8,
}

impl<const BITS: u32, const UNIT: u8> TwosComplement<BITS, UNIT> {
    const VALID: () = assert!(BITS > 0 && BITS <= 8, "the value must fit in an i8");
    pub const MIN: i8 = {
        let () = Self::VALID;
        (-1i16 << (BITS - 1)) as i8
    };
    pub const MAX: i8 = -(Self::MIN + 1);

    pub fn new(value: i8) -> Result<Self, ParseError> {
        if value < Self::MIN || value > Self::MAX {
            return Err(ParseError::OutOfBounds {
                value: format!("{value}"),
                bound: format!("{}..={}", Self::MIN, Self::MAX),
            });
        }
        Ok(TwosComplement { inner: value })
    }

    pub fn inner(&self) -> i8 {
        self.inner
    }
}

impl<const BITS: u32, const UNIT: u8> Packed for TwosComplement<BITS, UNIT> {
    const MAX_BITS: u32 = {
        let () = Self::VALID;
        BITS
    };
    const CONTROL: ControlKind = ControlKind::Shift(Unit::expect_code(UNIT));
    type Error = Infallible;

    fn from_bits(bits: u64) -> Result<Self, Infallible> {
        let unused = u8::BITS - BITS;
        Ok(TwosComplement {
            inner: ((bits as u8) << unused) as i8 >> unused,
        })
    }

    fn to_bits(&self) -> u64 {
        u64::from(self.inner as u8 & (u8::MAX >> (u8::BITS - BITS)))
    }
}

impl<const BITS: u32, const UNIT: u8> Debug for TwosComplement<BITS, UNIT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8> Display for TwosComplement<BITS, UNIT> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:+}", self.inner)
    }
}

impl<const BITS: u32, const UNIT: u8> PartialEq<i8> for TwosComplement<BITS, UNIT> {
    fn eq(&self, other: &i8) -> bool {
        self.inner == *other
    }
}

/// Half-step global transposition. The panel offers `-6..=6` and shows 0 as Off.
pub type GlobalTranspose = TwosComplement<4, { Unit::Semitones.code() }>;

/// Master tuning offset in cents. The panel offers `-50..=50`.
pub type FineTune = TwosComplement<8, { Unit::None.code() }>;

/// Piano string-resonance level in dB. The panel offers `-6..=6`.
pub type ResonanceLevel = TwosComplement<4, { Unit::Decibels.code() }>;

/// A MIDI channel as the panel numbers it, `1..=16`, with 0 for off.
pub type MidiChannel = RangedU8<31>;

/// The 212-byte settings body.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates on
/// [`KNOWN_VERSIONS`], and range-checks every field; unclaimed bits survive a re-encode.
/// Changing one setting on the panel moves only the bits its field claims. Confirmed on
/// hardware.
#[drawbar_bits_derive::bitbody(212)]
pub struct Settings {
    /// The header's schema version again.
    /// Inferred from specimens; not confirmed on hardware.
    #[bits(0..=31)]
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
    pub sustain_left_pedal: Selector<1>,
    // Confirmed on hardware at one menu value, which set this bit alone. ⚠️ The field
    // has lower bits, and neither they nor its higher bits are placed.
    #[bits(134..=134)]
    pub sustain_middle_pedal: Selector<1>,
    // Confirmed on hardware at one menu value, which set this bit. ⚠️ The field's
    // higher bits, up to bit 137, are not placed.
    #[bits(140..=140)]
    pub sustain_right_pedal: Selector<1>,

    // Confirmed on hardware. Panel +6 and -6 dB store 6 and 10; no capture set an odd
    // value.
    #[bits(141..=144)]
    pub piano_pedal_noise_level: RangedU8<15>,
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
    pub rotary_balance: Selector<2>,

    // Confirmed on hardware.
    #[bits(199..=199)]
    pub midi_type: Selector<1>,
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Settings>, Error> {
    crate::formats::read_known(reader, FORMAT, KNOWN_VERSIONS)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(down.global_transpose, -6);

        let mut up = settings(&[]);
        up.global_transpose = GlobalTranspose::new(6).unwrap();
        assert_eq!(raw(&up)[9], 0b0011_0000);
    }

    #[test]
    fn a_fine_tune_of_minus_fifty_cents_stores_206_across_two_bytes() {
        let flat = settings(&[(9, 0b0000_0110), (10, 0b0111_0000)]);
        assert_eq!(flat.fine_tune, -50);

        let mut sharp = settings(&[]);
        sharp.fine_tune = FineTune::new(50).unwrap();
        assert_eq!(raw(&sharp)[9..=10], [0b0000_0001, 0b1001_0000]);
    }

    #[test]
    fn a_string_resonance_of_minus_six_db_stores_ten() {
        let quiet = settings(&[(18, 0b0101_0000)]);
        assert_eq!(quiet.piano_string_resonance, -6);
        assert_eq!(quiet.piano_string_resonance.to_string(), "-6");
    }

    #[test]
    fn a_channel_stores_its_panel_number_and_off_stores_zero() {
        let sixteen = settings(&[(11, 0b1000_0000)]);
        assert_eq!(sixteen.global_channel, 16);
        assert_eq!(sixteen.aux_kb_channel, 0);

        let aux_two = settings(&[(12, 0b1000_0000)]);
        assert_eq!(aux_two.global_channel, 0);
        assert_eq!(aux_two.aux_kb_channel, 2);
    }

    #[test]
    fn a_twos_complement_value_outside_its_slot_is_refused() {
        assert!(GlobalTranspose::new(-8).is_ok());
        assert!(GlobalTranspose::new(7).is_ok());
        assert!(GlobalTranspose::new(8).is_err());
        assert!(GlobalTranspose::new(-9).is_err());
        assert!(FineTune::new(i8::MIN).is_ok());
    }

    #[test]
    fn every_twos_complement_pattern_re_encodes_to_itself() {
        for bits in 0..16 {
            let value = GlobalTranspose::from_bits(bits).unwrap();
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
