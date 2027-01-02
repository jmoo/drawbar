//! The Stage bodies in the default suite. Synthetic specimens of each decoded body test
//! field placement, version gating, and the round-trip invariant without the corpus.
//!
//! Three synthetic bodies test the round trip: all zeros, all ones, and a body with 1 at
//! every bit no field claims and 0 at every claimed bit. The last isolates the unclaimed
//! bits, where the invariant can break without any decoded field changing.

use drawbar_format::cbin::{Cbin, Header};
use drawbar_format::components::{EqBand3, KbZoneStage4, ProgramCategory};
use drawbar_format::fields::{accepted, ControlKind, Field, FieldSpec, Registry, Unit};
use drawbar_format::formats::{ns2, ns3, ns4};
use drawbar_format::layout::{BodyLayout, LayoutField};
use drawbar_format::{Entity, Live, OrganPreset, PianoPreset, Program, Synth};

/// A body with 1 at every bit no [`LayoutField`] claims and 0 at every claimed bit, so
/// every unclaimed bit is set and no field has to decode a value it might refuse.
fn unclaimed_ones<const LEN: usize>(fields: &'static [LayoutField]) -> [u8; LEN] {
    fn clear(fields: &'static [LayoutField], base: u32, raw: &mut [u8]) {
        for field in fields {
            match field.nested {
                Some(nested) => clear(nested(), base + field.lo, raw),
                None => {
                    for bit in base + field.lo..=base + field.hi {
                        raw[bit as usize / 8] &= !(1 << (7 - bit % 8));
                    }
                }
            }
        }
    }
    let mut raw = [0xffu8; LEN];
    clear(fields, 0, &mut raw);
    raw
}

macro_rules! stage_body {
    ($name:ident, $body:ty, $len:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn unclaimed_bits_ride_through_a_re_encode() {
                let raw: [u8; $len] = unclaimed_ones(<$body>::layout());
                let body = <$body>::try_from(raw).expect("a body with every claimed bit zero");
                assert_eq!(
                    <[u8; $len]>::from(&body),
                    raw,
                    "a bit no field claims did not survive the round trip"
                );
            }

            #[test]
            fn an_all_ones_body_decodes_and_re_encodes_byte_for_byte() {
                let raw = [0xffu8; $len];
                let body = <$body>::try_from(raw).expect("every field decodes its maximum");
                assert_eq!(
                    <[u8; $len]>::from(&body),
                    raw,
                    "a field did not hold its maximum through the round trip"
                );
            }
        }
    };
}

macro_rules! stage_tag {
    ($name:ident, $body:ty, $len:expr, $format:expr, $versions:expr, $wrap:expr, $unwrap:pat => $inner:expr) => {
        mod $name {
            use super::*;

            fn file(body: $body, version: u32) -> Vec<u8> {
                let file = Cbin {
                    header: Header::new($format, (0, 0), version),
                    body,
                };
                drawbar_format::to_bytes(&$wrap(file)).expect("a synthetic file encodes")
            }

            #[test]
            fn a_zeroed_body_decodes_and_re_encodes_byte_for_byte() {
                let body = <$body>::try_from([0u8; $len]).expect("a zeroed body decodes");
                let version = *$versions.last().unwrap();
                let bytes = file(body, version);
                let entity = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes))
                    .expect("the file reads back");
                match &entity {
                    $unwrap => assert_eq!($inner.header.version, version, "header version"),
                    other => panic!("decoded to {other:?}"),
                }
                assert_eq!(
                    drawbar_format::to_bytes(&entity).unwrap(),
                    bytes,
                    "re-encoded file"
                );
            }

            #[test]
            fn an_unknown_version_is_refused() {
                let body = <$body>::try_from([0u8; $len]).unwrap();
                let bytes = file(body, 999_999);
                let err = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes))
                    .expect_err("version 999999 was accepted");
                assert!(err.to_string().contains("999999"), "{err}");
            }
        }
    };
}

stage_body!(stage2_program_body, ns2::Program, ns2::program::BODY_LEN);
stage_body!(stage3_program_body, ns3::Program, ns3::program::BODY_LEN);
stage_body!(stage3_synth_body, ns3::SynthPreset, ns3::synth::BODY_LEN);
stage_body!(stage4_program_body, ns4::Program, ns4::program::BODY_LEN);
stage_body!(
    stage4_synth_body,
    ns4::synth::SynthPreset,
    ns4::synth::BODY_LEN
);
stage_body!(
    stage4_piano_preset_body,
    ns4::piano_preset::PianoPreset,
    ns4::piano_preset::BODY_LEN
);
stage_body!(
    stage4_organ_preset_body,
    ns4::organ_preset::OrganPreset,
    ns4::organ_preset::BODY_LEN
);

