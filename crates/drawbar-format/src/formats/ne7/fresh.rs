//! New Electro 7 programs, live slots and settings, built from nothing.
//!
//! A new body holds the version an instrument at OS 1.14 writes, each chunk's length
//! byte, the few bits every file read holds set, and zero everywhere else: in a program
//! every section is off and every control is at its stored zero, except the pitch stick,
//! which is on and bends two semitones either way. It is not a factory program. An
//! Electro 7 takes a new program. A new live slot and new settings: not
//! confirmed on hardware.
//!
//! ⚠️ The piano and sample ids and two unclaimed runs of the synth's data are zero here
//! and in no file read. What the instrument makes of that is unknown. The split point is
//! left at F2, its lowest position.

use super::program::{self, Program};
use super::settings::{self, Settings};
use crate::bits::Packed;
use crate::cbin::{Cbin, Header};
use crate::components::Selector;
use crate::types::RangedU16Pair;

/// The version a new program or live slot states, in its header and in its echo.
/// ⚠️ An instrument at OS 1.14 writes 107; whether it accepts a body that says 110 is
/// untested.
pub const PROGRAM_VERSION: u32 = 107;
/// The version a new settings body states, in its header and in its echo.
pub const SETTINGS_VERSION: u32 = 301;

// The instrument's storage geometry reports 20 banks of 25 programs and one bank of 5
// live slots. Confirmed on hardware.
pub type ProgramLocation = RangedU16Pair<20, 25>;
pub type LiveLocation = RangedU16Pair<1, 5>;

// Unexplained: every program and live slot read holds these bits set, and no control
// moved them.
const PROGRAM_SET_BITS: [usize; 3] = [55, 335, 2114];

/// The position of two semitones either way in the panel's list of bend ranges.
/// Confirmed on hardware.
const PITCH_BEND_TWO_SEMITONES: u8 = 1;

const PROGRAM_RAW: [u8; program::BODY_LEN] = {
    let mut raw = chunked(PROGRAM_VERSION, &program::CHUNKS);
    let mut at = 0;
    while at < PROGRAM_SET_BITS.len() {
        let bit = PROGRAM_SET_BITS[at];
        raw[bit / 8] |= 0x80 >> (bit % 8);
        at += 1;
    }
    raw
};
const SETTINGS_RAW: [u8; settings::BODY_LEN] = chunked(SETTINGS_VERSION, &settings::CHUNKS);

/// A new program addressed to `location`.
pub fn program(location: ProgramLocation) -> Cbin<Program> {
    Cbin {
        header: Header::new(program::FORMAT, location.inner(), PROGRAM_VERSION),
        body: Program::default(),
    }
}

/// A new live slot addressed to `location`.
pub fn live(location: LiveLocation) -> Cbin<Program> {
    Cbin {
        header: Header::new(super::live::FORMAT, location.inner(), PROGRAM_VERSION),
        body: Program::default(),
    }
}

/// New settings, addressed to bank 0 slot 0 as the instrument's one settings slot is.
pub fn settings() -> Cbin<Settings> {
    Cbin {
        header: Header::new(settings::FORMAT, (0, 0), SETTINGS_VERSION),
        body: Settings::default(),
    }
}

/// A new program body. See the [module](self) for what it holds.
impl Default for Program {
    fn default() -> Program {
        let mut program = Program::try_from(PROGRAM_RAW).expect("every program field decodes zero");
        program.synth.pitch_stick_enabled = true;
        program.synth.pitch_bend_range = PITCH_BEND_TWO_SEMITONES
            .try_into()
            .expect("the panel lists ten ranges");
        program
    }
}

/// A new settings body. See the [module](self) for what it holds.
impl Default for Settings {
    fn default() -> Settings {
        let mut settings =
            Settings::try_from(SETTINGS_RAW).expect("every settings field decodes zero");
        // Every settings file read holds 2 or 3 here, never 0.
        settings.switch_b = Selector::from_bits(2).unwrap_or_else(|never| match never {});
        settings
    }
}

/// The version echo, then each chunk's length byte followed by that many zero bytes.
/// Chunks that do not fill `N` exactly fail to compile.
const fn chunked<const N: usize>(version: u32, chunks: &[u8]) -> [u8; N] {
    let mut raw = [0; N];
    let echo = version.to_be_bytes();
    let mut at = 0;
    while at < echo.len() {
        raw[at] = echo[at];
        at += 1;
    }
    let mut chunk = 0;
    while chunk < chunks.len() {
        raw[at] = chunks[chunk];
        at += 1 + chunks[chunk] as usize;
        chunk += 1;
    }
    assert!(at == N, "the chunks must fill the body exactly");
    raw
}

// Binary literals are grouped at field boundaries.
#[cfg(test)]
#[allow(clippy::unusual_byte_groupings)]
mod tests {
    use super::*;
    use crate::error::{Error, ParseError};
    use crate::layout::BodyLayout;
    use crate::{Entity, Live};
    use std::io::Cursor;

    fn bytes<B: crate::cbin::Body>(file: &Cbin<B>) -> Vec<u8> {
        let mut out = Vec::new();
        file.write_to(&mut Cursor::new(&mut out)).unwrap();
        out
    }

