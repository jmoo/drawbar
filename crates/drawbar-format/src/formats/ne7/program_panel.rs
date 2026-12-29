//! The Electro 7 program, grouped as the panel groups it.
//!
//! Each section's on switch decides whether the section plays, so the three switches sit
//! in a group of their own ahead of the sections they govern. Within a section, a cluster
//! that a switch arms is relevant while the switch is on, and the switch stays outside it.
//!
//! Most selector positions are numbers, and no group is conditioned on one: which organ model
//! a vibrato type belongs to, which synth mode an engine's controls serve, and which
//! drawbar set plays have not been established, so every alternative stays relevant.
//! For the same reason an effects block does not follow its section's switch: which
//! block a section plays is inferred from specimens, not confirmed on hardware.

use crate::panel::{switched_on, Group, Panel};

/// A cluster of `$prefix` controls, relevant while `$when` holds.
macro_rules! controls {
    ($title:expr, $when:expr, $prefix:expr, [$($field:literal),* $(,)?]) => {
        Group {
            title: $title,
            selected_by: None,
            when: $when,
            members: &[$(concat!($prefix, $field)),*],
            groups: &[],
        }
    };
}

/// One drawbar set: its octave shift, its nine bars in panel order, and its switches.
macro_rules! drawbar_set {
    ($title:expr, $set:literal) => {
        Group {
            title: $title,
            selected_by: None,
            when: None,
            members: &[
                concat!("organ_octaves_", $set, ".octave_shift"),
                concat!("organ_drawbars_", $set, ".drawbar_1"),
                concat!("organ_drawbars_", $set, ".drawbar_2"),
                concat!("organ_drawbars_", $set, ".drawbar_3"),
                concat!("organ_drawbars_", $set, ".drawbar_4"),
                concat!("organ_drawbars_", $set, ".drawbar_5"),
                concat!("organ_drawbars_", $set, ".drawbar_6"),
                concat!("organ_drawbars_", $set, ".drawbar_7"),
                concat!("organ_drawbars_", $set, ".drawbar_8"),
                concat!("organ_drawbars_", $set, ".drawbar_9"),
                concat!("organ_drawbars_", $set, ".vib_chorus_enabled"),
                concat!("organ_drawbars_", $set, ".percussion_enabled"),
            ],
            groups: &[controls!(
                "Percussion",
                switched_on!(concat!("organ_drawbars_", $set, ".percussion_enabled")),
                concat!("organ_drawbars_", $set, "."),
                [
                    "percussion_harmonic",
                    "percussion_decay",
                    "percussion_volume"
                ]
            )],
        }
    };
}

/// One section's effects block: the effect switches, then each effect's controls while
/// it is on. The reverb itself is one global unit; a block holds only its send amount.
macro_rules! effects {
    ($title:expr, $prefix:expr) => {
        Group {
            title: $title,
            selected_by: None,
            when: None,
            members: &[
                concat!($prefix, "mod_1_enabled"),
                concat!($prefix, "mod_2_enabled"),
                concat!($prefix, "amp_sim_eq_enabled"),
                concat!($prefix, "delay_enabled"),
                concat!($prefix, "comp_enabled"),
            ],
            groups: &[
                controls!(
                    "Mod 1",
                    switched_on!(concat!($prefix, "mod_1_enabled")),
                    $prefix,
                    ["mod_1_type", "mod_1_rate", "mod_1_amount"]
                ),
                controls!(
                    "Mod 2",
                    switched_on!(concat!($prefix, "mod_2_enabled")),
                    $prefix,
                    [
                        "mod_2_type",
                        "mod_2_rate",
                        "mod_2_amount",
                        "mod_2_wide_enabled"
                    ]
                ),
                controls!(
                    "Amp / EQ",
                    switched_on!(concat!($prefix, "amp_sim_eq_enabled")),
                    $prefix,
                    [
                        "amp_sim_eq_type",
                        "amp_sim_eq_drive",
                        "amp_sim_eq_treb",
                        "amp_sim_eq_mid",
                        "amp_sim_eq_freq",
                        "amp_sim_eq_bass"
                    ]
                ),
                controls!(
                    "Delay",
                    switched_on!(concat!($prefix, "delay_enabled")),
                    $prefix,
                    [
                        "delay_tempo",
                        "delay_mix",
                        "delay_feedback",
                        "delay_ping_pong",
                        "delay_filter_type",
                        "delay_analog_enabled"
                    ]
                ),
                controls!(
                    "Compressor",
                    switched_on!(concat!($prefix, "comp_enabled")),
                    $prefix,
                    ["comp_amount"]
                ),
                controls!(
                    "Reverb",
                    switched_on!("global.reverb_enabled"),
                    $prefix,
                    ["reverb_amount"]
                ),
            ],
        }
    };
}