stage_tag!(
    stage2_program,
    ns2::Program,
    ns2::program::BODY_LEN,
    ns2::program::FORMAT,
    ns2::program::KNOWN_VERSIONS,
    |f| Entity::Program(Program::Stage2(f)),
    Entity::Program(Program::Stage2(f)) => f
);
stage_tag!(
    stage2_live,
    ns2::Program,
    ns2::program::BODY_LEN,
    ns2::live::FORMAT,
    ns2::program::KNOWN_VERSIONS,
    |f| Entity::Live(Live::Stage2(f)),
    Entity::Live(Live::Stage2(f)) => f
);
stage_tag!(
    stage3_program,
    ns3::Program,
    ns3::program::BODY_LEN,
    ns3::program::FORMAT,
    ns3::program::KNOWN_VERSIONS,
    |f| Entity::Program(Program::Stage3(f)),
    Entity::Program(Program::Stage3(f)) => f
);
stage_tag!(
    stage3_live,
    ns3::Program,
    ns3::program::BODY_LEN,
    ns3::live::FORMAT,
    ns3::program::KNOWN_VERSIONS,
    |f| Entity::Live(Live::Stage3(f)),
    Entity::Live(Live::Stage3(f)) => f
);
stage_tag!(
    stage3_synth,
    ns3::SynthPreset,
    ns3::synth::BODY_LEN,
    ns3::synth::FORMAT,
    ns3::synth::KNOWN_VERSIONS,
    |f| Entity::Synth(Synth::Stage3(f)),
    Entity::Synth(Synth::Stage3(f)) => f
);
stage_tag!(
    stage4_program,
    ns4::Program,
    ns4::program::BODY_LEN,
    ns4::program::FORMAT,
    ns4::program::KNOWN_VERSIONS,
    |f| Entity::Program(Program::Stage4(f)),
    Entity::Program(Program::Stage4(f)) => f
);
stage_tag!(
    stage4_live,
    ns4::Program,
    ns4::program::BODY_LEN,
    ns4::live::FORMAT,
    ns4::program::KNOWN_VERSIONS,
    |f| Entity::Live(Live::Stage4(f)),
    Entity::Live(Live::Stage4(f)) => f
);
stage_tag!(
    stage4_synth,
    ns4::synth::SynthPreset,
    ns4::synth::BODY_LEN,
    ns4::synth::FORMAT,
    ns4::synth::KNOWN_VERSIONS,
    |f| Entity::Synth(Synth::Stage4(f)),
    Entity::Synth(Synth::Stage4(f)) => f
);
stage_tag!(
    stage4_piano_preset,
    ns4::piano_preset::PianoPreset,
    ns4::piano_preset::BODY_LEN,
    ns4::piano_preset::FORMAT,
    ns4::piano_preset::KNOWN_VERSIONS,
    |f| Entity::PianoPreset(PianoPreset::Stage4(f)),
    Entity::PianoPreset(PianoPreset::Stage4(f)) => f
);
stage_tag!(
    stage4_organ_preset,
    ns4::organ_preset::OrganPreset,
    ns4::organ_preset::BODY_LEN,
    ns4::organ_preset::FORMAT,
    ns4::organ_preset::KNOWN_VERSIONS,
    |f| Entity::OrganPreset(OrganPreset::Stage4(f)),
    Entity::OrganPreset(OrganPreset::Stage4(f)) => f
);

#[test]
fn program_split_bits_have_exact_placements() {
    let mut raw = [0u8; ns2::program::BODY_LEN];
    raw[3] = 0x04;
    let stage2 = ns2::Program::try_from(raw).unwrap();
    assert!(stage2.split_enabled(), "Stage 2 split at byte 3");
    assert_eq!(
        <[u8; ns2::program::BODY_LEN]>::from(&stage2),
        raw,
        "Stage 2"
    );

    let mut raw = [0u8; ns3::program::BODY_LEN];
    raw[5] = 0x10;
    let stage3 = ns3::Program::try_from(raw).unwrap();
    assert!(stage3.split_enabled, "Stage 3 split at byte 5");
    assert_eq!(
        <[u8; ns3::program::BODY_LEN]>::from(&stage3),
        raw,
        "Stage 3"
    );

    let mut raw = [0u8; ns4::program::BODY_LEN];
    raw[5] = 0x80;
    let stage4 = ns4::Program::try_from(raw).unwrap();
    assert!(stage4.split_enabled, "Stage 4 split at byte 5");
    assert_eq!(
        <[u8; ns4::program::BODY_LEN]>::from(&stage4),
        raw,
        "Stage 4"
    );
}

/// In each Stage 4 preset, layer B's keyboard zone sits one layer stride after layer A's.
///
/// Inferred from specimens; not confirmed on hardware.
#[test]
fn stage4_preset_zones_sit_one_stride_apart() {
    let mut raw = [0u8; ns4::synth::BODY_LEN];
    raw[42] |= 0b0010_0100;
    raw[93] |= 0b0010_0100;
    let body = ns4::synth::SynthPreset::try_from(raw).unwrap();
    assert_eq!(
        body.synth_a_performance.kb_zones,
        KbZoneStage4::V9,
        "synth A"
    );
    assert_eq!(
        body.synth_b_performance.kb_zones,
        KbZoneStage4::V9,
        "synth B"
    );
    assert_eq!(<[u8; ns4::synth::BODY_LEN]>::from(&body), raw);

    let mut raw = [0u8; ns4::organ_preset::BODY_LEN];
    raw[23] |= 0b1001_0000;
    raw[54] |= 0b1001_0000;
    let body = ns4::organ_preset::OrganPreset::try_from(raw).unwrap();
    assert_eq!(body.organ_a.kb_zones, KbZoneStage4::V9, "organ A");
    assert_eq!(body.organ_b.kb_zones, KbZoneStage4::V9, "organ B");
    assert_eq!(<[u8; ns4::organ_preset::BODY_LEN]>::from(&body), raw);

    let mut raw = [0u8; ns4::piano_preset::BODY_LEN];
    raw[18] |= 0b1001_0000;
    raw[30] |= 0b1001_0000;
    let body = ns4::piano_preset::PianoPreset::try_from(raw).unwrap();
    assert_eq!(body.piano_a.kb_zones, KbZoneStage4::V9, "piano A");
    assert_eq!(body.piano_b.kb_zones, KbZoneStage4::V9, "piano B");
    assert_eq!(<[u8; ns4::piano_preset::BODY_LEN]>::from(&body), raw);
}

