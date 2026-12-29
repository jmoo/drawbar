//! A WAV's chunks as their headers lay them out, with the bodies of those that state its
//! format, marks and settings: enough to read and rewrite its marks and settings without
//! its samples, whether the file is held whole or read a range at a time.

use std::borrow::Cow;
use std::ops::Range;

use super::{marks::push_chunk, read_format, u32_at, Format};
use crate::error::{malformed, out_of_bounds, Error};

/// The chunks whose bodies a head holds.
const HELD: [&[u8; 4]; 5] = [b"fmt ", b"cue ", b"LIST", b"smpl", b"npno"];

/// One chunk of a [`Head`].
#[derive(Clone, Debug)]
pub(super) struct Piece<'a> {
    pub id: [u8; 4],
    /// The chunk as it lies in the file read, its header and any pad byte included;
    /// none for one a rewrite adds.
    from: Option<Range<u64>>,
    /// How long its body is.
    len: u64,
    /// Its body, where it is one of [`HELD`] or a rewrite added it.
    body: Option<Cow<'a, [u8]>>,
}

impl Piece<'_> {
    /// The chunk as it lies in the file read, its header and any pad byte included.
    pub fn whole(&self) -> Range<u64> {
        self.from.clone().unwrap_or_default()
    }

    /// Where its body lies in the file read.
    pub fn body_at(&self) -> Range<u64> {
        let start = self.from.as_ref().map_or(0, |from| from.start + 8);
        start..start + self.len
    }

    /// Its body. Only a held chunk is asked for one.
    pub fn body(&self) -> &[u8] {
        self.body.as_deref().unwrap_or_default()
    }

    /// How many bytes it takes in a file: its header, its body and any pad byte.
    fn size(&self) -> u64 {
        8 + self.len + self.len % 2
    }
}

/// A WAV's chunks, in file order. See the module documentation.
#[derive(Clone, Debug)]
pub struct Head<'a> {
    pub(super) pieces: Vec<Piece<'a>>,
}

/// What a rewritten WAV is made of, in order: a range of the file its head was read from,
/// or bytes the rewrite adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Kept(Range<u64>),
    Added(Vec<u8>),
}

/// A [`Head`] read a range at a time: ask [`Reading::wants`] for the next range, hand its
/// bytes to [`Reading::take`], and take the head once nothing more is wanted.
pub struct Reading<'a> {
    len: u64,
    /// Where the next chunk header is, once the RIFF header is read.
    at: Option<u64>,
    /// A held chunk whose body is wanted next.
    pending: Option<Piece<'a>>,
    pieces: Vec<Piece<'a>>,
}

impl<'a> Reading<'a> {
    /// The reading of a file `len` bytes long.
    pub fn new(len: u64) -> Reading<'a> {
        Reading {
            len,
            at: None,
            pending: None,
            pieces: Vec::new(),
        }
    }

    /// The range to read next, none once the head is read.
    pub fn wants(&self) -> Option<Range<u64>> {
        let Some(at) = self.at else {
            return Some(0..self.len.min(12));
        };
        if let Some(piece) = &self.pending {
            return Some(piece.body_at());
        }
        (self.len - at >= 8).then_some(at..at + 8)
    }

    /// Take the bytes of the range [`Reading::wants`] gave, which must be all of them.
    pub fn take(&mut self, bytes: Cow<'a, [u8]>) -> Result<(), Error> {
        let Some(wanted) = self.wants() else {
            return out_of_bounds(format!("{} more bytes", bytes.len()), "the head read");
        };
        if bytes.len() as u64 != wanted.end - wanted.start {
            return out_of_bounds(
                format!("{} bytes", bytes.len()),
                format!("the {} bytes at {wanted:?}", wanted.end - wanted.start),
            );
        }
        let Some(at) = self.at else {
            let declared = (bytes.len() == 12).then(|| u64::from(u32_at(&bytes, 4)));
            if &bytes[..4.min(bytes.len())] != b"RIFF" || bytes.get(8..12) != Some(b"WAVE") {
                return malformed("not a RIFF/WAVE file");
            }
            if declared.and_then(|n| n.checked_add(8)) != Some(self.len) {
                return malformed(format!(
                    "RIFF declares {} payload bytes but the file is {} bytes",
                    declared.unwrap_or_default(),
                    self.len
                ));
            }
            self.at = Some(12);
            return Ok(());
        };
        if let Some(mut piece) = self.pending.take() {
            piece.body = Some(bytes);
            self.pieces.push(piece);
            return Ok(());
        }
        let id: [u8; 4] = std::array::from_fn(|i| bytes[i]);
        let len = u64::from(u32_at(&bytes, 4));
        let end = at + 8 + len;
        if end > self.len {
            return malformed(format!(
                "chunk {} claims {len} bytes but the file ends first",
                String::from_utf8_lossy(&id)
            ));
        }
        let next = end + len % 2;
        if next > self.len {
            return malformed("an odd-sized chunk has no pad byte");
        }
        let piece = Piece {
            id,
            from: Some(at..next),
            len,
            body: None,
        };
        match HELD.contains(&&id) {
            true => self.pending = Some(piece),
            false => self.pieces.push(piece),
        }
        self.at = Some(next);
        Ok(())
    }

    /// The head read, or why the file is not a WAV. Refused while a range is still wanted.
    pub fn head(self) -> Result<Head<'a>, Error> {
        if let Some(piece) = &self.pending {
            return malformed(format!(
                "the {} chunk's body is not read",
                String::from_utf8_lossy(&piece.id).trim_end()
            ));
        }
        match self.at {
            Some(at) if at == self.len => Ok(Head {
                pieces: self.pieces,
            }),
            Some(at) => malformed(format!(
                "{} trailing byte(s) do not form a chunk",
                self.len - at
            )),
            None => malformed("not a RIFF/WAVE file"),
        }
    }
}

