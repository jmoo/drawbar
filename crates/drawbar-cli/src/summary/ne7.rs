//! The Electro 7 printout, shared by `.ne7p` programs and `.ne7l` live slots, and the
//! `.ne7t` settings.
//!
//! Values are the stored numbers. A selector prints its stored position, because what
//! each position is called on the panel has not been established. Knobs print with
//! `{:?}`, which is the stored number without a panel reading.

use drawbar_format::formats::ne7::fx::Effects;
use drawbar_format::formats::ne7::organ::{OrganDrawbars, OrganOctaves};
use drawbar_format::formats::ne7::{Program, Settings};

use super::{dep_id, drawbars, field, section, yn, SETTING_WIDTH};
use crate::slot::shown_at;
use crate::ui::Ui;

/// The panel printout. `at` is the header's own `(bank, slot)`.
pub(super) fn panels(ui: &Ui, at: (u16, u16), p: &Program) {
    ui.out(field(ui, 2, "location", shown_at(at.0, at.1)));
    section(ui, "Sections");
    for line in sections(ui, p) {
        ui.out(line);
    }
    if p.organ.enabled {
        section(ui, "Organ");
        for line in organ(ui, p) {
            ui.out(line);
        }
    }
    if p.piano.enabled {
        section(ui, "Piano");
        ui.out(piano(ui, p));
    }
    if p.synth.enabled {
        section(ui, "Synth");
        for line in synth(ui, p) {
            ui.out(line);
        }
    }
    section(ui, "Effects");
    for line in effects(ui, p) {
        ui.out(line);
    }
    ui.out(field(
        ui,
        4,
        "note",
        ui.dim("values are raw; a section that is off is left to --raw"),
    ));
}

/// `on` in plain text, `off` dimmed, so the sections in play stand out.
fn on_off(ui: &Ui, on: bool) -> String {
    if on {
        "on ".to_string()
    } else {
        ui.dim("off")
    }
}

fn sections(ui: &Ui, p: &Program) -> Vec<String> {
    let (organ, piano, synth) = (&p.organ, &p.piano, &p.synth);
    vec![
        field(
            ui,
            4,
            "organ",
            format!(
                "{}  {} {:?}  {} {:?}  {} {:?}  {} {}  {} {}",
                on_off(ui, organ.enabled),
                ui.dim("model"),
                organ.model,
                ui.dim("level"),
                organ.level,
                ui.dim("zone"),
                organ.kb_zone,
                ui.dim("sustain"),
                yn(organ.sustain_pedal_enabled),
                ui.dim("swell"),
                yn(organ.swell_pedal_enabled),
            ),
        ),
        field(
            ui,
            4,
            "piano",
            format!(
                "{}  {} {:?}  {} {}  {} {}",
                on_off(ui, piano.enabled),
                ui.dim("level"),
                piano.level,
                ui.dim("octave"),
                piano.octave_shift,
                ui.dim("sustain"),
                yn(piano.sustain_pedal_enabled),
            ),
        ),
        field(
            ui,
            4,
            "synth",
            format!(
                "{}  {} {:?}  {} {}  {} {:?}  {} {}",
                on_off(ui, synth.enabled),
                ui.dim("level"),
                synth.level,
                ui.dim("octave"),
                synth.octave_shift,
                ui.dim("zone"),
                synth.kb_zone,
                ui.dim("sustain"),
                yn(synth.sustain_pedal_enabled),
            ),
        ),
        // The file stores only ids. `drawbar-cli program deps` on a slot resolves them.
        field(
            ui,
            4,
            "depends",
            format!(
                "{} {}  {} {}",
                ui.dim("piano"),
                dep_id(piano.model_id.id()),
                ui.dim("sample"),
                dep_id(p.synth_data.sample_id.id()),
            ),
        ),
    ]
}

fn organ(ui: &Ui, p: &Program) -> Vec<String> {
    let o = &p.organ;
    vec![
        format!("    {}", ui.dim("drawbar positions 0-8")),
        drawbar_set(ui, "set 1", &p.organ_drawbars_1, &p.organ_octaves_1),
        drawbar_set(ui, "set 2", &p.organ_drawbars_2, &p.organ_octaves_2),
        field(
            ui,
            4,
            "vibrato",
            format!(
                "{} {:?}  {} {:?}  {} {:?}  {} {}",
                ui.dim("b3"),
                o.b3_vib_type,
                ui.dim("vox"),
                o.vox_vib_type,
                ui.dim("farfisa"),
                o.farfisa_vib_type,
                ui.dim("deep"),
                yn(o.vib_deep_enabled),
            ),
        ),
        field(ui, 4, "perc poly", yn(o.percussion_poly_enabled)),
    ]
}