/// Each Stage 4 preset nests the layer type its program declares, so this checks the
/// nesting offsets. Each bit sits at the far end of its layer, where a block placed one
/// byte off would show first.
#[test]
fn stage4_preset_layers_end_where_the_offsets_say() {
    let mut raw = [0u8; ns4::organ_preset::BODY_LEN];
    raw[51] = 0b0000_1000; // organ A percussion volume soft, bit 412
    raw[82] = 0b0000_1000; // organ B percussion volume soft, bit 660
    let body = ns4::organ_preset::OrganPreset::try_from(raw).unwrap();
    assert!(body.organ_a.percussion_volume_soft_enabled);
    assert!(body.organ_b.percussion_volume_soft_enabled);
    assert_eq!(<[u8; ns4::organ_preset::BODY_LEN]>::from(&body), raw);

    let mut raw = [0u8; ns4::piano_preset::BODY_LEN];
    raw[24] = 0b0000_1000; // piano A soft release, bit 196
    raw[36] = 0b0000_1000; // piano B soft release, bit 292
    let body = ns4::piano_preset::PianoPreset::try_from(raw).unwrap();
    assert!(body.piano_a.soft_rel_enabled);
    assert!(body.piano_b.soft_rel_enabled);
    assert_eq!(<[u8; ns4::piano_preset::BODY_LEN]>::from(&body), raw);

    let mut raw = [0u8; ns4::synth::BODY_LEN];
    raw[46] = 0b1000_0000; // synth A extern, bit 368
    raw[97] = 0b1000_0000; // synth B extern, bit 776
    raw[148] = 0b1000_0000; // synth C extern, bit 1184
    let body = ns4::synth::SynthPreset::try_from(raw).unwrap();
    assert!(body.synth_a_performance.extern_enabled);
    assert!(body.synth_b_performance.extern_enabled);
    assert!(body.synth_c_performance.extern_enabled);
    assert_eq!(<[u8; ns4::synth::BODY_LEN]>::from(&body), raw);
}

/// Look one field up in a body's registry, failing by name when it is not there.
fn spec<'a>(specs: &'a [FieldSpec], name: &str) -> &'a FieldSpec {
    specs
        .iter()
        .find(|spec| spec.name == name)
        .unwrap_or_else(|| panic!("no field {name}"))
}

/// Like every other morphable parameter in the body, a Stage 2 delay parameter is
/// followed by its three morph slots, which carry its name and share one width.
#[test]
fn stage2_delay_slots_carry_the_name_of_what_they_morph() {
    let specs = ns2::Slot::field_specs();
    for parameter in [
        "delay_tempo_master_clock_divisor",
        "delay_tempo",
        "delay_amount",
    ] {
        let widths: Vec<u32> = ["wheel", "aftertouch", "ctrl_pedal"]
            .iter()
            .map(|control| spec(&specs, &format!("{parameter}_{control}")).width)
            .collect();
        assert_eq!(widths[0], widths[1], "{parameter}");
        assert_eq!(widths[1], widths[2], "{parameter}");
    }
}

/// A morph slot beside a switch binds to that switch in every body, so it is drawn on the
/// switch and not as a control of its own.
#[test]
fn switch_morph_slots_bind_to_the_switch_beside_them() {
    let bound = |specs: &[FieldSpec], slot: &str, parent: &str| {
        assert_eq!(
            spec(specs, slot).morph_parent().as_deref(),
            Some(parent),
            "{slot}",
        );
    };

    let globals = ns2::Program::field_specs();
    let slot = ns2::Slot::field_specs();
    let panel = ns3::Panel::field_specs();
    let voice = ns4::SynthVoice::field_specs();
    for control in ["wheel", "aftertouch", "ctrl_pedal"] {
        bound(
            &globals,
            &format!("rotary_speaker_speed_{control}"),
            "rotary_speaker_speed",
        );
        bound(
            &slot,
            &format!("synth_skip_sample_attack_{control}"),
            "synth_skip_sample_attack",
        );
        bound(
            &panel,
            &format!("extern_midi_cc_{control}"),
            "extern_midi_cc",
        );
        bound(
            &voice,
            &format!("filter_resonance_{control}"),
            "filter_resonance_freq_hp",
        );
    }
}

/// A Stage 2 slot names every section's keyboard zone and every clocked parameter's
/// divisor the same way, so a caller finds them by section.
#[test]
fn a_stage2_slot_spells_its_repeated_concepts_alike() {
    let specs = ns2::Slot::field_specs();
    for section in ["organ", "piano", "synth", "extern"] {
        spec(&specs, &format!("{section}_kb_zone"));
    }
    for run in ["effect_1_rate", "effect_2_rate", "delay_tempo"] {
        spec(&specs, &format!("{run}_master_clock_divisor"));
    }
}

#[test]
fn every_stage_offers_the_same_rotor_speeds() {
    let legal = |specs: &[FieldSpec], name: &str| (spec(specs, name).legal)();
    let stage2 = ns2::Program::field_specs();
    let stage3 = ns3::Program::field_specs();
    let stage4 = ns4::Program::field_specs();
    assert_eq!(
        legal(&stage2, "rotary_speaker_speed"),
        legal(&stage3, "rotary_speaker_speed"),
    );
    assert_eq!(
        legal(&stage3, "rotary_speaker_speed"),
        legal(&stage4, "rotary_speaker_slow_fast"),
    );
}

