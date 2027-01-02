//! The Electro 7 program body (`.ne7p`, `.ne7l`): 336 bytes in twelve chunks.

use super::fx::Effects;
use super::global::Global;
use super::organ::{OrganDrawbars, OrganHeader, OrganOctaves};
use super::piano::PianoHeader;
use super::synth::{SynthData, SynthHeader};
use crate::cbin::Cbin;
use crate::error::Error;
use crate::fields::{Field, FieldError, FieldValue, Registry};
use std::io::{Read, Seek};

pub use super::program_panel::PANEL;

pub const FORMAT: &str = "ne7p";
/// Schema versions whose field offsets have been validated, stored ×100: 1.07 is what
/// an instrument at OS 1.14 reports, 1.10 what the vendor's librarian exports.
pub const KNOWN_VERSIONS: &[u32] = &[107, 110];
pub const BODY_LEN: usize = 336;
/// Each chunk's payload length, in body order. A file with any other is refused.
pub(super) const CHUNKS: [u8; 12] = [32, 16, 40, 11, 11, 16, 16, 16, 40, 16, 66, 40];

/// The 336-byte program body.
///
/// Reads and writes byte-exactly. A read verifies the container checksum, gates on
/// [`KNOWN_VERSIONS`] and refuses a chunk whose length byte is not the layout's. A stored
/// value past a control's range is kept, and unclaimed bits survive a re-encode.
///
/// While [`Global`] shares the delay, the compressor or the reverb amount, the three
/// effects chunks hold equal copies of it. Setting a copy through
/// [`Registry`] sets all three, and turning sharing on gives every
/// section the organ's copy, as the instrument does with the organ's effects in focus.
/// Confirmed on hardware; with another section in focus: not confirmed on hardware.
/// ⚠️ `Program::set_field` and the Rust fields set one copy alone.
#[drawbar_bits_derive::bitbody(336)]
pub struct Program {
    /// The header's schema version again. ⚠️ Keep it equal to the header's: an
    /// instrument reports 107 and the librarian exports 110, in both places.
    /// Inferred from specimens; not confirmed on hardware.
    #[bits(0..=31)]
    #[read_only("the header holds this version too, and the two must agree")]
    pub version_echo: u32,

    #[at(4..37)]
    pub global: Global,
    #[at(37..54)]
    pub organ: OrganHeader,
    #[at(54..95)]
    pub organ_fx: Effects,
    #[at(95..107)]
    pub organ_octaves_1: OrganOctaves,
    #[at(107..119)]
    pub organ_octaves_2: OrganOctaves,
    #[at(119..136)]
    pub organ_drawbars_1: OrganDrawbars,
    #[at(136..153)]
    pub organ_drawbars_2: OrganDrawbars,
    #[at(153..170)]
    pub piano: PianoHeader,
    #[at(170..211)]
    pub piano_fx: Effects,
    #[at(211..228)]
    pub synth: SynthHeader,
    #[at(228..295)]
    pub synth_data: SynthData,
    #[at(295..336)]
    pub synth_fx: Effects,
}

/// The registry prefixes of the three effects chunks, the organ's first.
const EFFECTS: [&str; 3] = ["organ_fx", "piano_fx", "synth_fx"];

const DELAY: &[&str] = &[
    "delay_enabled",
    "delay_tempo",
    "delay_mix",
    "delay_ping_pong",
    "delay_filter_type",
    "delay_feedback",
    "delay_analog_enabled",
];
const COMPRESSOR: &[&str] = &["comp_enabled", "comp_amount"];
const REVERB: &[&str] = &["reverb_amount"];

