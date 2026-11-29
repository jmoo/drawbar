//! Oracle-sidecar checking. `<specimen>.oracle.json` records what a differential
//! capture established about its specimen, in machine-readable form. Adding a
//! sidecar beside a specimen adds its checks to the sweep; no case is written
//! here, and no specimen is named.

use crate::lookup;
use crate::samples::{self, related};
use crate::sidecar::{Expectation, Sidecar};
use crate::Context;
use drawbar_format::formats::ne5::{OrganModel, Preset};
use drawbar_format::formats::nsmp;
use drawbar_format::{Entity, Live, Program, Sample};
use std::fs;
use std::io::Cursor;
use std::path::Path;

/// Check one specimen against its sidecar, if it has one.
pub fn check_specimen(path: &Path, bytes: &[u8], entity: &Entity) -> Result<(), String> {
    let Some(sidecar) = crate::sidecar::of(path)? else {
        return Ok(());
    };
    let specimen = Specimen {
        path,
        bytes,
        entity,
        sidecar: &sidecar,
    };
    let mut wrong: Vec<String> = Vec::new();
    for (key, check) in CLAIMS {
        if let Err(e) = check(&specimen) {
            wrong.push(format!("{key}: {e}"));
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} oracle mismatches:\n  {}",
            wrong.len(),
            wrong.join("\n  ")
        ))
    }
}

/// A file named in a sidecar must be refused by the reader, with an error that
/// contains the sidecar's text.
pub fn check_refusal(specimen: &Path, refusal: &str) -> Result<(), String> {
    let bytes = fs::read(specimen).context("read")?;
    match drawbar_format::from_stream(&mut Cursor::new(&bytes)) {
        Ok(entity) => Err(format!(
            "read as {}; the sidecar says the reader refuses it",
            entity.identity().kind
        )),
        Err(e) if e.to_string().contains(refusal) => Ok(()),
        Err(e) => Err(format!("refused as {e:?}, which does not say {refusal:?}")),
    }
}

struct Specimen<'a> {
    path: &'a Path,
    bytes: &'a [u8],
    entity: &'a Entity,
    sidecar: &'a Sidecar,
}

type Claim = fn(&Specimen) -> Result<(), String>;

/// One checker per sidecar claim, each a no-op when its key is absent.
const CLAIMS: &[(&str, Claim)] = &[
    ("same_body_as", same_body_as),
    ("fields", fields),
    ("traits", traits),
    ("source", source),
    ("wide_renders", wide_renders),
    ("edited_from", edited_from),
    ("render", render),
];

fn same_body_as(s: &Specimen) -> Result<(), String> {
    let Some(sibling) = &s.sidecar.same_body_as else {
        return Ok(());
    };
    let other = fs::read(s.path.parent().unwrap().join(sibling)).context(sibling)?;
    ensure!(
        other == s.bytes,
        "not byte-identical to {sibling}; replace `same_body_as` with the fields that differ"
    );
    Ok(())
}

fn fields(s: &Specimen) -> Result<(), String> {
    let wrong: Vec<String> = s
        .sidecar
        .fields
        .iter()
        .filter_map(|(path, expected)| match lookup::lookup(s.entity, path) {
            Err(e) => Some(format!("{path}: {e}")),
            Ok(spellings) if matches(expected, &spellings) => None,
            Ok(spellings) => Some(format!(
                "{path}: decodes to {spellings:?}, sidecar says {:?}",
                expected.value
            )),
        })
        .collect();
    ensure!(wrong.is_empty(), "{}", wrong.join("; "));
    Ok(())
}

/// `+5`, `5`, and ` 5 ` are one value, and case is ignored.
fn normalize(s: &str) -> String {
    s.trim().trim_start_matches('+').to_ascii_lowercase()
}

/// A value as a number, if it is one: `0x…` as hex, anything else as decimal.
fn number(s: &str) -> Option<f64> {
    if let Some(hex) = s.strip_prefix("0x") {
        return u64::from_str_radix(hex, 16).ok().map(|v| v as f64);
    }
    s.parse().ok()
}

/// A sidecar value matches if it equals any of the field's spellings or, when
/// both read as numbers, is within its slack of one. Without a slack, the numbers
/// must be equal.
fn matches(expected: &Expectation, spellings: &[String]) -> bool {
    let want = normalize(&expected.value);
    if spellings.iter().any(|s| normalize(s) == want) {
        return true;
    }
    let Some(a) = number(&want) else {
        return false;
    };
    let tolerance = expected.slack.unwrap_or(0.0);
    spellings
        .iter()
        .filter_map(|s| number(&normalize(s)))
        .any(|b| (a - b).abs() <= tolerance)
}