/// A MIDI number, a filter cutoff, and half of a split word are not panel `0..10` knobs,
/// so an interface must not show them with a panel reading.
#[test]
fn slots_that_are_not_panel_knobs_are_not_typed_as_knobs() {
    let slot = ns2::Slot::field_specs();
    for midi in [
        "extern_midi_cc_number",
        "extern_midi_program",
        "extern_midi_bank_select_cc00",
        "extern_midi_bank_select_cc32",
    ] {
        assert_eq!(spec(&slot, midi).control, ControlKind::Number, "{midi}");
    }

    let panel = ns3::Panel::field_specs();
    assert_eq!(spec(&panel, "delay_tempo_lsw").control, ControlKind::Number);
    for (slot, parent) in [
        ("delay_tempo_wheel", "delay_tempo"),
        ("delay_tempo_lsw_wheel", "delay_tempo_lsw"),
    ] {
        let control = spec(&panel, slot).control;
        assert_eq!(control, ControlKind::Morph { of: Some(parent) }, "{slot}");
    }

    let voice = ns4::SynthVoice::field_specs();
    assert_eq!(
        spec(&voice, "filter_freq").control,
        ControlKind::Knob(Unit::Hertz),
        "filter_freq"
    );
}

/// A header value wider than a category id names no category; it is never truncated to
/// one.
#[test]
fn a_program_category_reads_the_whole_aux_id() {
    let mut header = Header::new(ns3::program::FORMAT, (0, 0), 304);

    header.aux = 0x07;
    assert_eq!(ProgramCategory::of(&header), Some(ProgramCategory::Organ));

    header.aux = 0x0107;
    assert_eq!(ProgramCategory::of(&header), None, "0x0107 is not Organ");

    header.aux = 0xffff_ffff;
    assert_eq!(
        ProgramCategory::of(&header),
        None,
        "0xffffffff is no category"
    );
}

/// A Stage 4 program with `value` stored in the bits `lo..=hi` and every other bit clear.
fn stage4_storing(lo: usize, hi: usize, value: u64) -> ns4::Program {
    let mut raw = [0u8; ns4::program::BODY_LEN];
    for (from_end, bit) in (lo..=hi).rev().enumerate() {
        raw[bit / 8] |= (((value >> from_end) & 1) as u8) << (7 - bit % 8);
    }
    let body = ns4::Program::try_from(raw).unwrap();
    assert_eq!(<[u8; ns4::program::BODY_LEN]>::from(&body), raw);
    body
}

/// Each zone picture as a Stage 4's panel lights it for the stored value.
///
/// Confirmed on hardware.
#[test]
fn a_stage4_zone_reads_as_the_panel_lights_it() {
    let lit = [
        "o---",
        "-o--",
        "oo--",
        "-oo-",
        "ooo-",
        "oooo",
        "-ooo",
        "unknown (7)",
        "--oo",
        "--o-",
        "---o",
    ];
    for (stored, picture) in lit.into_iter().enumerate() {
        let body = stage4_storing(1584, 1587, stored as u64);
        assert_eq!(body.piano_a.kb_zones.to_string(), picture, "{stored}");
    }
}

/// A split point is one of eleven notes, alternating C and F from C2 to C7.
///
/// Confirmed on hardware, but for F6.
#[test]
fn a_stage4_split_point_runs_from_c2_to_c7() {
    let notes = [
        "C2", "F2", "C3", "F3", "C4", "F4", "C5", "F5", "C6", "F6", "C7",
    ];
    for (stored, note) in notes.into_iter().enumerate() {
        let body = stage4_storing(44, 47, stored as u64);
        assert_eq!(body.kb_zones_1_2_split_point.to_string(), note, "{stored}");
    }
}

/// The settings a Stage 4's menus and panel store, each alone in an otherwise clear body.
///
/// Confirmed on hardware.
#[test]
fn stage4_panel_settings_sit_where_the_instrument_stores_them() {
    type Read = fn(&ns4::Program) -> String;
    let stored: [(usize, usize, u64, &str, Read); 14] = [
        (77, 78, 2, "Synth", |p| p.fx_focus.to_string()),
        (323, 324, 2, "Hard", |p| p.aux_kb_curve.to_string()),
        (326, 327, 1, "Sub I", |p| p.organ_output.to_string()),
        (328, 330, 5, "Auto", |p| p.rotary_speaker_output.to_string()),
        (333, 335, 4, "Follow", |p| p.piano_b_output.to_string()),
        (341, 343, 3, "Sub III", |p| p.synth_c_output.to_string()),
        (506, 506, 1, "true", |p| p.aux_kb_organ_a.to_string()),
        (1551, 1551, 1, "true", |p| p.aux_kb_piano_b.to_string()),
        (2852, 2852, 1, "true", |p| {
            p.synth_filter_group_enabled.to_string()
        }),
        (2857, 2857, 1, "true", |p| p.aux_kb_synth_b.to_string()),
        (2973, 2974, 1, "Mono", |p| {
            p.synth_a_performance.voice_mode.to_string()
        }),
        (2973, 2974, 2, "Legato", |p| {
            p.synth_a_performance.voice_mode.to_string()
        }),
        (2999, 3006, 6, "5", |p| {
            p.synth_a_performance.extern_bank_lsb.to_string()
        }),
        (1183, 1189, 68, "-60", |p| {
            p.organ_fx.amp_sim_eq_mid.to_string()
        }),
    ];
    for (lo, hi, bits, name, read) in stored {
        assert_eq!(
            read(&stage4_storing(lo, hi, bits)),
            name,
            "bits {lo}..={hi}"
        );
    }
}

/// A Stage 4 program of version `version` holding `raw`, as a caller of the registry gets it.
fn stage4_entity(raw: [u8; ns4::program::BODY_LEN], version: u32) -> Entity {
    Entity::Program(Program::Stage4(Cbin {
        header: Header::new(ns4::program::FORMAT, (0, 0), version),
        body: ns4::Program::try_from(raw).unwrap(),
    }))
}