/// One drawbar set with the octave shift and switches stored beside it.
fn drawbar_set(ui: &Ui, name: &str, set: &OrganDrawbars, octaves: &OrganOctaves) -> String {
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
    let perc = if set.percussion_enabled {
        format!(
            "{} {:?}  {} {:?}  {} {:?}",
            ui.dim("harmonic"),
            set.percussion_harmonic,
            ui.dim("decay"),
            set.percussion_decay,
            ui.dim("volume"),
            set.percussion_volume,
        )
    } else {
        "off".to_string()
    };
    field(
        ui,
        4,
        name,
        format!(
            "{}  {} {}  {} {}  {} {perc}",
            drawbars(ui, &bars),
            ui.dim("octave"),
            octaves.octave_shift,
            ui.dim("vib/chorus"),
            yn(set.vib_chorus_enabled),
            ui.dim("perc"),
        ),
    )
}

fn piano(ui: &Ui, p: &Program) -> String {
    let piano = &p.piano;
    field(
        ui,
        4,
        "piano",
        format!(
            "{} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {}",
            ui.dim("touch"),
            piano.touch,
            ui.dim("timbre"),
            piano.timbre,
            ui.dim("dyn comp"),
            piano.dyn_comp,
            ui.dim("unison"),
            piano.unison_level,
            ui.dim("string res"),
            yn(piano.string_res_enabled),
        ),
    )
}

fn synth(ui: &Ui, p: &Program) -> Vec<String> {
    let s = &p.synth_data;
    let vibrato = if s.vibrato_enabled {
        format!(
            "{} {:?}  {} {:?}  {} {:?}",
            ui.dim("rate"),
            s.vibrato_rate,
            ui.dim("amount"),
            s.vibrato_amount,
            ui.dim("delay"),
            s.vibrato_delay,
        )
    } else {
        "off".to_string()
    };
    let filter = if s.filter_enabled {
        format!(
            "{} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {:?}",
            ui.dim("freq"),
            s.filter_freq,
            ui.dim("resonance"),
            s.filter_resonance,
            ui.dim("track"),
            s.filter_track,
            ui.dim("drive"),
            s.filter_drive,
            ui.dim("env"),
            s.filter_env_amount,
        )
    } else {
        "off".to_string()
    };
    vec![
        field(
            ui,
            4,
            "mode",
            format!(
                "{:?}  {} {:?}  {} {:?}  {} {:?}  {} {:?}",
                s.mode,
                ui.dim("voice"),
                s.voice_mode,
                ui.dim("glide"),
                s.glide,
                ui.dim("unison"),
                s.unison,
                ui.dim("dynamics"),
                s.dynamics,
            ),
        ),
        field(
            ui,
            4,
            "sample",
            format!(
                "{} {:?}  {} {}",
                ui.dim("number"),
                s.sample_number,
                ui.dim("id"),
                dep_id(s.sample_id.id()),
            ),
        ),
        field(
            ui,
            4,
            "analog",
            format!(
                "{} {:?}  {} {:?}  {} {}  {} {:?}  {} {}",
                ui.dim("a wave"),
                s.analog_a_waveform,
                ui.dim("b wave"),
                s.analog_b_waveform,
                ui.dim("b semi"),
                s.analog_b_semi,
                ui.dim("b detune"),
                s.analog_b_detune,
                ui.dim("b level"),
                s.analog_b_level,
            ),
        ),
        field(
            ui,
            4,
            "fm",
            format!(
                "{} {}  {} {:?}  {} {:?}  {} {:?}  {} {:?}",
                ui.dim("balance"),
                s.fm_balance,
                ui.dim("feedback"),
                s.fm_feedback,
                ui.dim("body env"),
                s.fm_body_env_amount,
                ui.dim("body partial"),
                s.fm_body_partial,
                ui.dim("spectra partial"),
                s.fm_spectra_partial,
            ),
        ),
        field(ui, 4, "vibrato", vibrato),
        field(ui, 4, "filter", filter),
        field(
            ui,
            4,
            "amp env",
            envelope(
                ui,
                [
                    s.amp_env_attack.as_u8(),
                    s.amp_env_decay.as_u8(),
                    s.amp_env_sustain.as_u8(),
                    s.amp_env_release.as_u8(),
                ],
            ),
        ),
        field(
            ui,
            4,
            "filt env",
            format!(
                "{}  {} {}",
                envelope(
                    ui,
                    [
                        s.filter_fm_env_attack.as_u8(),
                        s.filter_fm_env_decay.as_u8(),
                        s.filter_fm_env_sustain.as_u8(),
                        s.filter_fm_env_release.as_u8(),
                    ],
                ),
                ui.dim("velocity"),
                yn(s.filter_fm_env_velocity_enabled),
            ),
        ),
    ]
}

