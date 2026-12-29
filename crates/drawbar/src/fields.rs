//! The registry plumbing under the document: which bodies have fields, how a change is
//! applied, and what changed.
//!
//! Field paths, values, and refusals all come from `drawbar-format`, so declaring a field
//! there makes it editable here.

use std::io::Cursor;

use drawbar_format::fields::Field;
use drawbar_format::{Entity, Settings, Song};

/// Every registered field's current value, for a body that has a registry.
///
/// Dispatches through `drawbar-format`'s [`Entity::registry`], so this app keeps no list
/// of bodies.
pub fn fields_of(entity: &Entity) -> Option<Vec<Field>> {
    entity.registry().map(|body| body.fields())
}

/// Whether the body has the generated registry, and so a friendly view.
pub fn has_registry(entity: &Entity) -> bool {
    entity.registry().is_some()
}

pub fn is_electro5_settings(entity: &Entity) -> bool {
    matches!(entity, Entity::Settings(Settings::Electro5(_)))
}

/// Whether the body is an Electro 5 set list, which holds only the four programs it
/// points at.
///
/// ⚠️ It gets its own view instead of a field strip, because `ne5::Song` declares no
/// registry: its four slots are edited through `Song::set` in `document::setlist`. A
/// Stage 3 song is an undecoded stub with no view, so it is not a set list here.
pub fn is_set_list(entity: &Entity) -> bool {
    matches!(entity, Entity::Song(Song::Electro5(_)))
}

/// Apply every set to a fresh decode of `bytes` and re-encode.
///
/// Every set is applied before anything is encoded, so a value the field cannot hold
/// leaves no half-edited body. Applying the sets together lets a control that owns two
/// fields, such as the transpose pair, move both or neither.
pub fn apply(bytes: &[u8], sets: &[(String, String)]) -> Result<(Vec<Field>, Vec<u8>), String> {
    let mut entity =
        drawbar_format::from_stream(&mut Cursor::new(bytes)).map_err(|e| e.to_string())?;
    {
        let body = entity
            .registry_mut()
            .ok_or("this entity has no field registry")?;
        for (path, value) in sets {
            body.set_field(path, value).map_err(|e| e.to_string())?;
        }
    }
    let fields = entity
        .registry()
        .ok_or("this entity has no field registry")?
        .fields();
    let out = drawbar_format::to_bytes(&entity).map_err(|e| e.to_string())?;
    Ok((fields, out))
}

/// Every registered field of a body, decoded straight from bytes.
///
/// The document draws the working copy and compares it with its last saved bytes; both
/// decodes come through here.
pub fn decoded(bytes: &[u8]) -> Option<Vec<Field>> {
    let entity = drawbar_format::from_stream(&mut Cursor::new(bytes)).ok()?;
    fields_of(&entity)
}