/// The body opens with the header's version word. An edit that reached it would leave a
/// file whose two version words disagree.
#[test]
fn no_edit_reaches_a_stage4_programs_version_echo() {
    let mut raw = [0u8; ns4::program::BODY_LEN];
    raw[..4].copy_from_slice(&313u32.to_be_bytes());
    assert_eq!(ns4::Program::try_from(raw).unwrap().version_echo(), 313);
    let mut entity = stage4_entity(raw, 313);
    let before = drawbar_format::to_bytes(&entity).unwrap();
    let registry = entity.registry_mut().unwrap();
    assert!(registry.set_field("version_echo", "57").is_err());
    assert!(registry.fields().iter().all(|f| f.path != "version_echo"));
    assert_eq!(drawbar_format::to_bytes(&entity).unwrap(), before);
}

/// A caller of the registry reads, is offered and writes a zone as the picture the panel
/// lights.
#[test]
fn a_stage4_zone_is_shown_and_set_as_its_picture() {
    let zones = ["organ_a", "piano_a", "synth_a_performance"].map(|l| format!("{l}.kb_zones"));
    let mut entity = stage4_entity([0; ns4::program::BODY_LEN], 313);
    let registry = entity.registry_mut().unwrap();
    for path in &zones {
        registry.set_field(path, "---o").unwrap();
    }
    for path in &zones {
        let fields = registry.fields();
        let zone = fields.iter().find(|f| f.path == *path).unwrap();
        let raw = registry.field_values();
        let raw = raw.iter().find(|f| f.name == *path).unwrap();
        assert_eq!((raw.bits, raw.value.as_str()), (10, "---o"), "{path}");
        assert_eq!(
            (zone.value.as_str(), zone.display.as_str()),
            ("---o", "---o")
        );
        let legal = (zone.spec.legal)();
        assert_eq!(legal[5], "oooo", "{path}");
        assert_eq!(legal[7], "unknown (7)", "{path}");
        for value in legal {
            registry.set_field(path, &value).unwrap();
        }
    }
}

/// Only the rotary speaker has an Auto output, and only a layer can follow another.
#[test]
fn a_stage4_output_offers_only_what_its_own_menu_has() {
    let specs = ns4::Program::field_specs();
    for layer in ["piano_b", "synth_b", "synth_c"] {
        let legal = (spec(&specs, &format!("{layer}_output")).legal)();
        assert!(!legal.contains(&"Auto".to_string()), "{layer}: {legal:?}");
        assert_eq!(legal[4], "Follow", "{layer}");
    }
    let legal = (spec(&specs, "rotary_speaker_output").legal)();
    assert!(!legal.contains(&"Follow".to_string()), "{legal:?}");
    assert_eq!(legal[5], "Auto");
}

/// The fine delay tempo is the low seven bits of the byte whose high bit ends the coarse
/// one.
#[test]
fn a_stage4_fine_delay_tempo_shares_its_byte_with_the_coarse_one() {
    let mut raw = [0u8; 52];
    raw[30] = 0x80;
    let mut chain = ns4::FxChain::try_from(raw).unwrap();
    assert_eq!(chain.delay_tempo.as_u8(), 1);
    assert_eq!(chain.delay_tempo_fine.as_u8(), 0);
    chain.set_field("delay_tempo_fine", "127").unwrap();
    assert_eq!(chain.delay_tempo.as_u8(), 1);
    raw[30] = 0xff;
    assert_eq!(<[u8; 52]>::from(&chain), raw);
}

/// The field of `registry` at `path`.
fn field_at(registry: &dyn Registry, path: &str) -> Field {
    let mut fields = registry.fields().into_iter();
    fields
        .find(|f| f.path == path)
        .unwrap_or_else(|| panic!("no field {path}"))
}

/// The stored bits of the field at `path`.
fn stored_at(registry: &dyn Registry, path: &str) -> u64 {
    let values = registry.field_values();
    values.iter().find(|v| v.name == path).unwrap().bits
}

/// What each Stage 4 list offers, in stored order, in the words the panel and the manual
/// use. A path is matched by its end, so one row covers every layer and chain.
const STAGE4_WORDS: [(&str, &str); 35] = [
    ("fx_focus", "Organ, Piano, Synth"),
    ("aux_kb_curve", "Soft, Medium, Hard"),
    ("organ_output", "Main, Sub I, Sub II, Sub III"),
    ("piano_a_output", "Main, Sub I, Sub II, Sub III"),
    ("synth_a_output", "Main, Sub I, Sub II, Sub III"),
    ("piano_b_output", "Main, Sub I, Sub II, Sub III, Follow"),
    ("synth_b_output", "Main, Sub I, Sub II, Sub III, Follow"),
    ("synth_c_output", "Main, Sub I, Sub II, Sub III, Follow"),
    (
        "rotary_speaker_output",
        "Main, Sub I, Sub II, Sub III, Auto",
    ),
    ("_split_point", "C2, F2, C3, F3, C4, F4, C5, F5, C6, F6, C7"),
    (
        ".kb_zones",
        "o---, -o--, oo--, -oo-, ooo-, oooo, -ooo, --oo, --o-, ---o",
    ),
    (".model", "B3, Vox, Farf, Pipe 1, Pipe 2, B3 Bass"),
    (
        ".piano_type",
        "Grand, Upright, Electric, Clav, Digital, Misc",
    ),
    (".touch", "Heavy, Medium, Light"),
    (".unison_level", "None, 1, 2, 3"),
    (".dyn_comp", "None, 1, 2, 3"),
    (".vibrato_mode", "None, On, Delay, Wheel, Aftertouch, Pedal"),
    (".voice_mode", "Poly, Mono, Legato"),
    (".voice_priority", "None, Lo, Hi"),
    (".extern_kb_velocity", "Soft, Normal, Hard"),
    (".arpeggiator_mode", "Arp, Poly, Gate"),
    (".arp_direction", "Up, Down, Up/Down, Random"),
    (
        ".analog_type_knob_1",
        "Analog, FM Harmonic, FM Inharmonic, Wave",
    ),
    (".lfo_target", "None, Osc Ctrl, Osc Pitch, Filter"),
    (
        ".lfo_shape",
        "Triangle, Sawtooth 1, Sawtooth 2, Square, Sample & Hold",
    ),
    (".amp_env_velocity", "None, 1, 2, 1 & 2"),
    (".filter_type", "LP12, LP24, LP M, LP+HP, BP, HP"),
    (".filter_track", "Off, 1/3, 2/3, 1"),
    (
        ".mod_1_mode",
        "A-Pan, A-Pan + Variation, Trem, Trem + Variation, RM, RM + Variation, A-Wah, \
         A-Wah + Variation, Wah, Wah Ped, Pump, Pump Ped",
    ),
    (
        ".mod_2_mode",
        "Phaser, Phaser + Variation, Flanger, Flanger + Variation, Chorus, \
         Chorus + Variation, Vibe, Vibe + Variation, Ensemble, Ensemble + Variation, Spin, \
         Spin + Variation",
    ),
    (
        ".amp_sim_eq_mode",
        "None, Twin, Twin + Variation, JC, JC + Variation, Small, Small + Variation, \
         To Rotary, LP24 Filter, HP24 Filter",
    ),
    (
        ".reverb_type",
        "Spring, Spring + Variation, Booth, Booth + Variation, Room, Room + Variation, \
         Stage, Stage Chorale, Hall, Hall Chorale, Cathedral, Cathedral Chorale",
    ),
    (".reverb_dark_bright", "None, Dark, Bright"),
    (
        ".delay_effects",
        "Off, Ensemble, Ensemble + Variation, Vibe, Vibe + Variation, Chorus, \
         Chorus + Variation, Flam, Flam + Variation, Space, Space + Variation",
    ),
    (".delay_filter_type", "Off, LP, HP, BP"),
];