fn envelope(ui: &Ui, adsr: [u8; 4]) -> String {
    let [a, d, s, r] = adsr;
    format!(
        "{} {a}  {} {d}  {} {s}  {} {r}",
        ui.dim("a"),
        ui.dim("d"),
        ui.dim("s"),
        ui.dim("r"),
    )
}

fn effects(ui: &Ui, p: &Program) -> Vec<String> {
    let g = &p.global;
    let mut lines = vec![field(
        ui,
        4,
        "global",
        format!(
            "{} {:?}  {} {}  {} {}",
            ui.dim("focus"),
            g.fx_focus,
            ui.dim("delay"),
            yn(g.delay_global_enabled),
            ui.dim("comp"),
            yn(g.compressor_global_enabled),
        ),
    )];
    lines.push(field(
        ui,
        4,
        "reverb",
        if g.reverb_enabled {
            format!(
                "{} {:?}  {} {:?}  {} {}  {} {}",
                ui.dim("type"),
                g.reverb_type,
                ui.dim("dark/bright"),
                g.reverb_dark_bright,
                ui.dim("chorale"),
                yn(g.reverb_chorale_enabled),
                ui.dim("layer send"),
                yn(g.reverb_layer_send_enabled),
            )
        } else {
            ui.dim("off")
        },
    ));
    lines.push(field(
        ui,
        4,
        "rotary",
        if g.rotary_enabled {
            format!(
                "{} {:?}  {} {:?}",
                ui.dim("source"),
                g.rotary_source,
                ui.dim("drive"),
                g.rotary_drive,
            )
        } else {
            ui.dim("off")
        },
    ));
    for (name, on, fx) in [
        ("organ", p.organ.enabled, &p.organ_fx),
        ("piano", p.piano.enabled, &p.piano_fx),
        ("synth", p.synth.enabled, &p.synth_fx),
    ] {
        if on {
            lines.push(format!("    {}", ui.bold(name)));
            lines.extend(section_effects(ui, fx));
        }
    }
    lines
}

/// The effect-name column, whose longest entry is `amp/eq`, and two spaces.
const FX_WIDTH: usize = 8;

/// One section's effects chunk, one row per unit, an unused unit dimmed as `off`.
fn section_effects(ui: &Ui, fx: &Effects) -> Vec<String> {
    let row = |name: &str, on: bool, says: String| {
        if on {
            format!("      {name:<FX_WIDTH$}{says}")
        } else {
            ui.dim(format!("      {name:<FX_WIDTH$}off"))
        }
    };
    vec![
        row(
            "mod 1",
            fx.mod_1_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {:?}",
                ui.dim("type"),
                fx.mod_1_type,
                ui.dim("rate"),
                fx.mod_1_rate,
                ui.dim("amount"),
                fx.mod_1_amount,
            ),
        ),
        row(
            "mod 2",
            fx.mod_2_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {:?}  {} {}",
                ui.dim("type"),
                fx.mod_2_type,
                ui.dim("rate"),
                fx.mod_2_rate,
                ui.dim("amount"),
                fx.mod_2_amount,
                ui.dim("wide"),
                yn(fx.mod_2_wide_enabled),
            ),
        ),
        row(
            "amp/eq",
            fx.amp_sim_eq_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {}  {} {}  {} {}  {} {:?}",
                ui.dim("type"),
                fx.amp_sim_eq_type,
                ui.dim("drive"),
                fx.amp_sim_eq_drive,
                ui.dim("treble"),
                fx.amp_sim_eq_treb,
                ui.dim("mid"),
                fx.amp_sim_eq_mid,
                ui.dim("bass"),
                fx.amp_sim_eq_bass,
                ui.dim("freq"),
                fx.amp_sim_eq_freq,
            ),
        ),
        row(
            "delay",
            fx.delay_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {}",
                ui.dim("tempo"),
                fx.delay_tempo,
                ui.dim("mix"),
                fx.delay_mix,
                ui.dim("feedback"),
                fx.delay_feedback,
                ui.dim("ping-pong"),
                fx.delay_ping_pong,
                ui.dim("filter"),
                fx.delay_filter_type,
                ui.dim("analog"),
                yn(fx.delay_analog_enabled),
            ),
        ),
        row(
            "comp",
            fx.comp_enabled,
            format!("{} {:?}", ui.dim("amount"), fx.comp_amount),
        ),
        format!(
            "      {:<FX_WIDTH$}{} {:?}",
            "reverb",
            ui.dim("amount"),
            fx.reverb_amount,
        ),
    ]
}