/// The trait naming a vendor per-key table the partner law does not describe.
pub const KEY_MAP_OUTSIDE_PARTNER_LAW: &str = "key_map_outside_partner_law";

/// The trait vocabulary, one checker per name. A trait this reader does not
/// know is an error, so the vocabulary cannot drift.
fn traits(s: &Specimen) -> Result<(), String> {
    let wrong: Vec<String> = s
        .sidecar
        .traits
        .iter()
        .filter_map(|name| {
            let check: Claim = match name.as_str() {
                "b3_bass_manual" => b3_bass_manual,
                "builds_from_source" => builds_from_source,
                "editor_render" => editor_render,
                KEY_MAP_OUTSIDE_PARTNER_LAW => key_map_outside_partner_law,
                "stroke_ids_past_a_byte" => stroke_ids_past_a_byte,
                "zone_top_notes_derived" => |s| zone_top_notes(s, true),
                "zone_top_notes_overridden" => |s| zone_top_notes(s, false),
                other => return Some(format!("unknown trait {other:?}")),
            };
            check(s).err().map(|e| format!("{name}: {e}"))
        })
        .collect();
    ensure!(wrong.is_empty(), "{}", wrong.join("; "));
    Ok(())
}

/// The planner does not reproduce the populated per-key table, and the zones refuse
/// edits, so an edit cannot rewrite a table the planner cannot derive.
fn key_map_outside_partner_law(s: &Specimen) -> Result<(), String> {
    let wide = samples::wide(s.entity)?;
    let plan = samples::planned_key_map(wide)?.ok_or("the map holds no per-key table")?;
    ensure!(
        plan.kind == nsmp::zone::KeyMap::Populated,
        "the per-key table is {:?}",
        plan.kind
    );
    ensure!(
        plan.planned != plan.stored,
        "the planner reproduces the table"
    );
    ensure!(!wide.zones_are_editable(), "the zones are editable");
    Ok(())
}

/// B3+bass preset 1 must read its separate bass drawbars, not stale nibbles.
fn b3_bass_manual(s: &Specimen) -> Result<(), String> {
    let (Entity::Program(Program::Electro5(p)) | Entity::Live(Live::Electro5(p))) = s.entity else {
        return Err("not an Electro 5 program".into());
    };
    let organ = &p.organ_panel;
    let bass = organ.b3_bass_drawbars();
    let main = organ.drawbars(OrganModel::B3, Preset::One);
    ensure!(
        bass == [0, 0] || [main[0], main[1]] != bass,
        "bass drawbars also appear in the main block's shadow nibbles; the accessor may be \
         reading the wrong place"
    );
    Ok(())
}

/// The zone upper keys are, or with `derived` false are not, the layout the root
/// keys imply.
fn zone_top_notes(s: &Specimen, derived: bool) -> Result<(), String> {
    let sample = samples::narrow(s.entity)?;
    let roots: Vec<u8> = sample
        .strokes()
        .context("strokes")?
        .iter()
        .map(|stroke| stroke.root_key)
        .collect();
    let stored: Vec<u8> = sample
        .zones()
        .context("zones")?
        .iter()
        .map(|zone| zone.top_note)
        .collect();
    ensure!(
        (stored == nsmp::zone::derive_top_notes(&roots)) == derived,
        "roots {roots:?} and upper keys {stored:?}"
    );
    Ok(())
}

