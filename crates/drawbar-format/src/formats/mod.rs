//! One module per file format. A CBIN module is named for the four-character tag it
//! carries; where a model family shares a prefix across several tags, for that prefix;
//! and where the tags share no usable prefix (`nsclassic`, `np`), for the model. The
//! formats outside CBIN (`cn3`, `midi`, `sysex`, `nsmpproj`) are named for their file
//! type.
//!
//! # How far each format goes
//!
//! Writable formats round-trip byte-exactly (`to_bytes(from_stream(x)) == x`), and a
//! read verifies its container: the CBIN header and checksum for the CBIN formats, and
//! the envelope for the SysEx and MIDI carriers. Archives are read-only. What differs is
//! how much of the body decodes, in three tiers:
//!
//! - **Decoded.** The body is a bit-mapped struct of named fields. The struct's doc
//!   carries its byte map, a read gates on the schema versions the offsets are
//!   validated against and range-checks every field, and bits no field claims survive
//!   a re-encode unchanged. These are the Electro 5 program, live slot, song and
//!   settings ([`ne5`]); the Electro 7 program, live slot and settings ([`ne7`]); the
//!   Stage 2, 3 and 4 programs and live slots ([`ns2`], [`ns3`], [`ns4`]); the Stage 3
//!   synth preset; and the Stage 4 synth, piano and organ presets.
//! - **Structurally decoded.** The body's framing decodes and is editable, the audio is
//!   kept as stored, and new audio can be encoded. These are sample instruments ([`nsmp`]: section
//!   chain, zones, stroke metadata, and encoded audio) and piano libraries ([`npno`]:
//!   the CNSP prefix, the stroke directory, and audio spans, which transforms can drop
//!   and the writer lays out again). Sample Editor projects ([`nsmpproj`]) are text,
//!   read and written as a key-value tree with typed views.
//! - **Container-verified stubs.** Everything else. The body is kept as stored until
//!   it is mapped, and each stub module's doc records what is known of it.
//!
//! Each reverse-engineered fact carries its provenance where it is stated: confirmed
//! on hardware, inferred from specimens, reported by public documentation, or
//! unexplained. The Electro 5 bodies are pinned by hardware sweeps that change one
//! setting at a time, as most Electro 7 fields are. The Stage bodies come from community byte maps and specimen
//! measurement and are not confirmed on hardware.

pub(crate) mod predictor;
pub(crate) mod raw;

pub mod cn3;
pub mod midi;
pub mod nc2;
pub mod nc2d;
pub mod nd2;
pub mod nd3;
pub mod ne3;
pub mod ne4;
pub mod ne5;
pub mod ne6;
pub mod ne7;
pub mod ng2;
pub mod nl4;
pub mod nla1;
pub mod no3;
pub mod np;
pub mod np2;
pub mod np3;
pub mod np4;
pub mod np5;
pub mod npip;
pub mod npno;
pub mod ns2;
pub mod ns3;
pub mod ns4;
pub mod nsclassic;
pub mod nsmp;
pub mod nsmpproj;
pub mod nw;
pub mod nw2;
pub mod sysex;

use crate::error::{Error, ParseError};
use crate::EntityKind;

/// A format a file's name can say it holds: the tag [`crate::from_stream`] reads it
/// under, and the [`EntityKind`] it decodes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    /// The CBIN tag, NULs preserved, or the carrier's name: what
    /// [`Identity::format`](crate::Identity::format) gives.
    pub tag: &'static str,
    pub entity: EntityKind,
}

/// The formats outside CBIN, each by its file's extension.
const CARRIERS: [Format; 4] = [
    Format {
        tag: cn3::FORMAT,
        entity: EntityKind::Cne3,
    },
    Format {
        tag: midi::FORMAT,
        entity: EntityKind::Midi,
    },
    Format {
        tag: nsmpproj::FORMAT,
        entity: EntityKind::SampleProject,
    },
    Format {
        tag: sysex::FORMAT,
        entity: EntityKind::Sysex,
    },
];

/// Every format a file's name can say: each CBIN tag [`crate::from_stream`] reads, and
/// each carrier outside CBIN. A ZIP is a bundle only by its members, so no name says one.
pub fn all() -> impl Iterator<Item = Format> {
    crate::cbin_readers()
        .map(|&(tag, entity, _)| Format { tag, entity })
        .chain(CARRIERS)
}

/// The format a file named `*.{extension}` holds, the extension without its dot and in
/// any case. A CBIN file's extension is its tag without NULs, except a sample
/// instrument's, which names its generation where its tag does not
/// ([`nsmp::codec::Layout::extension`]).
pub fn by_extension(extension: &str) -> Option<Format> {
    let generation = nsmp::codec::Layout::ALL
        .iter()
        .any(|layout| layout.extension().eq_ignore_ascii_case(extension));
    let tag = match generation {
        true => nsmp::FORMAT,
        false => extension,
    };
    all().find(|format| format.tag.trim_end_matches('\0').eq_ignore_ascii_case(tag))
}

