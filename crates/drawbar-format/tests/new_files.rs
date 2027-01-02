//! What a new file of every format starts at: nothing shifted, off center, morphed or
//! referring to a library entry, under a version its header and body agree on.

use drawbar_format::fields::{ControlKind, Field};
use drawbar_format::formats::{ne5, ne7, ns2, ns3, ns4};
use drawbar_format::{Entity, Live, OrganPreset, PianoPreset, Program, Settings, Song, Synth};
use std::collections::BTreeSet;
use std::io::Cursor;

/// One new file of every format this crate can start, with the bytes of its body that
/// repeat the header's version.
fn new_files() -> Vec<(Entity, usize)> {
    let programs = [ne5::program::Location::new(0, 0).unwrap(); ne5::song::PROGRAM_COUNT];
    let song = ne5::song::new(
        ne5::song::Location::new(0, 0).unwrap(),
        ne5::song::DEFAULT_VERSION,
        programs,
    )
    .unwrap();
    vec![
        (
            Entity::Program(Program::Electro5(ne5::program::new(programs[0]))),
            2,
        ),
        (
            Entity::Live(Live::Electro5(ne5::live::new(
                ne5::live::Location::new(0, 0).unwrap(),
            ))),
            2,
        ),
        (
            Entity::Settings(Settings::Electro5(ne5::settings::new())),
            2,
        ),
        (Entity::Song(Song::Electro5(song)), 2),
        (
            Entity::Program(Program::Electro7(ne7::fresh::program(
                ne7::fresh::ProgramLocation::new(0, 0).unwrap(),
            ))),
            4,
        ),
        (
            Entity::Live(Live::Electro7(ne7::fresh::live(
                ne7::fresh::LiveLocation::new(0, 0).unwrap(),
            ))),
            4,
        ),
        (
            Entity::Settings(Settings::Electro7(ne7::fresh::settings())),
            4,
        ),
        (Entity::Program(Program::Stage2(ns2::program::new())), 2),
        (Entity::Program(Program::Stage3(ns3::program::new())), 4),
        (Entity::Synth(Synth::Stage3(ns3::synth::new())), 4),
        (Entity::Program(Program::Stage4(ns4::program::new())), 4),
        (
            Entity::OrganPreset(OrganPreset::Stage4(ns4::organ_preset::new())),
            4,
        ),
        (
            Entity::PianoPreset(PianoPreset::Stage4(ns4::piano_preset::new())),
            4,
        ),
        (Entity::Synth(Synth::Stage4(ns4::synth::new())), 4),
    ]
}

/// The signed controls and morph slots a new file leaves at their stored zero, by the start
/// of the format tag: which value is at rest, or where the slot sits, is not known.
const UNKNOWN: [(&str, &str); 4] = [
    ("ns3", "synth_pitch"),
    ("ns4", "delay_tempo_wheel"),
    ("ns4", "delay_tempo_aftertouch"),
    ("ns4", "delay_tempo_ctrl_pedal"),
];

fn leaf(field: &Field) -> &str {
    field.path.rsplit('.').next().unwrap_or(&field.path)
}

/// What is wrong with the value a new file holds in `field`, if anything.
fn astray(format: &str, field: &Field, stored: u64) -> Option<String> {
    let path = &field.path;
    let has_a_rest = match field.spec.control {
        ControlKind::Shift(_)
        | ControlKind::Bipolar(_)
        | ControlKind::Morph { .. }
        | ControlKind::Reference(_) => true,
        ControlKind::Toggle
        | ControlKind::Selector
        | ControlKind::Knob(_)
        | ControlKind::Drawbar { .. }
        | ControlKind::Pattern { .. }
        | ControlKind::Number => false,
    };
    let mut unknown = UNKNOWN.iter();
    if unknown.any(|(tag, name)| format.starts_with(tag) && *name == leaf(field)) {
        return (stored != 0).then(|| format!("{path} holds {stored}, but its rest is unknown"));
    }
    match field.spec.resting {
        Some(resting) if stored != resting => Some(format!("{path} holds {stored}, not {resting}")),
        None if has_a_rest => Some(format!("{path} names no resting value")),
        _ => None,
    }
}

