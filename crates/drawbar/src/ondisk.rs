//! An asset left in its file: a piano or sample instrument, which runs to hundreds of
//! megabytes, is read by range through its index rather than held.
//!
//! The desktop reads the file by position, through a handle opened for each read, or for
//! the whole of a send. The browser reads slices of the `File` the page took of it, and a
//! slice answers only later: a read on the frame of a range not fetched yet answers
//! [`io::ErrorKind::WouldBlock`] and fetches it, and a pass over the whole file runs as a
//! task of its own.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use drawbar_format::cbin::{self, Header, Verifier};
use drawbar_format::crc::Crc32Stream;
use drawbar_format::formats::{npno, nsmp};
use eframe::egui;
use toshokan::{Identity, RelPath};

use crate::store::{self, LibPath};
use crate::work::{Job, Progress};

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(unix)]
pub use native::raise_open_files;
#[cfg(not(target_arch = "wasm32"))]
use native::{At, Source};
#[cfg(target_arch = "wasm32")]
pub use web::repaint_with;
#[cfg(target_arch = "wasm32")]
pub(crate) use web::{slice, sliced, Sliced};
#[cfg(target_arch = "wasm32")]
use web::{At, Source};

/// Where each stroke or zone's audio sits in the file.
#[derive(Debug)]
pub enum Index {
    Piano(npno::Index),
    Sample(nsmp::Index),
}

impl Index {
    /// How much of a file's start says whether it may be indexed: the magic and the tag.
    pub const HEAD: usize = 12;

    /// The format a file starting `head` would be indexed as, where it is a piano or
    /// sample instrument.
    pub(crate) fn tagged(head: &[u8]) -> Option<&'static str> {
        if head.get(..4)? != &cbin::MAGIC[..] {
            return None;
        }
        let tag = head.get(8..Index::HEAD)?;
        [npno::FORMAT, nsmp::FORMAT]
            .into_iter()
            .find(|format| format.as_bytes() == tag)
    }

    pub fn header(&self) -> &Header {
        match self {
            Index::Piano(index) => &index.library().header,
            Index::Sample(index) => index.header(),
        }
    }

    pub fn tag(&self) -> &'static str {
        match self {
            Index::Piano(_) => npno::FORMAT,
            Index::Sample(_) => nsmp::FORMAT,
        }
    }

    /// The index of the file `r` reads, when it is a piano or sample instrument. `None`
    /// for any other file, and for one whose index does not read, which is then read
    /// whole so that its decode says why. It fails only where a read of the file does:
    /// over [`Slices`], at a range not fetched yet.
    pub fn read(r: &mut (impl Read + Seek), len: u64) -> io::Result<Option<Index>> {
        let mut head = [0u8; Index::HEAD];
        if len < head.len() as u64 {
            return Ok(None);
        }
        r.seek(SeekFrom::Start(0))?;
        r.read_exact(&mut head)?;
        r.seek(SeekFrom::Start(0))?;
        let index = match Index::tagged(&head) {
            Some(npno::FORMAT) => npno::Index::read_from(r).map(Index::Piano),
            Some(_) => nsmp::Index::read_from(r).map(Index::Sample),
            None => return Ok(None),
        };
        match index {
            Ok(index) => Ok(Some(index)),
            Err(drawbar_format::error::Error::Io(e)) if Missing::of(&e).is_some() => Err(e),
            Err(_) => Ok(None),
        }
    }
}

/// A piano or sample instrument's file, left where it is, with its index.
///
/// ⚠️ On the desktop a read opens the file where the library last moved it, and fails
/// where the file there has another length or modification time than the one indexed. One
/// replaced or rewritten that keeps both reads as whatever is there now, and a rescan
/// does not notice it either. A file moved outside drawbar reads as gone until a scan
/// finds where it went. In the browser a read of a file changed since it was indexed
/// fails.
#[derive(Debug)]
pub struct OnDisk {
    source: Source,
    /// The file's length when it was indexed.
    pub len: u64,
    /// CRC-32 over every byte of the file, once a pass over all of it has taken it.
    crc: OnceLock<u32>,
    /// Distinct for every file indexed in this run, so two indexings of one path are told
    /// apart.
    pub serial: u64,
    pub index: Index,
    /// Every range [`OnDisk::read`] or a send was asked for.
    #[cfg(test)]
    reads: std::sync::Mutex<Vec<Range<u64>>>,
    /// How many checks have read the whole file through.
    #[cfg(test)]
    checks: AtomicU64,
    /// How many reads a send makes before the file reads as gone.
    #[cfg(test)]
    vanishes: std::sync::Mutex<Option<usize>>,
}