    #[test]
    fn a_new_program_reads_back_as_an_electro_7_program_byte_for_byte() {
        let written = bytes(&program(ProgramLocation::new(19, 9).unwrap()));
        let entity = crate::from_stream(&mut Cursor::new(&written)).unwrap();
        assert!(matches!(
            entity,
            Entity::Program(crate::Program::Electro7(_))
        ));
        assert_eq!(crate::to_bytes(&entity).unwrap(), written);

        let read = program::read_from(&mut Cursor::new(&written)).unwrap();
        assert_eq!(read.header.slot(), (19, 9));
        assert_eq!(read.header.version, PROGRAM_VERSION);
    }

    #[test]
    fn a_new_live_slot_is_the_program_body_under_the_live_tag() {
        let written = bytes(&live(LiveLocation::new(0, 4).unwrap()));
        let entity = crate::from_stream(&mut Cursor::new(&written)).unwrap();
        assert!(matches!(entity, Entity::Live(Live::Electro7(_))));
        assert_eq!(crate::to_bytes(&entity).unwrap(), written);
        assert_eq!(
            written[0x2c..],
            bytes(&program(ProgramLocation::new(0, 0).unwrap()))[0x2c..]
        );
    }

    #[test]
    fn locations_outside_the_instrument_are_refused() {
        assert!(ProgramLocation::new(20, 0).is_err());
        assert!(ProgramLocation::new(0, 25).is_err());
        assert!(LiveLocation::new(1, 0).is_err());
        assert!(LiveLocation::new(0, 5).is_err());
    }

    #[test]
    fn a_new_program_echoes_its_version_and_has_every_section_off() {
        let body = Program::default();
        assert_eq!(body.version_echo, PROGRAM_VERSION);
        assert!(!body.organ.enabled && !body.piano.enabled && !body.synth.enabled);
    }

    /// The chunk table and the struct's `#[at]` placements must name the same chunks:
    /// each nested body opens with its own length byte.
    #[test]
    fn each_program_chunk_opens_with_its_length() {
        let raw: [u8; program::BODY_LEN] = (&Program::default()).into();
        let chunks: Vec<_> = Program::layout()
            .iter()
            .filter(|field| field.nested.is_some())
            .collect();
        assert_eq!(chunks.len(), program::CHUNKS.len());
        for chunk in chunks {
            let (first, len) = (
                chunk.lo as usize / 8,
                (chunk.hi + 1 - chunk.lo) as usize / 8,
            );
            assert_eq!(raw[first] as usize, len - 1, "{}", chunk.path);
        }
    }

    #[test]
    fn a_new_program_sets_only_the_echo_the_lengths_the_constant_bits_and_the_pitch_stick() {
        let raw: [u8; program::BODY_LEN] = (&Program::default()).into();
        assert_eq!(raw[..4], [0, 0, 0, 107]);
        let set: Vec<usize> = (0..raw.len())
            .filter(|&at| at >= 4 && raw[at] != 0)
            .collect();
        assert_eq!(
            set,
            [4, 6, 37, 41, 54, 95, 107, 119, 136, 153, 170, 211, 214, 228, 264, 295]
        );
        assert_eq!((raw[6], raw[41], raw[264]), (0x01, 0x01, 0x20));
        assert_eq!(raw[214], 0b0_1_0001_00, "the pitch stick and its range");
    }

    /// Position 1 in the panel's list of ranges is two semitones.
    #[test]
    fn a_new_program_has_the_pitch_stick_on_and_bending_two_semitones() {
        let body = Program::default();
        assert!(body.synth.pitch_stick_enabled);
        assert_eq!(body.synth.pitch_bend_range, 1);
    }

    /// Every length byte in turn, on a file whose checksum is right for what it holds.
    #[test]
    fn a_body_whose_chunk_lengths_are_not_the_layouts_is_refused() {
        fn length_bytes(chunks: &[u8]) -> Vec<usize> {
            (0..chunks.len())
                .map(|nth| {
                    4 + nth
                        + chunks[..nth]
                            .iter()
                            .map(|&len| usize::from(len))
                            .sum::<usize>()
                })
                .collect()
        }
        for (new, chunks) in [
            (
                bytes(&program(ProgramLocation::new(0, 0).unwrap())),
                &program::CHUNKS[..],
            ),
            (
                bytes(&live(LiveLocation::new(0, 0).unwrap())),
                &program::CHUNKS[..],
            ),
            (bytes(&settings()), &settings::CHUNKS[..]),
        ] {
            for at in length_bytes(chunks) {
                let mut file = crate::cbin::read_raw(&mut Cursor::new(&new)).unwrap();
                file.body.0[at] ^= 1;
                let read = crate::from_stream(&mut Cursor::new(&bytes(&file)));
                assert!(
                    matches!(read, Err(Error::Parse(ParseError::AssertFail(_)))),
                    "{:?} with byte {at} changed: {read:?}",
                    file.header.tag,
                );
            }
        }
    }

    #[test]
    fn new_settings_read_back_byte_for_byte() {
        let written = bytes(&settings());
        let entity = crate::from_stream(&mut Cursor::new(&written)).unwrap();
        assert!(matches!(
            entity,
            Entity::Settings(crate::Settings::Electro7(_))
        ));
        assert_eq!(crate::to_bytes(&entity).unwrap(), written);

        let raw: [u8; settings::BODY_LEN] = (&Settings::default()).into();
        assert_eq!(raw[..9], [0, 0, 0x01, 0x2d, 3, 0, 0, 0, 203]);
        assert_eq!(Settings::default().switch_b.to_bits(), 2);
    }
}