impl<'a> Head<'a> {
    /// The head of a WAV held whole, its bodies borrowed.
    pub fn of(bytes: &'a [u8]) -> Result<Head<'a>, Error> {
        let mut reading = Reading::new(bytes.len() as u64);
        while let Some(range) = reading.wants() {
            reading.take(Cow::Borrowed(
                &bytes[range.start as usize..range.end as usize],
            ))?;
        }
        reading.head()
    }

    /// The one chunk of `id`, if there is one; a second is refused.
    pub(super) fn only(&self, id: &[u8; 4]) -> Result<Option<&Piece<'a>>, Error> {
        let mut of_id = self.pieces.iter().filter(|piece| &piece.id == id);
        let first = of_id.next();
        if of_id.next().is_some() {
            return malformed(format!(
                "more than one {} chunk",
                String::from_utf8_lossy(id).trim_end()
            ));
        }
        Ok(first)
    }

    /// Whether `piece` is the `LIST` chunk of an `adtl` list.
    pub(super) fn is_adtl(piece: &Piece<'_>) -> bool {
        &piece.id == b"LIST" && piece.body().get(..4) == Some(b"adtl")
    }

    /// The format the head declares, and how many frames its data holds, checked as
    /// [`super::layout`] checks them.
    pub fn frames(&self) -> Result<(Format, usize), Error> {
        let Some(fmt) = self.only(b"fmt ")? else {
            return malformed("no fmt chunk");
        };
        let format = read_format(fmt.body())?;
        let Some(data) = self.only(b"data")? else {
            return malformed("no data chunk");
        };
        // A chunk's length is a u32, which a usize holds.
        let len = data.len as usize;
        if !len.is_multiple_of(format.block()) {
            return malformed(format!(
                "data chunk is {len} bytes, not a whole {}-byte frame",
                format.block()
            ));
        }
        Ok((format, len / format.block()))
    }

    /// These chunks but those `drop` names, then `added`, each a chunk id and its body,
    /// refused where the file would be longer than a RIFF length counts.
    pub(super) fn rewritten(
        &self,
        drop: impl Fn(&Piece<'_>) -> bool,
        added: Vec<([u8; 4], Vec<u8>)>,
    ) -> Result<Head<'a>, Error> {
        let kept = self.pieces.iter().filter(|piece| !drop(piece)).cloned();
        let added = added.into_iter().map(|(id, body)| Piece {
            id,
            from: None,
            len: body.len() as u64,
            body: Some(Cow::Owned(body)),
        });
        let head = Head {
            pieces: kept.chain(added).collect(),
        };
        let len = 4 + head.pieces.iter().map(Piece::size).sum::<u64>();
        if u32::try_from(len).is_err() {
            return out_of_bounds(
                format!("{} bytes", len + 8),
                "a WAV whose RIFF length fits u32",
            );
        }
        Ok(head)
    }