/// A caller of the registry reads, is offered and writes every named list of a Stage 4
/// program in the panel's words, never in the library's own names for them.
#[test]
fn every_stage4_list_is_shown_and_set_in_the_panels_words() {
    let mut entity = stage4_entity([0; ns4::program::BODY_LEN], 313);
    let registry = entity.registry_mut().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for field in registry.fields() {
        let named: Vec<String> = (field.spec.legal)()
            .into_iter()
            .filter(|value| !value.starts_with("unknown ("))
            .collect();
        let numbers = named.iter().all(|value| value.parse::<u16>().is_ok());
        if field.spec.control != ControlKind::Selector || numbers {
            continue;
        }
        let path = field.path.as_str();
        let Some((end, words)) = STAGE4_WORDS.iter().find(|(end, _)| path.ends_with(end)) else {
            panic!("{path} is a list of names this table leaves out: {named:?}");
        };
        seen.insert(*end);
        assert_eq!(named.join(", "), *words, "{path}");
        for word in &named {
            registry.set_field(path, word).unwrap();
            let after = field_at(registry, path);
            assert_eq!((&after.value, &after.display), (word, word), "{path}");
        }
    }
    let unread: Vec<_> = STAGE4_WORDS
        .iter()
        .filter(|(end, _)| !seen.contains(end))
        .collect();
    assert!(unread.is_empty(), "no field reads {unread:?}");
    for (path, code) in [
        ("synth_a_voice.filter_track", "V1Slash3"),
        ("synth_a_voice.filter_type", "LpPlusHp"),
        ("synth_a_voice.analog_type_knob_1", "FmHarmonic"),
    ] {
        assert!(registry.set_field(path, code).is_err(), "{path} = {code}");
    }
}

/// A control with a center reads either side of 0, over the range the instrument stores.
/// A stored value past it is kept, and is not offered as a setting.
///
/// Confirmed on hardware.
#[test]
fn a_stage4_control_with_a_center_reads_either_side_of_zero() {
    let shift = ControlKind::Shift(Unit::Semitones);
    for (path, limit, lowest, width, control) in [
        ("synth_a_pan", 30, 34, 6, ControlKind::Bipolar(Unit::Pan)),
        ("synth_c_pan", 30, 34, 6, ControlKind::Bipolar(Unit::Pan)),
        ("synth_a_voice.pitch_coarse", 24, 40, 6, shift),
        (
            "synth_b_voice.pitch_fine",
            50,
            78,
            7,
            ControlKind::Bipolar(Unit::None),
        ),
        (
            "organ_fx.amp_sim_eq_mid",
            60,
            68,
            7,
            ControlKind::Bipolar(Unit::None),
        ),
    ] {
        let mut entity = stage4_entity([0; ns4::program::BODY_LEN], 313);
        let registry = entity.registry_mut().unwrap();
        let spec = field_at(registry, path).spec;
        assert_eq!((spec.width, spec.control), (width, control), "{path}");
        assert_eq!(
            accepted(&(spec.legal)()),
            format!("-{limit} .. {limit}"),
            "{path}"
        );
        for (value, stored) in [(0, 0), (limit, limit as u64), (-limit, lowest)] {
            registry.set_field(path, &value.to_string()).unwrap();
            assert_eq!(stored_at(registry, path), stored, "{path} = {value}");
            assert_eq!(field_at(registry, path).value, value.to_string(), "{path}");
        }
        let past = (limit + 1).to_string();
        let refused = registry.set_field(path, &past).unwrap_err().to_string();
        assert!(
            refused.contains(&format!("accepts -{limit} .. {limit}")),
            "{refused}"
        );

        let kept = format!("unknown ({past})");
        registry.set_field(path, &kept).unwrap();
        assert_eq!(stored_at(registry, path), limit as u64 + 1, "{path}");
        assert_eq!(field_at(registry, path).value, kept, "{path}");
    }
}