impl OnDisk {
    fn indexed(source: Source, len: u64, crc: Option<u32>, index: Index) -> OnDisk {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        OnDisk {
            source,
            len,
            crc: crc.map(OnceLock::from).unwrap_or_default(),
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            index,
            #[cfg(test)]
            reads: Default::default(),
            #[cfg(test)]
            checks: AtomicU64::new(0),
            #[cfg(test)]
            vanishes: Default::default(),
        }
    }

    /// The bytes at `range`.
    ///
    /// ⚠️ In the browser a range not fetched yet answers [`io::ErrorKind::WouldBlock`] and
    /// is fetched, and the repaint once it lands is the time to ask again. A range is
    /// handed to the read that asks for it once.
    pub fn read(&self, range: Range<u64>) -> io::Result<Vec<u8>> {
        if range.start > range.end || range.end > self.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{range:?} is not within the {}-byte file", self.len),
            ));
        }
        #[cfg(test)]
        self.reads.lock().expect("unpoisoned").push(range.clone());
        self.source.read(self.serial, range)
    }

    /// Every byte of the file, read on this thread.
    ///
    /// ⚠️ On the desktop that is hundreds of megabytes for a piano library. The browser
    /// cannot wait for a read, and refuses.
    pub fn whole(&self) -> io::Result<Vec<u8>> {
        #[cfg(test)]
        self.reads.lock().expect("unpoisoned").push(0..self.len);
        self.source.whole(self.len)
    }

    /// Check the file's stored checksum in one streaming pass off the frame, taking the
    /// file's own CRC-32 on the way.
    pub fn verify(self: &Arc<Self>, ctx: &egui::Context) -> Job<Result<Sums, String>> {
        #[cfg(test)]
        self.checks.fetch_add(1, Ordering::Relaxed);
        let file = self.clone();
        let summing = Summing::new(self.len);
        self.pass(
            ctx,
            summing,
            |summing, chunk| summing.feed(chunk),
            move |_, summed| {
                let sums = summed?.finish()?;
                let _ = file.crc.set(sums.crc);
                Ok(sums)
            },
        )
    }

    /// Feed every byte of the file to `each`, in order, a chunk at a time, off the frame,
    /// then hand what it built to `then`, or why the file did not read. The job's progress
    /// says it is reading the file until `then` says otherwise.
    fn pass<S: Send + 'static, T: Send + 'static>(
        self: &Arc<Self>,
        ctx: &egui::Context,
        state: S,
        each: impl FnMut(&mut S, &[u8]) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&Progress, Result<S, String>) -> Result<T, String> + Send + 'static,
    ) -> Job<Result<T, String>> {
        Source::pass(self, ctx, state, each, then)
    }

    /// CRC-32 over every byte of the file, taken in one streaming pass the first time it
    /// is asked for, in a task that may wait for the browser's slices.
    pub async fn crc_now(&self) -> io::Result<u32> {
        if let Some(crc) = self.crc.get() {
            return Ok(*crc);
        }
        let crc = self.source.crc_now(self.serial, self.len).await?;
        Ok(*self.crc.get_or_init(|| crc))
    }

    /// The file as a send reads it.
    pub fn send(&self) -> Sending<'_> {
        Sending {
            file: self,
            at: self.at(),
        }
    }

    /// The identity the library knows the file at `path` by, or `None` for a path toshokan
    /// does not take, in a task that may wait for the browser's slices.
    pub async fn identity(&self, path: &LibPath) -> io::Result<Option<Identity>> {
        let Ok(path) = RelPath::new(path.as_str()) else {
            return Ok(None);
        };
        let mut at = self.at();
        let read = async |range: toshokan::io::Range| {
            let mut bytes = vec![0; range.len as usize];
            at.read_into(range.offset, &mut bytes).await?;
            Ok(bytes)
        };
        store::identity(&path, self.len, read).await.map(Some)
    }

    /// The CRC, where a pass has taken it already.
    pub fn known_crc(&self) -> Option<u32> {
        self.crc.get().copied()
    }

    /// Whether `bytes` are known to be what the file held when it was indexed. Never
    /// before a pass has taken the file's CRC: the check every resting file is given takes
    /// it, off the frame.
    pub fn holds(&self, bytes: &[u8]) -> bool {
        self.len == bytes.len() as u64
            && self
                .known_crc()
                .is_some_and(|crc| crc == drawbar_format::crc::crc32(bytes))
    }

    /// The ranges read so far, a read of the whole file among them, emptied.
    #[cfg(test)]
    pub fn take_reads(&self) -> Vec<Range<u64>> {
        std::mem::take(&mut self.reads.lock().expect("unpoisoned"))
    }

    /// How many checks have read the whole file through so far, zeroed.
    #[cfg(test)]
    pub fn take_checks(&self) -> u64 {
        self.checks.swap(0, Ordering::Relaxed)
    }

    /// Fail every read a send asks for once `reads` more have answered, as a file gone
    /// from the disk does.
    #[cfg(test)]
    pub fn vanish_after(&self, reads: usize) {
        *self.vanishes.lock().expect("unpoisoned") = Some(reads);
    }

    #[cfg(test)]
    fn sending(&self, range: Range<u64>) -> io::Result<()> {
        self.reads.lock().expect("unpoisoned").push(range);
        let mut vanishes = self.vanishes.lock().expect("unpoisoned");
        match vanishes.as_mut() {
            Some(0) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "No such file or directory",
            )),
            Some(left) => {
                *left -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }
}