/// A field value as the registry spells a number: `0x…` or decimal.
pub fn number(value: &str) -> Option<u64> {
    let text = value.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// The registry paths the two sets of bytes spell differently, in registry order.
///
/// ⚠️ An edit reaches the working copy in the frame it is made, so a pending change
/// shows only against the saved bytes, never between `raw` and `bits` of one decode.
/// Bytes that do not decode name no paths.
pub fn changed(saved: &[u8], current: &[u8]) -> Vec<String> {
    let (Some(before), Some(after)) = (decoded(saved), decoded(current)) else {
        return Vec::new();
    };
    before
        .iter()
        .zip(&after)
        .filter(|(before, after)| before.path == after.path && before.value != after.value)
        .map(|(_, after)| after.path.clone())
        .collect()
}

/// A blank Stage 3 song for tests.
///
/// ⚠️ Not a [`Fresh`]: the body is an undecoded stub, so the New menu does not offer one
/// and [`Fresh::bytes`] cannot build one. Every other blank body a test opens is a
/// `Fresh`.
///
/// [`Fresh`]: crate::workspace::Fresh
/// [`Fresh::bytes`]: crate::workspace::Fresh::bytes
#[cfg(test)]
pub mod blank {
    use drawbar_format::cbin::{Cbin, Header, RawBody};
    use drawbar_format::formats::ns3;
    use drawbar_format::{Entity, Song};

    pub fn stage3_song() -> Vec<u8> {
        let file = Cbin {
            header: Header::new(ns3::song::FORMAT, (0, 0), 0),
            body: RawBody(vec![0u8; ns3::song::BODY_LEN]),
        };
        drawbar_format::to_bytes(&Entity::Song(Song::Stage3(file))).expect("a stub encodes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawbar_widget;
    use crate::workspace::Fresh;
    use drawbar_format::formats::ne5;
    use drawbar_format::Program;

    /// A spelling that is not a number is refused, not read as zero.
    #[test]
    fn a_value_is_refused_unless_it_spells_a_number() {
        assert_eq!(number("0x1f"), Some(31));
        assert_eq!(number("0X1F"), Some(31));
        assert_eq!(number(" 42 "), Some(42));
        assert_eq!(number("2290649224"), Some(2290649224));
        assert_eq!(number("0x"), None);
        assert_eq!(number(""), None);
        assert_eq!(number("ff"), None);
        assert_eq!(number("-1"), None);
        assert_eq!(number("nonsense"), None);
    }

    fn program() -> Vec<u8> {
        let entity = Entity::Program(Program::Electro5(ne5::program::new(
            (0, 0).try_into().unwrap(),
        )));
        drawbar_format::to_bytes(&entity).unwrap()
    }

    #[test]
    fn a_set_changes_the_field_it_names_and_nothing_else() {
        let bytes = program();
        let (before, _) = apply(&bytes, &[]).unwrap();
        let (after, edited) = apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();

        let moved: Vec<&str> = before
            .iter()
            .zip(&after)
            .filter(|(b, a)| b.display != a.display)
            .map(|(_, a)| a.path.as_str())
            .collect();
        assert_eq!(moved, ["center_panel.gain"]);
        assert_eq!(edited.len(), bytes.len());
    }

    /// The refusal names the accepted range.
    #[test]
    fn an_out_of_range_value_is_refused_by_the_library() {
        let err = apply(&program(), &[("center_panel.gain".into(), "200".into())])
            .err()
            .expect("200 is not a gain");
        assert!(err.contains("not a value of gain"), "{err}");
        assert!(err.contains("0 .. 127"), "{err}");
    }

    #[test]
    fn an_edit_to_a_shared_electro_7_effect_writes_three_equal_copies() {
        let bytes = Fresh::Electro7Program.bytes().unwrap();
        let sets = [
            ("global.delay_global_enabled".into(), "true".into()),
            ("synth_fx.delay_mix".into(), "77".into()),
        ];
        let (_, edited) = apply(&bytes, &sets).unwrap();
        let mixes: Vec<String> = decoded(&edited)
            .unwrap()
            .into_iter()
            .filter(|field| field.path.ends_with("_fx.delay_mix"))
            .map(|field| field.value)
            .collect();
        assert_eq!(mixes, ["77"; 3]);
    }

    /// One refused half of a two-field control must not leave the other half applied.
    #[test]
    fn a_refusal_anywhere_in_a_batch_applies_none_of_it() {
        let bytes = program();
        let sets = [
            ("center_panel.transpose_enabled".into(), "true".into()),
            ("center_panel.transpose".into(), "99".into()),
        ];
        assert!(apply(&bytes, &sets).is_err());
        let (fields, _) = apply(&bytes, &[]).unwrap();
        let enabled = fields
            .iter()
            .find(|f| f.path == "center_panel.transpose_enabled")
            .unwrap();
        assert_eq!(enabled.value, "false");
    }

    /// Every body the library decodes into fields reads and writes here.
    #[test]
    fn every_registry_backed_body_reads_and_writes() {
        for bytes in [
            Fresh::Stage2Program.bytes().unwrap(),
            Fresh::Stage3Synth.bytes().unwrap(),
            Fresh::Stage4Organ.bytes().unwrap(),
            Fresh::Stage4Piano.bytes().unwrap(),
            Fresh::Stage4Program.bytes().unwrap(),
            Fresh::Stage4Synth.bytes().unwrap(),
        ] {
            let (fields, out) = apply(&bytes, &[]).expect("a blank body round-trips");
            assert!(!fields.is_empty());
            assert_eq!(out, bytes, "an empty set changes nothing");
        }
    }

    #[test]
    fn changed_names_the_edited_paths_and_nothing_else() {
        let bytes = program();
        let (_, once) = apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();
        assert_eq!(changed(&bytes, &once), ["center_panel.gain"]);

        let (_, twice) = apply(&once, &[("center_panel.split".into(), "true".into())]).unwrap();
        assert_eq!(
            changed(&bytes, &twice),
            ["center_panel.split", "center_panel.gain"],
            "registry order, not the order the edits were made in",
        );
        assert!(changed(&bytes, &bytes).is_empty());
        assert!(changed(b"not a nord file", &bytes).is_empty());
    }

    #[test]
    fn a_register_round_trips_through_the_widgets_spelling() {
        let bytes = program();
        let (fields, _) = apply(&bytes, &[]).unwrap();
        let register = fields
            .iter()
            .find(|f| f.path == "organ_panel.vox_preset1_drawbars")
            .unwrap();
        let bits = number(&register.value).unwrap();
        let parked = drawbar_widget::written(bits, drawbar_widget::bars(bits))
            .expect("every bar is where it was stored");
        assert_eq!(drawbar_widget::spell(parked), register.value);

        let (after, _) = apply(&bytes, &[(register.path.clone(), "0x888800000".into())]).unwrap();
        let edited = after.iter().find(|f| f.path == register.path).unwrap();
        assert_eq!(
            drawbar_widget::bars(number(&edited.value).unwrap()),
            [8, 8, 8, 8, 0, 0, 0, 0, 0]
        );
    }
}