/// The editor's render of its own source: each stroke's statistic A is built from
/// the file peak and the stroke's gain. A wide header states the gain in decibels.
/// A narrow zone record stores it mod `2^24`, so above a gain of 16 it reads back
/// quieter than the gain the mantissa was built from, and a wide render of the same
/// source, where the sidecar names one, supplies the gain instead.
///
/// Inferred from specimens; not confirmed on hardware.
fn editor_render(s: &Specimen) -> Result<(), String> {
    match samples::sample(s.entity)? {
        Sample::V3(sample) => {
            let layout = nsmp::codec::Layout::from_version(sample.header.version)
                .ok_or("a content version the codec does not model")?;
            let streams = sample.stroke_streams();
            let peak = u64::from(nsmp::codec::file_peak(streams.iter().map(|s| s.1), layout));
            for (_, stroke) in &streams {
                let decibels =
                    nsmp::codec::zone_gain_db(stroke, layout).ok_or("no decibel field")?;
                samples::statistic_a(stroke, peak, samples::gain_units(decibels))?;
            }
        }
        Sample::V2(sample) => {
            let wide: Vec<_> = s
                .sidecar
                .wide_renders
                .iter()
                .map(|name| related(s.path, name))
                .collect::<Result<_, _>>()?;
            let zones = sample.zones().context("zones")?;
            let streams = sample.stroke_streams();
            let peak = u64::from(nsmp::codec::file_peak(
                streams.iter().map(|s| s.1),
                nsmp::codec::Layout::V2,
            ));
            for (_, stroke) in &streams {
                let id = stroke[3];
                let from_wide = wide.iter().find_map(|(_, entity)| {
                    samples::wide(entity)
                        .ok()
                        .and_then(|w| samples::wide_stroke_gain(w, id))
                });
                let gain = from_wide.unwrap_or_else(|| {
                    u64::from(
                        zones
                            .iter()
                            .find(|z| z.stroke_id == id)
                            .map_or(nsmp::zone::GAIN_UNITY, |z| z.gain),
                    )
                });
                samples::statistic_a(stroke, peak, gain)?;
            }
        }
    }
    Ok(())
}

/// The instrument has a stroke whose id does not fit the byte a zone record names
/// it by, and every zone still pairs with its stroke.
fn stroke_ids_past_a_byte(s: &Specimen) -> Result<(), String> {
    let sample = samples::narrow(s.entity)?;
    ensure!(
        sample
            .stroke_streams()
            .iter()
            .any(|(_, st)| u32::from_be_bytes([st[0], st[1], st[2], st[3]]) > u32::from(u8::MAX)),
        "no stroke id past 255"
    );
    let zones = sample.zones().context("zones")?.len();
    let strokes = sample.strokes().context("strokes")?.len();
    ensure!(zones == strokes, "{zones} zones for {strokes} strokes");
    Ok(())
}

/// The editor's loader replaces `samplib_attrs` with a preset chosen by the
/// instrument's category, and the narrow encoder copies that preset's two velocity
/// depths into the file. No project can set the depths directly, so the project a
/// render came from identifies them.
fn source(s: &Specimen) -> Result<(), String> {
    let Some(name) = &s.sidecar.source else {
        return Ok(());
    };
    let sample = samples::narrow(s.entity)?;
    let (_, entity) = related(s.path, name)?;
    let installed = samples::project(&entity)?
        .velocity_defaults()
        .context("velocity defaults")?;
    let sty = sample.sty().context("sty")?;
    let depth = |value: u8| {
        nsmp::velocity_level(value).ok_or_else(|| format!("unsupported velocity depth {value}"))
    };
    let want = (depth(installed.amplitude)?, depth(installed.timbre)?);
    let held = (sty.velocity_to_amplitude(), sty.velocity_to_timbre());
    ensure!(
        held == want,
        "velocity depths {held:?}, and {name}'s preset {installed:?} installs {want:?}"
    );
    Ok(())
}

/// Building the source project reproduces the render's container header, section
/// chain, and `hdr`, `cat` and `map` payloads, and each built stroke is its header
/// plus whole packets.
fn builds_from_source(s: &Specimen) -> Result<(), String> {
    let name = s.sidecar.source.as_ref().ok_or("no source")?;
    let twin = samples::narrow(s.entity)?;
    let (_, entity) = related(s.path, name)?;
    let project = samples::project(&entity)?;
    let (_, built) = samples::built_v2(project)?;

    let ours = built.to_bytes().context("write")?;
    ensure!(ours[..0x18] == s.bytes[..0x18], "container header");
    let chain = |body: &nsmp::Sample| -> Vec<(String, u8)> {
        body.sections
            .iter()
            .map(|section| (section.tag_str(), section.version))
            .collect()
    };
    ensure!(
        chain(&built.body) == chain(&twin.body),
        "section chain {:?}, the editor's {:?}",
        chain(&built.body),
        chain(&twin.body)
    );
    for tag in [nsmp::section::HDR, nsmp::section::CAT, nsmp::section::MAP] {
        ensure!(
            nsmp::section::find(&built.body.sections, tag).map(|s| &s.payload)
                == nsmp::section::find(&twin.body.sections, tag).map(|s| &s.payload),
            "{} section",
            String::from_utf8_lossy(tag)
        );
    }

    let section_len = |tag| {
        nsmp::section::find(&built.body.sections, tag)
            .map(|s| s.payload.len())
            .ok_or_else(|| format!("built instrument has no {}", String::from_utf8_lossy(tag)))
    };
    let (map_len, cat_len) = (
        section_len(nsmp::section::MAP)?,
        section_len(nsmp::section::CAT)?,
    );
    let layout = nsmp::codec::Layout::V2;
    for (index, (_, stream)) in built.stroke_streams().iter().enumerate() {
        let head = nsmp::stroke::header_len(layout, nsmp::Chain::Library2, index, cat_len, map_len);
        ensure!(
            (stream.len() - head).is_multiple_of(nsmp::stroke::packet_len(layout)),
            "built stroke {index}: {} bytes over a {head}-byte header",
            stream.len()
        );
    }
    Ok(())
}