/// The settings, grouped the way the body declares them.
pub(super) fn settings(ui: &Ui, s: &Settings) {
    for (group, rows) in settings_groups(s) {
        section(ui, group);
        for (name, value) in rows {
            ui.out(format!(
                "    {}{value}",
                ui.dim(format!("{name:<SETTING_WIDTH$}"))
            ));
        }
    }
}

type Rows = Vec<(&'static str, String)>;

fn settings_groups(s: &Settings) -> Vec<(&'static str, Rows)> {
    let b = |on: bool| yn(on).to_string();
    vec![
        (
            "System",
            vec![
                ("memory protect", b(s.memory_protect_enabled)),
                ("global transpose", s.global_transpose.to_string()),
                ("fine tune", s.fine_tune.to_string()),
                ("display brightness", format!("{:?}", s.display_brightness)),
                ("led brightness", format!("{:?}", s.led_brightness)),
            ],
        ),
        (
            "MIDI",
            vec![
                ("global channel", format!("{:?}", s.global_channel)),
                ("aux kb channel", format!("{:?}", s.aux_kb_channel)),
                (
                    "control change mode",
                    format!("{:?}", s.control_change_mode),
                ),
                (
                    "program change mode",
                    format!("{:?}", s.program_change_mode),
                ),
                ("device change mode", format!("{:?}", s.device_change_mode)),
                ("transpose at", format!("{:?}", s.transpose_at)),
                ("output velocity", format!("{:?}", s.output_velocity)),
                ("midi type", format!("{:?}", s.midi_type)),
            ],
        ),
        (
            "Pedals",
            vec![
                ("sustain pedal type", format!("{:?}", s.sustain_pedal_type)),
                ("foot switch type", format!("{:?}", s.foot_switch_type)),
                ("switch a", format!("{:?}", s.switch_a)),
                ("switch b", format!("{:?}", s.switch_b)),
                (
                    "expression pedal type",
                    format!("{:?}", s.expression_pedal_type),
                ),
                (
                    "expression pedal gain",
                    format!("{:?}", s.expression_pedal_gain),
                ),
                ("sustain left pedal", format!("{:?}", s.sustain_left_pedal)),
                (
                    "sustain right pedal",
                    format!("{:?}", s.sustain_right_pedal),
                ),
            ],
        ),
        (
            "Piano",
            vec![
                ("pedal noise", b(s.piano_pedal_noise_enabled)),
                ("pedal noise level", s.piano_pedal_noise_level.to_string()),
                ("string resonance", s.piano_string_resonance.to_string()),
            ],
        ),
        (
            "Organ",
            vec![
                ("trigger point", format!("{:?}", s.organ_trigger_point)),
                ("b3 perc decay slow", format!("{:?}", s.b3_perc_decay_slow)),
                ("b3 perc decay fast", format!("{:?}", s.b3_perc_decay_fast)),
                (
                    "b3 perc volume normal",
                    format!("{:?}", s.b3_perc_volume_normal),
                ),
                (
                    "b3 perc volume soft",
                    format!("{:?}", s.b3_perc_volume_soft),
                ),
                ("b3 key click level", format!("{:?}", s.b3_key_click_level)),
                ("b3 key bounce", b(s.b3_key_bounce)),
                ("b3 tonewheel mode", format!("{:?}", s.b3_tonewheel_mode)),
            ],
        ),
        (
            "Rotary",
            vec![
                ("horn speed", format!("{:?}", s.rotary_horn_speed)),
                ("rotor speed", format!("{:?}", s.rotary_rotor_speed)),
                (
                    "horn acceleration",
                    format!("{:?}", s.rotary_horn_acceleration),
                ),
                (
                    "rotor acceleration",
                    format!("{:?}", s.rotary_rotor_acceleration),
                ),
                ("balance", format!("{:?}", s.rotary_balance)),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use drawbar_format::formats::ne7::program::BODY_LEN;
    use drawbar_format::formats::ne7::settings;

    /// A program body that is zero but for `(body byte, value)` pairs, with every chunk's
    /// length byte left zero: no field reads it.
    fn program(bytes: &[(usize, u8)]) -> Program {
        let mut raw = [0u8; BODY_LEN];
        for &(at, byte) in bytes {
            raw[at] = byte;
        }
        Program::try_from(raw).expect("a zero body decodes")
    }

    fn settings_body(bytes: &[(usize, u8)]) -> Settings {
        let mut raw = [0u8; settings::BODY_LEN];
        for &(at, byte) in bytes {
            raw[at] = byte;
        }
        Settings::try_from(raw).expect("a zero body decodes")
    }

    fn value<'a>(groups: &'a [(&str, Rows)], name: &str) -> &'a str {
        groups
            .iter()
            .flat_map(|(_, rows)| rows)
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
            .unwrap_or_else(|| panic!("no setting {name}"))
    }

    #[test]
    fn a_drawbar_set_prints_its_nine_stored_positions_and_its_octave() {
        // The first set's drawbars start one byte into the chunk at 119, its octave
        // nibble one byte into the chunk at 95.
        let p = program(&[(120, 0x88), (121, 0x80), (122, 0x04), (96, 0xf0)]);
        let set = drawbar_set(
            &Ui::piped(),
            "set 1",
            &p.organ_drawbars_1,
            &p.organ_octaves_1,
        );
        assert_eq!(
            set,
            "    set 1:     888004000  octave -1  vib/chorus no  perc off",
        );
    }

    #[test]
    fn a_selector_prints_its_stored_position_not_a_name() {
        // Organ enabled, model position 5, level 127.
        let p = program(&[(38, 0b1101_1111), (39, 0b1110_0000)]);
        let organ = &sections(&Ui::piped(), &p)[0];
        assert!(organ.contains("on   model 5  level 127"), "{organ}");
    }

    #[test]
    fn a_section_that_is_off_says_so_and_leaves_its_effects_out() {
        let p = program(&[]);
        let ui = Ui::piped();
        assert!(sections(&ui, &p)[1].starts_with("    piano:     off  level 0"));
        assert!(
            effects(&ui, &p).iter().all(|line| !line.contains("mod 1")),
            "{:?}",
            effects(&ui, &p)
        );
    }

    #[test]
    fn an_unused_effect_prints_off_and_a_signed_eq_gain_keeps_its_sign() {
        // Organ effects chunk at 54: amp/eq enabled at bit 54, treble -60 at 67..=73.
        let p = program(&[(54 + 6, 0b0000_0010), (54 + 8, 0b0001_0001)]);
        let rows = section_effects(&Ui::piped(), &p.organ_fx);
        assert_eq!(rows[0], "      mod 1   off");
        assert!(rows[2].contains("treble -60  mid +0"), "{}", rows[2]);
    }

    #[test]
    fn an_absent_dependency_prints_none() {
        let line = &sections(&Ui::piped(), &program(&[]))[3];
        assert_eq!(line, "    depends:   piano none  sample none");
    }

    #[test]
    fn a_signed_setting_prints_its_sign_and_a_menu_choice_its_number() {
        // Transpose -6 stores 0b1010 at bits 73..=76; display brightness 2 at 85..=86.
        let s = settings_body(&[(9, 0b0101_0000), (10, 0b0000_0100)]);
        let groups = settings_groups(&s);
        assert_eq!(value(&groups, "global transpose"), "-6");
        assert_eq!(value(&groups, "display brightness"), "2");
        assert_eq!(value(&groups, "memory protect"), "no");
    }
}