impl Program {
    /// After `path` is set, copy each shared effect it belongs to or switches from the
    /// section it was set in to the other two.
    fn share(&mut self, path: &str) -> Result<(), FieldError> {
        let shared = [
            (
                "global.delay_global_enabled",
                self.global.delay_global_enabled,
                DELAY,
            ),
            (
                "global.compressor_global_enabled",
                self.global.compressor_global_enabled,
                COMPRESSOR,
            ),
            (
                "global.reverb_layer_send_enabled",
                !self.global.reverb_layer_send_enabled,
                REVERB,
            ),
        ];
        for (switch, _, effect) in shared.into_iter().filter(|(_, on, _)| *on) {
            let from = match path.split_once('.') {
                _ if path == switch => EFFECTS[0],
                Some((section, leaf)) if EFFECTS.contains(&section) && effect.contains(&leaf) => {
                    section
                }
                _ => continue,
            };
            let held = self.fields();
            for leaf in effect {
                let source = format!("{from}.{leaf}");
                let copied = held.iter().find(|field| field.path == source);
                let copied = copied.expect("every shared effect field is registered");
                for section in EFFECTS.iter().filter(|section| **section != from) {
                    self.set_field(&format!("{section}.{leaf}"), &copied.value)?;
                }
            }
        }
        Ok(())
    }
}

impl Registry for Cbin<Program> {
    fn fields(&self) -> Vec<Field> {
        self.body.fields()
    }

    fn field_values(&self) -> Vec<FieldValue> {
        self.body.field_values()
    }

    fn set_field(&mut self, path: &str, value: &str) -> Result<(), FieldError> {
        self.body.set_field(path, value)?;
        self.body.share(path)
    }
}

pub fn read_from(reader: &mut (impl Read + Seek)) -> Result<Cbin<Program>, Error> {
    super::read_chunked(reader, FORMAT, KNOWN_VERSIONS, &CHUNKS)
}

#[cfg(test)]
mod tests {
    use super::super::fresh;
    use super::*;
    use crate::bits::Packed;
    use crate::components::PianoRef;

    /// The value each section's copy of `leaf` holds: organ, piano, synth.
    fn copies(file: &Cbin<Program>, leaf: &str) -> [String; 3] {
        let fields = Registry::fields(file);
        ["organ_fx", "piano_fx", "synth_fx"].map(|section| {
            let path = format!("{section}.{leaf}");
            let field = fields.iter().find(|field| field.path == path);
            field.expect(&path).value.clone()
        })
    }

    fn program(sets: &[(&str, &str)]) -> Cbin<Program> {
        let mut file = fresh::program(fresh::ProgramLocation::new(0, 0).unwrap());
        for (path, value) in sets {
            Registry::set_field(&mut file, path, value).expect(path);
        }
        file
    }

    #[test]
    fn a_shared_effects_edit_reaches_all_three_copies() {
        const SEND: (&str, &str) = ("global.reverb_layer_send_enabled", "false");
        for (sharing, leaf, value) in [
            (
                ("global.delay_global_enabled", "true"),
                "delay_enabled",
                "true",
            ),
            (("global.delay_global_enabled", "true"), "delay_tempo", "90"),
            (("global.delay_global_enabled", "true"), "delay_mix", "90"),
            (
                ("global.delay_global_enabled", "true"),
                "delay_feedback",
                "90",
            ),
            (
                ("global.delay_global_enabled", "true"),
                "delay_ping_pong",
                "2",
            ),
            (
                ("global.delay_global_enabled", "true"),
                "delay_filter_type",
                "2",
            ),
            (
                ("global.delay_global_enabled", "true"),
                "delay_analog_enabled",
                "true",
            ),
            (
                ("global.compressor_global_enabled", "true"),
                "comp_enabled",
                "true",
            ),
            (
                ("global.compressor_global_enabled", "true"),
                "comp_amount",
                "90",
            ),
            (SEND, "reverb_amount", "90"),
        ] {
            for section in ["organ_fx", "piano_fx", "synth_fx"] {
                let path = format!("{section}.{leaf}");
                let file = program(&[sharing, (&path, value)]);
                assert_eq!(copies(&file, leaf), [value; 3], "{path}");
            }
        }
    }

