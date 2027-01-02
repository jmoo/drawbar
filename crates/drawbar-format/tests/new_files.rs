//! What a new file of every format starts at: nothing shifted, off center, morphed or
//! referring to a library entry, under a version its header and body agree on.

use drawbar_format::fields::{ControlKind, Field};
use drawbar_format::formats::{ne5, ne7, ns2, ns3, ns4};
use drawbar_format::{Entity, Live, OrganPreset, PianoPreset, Program, Settings, Song, Synth};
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

/// The signed controls whose resting value is not known. A new file holds their stored
/// zero, which may read as anything.
const UNKNOWN: [&str; 1] = ["synth_pitch"];

/// What is wrong with the value a new file holds in `field`, if anything.
fn astray(field: &Field, stored: u64) -> Option<String> {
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
    let unknown = UNKNOWN.contains(&path.rsplit('.').next().unwrap_or(path));
    match field.spec.resting {
        Some(resting) if stored != resting => Some(format!("{path} holds {stored}, not {resting}")),
        Some(_) if unknown => Some(format!("{path} has a resting value: it is not unknown")),
        None if has_a_rest && !unknown => Some(format!("{path} names no resting value")),
        _ => None,
    }
}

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
            wrong.extend(astray(field, value.bits).map(|why| format!("{format} {why}")));
        }
    }
    assert!(
        wrong.is_empty(),
        "new files start away from rest:\n{}",
        wrong.join("\n"),
    );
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