/// The Extern menu's bank and controller numbers read as the menu shows them. The file
/// stores each plus one.
///
/// Confirmed on hardware.
#[test]
fn a_stage4_extern_number_reads_as_the_menu_shows_it() {
    let mut entity = stage4_entity([0; ns4::program::BODY_LEN], 313);
    let registry = entity.registry_mut().unwrap();
    for (path, shown, stored, highest) in [
        ("synth_a_performance.extern_bank_msb", "1", 2, 127),
        ("synth_a_performance.extern_bank_msb", "127", 128, 127),
        ("synth_a_performance.extern_bank_lsb", "5", 6, 127),
        ("synth_a_performance.extern_cc_number1", "7", 8, 126),
        ("synth_a_performance.extern_cc_number2", "119", 120, 126),
        ("synth_b_performance.extern_cc_number1", "11", 12, 126),
        ("synth_c_performance.extern_cc_number2", "0", 1, 126),
    ] {
        registry.set_field(path, "none").unwrap();
        assert_eq!(stored_at(registry, path), 0, "{path}");
        registry.set_field(path, shown).unwrap();
        assert_eq!(stored_at(registry, path), stored, "{path} = {shown}");
        let field = field_at(registry, path);
        assert_eq!(
            (field.value.as_str(), field.display.as_str()),
            (shown, shown)
        );
        assert_eq!(
            accepted(&(field.spec.legal)()),
            format!("none, 0 .. {highest}"),
            "{path}"
        );
        let past = (highest + 1).to_string();
        assert!(registry.set_field(path, &past).is_err(), "{path} = {past}");
        for value in (field.spec.legal)() {
            registry.set_field(path, &value).unwrap();
            assert_eq!(field_at(registry, path).value, value, "{path}");
        }
    }
}

/// The oscillator type's names are those of version 3.13. An older program holds the
/// stored number, and takes no name.
#[test]
fn a_stage4_program_older_than_3_13_does_not_name_its_oscillator_type() {
    for layer in ["a", "b", "c"] {
        let path = format!("synth_{layer}_voice.analog_type_knob_1");
        let mut entity = stage4_entity([0; ns4::program::BODY_LEN], 304);
        let registry = entity.registry_mut().unwrap();
        assert!(registry.set_field(&path, "FM Harmonic").is_err(), "{path}");
        registry.set_field(&path, "1").unwrap();
        let field = field_at(registry, &path);
        assert_eq!((field.value.as_str(), field.display.as_str()), ("1", "1"));
        assert_eq!((field.spec.legal)(), ["0", "1", "2", "3"]);
        let values = registry.field_values();
        let value = values.iter().find(|v| v.name == path).unwrap();
        assert_eq!((value.bits, value.value.as_str()), (1, "1"));

        let bytes = drawbar_format::to_bytes(&entity).unwrap();
        let mut named = stage4_entity([0; ns4::program::BODY_LEN], 313);
        let registry = named.registry_mut().unwrap();
        assert!(registry.set_field(&path, "1").is_err(), "{path}");
        registry.set_field(&path, "FM Harmonic").unwrap();
        let newer = drawbar_format::to_bytes(&named).unwrap();
        assert_eq!(bytes[44..], newer[44..], "{path}: both store 1");
    }
}

/// Every value a seven-bit slot holds reads back, and writes the same bytes, whatever the
/// bits around it hold. `readings` are the field's words at chosen stored values.
fn every_seven_bit_pattern_survives<const LEN: usize, B>(
    lo: usize,
    read: fn(&B) -> (u8, String),
    readings: &[(u8, &str)],
) where
    B: TryFrom<[u8; LEN]>,
    for<'a> [u8; LEN]: From<&'a B>,
{
    for background in [0x00, 0xff] {
        for stored in 0..=127u8 {
            let mut raw = [background; LEN];
            for bit in 0..7 {
                let (byte, mask) = ((lo + bit) / 8, 0x80 >> ((lo + bit) % 8));
                match stored >> (6 - bit) & 1 {
                    1 => raw[byte] |= mask,
                    _ => raw[byte] &= !mask,
                }
            }
            let body = B::try_from(raw).unwrap_or_else(|_| panic!("{stored} is refused"));
            assert_eq!(<[u8; LEN]>::from(&body), raw, "{stored} on {background:#x}");
            let (value, reading) = read(&body);
            assert_eq!(value, stored, "bit {lo} on {background:#x}");
            if let Some((_, expected)) = readings.iter().find(|(at, _)| *at == stored) {
                assert_eq!(reading, *expected, "bit {lo} holding {stored}");
            }
        }
    }
}

#[test]
fn the_stage_2_first_filter_modulation_reads_up_from_zero() {
    every_seven_bit_pattern_survives::<249, ns2::Slot>(
        1404,
        |slot| {
            let amount = slot.synth_filter_mod_1;
            (amount.as_u8(), amount.to_string())
        },
        &[(0, "0 (0.0)"), (64, "64 (5.0)"), (127, "127 (10.0)")],
    );
}

#[test]
fn a_stage_3_equalizer_band_is_flat_at_60() {
    let readings = &[
        (0, "0 (-15.0)"),
        (60, "60 (+0.0)"),
        (64, "64 (+1.0)"),
        (120, "120 (+15.0)"),
    ];
    fn read(band: EqBand3) -> (u8, String) {
        (band.as_u8(), band.to_string())
    }
    let check = |lo, band| every_seven_bit_pattern_survives::<263, ns3::Panel>(lo, band, readings);
    check(1859, |panel| read(panel.amp_sim_eq_treble));
    check(1866, |panel| read(panel.amp_sim_eq_mid_res));
    check(1873, |panel| read(panel.amp_sim_eq_bass_dry_wet));
}

