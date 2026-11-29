//! Container sniffing: classify a stream by its leading bytes, before any
//! format-specific reader runs.

use std::io::{Read, Seek, SeekFrom};

use crate::cbin;
use crate::error::{Error, ParseError};
use crate::formats::{cn3, midi, nsmpproj, sysex};

/// The container classes [`peek`] distinguishes.
pub enum FileType {
    Cbin,
    /// An Electro 2 `.cn3` library, with `CNE3` magic instead of CBIN.
    Cne3,
    Midi,
    /// A Nord Sample Editor project, which opens with `SMACEditorProject {` text instead
    /// of CBIN.
    SampleProject,
    Sysex,
    Xml,
    Zip,
}

impl FileType {
    pub fn as_str(&self) -> &str {
        match self {
            FileType::Cbin => "cbin",
            FileType::Cne3 => "cne3",
            FileType::Midi => "midi",
            FileType::SampleProject => "nsmpproj",
            FileType::Sysex => "sysex",
            FileType::Xml => "xml",
            FileType::Zip => "zip",
        }
    }
}

/// What [`peek`] learned from the leading bytes.
pub struct Peek {
    /// The CBIN tag as text, NULs preserved (`nsp\0` matches the `"nsp\0"` const).
    /// `"unknown"` for every non-CBIN type.
    pub format: String,
    pub file_type: FileType,
}

fn unknown(file_type: FileType) -> Peek {
    Peek {
        format: String::from("unknown"),
        file_type,
    }
}

/// `file_type` if the whole of `magic` is next in `reader`, or the bytes found there as
/// an unknown format.
fn expect_magic(reader: &mut impl Read, magic: &[u8], file_type: FileType) -> Result<Peek, Error> {
    let mut head = vec![0u8; magic.len()];
    reader.read_exact(&mut head)?;
    if head != magic {
        return Err(ParseError::UnknownFormat(String::from_utf8_lossy(&head).into_owned()).into());
    }
    Ok(unknown(file_type))
}

/// Identify a file by its magic, leaving the stream where it started.
pub fn peek(reader: &mut (impl Read + Seek)) -> Result<Peek, Error> {
    let start = reader.stream_position()?;
    let result = (|| {
        let mut head = [0u8; 1];
        reader.read_exact(&mut head).map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => ParseError::Empty.into(),
            _ => Error::from(e),
        })?;
        reader.seek(SeekFrom::Start(start))?;

        match head[0] {
            // 'P': a ZIP local-file header, or the end record an archive of no members
            // starts with, checked in full so a stray P (or a bare central directory) is
            // not called an archive.
            0x50 => {
                let mut head = Vec::new();
                reader.take(4).read_to_end(&mut head)?;
                match head.as_slice() {
                    b"PK\x03\x04" | b"PK\x05\x06" => Ok(unknown(FileType::Zip)),
                    _ => Err(ParseError::UnknownFormat(
                        String::from_utf8_lossy(&head).into_owned(),
                    )
                    .into()),
                }
            }

            0x3c => Ok(unknown(FileType::Xml)),

            // 'S': a Sample Editor project, checked in full so a stray S is not called one.
            0x53 => expect_magic(reader, nsmpproj::MAGIC, FileType::SampleProject),

            sysex::SYSEX_START => Ok(unknown(FileType::Sysex)),

            // 'M': `MThd`, checked in full so a stray M is not called MIDI.
            0x4d => expect_magic(reader, midi::MAGIC, FileType::Midi),

            // 'C': CBIN, or the Electro 2 library's CNE3.
            0x43 => {
                let mut head = [0u8; 12];
                reader.read_exact(&mut head)?;
                if &head[0..4] == cbin::MAGIC {
                    Ok(Peek {
                        format: String::from_utf8_lossy(&head[8..12]).into_owned(),
                        file_type: FileType::Cbin,
                    })
                } else if &head[0..4] == cn3::MAGIC {
                    Ok(unknown(FileType::Cne3))
                } else {
                    Err(ParseError::UnknownFormat(
                        String::from_utf8_lossy(&head[0..4]).into_owned(),
                    )
                    .into())
                }
            }

            b => Err(ParseError::UnknownFormat(format!("first_byte = {b:0x}")).into()),
        }
    })();

    reader.seek(SeekFrom::Start(start))?;

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_refusal_restores_the_starting_position() {
        let mut reader = Cursor::new(b"skipCRUD\0\0\0\0abcdefgh".to_vec());
        reader.set_position(4);
        assert!(peek(&mut reader).is_err());
        assert_eq!(reader.stream_position().unwrap(), 4);
    }

    #[test]
    fn a_short_header_restores_the_starting_position() {
        let mut reader = Cursor::new(b"skipMTh".to_vec());
        reader.set_position(4);
        assert!(peek(&mut reader).is_err());
        assert_eq!(reader.stream_position().unwrap(), 4);
    }

    #[test]
    fn a_match_restores_the_starting_position() {
        let mut reader = Cursor::new(b"skipMThd\0\0\0\x06\0\0\0\0\0".to_vec());
        reader.set_position(4);
        assert_eq!(peek(&mut reader).unwrap().file_type.as_str(), "midi");
        assert_eq!(reader.stream_position().unwrap(), 4);
    }

    #[test]
    fn an_empty_or_short_file_is_refused_by_what_it_holds() {
        for (bytes, said) in [
            (&b""[..], "the file is empty"),
            (b"P", "unknown format: P"),
            (b"PK", "unknown format: PK"),
        ] {
            let refused = peek(&mut Cursor::new(bytes.to_vec()))
                .err()
                .expect("nothing to peek");
            assert_eq!(refused.to_string(), said, "{bytes:?}");
        }
    }

    #[test]
    fn the_non_cbin_magics_classify() {
        for (bytes, want) in [
            (&b"\xf0\x33\x0f\x04\xf7\0\0\0\0\0\0\0\0"[..], "sysex"),
            (&b"MThd\0\0\0\x06\0\0\0\0\0"[..], "midi"),
            (&b"CNE3\x2c\x01\0\0\0\0\0\0\0"[..], "cne3"),
            (&b"SMACEditorProject {\n}\n"[..], "nsmpproj"),
            (&b"PK\x03\x04"[..], "zip"),
            (&b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"[..], "zip"),
        ] {
            let mut reader = Cursor::new(bytes.to_vec());
            let peeked = peek(&mut reader).unwrap();
            assert_eq!(peeked.file_type.as_str(), want);
            assert_eq!(reader.stream_position().unwrap(), 0);
        }
    }
}
