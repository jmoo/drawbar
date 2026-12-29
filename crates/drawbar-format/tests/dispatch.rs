//! Every CBIN tag in the format table dispatches to its entity and round-trips in
//! both header generations. No corpus is needed: the files are synthesized
//! through the container writer the library uses.

use drawbar_format::cbin::{Cbin, Generation, Header, RawBody};
use drawbar_format::formats::{ne7, ns3, ns4};
use std::collections::BTreeSet;
use std::io::Cursor;

#[path = "support/format_table.rs"]
mod format_table;
use format_table::{formats, UNTABLED};

/// A body the reader accepts under `tag`: zeros, or a new Electro 7 body, which carries the
/// chunk lengths a read requires.
fn body(tag: &str, len: usize) -> Vec<u8> {
    match tag {
        ne7::program::FORMAT | ne7::live::FORMAT => {
            <[u8; ne7::program::BODY_LEN]>::from(&ne7::Program::default()).to_vec()
        }
        ne7::settings::FORMAT => {
            <[u8; ne7::settings::BODY_LEN]>::from(&ne7::Settings::default()).to_vec()
        }
        _ => vec![0; len],
    }
}

fn synthesize(tag: &str, body_len: usize, version: u32, generation: Generation) -> Vec<u8> {
    let mut header = Header::new(tag, (0, 0), version);
    header.generation = generation;
    let file = Cbin {
        header,
        body: RawBody(body(tag, body_len)),
    };
    let mut out = Cursor::new(Vec::new());
    file.write_to(&mut out).unwrap();
    out.into_inner()
}

#[test]
fn every_tag_dispatches_and_round_trips_both_generations() {
    for (tag, body_len, version) in formats() {
        // A library's body varies in length, so any length stands for it.
        let body_len = body_len.unwrap_or(64);
        for generation in [Generation::V1, Generation::V0] {
            let bytes = synthesize(tag, body_len, version, generation);
            let entity = drawbar_format::from_stream(&mut Cursor::new(&bytes))
                .unwrap_or_else(|e| panic!("{tag:?} ({generation:?}): {e}"));
            assert_eq!(
                entity.identity().format,
                tag,
                "{tag:?} dispatched to {:?}",
                entity.identity()
            );
            let back = drawbar_format::to_bytes(&entity)
                .unwrap_or_else(|e| panic!("{tag:?} ({generation:?}) re-encode: {e}"));
            assert_eq!(back, bytes, "{tag:?} ({generation:?}) round trip");
        }
    }
}

#[test]
fn the_reader_dispatches_each_tag_once() {
    let mut seen = BTreeSet::new();
    for tag in drawbar_format::cbin_formats() {
        assert!(seen.insert(tag), "{tag:?} has two readers");
    }
}

#[test]
fn the_format_table_and_its_exclusions_are_every_dispatched_tag() {
    let dispatched: BTreeSet<&str> = drawbar_format::cbin_formats().collect();
    let tabled: BTreeSet<&str> = formats()
        .into_iter()
        .map(|(tag, _, _)| tag)
        .chain(UNTABLED.iter().copied())
        .collect();
    assert_eq!(tabled, dispatched, "format table against the reader");
}

/// A tag with a NUL in it dispatches by all four bytes: `nss\0` is not `nssX`.
#[test]
fn nul_padded_tags_are_matched_in_full() {
    let bytes = synthesize("nssX", 27, 100, Generation::V0);
    let err = drawbar_format::from_stream(&mut Cursor::new(&bytes)).unwrap_err();
    assert!(
        err.to_string().contains("unknown format"),
        "expected an unknown-format refusal, got {err}"
    );
}

/// An unknown version on a decoded format is refused. The same version on a stub
/// is kept, because a raw body cannot be misread.
#[test]
fn version_gates_cover_the_decoded_formats_only() {
    let bytes = synthesize(
        ns3::program::FORMAT,
        ns3::program::BODY_LEN,
        999,
        Generation::V1,
    );
    assert!(drawbar_format::from_stream(&mut Cursor::new(&bytes)).is_err());

    let bytes = synthesize(
        ns4::settings::FORMAT,
        ns4::settings::BODY_LEN,
        999,
        Generation::V1,
    );
    assert!(drawbar_format::from_stream(&mut Cursor::new(&bytes)).is_ok());
}