/// Refuse a schema version the field offsets have not been validated against;
/// decoding it could produce plausible but wrong values.
pub(crate) fn known_version(
    format: &'static str,
    version: u32,
    supported: &'static [u32],
) -> Result<(), Error> {
    if supported.contains(&version) {
        Ok(())
    } else {
        Err(ParseError::UnsupportedVersion {
            format,
            version,
            supported,
        }
        .into())
    }
}

/// A new `format` file, addressed to bank 0 slot 0 under the newest version in
/// `supported`. `body` builds its body over bytes that are zero but for the first `echo`,
/// which repeat the version, big-endian.
pub(crate) fn blank<B, const LEN: usize>(
    format: &'static str,
    supported: &'static [u32],
    echo: usize,
    body: fn([u8; LEN]) -> B,
) -> crate::cbin::Cbin<B> {
    let version = *(supported.last()).expect("a decoded format knows a version");
    let stated = version.to_be_bytes();
    let mut raw = [0; LEN];
    raw[..echo].copy_from_slice(&stated[stated.len() - echo..]);
    crate::cbin::Cbin {
        header: crate::cbin::Header::new(format, (0, 0), version),
        body: body(raw),
    }
}

/// Read one `format` container, refusing a schema version outside `supported`.
pub(crate) fn read_known<B: crate::cbin::Body>(
    reader: &mut (impl std::io::Read + std::io::Seek),
    format: &'static str,
    supported: &'static [u32],
) -> Result<crate::cbin::Cbin<B>, Error> {
    let file: crate::cbin::Cbin<B> = crate::cbin::read(reader, format)?;
    known_version(format, file.header.version, supported)?;
    Ok(file)
}

/// One ZIP member, read under the length its directory entry declares.
///
/// ⚠️ A member's decompressed length is chosen by the archive's author and can far
/// exceed the archive's size. Memory grows with the bytes the entry yields, capped by
/// the declaration, so neither the declaration nor the entry alone sizes an
/// allocation. An entry that yields a length other than the one it declares is
/// refused.
#[cfg(feature = "bundle")]
pub(crate) fn zip_member_bytes<R: std::io::Read + ?Sized>(
    file: &mut zip::read::ZipFile<'_, R>,
) -> Result<Vec<u8>, Error> {
    use std::cmp::Ordering;
    use std::io::Read;

    let refuse = |value: String| -> Error {
        ParseError::OutOfBounds {
            value,
            bound: "the length its directory entry declares".into(),
        }
        .into()
    };

    let declared = file.size();
    let one_past_declared = declared
        .checked_add(1)
        .ok_or_else(|| refuse(format!("a member declaring {declared} bytes")))?;
    let mut bytes = Vec::new();
    file.take(one_past_declared).read_to_end(&mut bytes)?;

    let yielded = bytes.len() as u64;
    match yielded.cmp(&declared) {
        Ordering::Greater => Err(refuse(format!(
            "a member yielding more than the {declared} bytes it declares"
        ))),
        Ordering::Less => Err(refuse(format!(
            "a member yielding {yielded} of the {declared} bytes it declares"
        ))),
        Ordering::Equal => Ok(bytes),
    }
}

/// Whether a ZIP entry is a member entity. Directories are not, by the same test as
/// `zip`'s own `is_dir`, and neither is a backup manifest, which describes the archive.
#[cfg(feature = "bundle")]
pub(crate) fn is_member(name: &str) -> bool {
    !(name.ends_with('/') || name.ends_with('\\') || name.ends_with("meta.xml"))
}

/// Every member of a ZIP archive, each parsed as a CBIN file of `format`.
///
/// For the drum banks, whose archives hold nothing else. A member that is not a
/// `format` file fails the read; it is not skipped.
#[cfg(feature = "bundle")]
pub(crate) fn zip_members(
    reader: &mut (impl std::io::Read + std::io::Seek),
    format: &'static str,
) -> Result<Vec<(String, crate::cbin::Cbin<crate::cbin::RawBody>)>, Error> {
    zip_walk(reader, |member| crate::cbin::read(member, format))
}

/// Every member of a ZIP archive as a container-verified CBIN file, tags mixed.
///
/// The shape every model's bundles and backups take: a plain ZIP of ordinary
/// program files, the member path encoding the slot. Reported by public
/// documentation; not confirmed on hardware. Members stay raw and are not dispatched
/// to their format modules. A member that is not a CBIN file fails the read, which is
/// how an unrecognized ZIP is judged not to be a bundle.
#[cfg(feature = "bundle")]
pub(crate) fn zip_raw_members(
    reader: &mut (impl std::io::Read + std::io::Seek),
) -> Result<Vec<(String, crate::cbin::Cbin<crate::cbin::RawBody>)>, Error> {
    zip_walk(reader, crate::cbin::read_raw)
}