/// The three 15-bit delay tempo morphs at `slots`, each read by `read` as its high eight
/// bits and its low seven. A value written to one slot reads back whole, writes the same
/// bytes, and leaves the other two slots as they were.
fn every_delay_tempo_morph_keeps_to_its_slot<const LEN: usize, B>(
    slots: [usize; 3],
    read: fn(&B) -> [(u8, u8); 3],
) where
    B: TryFrom<[u8; LEN]>,
    for<'a> [u8; LEN]: From<&'a B>,
{
    for background in [0xa5, 0xff] {
        let empty = B::try_from([background; LEN]);
        let around = read(&empty.unwrap_or_else(|_| panic!("{background:#x} is refused")));
        for (nth, lo) in slots.into_iter().enumerate() {
            for stored in 0..1u16 << 15 {
                let mut raw = [background; LEN];
                for bit in 0..15 {
                    let (byte, mask) = ((lo + bit) / 8, 0x80 >> ((lo + bit) % 8));
                    match stored >> (14 - bit) & 1 {
                        1 => raw[byte] |= mask,
                        _ => raw[byte] &= !mask,
                    }
                }
                let body = B::try_from(raw).unwrap_or_else(|_| panic!("{stored:#x} is refused"));
                assert_eq!(<[u8; LEN]>::from(&body), raw, "{stored:#x} at bit {lo}");
                let mut expected = around;
                expected[nth] = ((stored >> 7) as u8, (stored & 0x7f) as u8);
                assert_eq!(read(&body), expected, "{stored:#x} at bit {lo}");
            }
        }
    }
}

fn stage4_delay_tempo_morphs(fx: &ns4::FxChain) -> [(u8, u8); 3] {
    [
        (
            fx.delay_tempo_wheel.as_u8(),
            fx.delay_tempo_fine_wheel.as_u8(),
        ),
        (
            fx.delay_tempo_aftertouch.as_u8(),
            fx.delay_tempo_fine_aftertouch.as_u8(),
        ),
        (
            fx.delay_tempo_ctrl_pedal.as_u8(),
            fx.delay_tempo_fine_ctrl_pedal.as_u8(),
        ),
    ]
}

#[test]
fn a_stage_4_delay_tempo_morph_is_fifteen_bits() {
    every_delay_tempo_morph_keeps_to_its_slot::<52, ns4::FxChain>(
        [248, 263, 278],
        stage4_delay_tempo_morphs,
    );
}

#[test]
fn a_stage_3_delay_tempo_morph_is_fifteen_bits() {
    every_delay_tempo_morph_keeps_to_its_slot::<263, ns3::Panel>([1742, 1757, 1772], |panel| {
        [
            (
                panel.delay_tempo_wheel.as_u8(),
                panel.delay_tempo_lsw_wheel.as_u8(),
            ),
            (
                panel.delay_tempo_aftertouch.as_u8(),
                panel.delay_tempo_lsw_aftertouch.as_u8(),
            ),
            (
                panel.delay_tempo_ctrl_pedal.as_u8(),
                panel.delay_tempo_lsw_ctrl_pedal.as_u8(),
            ),
        ]
    });
}

#[test]
fn three_unmorphed_stage_4_delay_tempo_slots_read_127_in_both_halves() {
    let mut raw = [0u8; 52];
    raw[31..37].copy_from_slice(&[0x7f, 0xfe, 0xff, 0xfd, 0xff, 0xf8]);
    let fx = ns4::FxChain::try_from(raw).unwrap();
    assert_eq!(stage4_delay_tempo_morphs(&fx), [(127, 127); 3]);
}

#[test]
fn a_new_stage_file_reads_back_byte_for_byte_under_the_newest_known_version() {
    fn newest(versions: &[u32]) -> Option<u32> {
        versions.iter().copied().max()
    }
    let (ns2p, ns3f, ns3y) = (ns2::program::new(), ns3::program::new(), ns3::synth::new());
    let (ns4p, ns4o) = (ns4::program::new(), ns4::organ_preset::new());
    let (ns4n, ns4y) = (ns4::piano_preset::new(), ns4::synth::new());
    for (header, known) in [
        (&ns2p.header, ns2::program::KNOWN_VERSIONS),
        (&ns3f.header, ns3::program::KNOWN_VERSIONS),
        (&ns3y.header, ns3::synth::KNOWN_VERSIONS),
        (&ns4p.header, ns4::program::KNOWN_VERSIONS),
        (&ns4o.header, ns4::organ_preset::KNOWN_VERSIONS),
        (&ns4n.header, ns4::piano_preset::KNOWN_VERSIONS),
        (&ns4y.header, ns4::synth::KNOWN_VERSIONS),
    ] {
        assert_eq!(Some(header.version), newest(known), "{:?}", header.tag);
        assert_eq!(header.slot(), (0, 0), "{:?}", header.tag);
    }
    for (tag, entity) in [
        ("ns2p", Entity::Program(Program::Stage2(ns2p))),
        ("ns3f", Entity::Program(Program::Stage3(ns3f))),
        ("ns3y", Entity::Synth(Synth::Stage3(ns3y))),
        ("ns4p", Entity::Program(Program::Stage4(ns4p))),
        ("ns4o", Entity::OrganPreset(OrganPreset::Stage4(ns4o))),
        ("ns4n", Entity::PianoPreset(PianoPreset::Stage4(ns4n))),
        ("ns4y", Entity::Synth(Synth::Stage4(ns4y))),
    ] {
        let bytes = drawbar_format::to_bytes(&entity).unwrap();
        let read = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes))
            .unwrap_or_else(|e| panic!("a new {tag} file is refused: {e}"));
        assert_eq!(read.identity().format, tag);
        assert_eq!(drawbar_format::to_bytes(&read).unwrap(), bytes, "{tag}");
    }
}