    /// What a file of these chunks is made of: its RIFF header, then each chunk as it
    /// lies in the file read, or as added. Runs of the file read that follow on are one.
    pub fn parts(&self) -> Vec<Part> {
        let riff = 4 + self.pieces.iter().map(Piece::size).sum::<u64>();
        let mut header = b"RIFF".to_vec();
        header.extend_from_slice(&(riff as u32).to_le_bytes());
        header.extend_from_slice(b"WAVE");
        let mut parts = vec![Part::Added(header)];
        for piece in &self.pieces {
            match (&piece.from, parts.last_mut()) {
                (Some(from), Some(Part::Kept(run))) if run.end == from.start => run.end = from.end,
                (Some(from), _) => parts.push(Part::Kept(from.clone())),
                (None, Some(Part::Added(held))) => push_chunk(held, &piece.id, piece.body()),
                (None, _) => {
                    let mut held = Vec::new();
                    push_chunk(&mut held, &piece.id, piece.body());
                    parts.push(Part::Added(held));
                }
            }
        }
        parts
    }

    /// The file these chunks make of `source`, the file the head was read from.
    pub fn write(&self, source: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for part in self.parts() {
            match part {
                Part::Kept(run) => {
                    out.extend_from_slice(&source[run.start as usize..run.end as usize])
                }
                Part::Added(bytes) => out.extend_from_slice(&bytes),
            }
        }
        out
    }
}