/// Every field that reads as a bare number and names no resting value, by the start of the
/// format tag. A new file holds 0 or the instrument's own constant in them.
///
/// ⚠️ A number here may have a resting value nobody has read off an instrument. Before
/// adding one, look for it: a field that has one declares `Packed::RESTING` instead.
const BARE_NUMBERS: [(&[&str], &[&str]); 6] = [
    (
        &["ne5"],
        &[
            "acoustics",
            "clav_model",
            "dynamics",
            "fx4_feedback",
            "number",
            "piano_model",
            "program_version",
            "touch",
        ],
    ),
    (
        &["ne7p", "ne7l"],
        &[
            "amp_sim_eq_type",
            "analog_b_detune",
            "b3_vib_type",
            "delay_filter_type",
            "delay_ping_pong",
            "dyn_comp",
            "dynamics",
            "farfisa_vib_type",
            "filter_drive",
            "filter_track",
            "fm_body_partial",
            "fm_feedback",
            "fm_spectra_partial",
            "fx_focus",
            "glide",
            "kb_zone",
            "mod_1_type",
            "mod_2_type",
            "mode",
            "model",
            "reverb_dark_bright",
            "reverb_type",
            "rotary_source",
            "rotary_speed",
            "sample_number",
            "timbre",
            "touch",
            "unison",
            "unison_level",
            "version_echo",
            "vibrato_amount",
            "vibrato_delay",
            "voice_mode",
            "vox_vib_type",
        ],
    ),
    (
        &["ne7t"],
        &[
            "b3_key_click_level",
            "b3_perc_decay_fast",
            "b3_perc_decay_slow",
            "b3_perc_volume_normal",
            "b3_perc_volume_soft",
            "b3_tonewheel_mode",
            "control_change_mode",
            "device_change_mode",
            "display_brightness",
            "expression_pedal_gain",
            "expression_pedal_type",
            "foot_switch_type",
            "led_brightness",
            "midi_type",
            "organ_trigger_point",
            "output_velocity",
            "program_change_mode",
            "rotary_balance",
            "rotary_horn_acceleration",
            "rotary_horn_speed",
            "rotary_rotor_acceleration",
            "rotary_rotor_speed",
            "sustain_left_pedal",
            "sustain_pedal_type",
            "sustain_right_pedal",
            "switch_a",
            "switch_b",
            "transpose_at",
            "version_echo",
        ],
    ),
    (
        &["ns2"],
        &[
            "amp_sim_eq_source",
            "amp_type",
            "delay_source",
            "delay_tempo",
            "delay_tempo_aftertouch",
            "delay_tempo_ctrl_pedal",
            "delay_tempo_master_clock_divisor",
            "delay_tempo_wheel",
            "effect_1_rate_master_clock_divisor",
            "effect_1_source",
            "effect_2_rate_master_clock_divisor",
            "effect_2_source",
            "effect_focus",
            "extern_midi_bank_select_cc00",
            "extern_midi_bank_select_cc32",
            "extern_midi_cc_number",
            "extern_midi_channel",
            "extern_midi_control",
            "extern_midi_program",
            "extern_midi_velocity_curve",
            "organ_b3_vibrato_mode",
            "organ_farfisa_vibrato_mode",
            "organ_model",
            "organ_program_output",
            "organ_vox_vibrato_mode",
            "piano_clav_eq",
            "piano_clav_eq_hi",
            "piano_clavinet_model",
            "piano_dynamics",
            "piano_program_output",
            "piano_slot_detune",
            "piano_type",
            "rotary_speaker_source",
            "slot_selection",
            "synth_arp_master_clock_divisor",
            "synth_arp_master_range",
            "synth_arp_pattern",
            "synth_filter_type",
            "synth_glide_voice_mode",
            "synth_lfo_rate_clock_divisor",
            "synth_lfo_waveform",
            "synth_osc_mode",
            "synth_osc_waveform",
            "synth_program_output",
            "synth_unison",
            "synth_vibrato",
        ],
    ),
    (
        &["ns3"],
        &[
            "amp_sim_eq_source",
            "delay_filter",
            "delay_source",
            "delay_tempo_aftertouch_lsw",
            "delay_tempo_ctrl_pedal_lsw",
            "delay_tempo_lsw",
            "delay_tempo_wheel_lsw",
            "effect_1_source",
            "effect_2_source",
            "extern_kb_zone",
            "extern_midi_bank_select_cc00",
            "extern_midi_bank_select_cc32",
            "extern_midi_cc_number",
            "extern_midi_channel",
            "extern_midi_control",
            "extern_midi_program",
            "extern_midi_velocity_curve",
            "extern_octave_shift",
            "piano_model",
            "program_output_main",
            "program_output_sub_destination",
            "program_output_sub_source",
            "rotary_speaker_source",
            "synth_oscillator_1_wave_form",
            "synth_pitch_stick_range",
            "synth_preset_location",
        ],
    ),
    (
        &["ns4"],
        &[
            "analog_cat_knob_2",
            "analog_wave_partial_knob_3",
            "arp_pattern_length",
            "delay_tempo_fine",
            "filter_drive",
            "kb_zones_1_2_split_point_xfade",
            "kb_zones_2_3_split_point_xfade",
            "kb_zones_3_4_split_point_xfade",
            "model_slot",
            "model_variation",
            "organ_layer_focus",
            "organ_layer_focus_scene_2",
            "piano_layer_focus",
            "piano_layer_focus_scene_2",
            "pitch_stick_range",
            "program_transpose_amount",
            "rotary_speaker_stop_position",
            "sample_options",
            "sample_slot",
            "synth_layer_focus",
            "synth_layer_focus_scene_2",
            "timbre",
            "vibrato_delay",
        ],
    ),
];

