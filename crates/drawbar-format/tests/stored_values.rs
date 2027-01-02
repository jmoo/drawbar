//! No stored value of a decoded field stops its file from opening, and every one is
//! written back as it was read, through edits too. The files are synthesized.
//!
//! ⚠️ The Electro 5 formats are not covered: their readers refuse a value past a
//! control's range.

use drawbar_format::cbin::{self, Cbin, Header, RawBody};
use drawbar_format::error::Error;
use drawbar_format::layout::LayoutField;
use drawbar_format::Entity;
use std::collections::BTreeSet;
use std::io::Cursor;

#[path = "support/format_table.rs"]
mod format_table;
#[path = "support/registry.rs"]
mod registry;

struct Leaf {
    path: String,
    lo: u32,
    hi: u32,
}

impl Leaf {
    fn width(&self) -> u32 {
        self.hi - self.lo + 1
    }

    fn store(&self, body: &mut [u8], value: u64) {
        for bit in self.lo..=self.hi {
            let mask = 0x80 >> (bit % 8);
            let byte = &mut body[bit as usize / 8];
            match value >> (self.hi - bit) & 1 {
                0 => *byte &= !mask,
                _ => *byte |= mask,
            }
        }
    }
}

/// One decoded body type under the first tag that carries it.
struct Format {
    tag: &'static str,
    version: u32,
    blank: Vec<u8>,
    leaves: Vec<Leaf>,
}

impl Format {
    fn file(&self, body: &[u8]) -> Vec<u8> {
        file(self.tag, self.version, body)
    }

    /// `body` with each leaf holding the value beside it.
    fn holding(&self, values: &[(&Leaf, u64)]) -> Vec<u8> {
        let mut body = self.blank.clone();
        for (leaf, value) in values {
            leaf.store(&mut body, *value);
        }
        body
    }

    /// Panics with the first byte that differs and the field there, unless `entity`
    /// writes exactly `body`.
    fn assert_writes(&self, entity: &Entity, body: &[u8], case: &str) {
        let written = drawbar_format::to_bytes(entity).unwrap();
        let got = cbin::read_raw(&mut Cursor::new(&written)).unwrap().body.0;
        assert_eq!(got.len(), body.len(), "{} {case}: body length", self.tag);
        if let Some(at) = (0..body.len()).find(|&at| got[at] != body[at]) {
            let bit = at as u32 * 8 + (got[at] ^ body[at]).leading_zeros();
            let owner = self.leaves.iter().find(|l| (l.lo..=l.hi).contains(&bit));
            panic!(
                "{} {case}: body byte {at:#x} is {:#010b}, not {:#010b}, in {}",
                self.tag,
                got[at],
                body[at],
                owner.map_or("no field", |leaf| &leaf.path),
            );
        }
        assert!(
            written == self.file(body),
            "{} {case}: the header differs",
            self.tag
        );
    }
}

fn file(tag: &str, version: u32, body: &[u8]) -> Vec<u8> {
    let file = Cbin {
        header: Header::new(tag, (0, 0), version),
        body: RawBody(body.to_vec()),
    };
    let mut out = Cursor::new(Vec::new());
    file.write_to(&mut out).unwrap();
    out.into_inner()
}

fn open(bytes: &[u8]) -> Result<Entity, Error> {
    drawbar_format::from_stream(&mut Cursor::new(bytes))
}

fn leaves(layout: &[LayoutField], base: u32, prefix: &str) -> Vec<Leaf> {
    let mut out = Vec::new();
    for field in layout {
        let path = format!("{prefix}{}", field.path);
        match field.nested {
            Some(nested) => out.extend(leaves(nested(), base + field.lo, &format!("{path}."))),
            None => out.push(Leaf {
                path,
                lo: base + field.lo,
                hi: base + field.hi,
            }),
        }
    }
    out
}

fn decoded_formats() -> Vec<Format> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (tag, len, version) in format_table::formats() {
        let blank = format_table::body(tag, len.unwrap_or(64));
        let entity = open(&file(tag, version, &blank)).unwrap();
        let Some(layout) = registry::layout(&entity) else {
            continue;
        };
        if seen.insert(registry::body_type(&entity)) {
            out.push(Format {
                tag,
                version,
                blank,
                leaves: leaves(layout, 0, ""),
            });
        }
    }
    out
}