/// The file as a send reads it: a transfer chunk at a time, by position on the desktop,
/// and by slice through the snapshot in the browser.
///
/// The desktop opens the file at the first read and holds it open until this is dropped,
/// so a file saved over, moved or deleted meanwhile is sent as it was. ⚠️ Until then
/// Windows refuses to move the folder it is in.
pub struct Sending<'a> {
    file: &'a OnDisk,
    at: At<'a>,
}

impl drawbar_usb::FileSource for Sending<'_> {
    fn len(&self) -> u64 {
        self.file.len
    }

    async fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let range = offset
            ..offset
                .checked_add(buf.len() as u64)
                .filter(|end| *end <= self.file.len)
                .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        #[cfg(test)]
        self.file.sending(range.clone())?;
        self.at.read_into(range.start, buf).await
    }
}

/// How much a streaming pass reads at a time.
const CHUNK: usize = 4 << 20;

/// What a checksum pass found: the file's own CRC-32, and what the container says of
/// itself.
#[derive(Clone, Debug)]
pub struct Sums {
    /// CRC-32 over every byte of the file.
    pub crc: u32,
    pub info: cbin::Info,
}

/// A checksum pass in flight, fed the file's bytes in order: [`cbin::Verifier`]'s
/// verdict, with the CRC-32 of the whole file.
struct Summing {
    len: u64,
    /// How many bytes have been fed.
    at: u64,
    file: Crc32Stream<'static>,
    verifier: Verifier,
}

impl Summing {
    fn new(len: u64) -> Summing {
        Summing {
            len,
            at: 0,
            file: Crc32Stream::new(),
            verifier: Verifier::new(),
        }
    }

    fn feed(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.file.update(chunk);
        self.verifier.update(chunk).map_err(|e| e.to_string())?;
        self.at += chunk.len() as u64;
        Ok(())
    }

    fn finish(self) -> Result<Sums, String> {
        if self.at != self.len {
            return Err("the file changed while it was read".to_string());
        }
        Ok(Sums {
            crc: self.file.value(),
            info: self.verifier.finish().map_err(|e| e.to_string())?,
        })
    }
}