pub const PANEL: Panel = Panel {
    exhaustive: false,
    groups: &[
        Group {
            title: "Sections",
            selected_by: None,
            when: None,
            members: &["organ.enabled", "piano.enabled", "synth.enabled"],
            groups: &[],
        },
        Group {
            title: "Split",
            selected_by: None,
            when: None,
            members: &["global.split_enabled"],
            groups: &[controls!(
                "Split point",
                switched_on!("global.split_enabled"),
                "global.",
                ["split_point"]
            )],
        },
        Group {
            title: "Organ",
            selected_by: None,
            when: switched_on!("organ.enabled"),
            members: &[
                "organ.model",
                "organ.level",
                "organ.kb_zone",
                "organ.sustain_pedal_enabled",
                "organ.swell_pedal_enabled",
                "organ.percussion_poly_enabled",
            ],
            groups: &[
                controls!(
                    "Vibrato / chorus",
                    None,
                    "organ.",
                    [
                        "b3_vib_type",
                        "vox_vib_type",
                        "farfisa_vib_type",
                        "vib_deep_enabled"
                    ]
                ),
                drawbar_set!("Drawbar set 1", "1"),
                drawbar_set!("Drawbar set 2", "2"),
            ],
        },
        Group {
            title: "Piano",
            selected_by: None,
            when: switched_on!("piano.enabled"),
            members: &[
                "piano.model_id",
                "piano.level",
                "piano.octave_shift",
                "piano.sustain_pedal_enabled",
                "piano.string_res_enabled",
                "piano.touch",
                "piano.unison_level",
                "piano.dyn_comp",
                "piano.timbre",
            ],
            groups: &[],
        },
        Group {
            title: "Synth",
            selected_by: None,
            when: switched_on!("synth.enabled"),
            members: &[
                "synth_data.mode",
                "synth.level",
                "synth.kb_zone",
                "synth.octave_shift",
                "synth.sustain_pedal_enabled",
                "synth.level_on_wheel_enabled",
                "synth.pitch_stick_enabled",
                "synth.pitch_bend_range",
                "synth_data.voice_mode",
                "synth_data.glide",
                "synth_data.unison",
                "synth_data.vibrato_enabled",
                "synth_data.filter_enabled",
            ],
            groups: &[
                controls!(
                    "Sample",
                    None,
                    "synth_data.",
                    ["sample_id", "sample_number"]
                ),
                controls!(
                    "Analog",
                    None,
                    "synth_data.",
                    [
                        "analog_a_waveform",
                        "analog_b_waveform",
                        "analog_b_semi",
                        "analog_b_detune",
                        "analog_b_level"
                    ]
                ),
                controls!(
                    "FM",
                    None,
                    "synth_data.",
                    [
                        "fm_body_partial",
                        "fm_spectra_partial",
                        "fm_body_env_amount",
                        "fm_feedback",
                        "fm_balance"
                    ]
                ),
                controls!(
                    "Vibrato",
                    switched_on!("synth_data.vibrato_enabled"),
                    "synth_data.",
                    ["vibrato_rate", "vibrato_amount", "vibrato_delay"]
                ),
                controls!(
                    "Filter",
                    switched_on!("synth_data.filter_enabled"),
                    "synth_data.",
                    [
                        "filter_freq",
                        "filter_resonance",
                        "filter_track",
                        "filter_drive",
                        "filter_env_amount"
                    ]
                ),
                controls!(
                    "Amp envelope",
                    None,
                    "synth_data.",
                    [
                        "amp_env_attack",
                        "amp_env_decay",
                        "amp_env_sustain",
                        "amp_env_release",
                        "dynamics"
                    ]
                ),
                controls!(
                    "Filter / FM envelope",
                    None,
                    "synth_data.",
                    [
                        "filter_fm_env_attack",
                        "filter_fm_env_decay",
                        "filter_fm_env_sustain",
                        "filter_fm_env_release",
                        "filter_fm_env_velocity_enabled"
                    ]
                ),
            ],
        },
        Group {
            title: "Effects",
            selected_by: None,
            when: None,
            members: &[
                "global.fx_focus",
                "global.delay_global_enabled",
                "global.compressor_global_enabled",
            ],
            groups: &[
                effects!("Organ effects", "organ_fx."),
                effects!("Piano effects", "piano_fx."),
                effects!("Synth effects", "synth_fx."),
            ],
        },
        Group {
            title: "Reverb",
            selected_by: None,
            when: None,
            members: &["global.reverb_enabled"],
            groups: &[controls!(
                "Type & tone",
                switched_on!("global.reverb_enabled"),
                "global.",
                [
                    "reverb_type",
                    "reverb_dark_bright",
                    "reverb_chorale_enabled",
                    "reverb_layer_send_enabled"
                ]
            )],
        },
        Group {
            title: "Rotary speaker",
            selected_by: None,
            when: None,
            members: &["global.rotary_enabled"],
            groups: &[controls!(
                "Source & drive",
                switched_on!("global.rotary_enabled"),
                "global.",
                ["rotary_source", "rotary_speed", "rotary_drive"]
            )],
        },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::Field;
    use crate::formats::ne7::program::{Program, BODY_LEN};
    use crate::panel::Section;

    /// An all-zero body with `sets` applied, as the registry reads it back.
    fn program(sets: &[(&str, &str)]) -> Vec<Field> {
        let mut body = Program::try_from([0u8; BODY_LEN]).expect("every field decodes zero");
        for (path, value) in sets {
            body.set_field(path, value).expect(path);
        }
        body.fields()
    }

    /// Whether the panel draws `path` in a relevant group, for the state `fields` holds.
    fn relevant(fields: &[Field], path: &str) -> bool {
        fn find(sections: &[Section<'_>], path: &str) -> Option<bool> {
            sections.iter().find_map(|section| {
                match section.fields.iter().any(|field| field.path == path) {
                    true => Some(section.relevant),
                    false => find(&section.groups, path),
                }
            })
        }
        find(&PANEL.resolve(fields).sections, path)
            .unwrap_or_else(|| panic!("no panel control for {path}"))
    }

    #[test]
    fn a_section_plays_while_its_switch_is_on() {
        let off = program(&[]);
        for (switch, control) in [
            ("organ.enabled", "organ.level"),
            ("piano.enabled", "piano.timbre"),
            ("synth.enabled", "synth_data.amp_env_attack"),
        ] {
            assert!(!relevant(&off, control), "{control} with {switch} off");
            assert!(relevant(&off, switch), "{switch} stays reachable");
            let on = program(&[(switch, "true")]);
            assert!(relevant(&on, control), "{control} with {switch} on");
        }
    }

    #[test]
    fn an_effect_shows_its_controls_while_its_switch_is_on() {
        let off = program(&[]);
        assert!(!relevant(&off, "piano_fx.delay_feedback"));
        assert!(relevant(&off, "piano_fx.delay_enabled"));

        let on = program(&[("piano_fx.delay_enabled", "true")]);
        assert!(relevant(&on, "piano_fx.delay_feedback"));
        assert!(
            !relevant(&on, "organ_fx.delay_feedback"),
            "each block has its own switch"
        );
    }

    /// The reverb is one unit for the whole program, and a block holds only its send.
    #[test]
    fn a_reverb_amount_follows_the_global_reverb_switch() {
        let off = program(&[]);
        assert!(!relevant(&off, "synth_fx.reverb_amount"));
        assert!(!relevant(&off, "global.reverb_type"));

        let on = program(&[("global.reverb_enabled", "true")]);
        for amount in [
            "organ_fx.reverb_amount",
            "piano_fx.reverb_amount",
            "synth_fx.reverb_amount",
        ] {
            assert!(relevant(&on, amount), "{amount}");
        }
        assert!(relevant(&on, "global.reverb_type"));
    }

    #[test]
    fn percussion_settings_fold_away_with_percussion_off() {
        let on = program(&[
            ("organ.enabled", "true"),
            ("organ_drawbars_2.percussion_enabled", "true"),
        ]);
        assert!(relevant(&on, "organ_drawbars_2.percussion_decay"));
        assert!(!relevant(&on, "organ_drawbars_1.percussion_decay"));
    }

    /// Which selector position chooses which alternative is not established, so none is
    /// hidden behind one.
    #[test]
    fn every_engine_and_vibrato_type_stays_relevant_whatever_the_selectors_hold() {
        let fields = program(&[
            ("organ.enabled", "true"),
            ("synth.enabled", "true"),
            ("organ.model", "5"),
            ("synth_data.mode", "2"),
        ]);
        for path in [
            "organ.b3_vib_type",
            "organ.vox_vib_type",
            "organ.farfisa_vib_type",
            "organ_drawbars_1.drawbar_1",
            "organ_drawbars_2.drawbar_1",
            "synth_data.sample_id",
            "synth_data.analog_a_waveform",
            "synth_data.fm_feedback",
        ] {
            assert!(relevant(&fields, path), "{path}");
        }
    }

    /// The app draws nine adjacent bars of one set as one register.
    #[test]
    fn each_drawbar_set_lists_its_nine_bars_in_order() {
        let fields = program(&[]);
        let resolved = PANEL.resolve(&fields);
        let organ = resolved
            .sections
            .iter()
            .find(|section| section.group.title == "Organ")
            .expect("an organ section");
        for (title, set) in [("Drawbar set 1", 1), ("Drawbar set 2", 2)] {
            let paths: Vec<&str> = organ
                .groups
                .iter()
                .find(|group| group.group.title == title)
                .unwrap_or_else(|| panic!("no {title}"))
                .fields
                .iter()
                .map(|field| field.path.as_str())
                .collect();
            let bars: Vec<String> = (1..=9)
                .map(|n| format!("organ_drawbars_{set}.drawbar_{n}"))
                .collect();
            let first = paths.iter().position(|path| *path == bars[0]).unwrap();
            assert_eq!(&paths[first..first + 9], bars.as_slice(), "{title}");
        }
    }

    /// The version echo is the body's, not a control's; every decoded control is placed.
    #[test]
    fn only_the_version_echo_is_left_over() {
        let fields = program(&[]);
        let left: Vec<&str> = PANEL
            .resolve(&fields)
            .leftovers
            .iter()
            .map(|field| field.path.as_str())
            .collect();
        assert_eq!(left, ["version_echo"]);
    }
}