/// The `nth` value to store in `width` bits. 256 of them are every value of a slot up to
/// a byte, and of a wider one both ends, each bit alone and each bit missing.
fn nth_value(width: u32, nth: u32) -> u64 {
    let full = u64::MAX >> (u64::BITS - width);
    if width <= 8 {
        return u64::from(nth) & full;
    }
    match nth % (2 * width + 2) {
        0 => 0,
        1 => full,
        n if n % 2 == 0 => 1 << (n / 2 - 1),
        n => full ^ 1 << (n / 2 - 1),
    }
}

/// Every field is given a value at once, 256 times over.
#[test]
fn every_value_a_field_can_store_opens_and_saves_back_byte_for_byte() {
    for format in decoded_formats() {
        for nth in 0..256 {
            let values: Vec<(&Leaf, u64)> = format
                .leaves
                .iter()
                .map(|leaf| (leaf, nth_value(leaf.width(), nth)))
                .collect();
            let body = format.holding(&values);
            let entity = open(&format.file(&body)).unwrap_or_else(|_| {
                let refused = values.iter().filter_map(|(leaf, value)| {
                    let alone = format.holding(&[(leaf, *value)]);
                    let why = open(&format.file(&alone)).err()?;
                    Some(format!("{} = {value}: {why}", leaf.path))
                });
                let refused: Vec<String> = refused.collect();
                panic!("{} does not open with {refused:#?}", format.tag)
            });
            format.assert_writes(&entity, &body, &format!("value set {nth}"));
        }
    }
}

/// Every stored value that reads as unknown, in every field that has one. The expected
/// bytes are stored bit by bit, without the field's own encoder.
#[test]
fn an_unknown_value_survives_another_fields_edit_and_comes_back_after_its_own() {
    let set = |entity: &mut Entity, path: &str, value: &str| {
        let registry = entity.registry_mut().unwrap();
        registry
            .set_field(path, value)
            .unwrap_or_else(|why| panic!("{path} = {value}: {why}"));
    };
    for format in decoded_formats() {
        let entity = open(&format.file(&format.blank)).unwrap();
        // Each settable field with its unknown values and two known ones. Where no two
        // stored values share a spelling, the nth legal value is the stored n.
        let mut fields = Vec::new();
        for field in registry::fields(&entity).unwrap() {
            let legal = (field.spec.legal)();
            if field.spec.read_only.is_some() || legal.len() != 1 << field.spec.width.min(12) {
                continue;
            }
            let leaf = format.leaves.iter().find(|leaf| leaf.path == field.path);
            let (unknown, known): (Vec<_>, Vec<_>) = (0u64..)
                .zip(legal)
                .partition(|(_, spelled)| spelled.starts_with("unknown ("));
            if let ([first, second, ..], false) = (&known[..], unknown.is_empty()) {
                fields.push((leaf.unwrap(), unknown, first.clone(), second.clone()));
            }
        }
        if format.tag.starts_with("ne7") || format.tag.starts_with("ns4") {
            assert!(fields.len() > 1, "{}: no field to edit", format.tag);
        }
        for (at, (leaf, unknown, _, known)) in fields.iter().enumerate() {
            let (other, _, before, after) = &fields[(at + 1) % fields.len()];
            for (stored, spelled) in unknown {
                let case = format!("{} = {spelled}", leaf.path);
                let held = format.holding(&[(other, before.0), (leaf, *stored)]);
                let mut entity = open(&format.file(&held)).unwrap();

                set(&mut entity, &leaf.path, &known.1);
                let edited = format.holding(&[(other, before.0), (leaf, known.0)]);
                format.assert_writes(&entity, &edited, &format!("{case}, then {}", known.1));
                set(&mut entity, &leaf.path, spelled);
                format.assert_writes(&entity, &held, &format!("{case}, put back"));

                if other.path != leaf.path {
                    set(&mut entity, &other.path, &after.1);
                    let beside = format.holding(&[(other, after.0), (leaf, *stored)]);
                    let case = format!("{case}, then {} = {}", other.path, after.1);
                    format.assert_writes(&entity, &beside, &case);
                }
            }
        }
    }
}