/// Every member of a ZIP archive, in directory order, each read by `read`.
#[cfg(feature = "bundle")]
fn zip_walk(
    reader: &mut (impl std::io::Read + std::io::Seek),
    read: impl Fn(
        &mut std::io::Cursor<Vec<u8>>,
    ) -> Result<crate::cbin::Cbin<crate::cbin::RawBody>, Error>,
) -> Result<Vec<(String, crate::cbin::Cbin<crate::cbin::RawBody>)>, Error> {
    let mut zip = zip::ZipArchive::new(reader)?;
    let mut members = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let name = file.name()?.into_owned();
        if !is_member(&name) {
            continue;
        }
        let buffer = zip_member_bytes(&mut file)?;
        members.push((name, read(&mut std::io::Cursor::new(buffer))?));
    }
    Ok(members)
}

#[cfg(all(test, feature = "bundle"))]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    const MEMBER: &[u8; 16] = b"0123456789abcdef";

    /// A one-member stored archive whose headers declare `declared` uncompressed
    /// bytes while the entry still holds all of [`MEMBER`]: `zip` caps a stored
    /// read at the compressed size, so patching only the uncompressed size
    /// leaves an entry that yields a length other than the one it declares.
    fn archive_declaring(declared: u32) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(
                "member.ne5p",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(MEMBER).unwrap();
        let mut bytes = writer.finish().unwrap().into_inner();

        let at = |signature: &[u8; 4]| {
            bytes
                .windows(4)
                .position(|window| window == signature)
                .expect("a ZIP signature")
        };
        let (local, central) = (at(b"PK\x03\x04"), at(b"PK\x01\x02"));
        bytes[local + 22..local + 26].copy_from_slice(&declared.to_le_bytes());
        bytes[central + 24..central + 28].copy_from_slice(&declared.to_le_bytes());
        bytes
    }

    fn member_bytes(archive: &[u8]) -> Result<Vec<u8>, Error> {
        let mut zip = zip::ZipArchive::new(Cursor::new(archive)).unwrap();
        let mut file = zip.by_index(0).unwrap();
        zip_member_bytes(&mut file)
    }

    #[test]
    fn a_member_is_read_to_its_declared_length() {
        let bytes = member_bytes(&archive_declaring(MEMBER.len() as u32)).unwrap();
        assert_eq!(bytes, MEMBER);
    }

    #[test]
    fn a_member_yielding_more_than_it_declares_is_refused() {
        let archive = archive_declaring(MEMBER.len() as u32 - 1);
        let read = member_bytes(&archive);
        assert!(
            read.is_err(),
            "a member yielding 16 bytes against 15 declared was read: {read:?}"
        );
    }

    #[test]
    fn a_member_yielding_fewer_bytes_than_it_declares_is_refused() {
        let archive = archive_declaring(MEMBER.len() as u32 + 1);
        let err = member_bytes(&archive).unwrap_err();
        assert!(
            err.to_string().contains("16 of the 17 bytes it declares"),
            "expected a refusal naming both lengths, got {err}"
        );
    }

    #[test]
    fn a_member_declaring_more_than_the_archive_holds_is_refused() {
        let archive = archive_declaring(64 * 1024 * 1024);
        assert!(
            archive.len() < 1024,
            "a declaration of 64 MiB should sit in a tiny archive, which is {} bytes",
            archive.len()
        );
        let err = member_bytes(&archive).unwrap_err();
        assert!(
            err.to_string()
                .contains("16 of the 67108864 bytes it declares"),
            "expected a refusal naming the bytes the member yielded, got {err}"
        );
    }
}

#[cfg(test)]
mod named_tests {
    use super::*;

    #[test]
    fn every_tag_from_stream_reads_is_said_by_its_extension_in_any_case() {
        for tag in crate::cbin_formats() {
            let extension = tag.trim_end_matches('\0').to_uppercase();
            assert_eq!(
                by_extension(&extension).map(|f| f.tag),
                Some(tag),
                "{tag:?}"
            );
        }
        for carrier in CARRIERS {
            assert_eq!(by_extension(carrier.tag), Some(carrier), "{carrier:?}");
        }
    }

    #[test]
    fn no_two_formats_share_a_tag() {
        let mut tags: Vec<&str> = all().map(|format| format.tag).collect();
        let named = tags.len();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), named);
    }

    #[test]
    fn a_sample_instruments_extension_names_its_generation() {
        for extension in ["nsmp", "nsmp3", "NSMP4"] {
            assert_eq!(
                by_extension(extension),
                Some(Format {
                    tag: nsmp::FORMAT,
                    entity: EntityKind::Sample
                }),
                "{extension}"
            );
        }
        assert_eq!(by_extension("nsmp5"), None, "no generation writes it");
    }

    #[test]
    fn an_extension_no_format_carries_says_nothing() {
        for extension in ["", "pdf", "zip", "txt", "nsp\0"] {
            assert_eq!(by_extension(extension), None, "{extension:?}");
        }
    }
}