    #[test]
    fn a_separate_effects_edit_stays_in_its_section() {
        let file = program(&[
            ("global.reverb_layer_send_enabled", "true"),
            ("piano_fx.reverb_amount", "90"),
            ("piano_fx.delay_mix", "80"),
            ("piano_fx.comp_amount", "70"),
        ]);
        assert_eq!(copies(&file, "reverb_amount"), ["0", "90", "0"]);
        assert_eq!(copies(&file, "delay_mix"), ["0", "80", "0"]);
        assert_eq!(copies(&file, "comp_amount"), ["0", "70", "0"]);

        // Sharing one effect leaves the section's others its own.
        let file = program(&[
            ("global.delay_global_enabled", "true"),
            ("piano_fx.mod_1_rate", "60"),
            ("piano_fx.comp_amount", "70"),
        ]);
        assert_eq!(copies(&file, "mod_1_rate"), ["0", "60", "0"]);
        assert_eq!(copies(&file, "comp_amount"), ["0", "70", "0"]);
    }

    #[test]
    fn sharing_an_effect_gives_every_section_the_organs_copy() {
        let file = program(&[
            ("global.reverb_layer_send_enabled", "true"),
            ("organ_fx.reverb_amount", "10"),
            ("piano_fx.reverb_amount", "61"),
            ("organ_fx.comp_amount", "20"),
            ("synth_fx.comp_amount", "38"),
            ("organ_fx.delay_mix", "30"),
            ("piano_fx.delay_mix", "40"),
            ("global.reverb_layer_send_enabled", "false"),
            ("global.compressor_global_enabled", "true"),
            ("global.delay_global_enabled", "true"),
        ]);
        assert_eq!(copies(&file, "reverb_amount"), ["10"; 3]);
        assert_eq!(copies(&file, "comp_amount"), ["20"; 3]);
        assert_eq!(copies(&file, "delay_mix"), ["30"; 3]);
    }

    #[test]
    fn a_value_past_a_controls_range_survives_an_unrelated_edit() {
        const UNKNOWN: [(&str, &str); 4] = [
            ("organ.model", "unknown (6)"),
            ("organ_fx.mod_1_type", "unknown (7)"),
            ("global.reverb_type", "unknown (5)"),
            ("synth.octave_shift", "unknown (8)"),
        ];
        let held = program(&UNKNOWN);
        let mut edited = program(&UNKNOWN);
        Registry::set_field(&mut edited, "piano.level", "1").unwrap();

        // The piano's chunk starts at body byte 153, its level at bits 9..=15.
        let mut expected = <[u8; BODY_LEN]>::from(&held.body);
        expected[154] = 1;
        assert_eq!(<[u8; BODY_LEN]>::from(&edited.body), expected);
        let fields = Registry::fields(&edited);
        for (path, value) in UNKNOWN {
            let field = fields.iter().find(|field| field.path == path).unwrap();
            assert_eq!(field.value, value, "{path}");
        }
        for path in ["organ.model", "synth.octave_shift"] {
            assert!(
                Registry::set_field(&mut edited, path, "7").is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn an_id_a_sample_number_and_the_version_echo_read_but_are_not_set() {
        let mut file = program(&[]);
        file.body.piano.model_id = PianoRef::from_bits(0xdead_beef).unwrap();
        let before = <[u8; BODY_LEN]>::from(&file.body);
        let fields = Registry::fields(&file);
        for path in [
            "version_echo",
            "piano.model_id",
            "synth_data.sample_id",
            "synth_data.sample_number",
        ] {
            assert!(fields.iter().any(|field| field.path == path), "{path}");
            let why = Registry::set_field(&mut file, path, "1").expect_err(path);
            assert!(why.to_string().contains("is read only"), "{why}");
        }
        assert_eq!(<[u8; BODY_LEN]>::from(&file.body), before);
    }
}
