//! No stored value of a decoded field stops its file from opening, and every one is
//! written back as it was read. The files are synthesized.
//!
//! ⚠️ The Electro 5 formats are not covered: their readers refuse a value past a
//! control's range.

use drawbar_format::cbin::{Cbin, Header, RawBody};
use drawbar_format::error::Error;
use drawbar_format::layout::LayoutField;
use drawbar_format::Entity;
use std::collections::BTreeSet;
use std::io::Cursor;

#[path = "support/format_table.rs"]
mod format_table;
#[path = "support/registry.rs"]
mod registry;

fn file(tag: &str, version: u32, body: Vec<u8>) -> Vec<u8> {
    let file = Cbin {
        header: Header::new(tag, (0, 0), version),
        body: RawBody(body),
    };
    let mut out = Cursor::new(Vec::new());
    file.write_to(&mut out).unwrap();
    out.into_inner()
}

fn open(bytes: &[u8]) -> Result<Entity, Error> {
    drawbar_format::from_stream(&mut Cursor::new(bytes))
}

/// Every leaf of a layout as its path and its bits in the whole body.
fn leaves(layout: &[LayoutField], base: u32, prefix: &str) -> Vec<(String, u32, u32)> {
    let mut out = Vec::new();
    for field in layout {
        let path = format!("{prefix}{}", field.path);
        match field.nested {
            Some(nested) => out.extend(leaves(nested(), base + field.lo, &format!("{path}."))),
            None => out.push((path, base + field.lo, base + field.hi)),
        }
    }
    out
}

/// Put the low bits of `pattern` in bits `lo..=hi`, repeating it over a wider field.
fn store(body: &mut [u8], lo: u32, hi: u32, pattern: u8) {
    for bit in lo..=hi {
        let mask = 0x80 >> (bit % 8);
        let byte = &mut body[bit as usize / 8];
        match pattern >> ((hi - bit) % 8) & 1 {
            0 => *byte &= !mask,
            _ => *byte |= mask,
        }
    }
}

/// Every field holds the same pattern at once, and all 256 patterns take a field of up to
/// a byte through every value it can store.
#[test]
fn every_value_a_field_can_store_opens_and_saves_back_byte_for_byte() {
    let mut seen = BTreeSet::new();
    for (tag, len, version) in format_table::formats() {
        let blank = format_table::body(tag, len.unwrap_or(64));
        let entity = open(&file(tag, version, blank.clone())).unwrap();
        let Some(layout) = registry::layout(&entity) else {
            continue;
        };
        if !seen.insert(registry::body_type(&entity)) {
            continue;
        }
        let leaves = leaves(layout, 0, "");
        for pattern in 0..=u8::MAX {
            let mut body = blank.clone();
            for (_, lo, hi) in &leaves {
                store(&mut body, *lo, *hi, pattern);
            }
            let bytes = file(tag, version, body);
            let entity = open(&bytes).unwrap_or_else(|_| {
                let refused = leaves.iter().filter_map(|(path, lo, hi)| {
                    let mut body = blank.clone();
                    store(&mut body, *lo, *hi, pattern);
                    let why = open(&file(tag, version, body)).err()?;
                    Some(format!("{path}: {why}"))
                });
                let refused: Vec<String> = refused.collect();
                panic!("{tag} does not open with {pattern:#010b} in {refused:#?}")
            });
            assert!(
                drawbar_format::to_bytes(&entity).unwrap() == bytes,
                "{tag} with {pattern:#010b} in every field is not written back as it was read"
            );
        }
    }
}