/// Each wide render of the same source is a wide instrument with this one's stroke
/// count and root keys.
fn wide_renders(s: &Specimen) -> Result<(), String> {
    if s.sidecar.wide_renders.is_empty() {
        return Ok(());
    }
    let roots = |sample: &Sample| -> Result<Vec<u8>, String> {
        Ok(sample
            .zones()
            .context("zones")?
            .iter()
            .map(|zone| zone.root_key)
            .collect())
    };
    let want = roots(samples::sample(s.entity)?)?;
    for name in &s.sidecar.wide_renders {
        let (_, entity) = related(s.path, name)?;
        samples::wide(&entity).context(name)?;
        let got = roots(samples::sample(&entity)?).context(name)?;
        ensure!(
            got == want,
            "{name}: root keys {got:?}, this one's {want:?}"
        );
    }
    Ok(())
}

/// Setting the instrument the file was saved from to this one's name and zone upper
/// keys reproduces this file byte for byte.
fn edited_from(s: &Specimen) -> Result<(), String> {
    let Some(name) = &s.sidecar.edited_from else {
        return Ok(());
    };
    let target = samples::sample(s.entity)?;
    let want_name = target.name().context("name")?;
    let want_tops: Vec<u8> = target
        .zones()
        .context("zones")?
        .iter()
        .map(|zone| zone.top_note)
        .collect();
    let (before, _) = related(s.path, name)?;
    let after = samples::edited(&before, |sample| {
        sample.set_name(&want_name).context("rename")?;
        for (index, top) in want_tops.iter().enumerate() {
            sample
                .set_zone_top_note(index, *top)
                .context(format!("zone {index}"))?;
        }
        Ok(())
    })?;
    ensure!(
        after == s.bytes,
        "{name} edited to this name and layout differs at {:#x?}",
        samples::moved(&after, s.bytes)
    );
    Ok(())
}

/// This crate's render of the silent source reproduces the file, except at the
/// offsets the sidecar names.
fn render(s: &Specimen) -> Result<(), String> {
    let Some(render) = &s.sidecar.render else {
        return Ok(());
    };
    let sample = samples::sample(s.entity)?;
    let root = sample
        .zones()
        .context("zones")?
        .first()
        .ok_or("no zone")?
        .root_key;
    let ours = nsmp::encode::instrument(
        &vec![0i16; render.frames * usize::from(render.channels)],
        &nsmp::encode::Options::new(&sample.name().context("name")?)
            .root_key(root)
            .channels(render.channels)
            .layout(sample.layout().context("layout")?)
            .secondary_start(render.secondary_start),
    )
    .context("encode")?
    .to_bytes()
    .context("write")?;
    ensure!(
        ours.len() == s.bytes.len(),
        "{} bytes, the editor's {}",
        ours.len(),
        s.bytes.len()
    );
    let differing: Vec<usize> = (0..ours.len()).filter(|&i| ours[i] != s.bytes[i]).collect();
    ensure!(
        differing == render.differs_at,
        "differs at {differing:#x?}, the sidecar says {:#x?}",
        render.differs_at
    );
    Ok(())
}

#[cfg(feature = "corpus")]
pub fn first_difference(ours: &[u8], theirs: &[u8]) -> String {
    let at = ours
        .iter()
        .zip(theirs)
        .position(|(a, b)| a != b)
        .map_or_else(|| "the length".to_string(), |i| format!("{i:#x}"));
    format!("{at} (ours {} bytes, theirs {})", ours.len(), theirs.len())
}