/// CRC-32 over everything `r` yields.
pub fn crc_of(r: &mut impl Read) -> io::Result<u32> {
    let mut crc = Crc32Stream::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        match r.read(&mut chunk) {
            Ok(0) => return Ok(crc.value()),
            Ok(n) => crc.update(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// A range of a file a read over [`Slices`] needed and was not fetched: from the first
/// byte missing to the end of the read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing(pub Range<u64>);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "bytes {}..{} are not read yet", self.0.start, self.0.end)
    }
}

impl std::error::Error for Missing {}

impl Missing {
    fn error(range: Range<u64>) -> io::Error {
        io::Error::new(io::ErrorKind::WouldBlock, Missing(range))
    }

    /// The range an error names, where it is a range not fetched yet.
    pub fn of(e: &io::Error) -> Option<Range<u64>> {
        let missing = e.get_ref()?.downcast_ref::<Missing>()?;
        Some(missing.0.clone())
    }
}

/// The least a fetch for an index takes within the file's first [`FETCH`] bytes. A
/// piano's container header, prefix and stroke directory sit together at its start, so
/// a fetch this size usually holds all of a piano's index.
pub const FETCH: u64 = 64 << 10;

/// The least a fetch for an index takes past the file's start. A sample's sections run
/// through its audio, each stroke's header and opening a few bytes beside the stroke's
/// audio, so a fetch this size holds one stroke's part of the index and little audio.
pub const STEP: u64 = 4 << 10;

/// The parts of a file fetched so far, read as the file itself: a reader over them
/// reports the file's whole length, and a read reaching a byte not fetched fails with
/// [`Missing`], naming the range it needed. Fetching that range and reading again
/// converges on whatever the reads need.
#[derive(Debug)]
pub struct Slices {
    len: u64,
    held: BTreeMap<u64, Vec<u8>>,
}

impl Slices {
    pub fn new(len: u64) -> Slices {
        Slices {
            len,
            held: BTreeMap::new(),
        }
    }

    /// The range to fetch for a read that needed `missing`: at least [`FETCH`] bytes
    /// from its start within the file's first [`FETCH`], at least [`STEP`] past them,
    /// within the file.
    pub fn widen(&self, missing: &Range<u64>) -> Range<u64> {
        let least = match missing.start < FETCH {
            true => FETCH,
            false => STEP,
        };
        let end = missing.end.max(missing.start.saturating_add(least));
        missing.start..end.min(self.len)
    }

    /// Hold the bytes fetched at `range`. Bytes of another length are refused, since the
    /// file is then not the one the reads are over.
    pub fn hold(&mut self, range: Range<u64>, bytes: Vec<u8>) -> io::Result<()> {
        if range.end > self.len || range.end - range.start != bytes.len() as u64 {
            return Err(io::Error::other("the file changed while it was read"));
        }
        self.held.insert(range.start, bytes);
        Ok(())
    }

    pub fn reader(&self) -> SliceReader<'_> {
        SliceReader {
            slices: self,
            pos: 0,
        }
    }

    /// Read `f` over the slices, fetching each range it is missing with `fetch` and
    /// reading again, until it answers. A fetch that fails ends it.
    #[cfg(test)]
    pub fn converge<T>(
        &mut self,
        mut fetch: impl FnMut(Range<u64>) -> io::Result<Vec<u8>>,
        mut f: impl FnMut(&mut SliceReader<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            let missing = match f(&mut self.reader()) {
                Err(e) => Missing::of(&e).ok_or(e)?,
                answer => return answer,
            };
            let range = self.widen(&missing);
            let bytes = fetch(range.clone())?;
            self.hold(range, bytes)?;
        }
    }
}

/// A reader over [`Slices`].
pub struct SliceReader<'a> {
    slices: &'a Slices,
    pos: u64,
}

impl Read for SliceReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.slices.len;
        if self.pos >= len || buf.is_empty() {
            return Ok(0);
        }
        let want = (buf.len() as u64).min(len - self.pos);
        let held = self.slices.held.range(..=self.pos).next_back();
        let Some((&at, bytes)) = held.filter(|(&at, bytes)| self.pos < at + bytes.len() as u64)
        else {
            return Err(Missing::error(self.pos..self.pos + want));
        };
        let from = (self.pos - at) as usize;
        let n = (bytes.len() - from).min(want as usize);
        buf[..n].copy_from_slice(&bytes[from..from + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SliceReader<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = seek(self.pos, self.slices.len, to)?;
        Ok(self.pos)
    }
}