#[test]
fn a_new_file_starts_every_field_at_its_resting_value() {
    let mut wrong = Vec::new();
    for (entity, _) in new_files() {
        // A song holds four program slots and no controls.
        let Some(registry) = entity.registry() else {
            assert!(matches!(entity, Entity::Song(_)));
            continue;
        };
        let format = entity.identity().format;
        let values = registry.field_values();
        for (field, value) in registry.fields().iter().zip(values) {
            wrong.extend(astray(format, field, value.bits).map(|why| format!("{format} {why}")));
        }
    }
    assert!(
        wrong.is_empty(),
        "new files start away from rest:\n{}",
        wrong.join("\n"),
    );
}

#[test]
fn every_bare_number_with_no_known_rest_is_listed() {
    let mut found: [BTreeSet<String>; BARE_NUMBERS.len()] = Default::default();
    for (entity, _) in new_files() {
        let Some(registry) = entity.registry() else {
            continue;
        };
        let format = entity.identity().format;
        let tagged = |(tags, _): &(&[&str], &[&str])| tags.iter().any(|t| format.starts_with(t));
        let nth = BARE_NUMBERS
            .iter()
            .position(tagged)
            .expect("a listed format");
        for field in registry.fields() {
            let numeric = matches!(
                field.spec.control,
                ControlKind::Number | ControlKind::Selector
            );
            let legal = (field.spec.legal)();
            let bare = legal.iter().all(|value| value.parse::<i64>().is_ok());
            if numeric && bare && field.spec.resting.is_none() {
                found[nth].insert(leaf(&field).to_string());
            }
        }
    }
    for ((tags, listed), found) in BARE_NUMBERS.iter().zip(found) {
        let listed: BTreeSet<String> = listed.iter().map(|name| name.to_string()).collect();
        let unlisted: Vec<_> = found.difference(&listed).collect();
        let stale: Vec<_> = listed.difference(&found).collect();
        assert!(
            unlisted.is_empty() && stale.is_empty(),
            "{tags:?}: not listed {unlisted:?}, listed but not found {stale:?}"
        );
    }
}

#[test]
fn a_new_file_states_one_version_in_its_header_and_its_body() {
    let mut wrong = Vec::new();
    for (entity, echo) in new_files() {
        let bytes = drawbar_format::to_bytes(&entity).unwrap();
        let file = drawbar_format::cbin::read_raw(&mut Cursor::new(&bytes)).unwrap();
        let body = (file.body.0[..echo].iter()).fold(0, |all, &byte| all << 8 | u32::from(byte));
        let header = file.header.version;
        if body != header {
            let format = entity.identity().format;
            wrong.push(format!("{format}: header {header}, body {body}"));
        }
    }
    assert!(wrong.is_empty(), "new files state two versions: {wrong:?}");
}