#[cfg(test)]
impl Head<'_> {
    /// The ids of the chunks of `bytes`, in order.
    pub(crate) fn ids_of(bytes: &[u8]) -> Vec<[u8; 4]> {
        let head = Head::of(bytes).expect("a WAV");
        head.pieces.iter().map(|piece| piece.id).collect()
    }

    /// Where the body of the one chunk of `bytes` named `id` lies.
    pub(crate) fn body_of(bytes: &[u8], id: &[u8; 4]) -> Range<usize> {
        let head = Head::of(bytes).expect("a WAV");
        let body = head.only(id).expect("one").expect("there").body_at();
        body.start as usize..body.end as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wav::{with_marks, with_settings, write, Audio, Encoding, Marks, Region, Settings};

    /// A stereo take of `frames` frames, marking one region.
    fn take(frames: usize) -> Vec<u8> {
        let samples = (0..frames * 2)
            .map(|i| (i as f32 / 900.0).sin() / 3.0)
            .collect();
        let audio = Audio {
            rate: 44_100,
            channels: 2,
            samples,
        };
        let marks = Marks {
            regions: vec![Region {
                start: 10,
                frames: 100,
                label: "060-b0-v22".into(),
            }],
            loops: Vec::new(),
        };
        with_marks(&write(&audio, Encoding::Int { bits: 24 }).unwrap(), &marks).unwrap()
    }

    /// The head of `bytes`, read a range at a time as a file is.
    fn read(bytes: &[u8]) -> Result<(Head<'static>, Vec<Range<u64>>), Error> {
        let mut reading = Reading::new(bytes.len() as u64);
        let mut ranges = Vec::new();
        while let Some(range) = reading.wants() {
            ranges.push(range.clone());
            reading.take(Cow::Owned(
                bytes[range.start as usize..range.end as usize].to_vec(),
            ))?;
        }
        Ok((reading.head()?, ranges))
    }

    #[test]
    fn a_head_read_by_range_rewrites_to_the_bytes_the_whole_file_writers_make() {
        let bytes = take(4_000);
        let settings = Settings {
            kind: Some("wurlitzer".into()),
            ..Settings::default()
        };
        let marks = Marks {
            regions: vec![Region {
                start: 200,
                frames: 3_000,
                label: "060-b0-v90".into(),
            }],
            loops: Vec::new(),
        };
        let expected = with_marks(&with_settings(&bytes, &settings).unwrap(), &marks).unwrap();

        let (head, ranges) = read(&bytes).unwrap();
        let data = crate::wav::layout(&bytes).unwrap().data;
        let read: u64 = ranges.iter().map(|range| range.end - range.start).sum();
        assert!(read < 1_000, "{read} bytes read for the head");
        let apart =
            |range: &Range<u64>| range.end <= data.start as u64 || range.start >= data.end as u64;
        assert!(ranges.iter().all(apart), "no sample is read: {ranges:?}");
        let made = head
            .with_settings(&settings)
            .unwrap()
            .with_marks(&marks)
            .unwrap();
        assert!(made.write(&bytes) == expected);
    }

    /// `id`, its length and `body`, with a pad byte where the body is odd.
    fn raw(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    /// `chunks` in a RIFF/WAVE container.
    fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(4 + body.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(&body);
        out
    }

    /// A take written byte by byte: an odd-sized chunk, an empty `LIST`, data that is not
    /// the last chunk, a `smpl` and an `npno`. A kind and one region over it make, in
    /// bytes written out here, every chunk but `npno`, `smpl` and the marks as they
    /// were, then the new `npno`, `cue `, `adtl` list and `smpl`.
    #[test]
    fn a_take_written_by_hand_gets_the_marks_and_settings_written_by_hand() {
        let fmt = raw(
            b"fmt ",
            &[1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0],
        );
        let odd = raw(b"odd ", b"abc");
        let empty = raw(b"LIST", b"");
        let data = raw(b"data", &[7; 16]);
        let mut old_smpl = vec![0u8; 36];
        old_smpl[12] = 64;
        let smpl = raw(b"smpl", &old_smpl);
        let npno = raw(b"npno", b"kind=grand\n");
        let take = riff(&[
            fmt.clone(),
            odd.clone(),
            empty.clone(),
            data.clone(),
            smpl,
            npno,
        ]);

        let settings = Settings {
            kind: Some("wurlitzer".into()),
            ..Settings::default()
        };
        let marks = Marks {
            regions: vec![Region {
                start: 1,
                frames: 4,
                label: "060-b0-v22".into(),
            }],
            loops: Vec::new(),
        };
        let mut cue = vec![1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
        cue.extend_from_slice(b"data");
        cue.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
        let mut adtl = b"adtl".to_vec();
        adtl.extend(raw(b"labl", &[&[1, 0, 0, 0][..], b"060-b0-v22\0"].concat()));
        adtl.extend(raw(b"ltxt", b"\x01\0\0\0\x04\0\0\0rgn \0\0\0\0\0\0\0\0"));
        let mut new_smpl = old_smpl.clone();
        new_smpl[28..36].fill(0);
        let expected = riff(&[
            fmt,
            odd,
            empty,
            data,
            raw(b"npno", b"kind=wurlitzer\n"),
            raw(b"cue ", &cue),
            raw(b"LIST", &adtl),
            raw(b"smpl", &new_smpl),
        ]);

        let whole = with_marks(&with_settings(&take, &settings).unwrap(), &marks).unwrap();
        assert!(whole == expected, "the whole file's writers");
        let (head, _) = read(&take).unwrap();
        let ranged = head
            .with_settings(&settings)
            .unwrap()
            .with_marks(&marks)
            .unwrap();
        assert!(ranged.write(&take) == expected, "a head read by range");
    }

    #[test]
    fn a_reading_whose_last_held_chunk_is_not_read_is_not_a_head() {
        let fmt = raw(
            b"fmt ",
            &[1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0],
        );
        let take = riff(&[fmt, raw(b"data", &[0; 4]), raw(b"npno", b"kind=grand\n")]);
        let mut reading = Reading::new(take.len() as u64);
        let npno = take.len() as u64 - 20;
        while let Some(range) = reading.wants().filter(|range| range.start < npno + 8) {
            let bytes = &take[range.start as usize..range.end as usize];
            reading.take(Cow::Borrowed(bytes)).unwrap();
        }
        assert!(reading.wants().is_some(), "the npno body is wanted");
        assert!(reading.head().is_err());
    }

    #[test]
    fn a_reading_refuses_bytes_it_did_not_ask_for() {
        let bytes = take(400);
        let mut reading = Reading::new(bytes.len() as u64);
        reading.take(Cow::Borrowed(&bytes[..12])).unwrap();
        let short = reading.take(Cow::Borrowed(&bytes[12..15]));
        assert!(short.is_err(), "a chunk header read short");
        let header = reading.wants().unwrap();
        let long = &bytes[header.start as usize..header.end as usize + 2];
        assert!(
            reading.take(Cow::Borrowed(long)).is_err(),
            "more than a header"
        );
    }

    #[test]
    fn a_head_read_by_range_refuses_what_a_whole_read_refuses() {
        let bytes = take(400);
        let mut long = bytes.clone();
        long.extend_from_slice(&[0; 3]);
        let mut cut = bytes.clone();
        cut.truncate(bytes.len() - 5);
        for (said, bad) in [
            ("trailing", long),
            ("cut", cut),
            ("not RIFF", b"RIFX".to_vec()),
        ] {
            let whole = Head::of(&bad).map(drop).map_err(|e| e.to_string());
            let ranged = read(&bad).map(drop).map_err(|e| e.to_string());
            assert!(whole.is_err(), "{said}");
            assert_eq!(ranged, whole, "{said}");
        }
    }
}