/// Where a seek from `pos` in a file of `len` bytes lands.
fn seek(pos: u64, len: u64, to: SeekFrom) -> io::Result<u64> {
    let landed = match to {
        SeekFrom::Start(at) => Some(at),
        SeekFrom::End(delta) => len.checked_add_signed(delta),
        SeekFrom::Current(delta) => pos.checked_add_signed(delta),
    };
    landed.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a seek before the file's start",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Index `bytes` over slices fetched as the reads need them, and count the fetches.
    fn converged(bytes: &[u8]) -> (Option<Index>, usize, u64) {
        let mut slices = Slices::new(bytes.len() as u64);
        let mut fetches = 0;
        let index = slices
            .converge(
                |range| {
                    fetches += 1;
                    Ok(bytes[range.start as usize..range.end as usize].to_vec())
                },
                |r| Index::read(r, bytes.len() as u64),
            )
            .expect("every fetch answers");
        let fetched = slices.held.values().map(|held| held.len() as u64).sum();
        (index, fetches, fetched)
    }

    fn fixture(path: &str) -> Vec<u8> {
        let at = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../drawbar-format/tests/fixtures/"
        );
        std::fs::read(format!("{at}{path}")).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    #[test]
    fn an_index_read_over_fetched_slices_is_the_index_of_the_whole_file() {
        for path in [
            "npno/tone.npno",
            "demo/drawbar-tine.npno",
            "nsmp/tone.nsmp3",
            "demo/drawbar-pad.nsmp",
            "demo/drawbar-pad.nsmp4",
        ] {
            let bytes = fixture(path);
            let whole = Index::read(&mut Cursor::new(&bytes), bytes.len() as u64)
                .unwrap()
                .unwrap_or_else(|| panic!("{path} indexes"));
            let (sliced, _, _) = converged(&bytes);
            let sliced = sliced.unwrap_or_else(|| panic!("{path} indexes over slices"));
            match (whole, sliced) {
                (Index::Piano(whole), Index::Piano(sliced)) => {
                    assert_eq!(whole.audio_ranges(), sliced.audio_ranges(), "{path}")
                }
                (Index::Sample(whole), Index::Sample(sliced)) => {
                    assert_eq!(whole.zones(), sliced.zones(), "{path}")
                }
                _ => panic!("{path} indexed as two kinds"),
            }
        }
    }

    #[test]
    fn a_piano_index_over_slices_fetches_its_directory_and_no_audio() {
        use drawbar_format::formats::npno::synthetic::{take, Build};
        use drawbar_format::formats::npno::Bank;

        let bytes = Build {
            takes: vec![
                take(60, Bank::Attack, 0, 4000),
                take(72, Bank::Attack, 0, 4000),
            ],
            map: vec![(60, 60), (72, 72)],
            ..Build::new()
        }
        .bytes()
        .expect("the builder lays out a library");
        let Some(Index::Piano(index)) =
            Index::read(&mut Cursor::new(&bytes), bytes.len() as u64).unwrap()
        else {
            panic!("a piano")
        };
        let first_audio = index.audio_ranges()[0].start;
        assert!(
            bytes.len() as u64 > first_audio + 4 * FETCH,
            "audio that would show"
        );
        let (_, fetches, fetched) = converged(&bytes);
        assert!(fetches <= 3, "{fetches} fetches");
        assert!(
            fetched <= first_audio + FETCH,
            "{fetched} bytes fetched, audio starting at {first_audio}"
        );
    }

    #[test]
    fn a_sample_index_over_slices_fetches_its_strokes_openings_and_little_audio() {
        use drawbar_format::formats::nsmp::{codec, encode};

        const ZONES: u8 = 40;
        let mut level = 0i32;
        let sources: Vec<Vec<i16>> = (0..ZONES)
            .map(|zone| {
                (0..30_000u32)
                    .map(|i| {
                        let step = (i.wrapping_mul(2_654_435_761) ^ u32::from(zone)) % 4096;
                        level = level * 7 / 8 + step as i32 - 2048;
                        level as i16
                    })
                    .collect()
            })
            .collect();
        let zones: Vec<encode::NewZone<'_>> = sources
            .iter()
            .zip(0u8..)
            .map(|(source, i)| encode::NewZone {
                source,
                channels: 1,
                root_key: 108 - i,
                top_note: 108 - i,
                global_id: 1 + u32::from(i),
                loops: None,
                secondary_start: encode::default_secondary_start(source.len(), None),
                shift: None,
                gain: 1.0,
                loop_decay: encode::DEFAULT_LOOP_DECAY,
            })
            .collect();
        let instrument = encode::Instrument {
            name: "Strokes",
            map_gain: 1.0,
            predictor: encode::Predictor::default(),
            layout: codec::Layout::V2,
            preset: Default::default(),
        };
        let sample = encode::multi_zone(instrument, &zones).expect("the zones encode");
        let bytes = drawbar_format::to_bytes(&drawbar_format::Entity::Sample(sample)).unwrap();
        let spacing = bytes.len() as u64 / u64::from(ZONES);
        assert!(
            spacing < FETCH,
            "strokes {spacing} bytes apart, closer than a wide fetch"
        );
        let (index, fetches, fetched) = converged(&bytes);
        let Some(Index::Sample(index)) = index else {
            panic!("a sample")
        };
        assert_eq!(index.zones().len(), usize::from(ZONES));
        let most = FETCH + u64::from(ZONES) * 2 * STEP;
        assert!(
            fetched <= most,
            "{fetched} of {} bytes fetched in {fetches} fetches, more than {most}",
            bytes.len()
        );
    }

    #[test]
    fn a_read_past_what_was_fetched_names_the_range_it_needs() {
        let mut slices = Slices::new(100);
        slices.hold(10..20, vec![7; 10]).unwrap();
        let mut reader = slices.reader();
        reader.seek(SeekFrom::Start(15)).unwrap();
        let mut buf = [0u8; 10];
        let e = reader.read_exact(&mut buf).unwrap_err();
        assert_eq!(Missing::of(&e), Some(20..25));
        assert_eq!(
            reader.seek(SeekFrom::End(0)).unwrap(),
            100,
            "the file's length"
        );
        assert!(slices.hold(90..101, vec![0; 11]).is_err(), "past the end");
        assert!(slices.hold(0..10, vec![0; 9]).is_err(), "short");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_file_holds_bytes_only_once_its_check_has_taken_its_crc() {
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        assert!(!file.holds(&bytes), "not known before its CRC is taken");
        assert_eq!(file.known_crc(), None, "and asking takes none");

        let ctx = crate::testing::context();
        let checked = file.verify(&ctx).wait();
        assert!(matches!(checked, crate::work::Answer::Answered(Ok(_))));
        assert!(file.holds(&bytes));
        let mut other = bytes.clone();
        other[20] ^= 1;
        assert!(!file.holds(&other));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_file_is_read_where_it_moved_and_not_once_it_is_replaced() {
        use std::fs;

        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::sample_bytes();
        let len = bytes.len() as u64;
        fs::create_dir(dir.at("Brass")).unwrap();
        let file = crate::testing::on_disk(&dir, "Brass/Marimba.nsmp", &bytes);

        fs::rename(dir.at("Brass"), dir.at("Horns")).expect("nothing holds the folder");
        file.moved_to(dir.at("Horns/Marimba.nsmp"));
        assert!(file.read(0..len).unwrap() == bytes);
        assert!(file.whole().unwrap() == bytes);

        let mut theirs = bytes.clone();
        theirs[20] ^= 1;
        fs::write(dir.at("Theirs.nsmp"), &theirs).unwrap();
        let stamped = fs::File::options().write(true).open(dir.at("Theirs.nsmp"));
        let then = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        stamped.and_then(|f| f.set_modified(then)).unwrap();
        fs::rename(dir.at("Theirs.nsmp"), dir.at("Horns/Marimba.nsmp")).unwrap();
        let mut whole = Vec::new();
        let reads = [
            file.read(0..len).map(drop),
            file.whole().map(drop),
            file.reader().read_to_end(&mut whole).map(drop),
        ];
        for (read, how) in reads.into_iter().zip(["a range", "whole", "a reader"]) {
            match read {
                Ok(()) => panic!("{how}: a file written since reads"),
                Err(e) => assert!(crate::rewrite::is_changed(&e), "{how}: {e}"),
            }
        }
    }

    /// The pass takes the CRC-32 of the whole file, of a type-1 file and a type-0 one,
    /// and refuses a file that ends before the length it was listed at.
    #[test]
    fn a_checksum_pass_takes_the_whole_files_crc() {
        let sample = crate::testing::sample_bytes();
        let type_0 = crate::workspace::as_type_0(&sample);
        for (name, bytes) in [("type 1", sample), ("type 0", type_0)] {
            let mut summing = Summing::new(bytes.len() as u64);
            for chunk in bytes.chunks(7) {
                summing.feed(chunk).unwrap();
            }
            let sums = summing.finish().unwrap();
            assert!(sums.info.checksum_ok, "{name}");
            assert_eq!(sums.crc, drawbar_format::crc::crc32(&bytes), "{name}");

            let mut cut = Summing::new(bytes.len() as u64 + 1);
            cut.feed(&bytes).unwrap();
            assert!(cut.finish().is_err(), "{name}");
        }
    }
}
