//! RIFF/WAVE as a take arrives: integer PCM of 8 to 32 bits or IEEE float, plain or
//! `WAVE_FORMAT_EXTENSIBLE`, read to `f32`.

mod gain;
mod marks;
mod pcm16;
mod settings;

use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;

pub use gain::{int_samples, scale, scaled};
pub use marks::{read_marks, with_marks, Loop, Marks, Play, Region};
pub use pcm16::{
    dithered, mono_pcm16, pcm16, pcm16_layout, quantize, read_pcm16, Pcm16, Pcm16Layout,
};
pub use settings::{read_settings, with_settings, Settings};

use crate::error::{malformed, out_of_bounds, Error};

/// How each sample is stored. Integer samples of 8 bits are unsigned, wider ones signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Int { bits: u16 },
    Float { bits: u16 },
}

impl Encoding {
    /// `self`, refused unless it is one this crate reads and writes: integer PCM of 8,
    /// 16, 24 or 32 bits, or float of 32 or 64.
    fn readable(self) -> Result<Self, Error> {
        match self {
            Encoding::Int {
                bits: 8 | 16 | 24 | 32,
            }
            | Encoding::Float { bits: 32 | 64 } => Ok(self),
            _ => out_of_bounds(format!("{self:?}"), "an encoding this crate reads"),
        }
    }

    fn bytes(self) -> usize {
        match self {
            Encoding::Int { bits } | Encoding::Float { bits } => usize::from(bits / 8),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub channels: u16,
    pub rate: u32,
    pub encoding: Encoding,
}

impl Format {
    fn block(&self) -> usize {
        usize::from(self.channels) * self.encoding.bytes()
    }
}

/// Where a file keeps its samples, found without copying them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub format: Format,
    /// The data chunk's body: frames interleaved by channel.
    pub data: Range<usize>,
}

impl Layout {
    pub fn frames(&self) -> usize {
        self.data.len() / self.format.block()
    }
}

/// Samples in -1.0..1.0, frames interleaved by channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Audio {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl Audio {
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels).max(1)
    }
}

/// A top-level chunk: its id and where its body sits in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chunk {
    pub id: [u8; 4],
    pub body: Range<usize>,
}

impl Chunk {
    /// The chunk with its header and any pad byte, as it sits in the file.
    pub fn whole(&self) -> Range<usize> {
        self.body.start - 8..self.body.end + self.body.len() % 2
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The top-level chunks of a RIFF/WAVE file, in file order.
pub(crate) fn chunks(bytes: &[u8]) -> Result<Vec<Chunk>, Error> {
    let header = |at: u64| Ok(std::array::from_fn(|i| bytes[at as usize + i]));
    let found = walk(bytes.len() as u64, bytes, header)?;
    Ok((found.into_iter())
        .map(|(id, body)| Chunk {
            id,
            body: body.start as usize..body.end as usize,
        })
        .collect())
}

/// A chunk as [`walk`] finds it: its id and where its body sits.
type Walked = ([u8; 4], Range<u64>);

/// The top-level chunks of a RIFF/WAVE file of `len` bytes, in file order, each its id
/// and its body's place: `head` is the file's first bytes, and `header(at)` the 8 bytes
/// of the chunk header at `at`, so only headers are read.
fn walk(
    len: u64,
    head: &[u8],
    mut header: impl FnMut(u64) -> Result<[u8; 8], Error>,
) -> Result<Vec<Walked>, Error> {
    if head.len() < 12 || &head[..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return malformed("not a RIFF/WAVE file");
    }
    let declared = u64::from(u32_at(head, 4));
    if declared + 8 != len {
        return malformed(format!(
            "RIFF declares {declared} payload bytes but the file is {len} bytes"
        ));
    }
    let mut found = Vec::new();
    let mut at = 12;
    while len - at >= 8 {
        let bytes = header(at)?;
        let id: [u8; 4] = std::array::from_fn(|i| bytes[i]);
        let size = u64::from(u32_at(&bytes, 4));
        let body = at + 8;
        let Some(end) = body.checked_add(size).filter(|&e| e <= len) else {
            return malformed(format!(
                "chunk {} claims {size} bytes but the file ends first",
                String::from_utf8_lossy(&id)
            ));
        };
        found.push((id, body..end));
        at = end + size % 2;
        if at > len {
            return malformed("an odd-sized chunk has no pad byte");
        }
    }
    if at != len {
        return malformed(format!("{} trailing byte(s) do not form a chunk", len - at));
    }
    Ok(found)
}

/// The chunks a [`skim`] reads whole: the format, and those the marks and settings sit
/// in. Every other chunk's body, the samples' among them, is passed over.
const SKIMMED: [&[u8; 4]; 5] = [b"fmt ", b"cue ", b"LIST", b"smpl", b"npno"];

/// What a WAV says of itself besides its samples.
#[derive(Clone, Debug, PartialEq)]
pub struct Skim {
    pub format: Format,
    pub frames: usize,
    pub marks: Marks,
    pub settings: Settings,
}

/// Read a WAV's format, length, marks and settings, as [`layout`], [`read_marks`] and
/// [`read_settings`] read them, from its chunk headers and the chunks those sit in alone:
/// every WAV of a set can be known without reading its audio.
pub fn skim(r: &mut (impl Read + Seek)) -> Result<Skim, Error> {
    let len = r.seek(SeekFrom::End(0))?;
    let mut read = |at: u64, n: u64| -> Result<Vec<u8>, Error> {
        let mut bytes = vec![0; usize::try_from(n).map_err(io::Error::other)?];
        r.seek(SeekFrom::Start(at))?;
        r.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    let head = read(0, len.min(12))?;
    let found = walk(len, &head, |at| {
        read(at, 8).map(|header| std::array::from_fn(|i| header[i]))
    })?;
    let mut kept = head;
    let mut data = Vec::new();
    for (id, body) in &found {
        match id {
            b"data" => data.push(body.end - body.start),
            id if SKIMMED.contains(&id) => {
                let size = body.end - body.start;
                kept.extend_from_slice(id);
                kept.extend_from_slice(&(size as u32).to_le_bytes());
                kept.extend(read(body.start, size)?);
                if size % 2 == 1 {
                    kept.push(0);
                }
            }
            _ => {}
        }
    }
    let size = match data[..] {
        [size] => size,
        [] => return malformed("no data chunk"),
        _ => return malformed("more than one data chunk"),
    };
    kept.extend_from_slice(b"data\0\0\0\0");
    let riff = (kept.len() - 8) as u32;
    kept[4..8].copy_from_slice(&riff.to_le_bytes());
    let format = layout(&kept)?.format;
    let block = format.block() as u64;
    if size % block != 0 {
        return malformed(format!(
            "data chunk is {size} bytes, not a whole {block}-byte frame"
        ));
    }
    let frames = usize::try_from(size / block).map_err(io::Error::other)?;
    Ok(Skim {
        format,
        frames,
        marks: marks::marks_of(&kept, frames)?,
        settings: read_settings(&kept)?,
    })
}

/// The one chunk of `id`, if there is one; a second is refused.
pub(crate) fn only<'a>(chunks: &'a [Chunk], id: &[u8; 4]) -> Result<Option<&'a Chunk>, Error> {
    let mut of_id = chunks.iter().filter(|c| &c.id == id);
    let first = of_id.next();
    if of_id.next().is_some() {
        return malformed(format!(
            "more than one {} chunk",
            String::from_utf8_lossy(id).trim_end()
        ));
    }
    Ok(first)
}

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// The length of the extensible extension: valid bits, channel mask and sub-format GUID.
const EXTENSIBLE_CB_SIZE: u16 = 22;
/// The tail every `KSDATAFORMAT_SUBTYPE_*` GUID shares; its first two bytes are the
/// format tag the sub-format stands for.
const SUBTYPE_TAIL: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

/// The format tag a fmt chunk stands for, looking through an extensible one to its
/// sub-format.
fn format_tag(fmt: &[u8], bits: u16) -> Result<u16, Error> {
    let tag = u16_at(fmt, 0);
    if tag != WAVE_FORMAT_EXTENSIBLE {
        return Ok(tag);
    }
    let Some(cb_size) = fmt.get(16..18).map(|b| u16::from_le_bytes([b[0], b[1]])) else {
        return malformed(format!(
            "the extensible fmt chunk is {} bytes, too short to declare its extension",
            fmt.len()
        ));
    };
    if cb_size != EXTENSIBLE_CB_SIZE {
        return malformed(format!(
            "the extensible fmt chunk declares a {cb_size}-byte extension; \
             the extension is {EXTENSIBLE_CB_SIZE} bytes"
        ));
    }
    let Some(extension) = fmt.get(18..18 + usize::from(EXTENSIBLE_CB_SIZE)) else {
        return malformed(format!(
            "the extensible fmt chunk is {} bytes, too short for its {EXTENSIBLE_CB_SIZE}-byte \
             extension",
            fmt.len()
        ));
    };
    let valid_bits = u16_at(extension, 0);
    if valid_bits == 0 || valid_bits > bits {
        return malformed(format!(
            "the extensible fmt chunk declares {valid_bits} valid bits in a {bits}-bit sample"
        ));
    }
    let sub_format = &extension[6..22];
    if sub_format[2..] != SUBTYPE_TAIL {
        return malformed("the extensible sub-format is not a KSDATAFORMAT_SUBTYPE GUID");
    }
    Ok(u16_at(sub_format, 0))
}

fn read_format(fmt: &[u8]) -> Result<Format, Error> {
    if fmt.len() < 16 {
        return malformed(format!(
            "fmt chunk is {} bytes; it needs at least 16",
            fmt.len()
        ));
    }
    let channels = u16_at(fmt, 2);
    let rate = u32_at(fmt, 4);
    let byte_rate = u32_at(fmt, 8);
    let block = u16_at(fmt, 12);
    let bits = u16_at(fmt, 14);
    let encoding = match (format_tag(fmt, bits)?, bits) {
        (WAVE_FORMAT_PCM, 8 | 16 | 24 | 32) => Encoding::Int { bits },
        (WAVE_FORMAT_IEEE_FLOAT, 32 | 64) => Encoding::Float { bits },
        (tag @ (WAVE_FORMAT_PCM | WAVE_FORMAT_IEEE_FLOAT), bits) => {
            return malformed(format!(
                "{bits}-bit samples in format {tag}; PCM is read at 8, 16, 24 or 32 bits, \
                 float at 32 or 64"
            ))
        }
        (tag, _) => {
            return malformed(format!(
                "format {tag} is neither PCM (1) nor IEEE float (3)"
            ))
        }
    };
    if channels == 0 {
        return malformed("the fmt chunk declares no channels");
    }
    if rate == 0 {
        return malformed("the fmt chunk declares a zero sample rate");
    }
    let format = Format {
        channels,
        rate,
        encoding,
    };
    let expected_block = format.block();
    let expected_rate = u64::from(rate) * expected_block as u64;
    if usize::from(block) != expected_block || u64::from(byte_rate) != expected_rate {
        return malformed(format!(
            "fmt declares {bits}-bit samples in {channels} channel(s) at byte rate \
             {byte_rate} and block size {block}; they take {expected_rate} and {expected_block}"
        ));
    }
    Ok(format)
}

/// Check a file as [`read`] does, and say where its samples are.
pub fn layout(bytes: &[u8]) -> Result<Layout, Error> {
    let chunks = chunks(bytes)?;
    let Some(fmt) = only(&chunks, b"fmt ")? else {
        return malformed("no fmt chunk");
    };
    let format = read_format(&bytes[fmt.body.clone()])?;
    let Some(data) = only(&chunks, b"data")? else {
        return malformed("no data chunk");
    };
    if data.body.len() % format.block() != 0 {
        return malformed(format!(
            "data chunk is {} bytes, not a whole {}-byte frame",
            data.body.len(),
            format.block()
        ));
    }
    Ok(Layout {
        format,
        data: data.body.clone(),
    })
}

/// Read every sample, whatever its encoding, at its stored rate and channel count.
pub fn read(bytes: &[u8]) -> Result<Audio, Error> {
    let layout = layout(bytes)?;
    let data = &bytes[layout.data.clone()];
    let width = layout.format.encoding.bytes();
    let decode: fn(&[u8]) -> f32 = match layout.format.encoding {
        Encoding::Int { bits: 8 } => |s: &[u8]| (f32::from(s[0]) - 128.0) / 128.0,
        Encoding::Int { bits: 16 } => {
            |s: &[u8]| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32_768.0
        }
        Encoding::Int { bits: 24 } => {
            |s: &[u8]| (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0
        }
        Encoding::Int { .. } => |s: &[u8]| {
            (f64::from(i32::from_le_bytes([s[0], s[1], s[2], s[3]])) / 2_147_483_648.0) as f32
        },
        Encoding::Float { bits: 32 } => |s: &[u8]| f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        Encoding::Float { .. } => {
            |s: &[u8]| f64::from_le_bytes(std::array::from_fn(|i| s[i])) as f32
        }
    };
    let samples = data.chunks_exact(width).map(decode).collect();
    Ok(Audio {
        rate: layout.format.rate,
        channels: layout.format.channels,
        samples,
    })
}

/// `x` on the integer scale whose full range is `full` each side, rounded and clipped.
fn to_int(x: f32, full: f64) -> i64 {
    (f64::from(x) * full).round().clamp(-full, full - 1.0) as i64
}

/// One sample stored as `encoding`. Integer encodings round and clip to their range;
/// float stores the value as it is.
fn put(out: &mut Vec<u8>, x: f32, encoding: Encoding) {
    let int = |full: f64| to_int(x, full);
    match encoding {
        Encoding::Int { bits: 8 } => out.push((int(128.0) + 128) as u8),
        Encoding::Int { bits: 16 } => out.extend_from_slice(&(int(32_768.0) as i16).to_le_bytes()),
        Encoding::Int { bits: 24 } => {
            out.extend_from_slice(&(int(8_388_608.0) as i32).to_le_bytes()[..3]);
        }
        Encoding::Int { .. } => {
            out.extend_from_slice(&(int(2_147_483_648.0) as i32).to_le_bytes());
        }
        Encoding::Float { bits: 32 } => out.extend_from_slice(&x.to_le_bytes()),
        Encoding::Float { .. } => out.extend_from_slice(&f64::from(x).to_le_bytes()),
    }
}

/// Write `audio` as a WAV of `encoding`: a fmt chunk, a `fact` chunk for float, and the
/// data.
pub fn write(audio: &Audio, encoding: Encoding) -> Result<Vec<u8>, Error> {
    let format = Format {
        channels: audio.channels,
        rate: audio.rate,
        encoding,
    };
    riff(format, &audio.samples, |out, x| put(out, x, encoding))
}

/// `bytes` with its audio replaced by `audio` stored as `encoding`, as a resample writes
/// it: a new fmt, fact and data, then every other chunk as it was, except the regions
/// and loops, which count frames at the old rate and so are dropped. A `smpl` chunk
/// keeps its header and sampler data, with its sample period at the new rate.
pub fn with_audio(bytes: &[u8], audio: &Audio, encoding: Encoding) -> Result<Vec<u8>, Error> {
    let frames = layout(bytes)?.frames();
    let mut out = write(audio, encoding)?;
    for chunk in &chunks(bytes)? {
        let body = &bytes[chunk.body.clone()];
        match &chunk.id {
            b"fmt " | b"fact" | b"data" | b"cue " => {}
            _ if marks::is_adtl(bytes, chunk) => {}
            b"smpl" => marks::push_chunk(
                &mut out,
                b"smpl",
                &marks::unlooped(body, frames, audio.rate)?,
            ),
            _ => out.extend_from_slice(&bytes[chunk.whole()]),
        }
    }
    let Ok(riff) = u32::try_from(out.len() - 8) else {
        return out_of_bounds(
            format!("{} bytes", out.len()),
            "a WAV whose RIFF length fits u32",
        );
    };
    out[4..8].copy_from_slice(&riff.to_le_bytes());
    Ok(out)
}

/// A WAV of `format` holding `samples`, frames interleaved by channel, each stored by
/// `store`.
pub(crate) fn riff<T: Copy>(
    format: Format,
    samples: &[T],
    store: impl Fn(&mut Vec<u8>, T),
) -> Result<Vec<u8>, Error> {
    let Format {
        channels,
        rate,
        encoding,
    } = format;
    let encoding = encoding.readable()?;
    if channels == 0 {
        return out_of_bounds("0 channels", "a positive channel count");
    }
    if rate == 0 {
        return out_of_bounds("0 Hz", "a positive sample rate");
    }
    if !samples.len().is_multiple_of(usize::from(channels)) {
        return out_of_bounds(
            format!("{} samples", samples.len()),
            format!("whole {}-channel frames", channels),
        );
    }
    let float = matches!(encoding, Encoding::Float { .. });
    let fmt_len: u32 = if float { 18 } else { 16 };
    let fact_len: u32 = if float { 12 } else { 0 };
    let header = 4 + 8 + fmt_len + fact_len + 8;
    let (Some(block), Some(frames)) = (
        u16::try_from(format.block()).ok(),
        u32::try_from(samples.len() / usize::from(channels)).ok(),
    ) else {
        return out_of_bounds(
            format!(
                "{} frames of {} channels",
                samples.len() / usize::from(channels),
                channels
            ),
            "a WAV whose frame size fits u16 and frame count u32",
        );
    };
    let data = u32::from(block)
        .checked_mul(frames)
        .filter(|&n| n < u32::MAX - header);
    let byte_rate = rate.checked_mul(u32::from(block));
    let (Some(data), Some(byte_rate)) = (data, byte_rate) else {
        return out_of_bounds(
            format!("{frames} frames at {} Hz", rate),
            "a WAV whose RIFF length and byte rate fit u32",
        );
    };

    let pad = data % 2;
    let mut out = Vec::with_capacity(8 + (header + data + pad) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(header + data + pad).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&fmt_len.to_le_bytes());
    let tag = if float {
        WAVE_FORMAT_IEEE_FLOAT
    } else {
        WAVE_FORMAT_PCM
    };
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&(encoding.bytes() as u16 * 8).to_le_bytes());
    if float {
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(b"fact");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&frames.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for &x in samples {
        store(&mut out, x);
    }
    if pad == 1 {
        out.push(0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::take::folder::SetShape;

    /// A reader that counts the bytes read through it.
    struct Counted<'a> {
        inner: io::Cursor<&'a [u8]>,
        read: usize,
    }

    impl Read for Counted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.read += n;
            Ok(n)
        }
    }

    impl Seek for Counted<'_> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.inner.seek(to)
        }
    }

    fn skimmed(bytes: &[u8]) -> (Result<Skim, Error>, usize) {
        let mut counted = Counted {
            inner: io::Cursor::new(bytes),
            read: 0,
        };
        (skim(&mut counted), counted.read)
    }

    /// A stereo take of `frames` with a region, a loop, settings and an odd-sized chunk
    /// no reader here knows.
    fn marked_take(frames: usize) -> Vec<u8> {
        let samples = (0..frames * 2).map(|i| (i % 200) as f32 / 400.0).collect();
        let audio = Audio {
            rate: 48_000,
            channels: 2,
            samples,
        };
        let mut bytes = write(&audio, Encoding::Int { bits: 24 }).unwrap();
        marks::push_chunk(&mut bytes, b"bext", b"odd");
        let riff = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff.to_le_bytes());
        let marks = Marks {
            regions: vec![Region {
                start: 100,
                frames: 5_000,
                label: "060-b0-l00".into(),
            }],
            loops: vec![Loop::forward(2_000, 4_000)],
        };
        let bytes = with_marks(&bytes, &marks).unwrap();
        let settings = Settings {
            kind: Some("grand".into()),
            shape: Some(SetShape::PerNote),
            ..Settings::default()
        };
        with_settings(&bytes, &settings).unwrap()
    }

    #[test]
    fn a_skim_reads_what_the_whole_file_says_without_its_samples() {
        let bytes = marked_take(100_000);
        let (skimmed, read) = skimmed(&bytes);
        let layout = layout(&bytes).unwrap();
        assert_eq!(
            skimmed.unwrap(),
            Skim {
                format: layout.format,
                frames: layout.frames(),
                marks: read_marks(&bytes).unwrap(),
                settings: read_settings(&bytes).unwrap(),
            }
        );
        assert!(read < 1_000, "{read} of {} bytes read", bytes.len());
    }

    #[test]
    fn a_skim_refuses_what_a_whole_read_refuses() {
        let bytes = marked_take(10_000);
        let (cut, _) = skimmed(&bytes[..bytes.len() - 3]);
        assert!(cut.is_err(), "a file shorter than its RIFF says");
        let (wrong, _) = skimmed(b"RIFX\0\0\0\0WAVE");
        assert!(wrong.is_err());

        let mut twice = bytes.clone();
        marks::push_chunk(&mut twice, b"data", &[0; 6]);
        let riff = (twice.len() - 8) as u32;
        twice[4..8].copy_from_slice(&riff.to_le_bytes());
        assert!(layout(&twice).is_err());
        assert!(skimmed(&twice).0.is_err(), "two data chunks");
    }

    fn audio(channels: u16, samples: &[f32]) -> Audio {
        Audio {
            rate: 44_100,
            channels,
            samples: samples.to_vec(),
        }
    }

    const EVERY_ENCODING: [Encoding; 6] = [
        Encoding::Int { bits: 8 },
        Encoding::Int { bits: 16 },
        Encoding::Int { bits: 24 },
        Encoding::Int { bits: 32 },
        Encoding::Float { bits: 32 },
        Encoding::Float { bits: 64 },
    ];

    #[test]
    fn every_encoding_reads_back_what_it_wrote() {
        let want = [0.0, 0.5, -0.5, -1.0, 0.25, -0.25];
        for encoding in EVERY_ENCODING {
            let wav = write(&audio(2, &want), encoding).unwrap();
            let read = read(&wav).unwrap();
            assert_eq!((read.rate, read.channels, read.frames()), (44_100, 2, 3));
            assert_eq!(read.samples, want, "{encoding:?}");
            assert_eq!(layout(&wav).unwrap().format.encoding, encoding);
        }
    }

    #[test]
    fn twenty_four_bit_keeps_every_step() {
        let steps: Vec<f32> = [-8_388_608, -1, 0, 1, 12_345, 8_388_607]
            .iter()
            .map(|&s| s as f32 / 8_388_608.0)
            .collect();
        let wav = write(&audio(1, &steps), Encoding::Int { bits: 24 }).unwrap();
        assert_eq!(read(&wav).unwrap().samples, steps);
        assert_eq!(
            &wav[44..47],
            &[0, 0, 0x80],
            "-1.0 is stored as the lowest step"
        );
    }

    #[test]
    fn odd_length_data_is_padded_to_a_whole_chunk() {
        let wav = write(&audio(1, &[0.5]), Encoding::Int { bits: 24 }).unwrap();
        assert_eq!(wav.len(), 44 + 3 + 1);
        assert_eq!(read(&wav).unwrap().samples, [0.5]);
    }

    #[test]
    fn integer_writes_clip_to_their_range() {
        let wav = write(&audio(1, &[1.0, -1.5, 2.0]), Encoding::Int { bits: 16 }).unwrap();
        let ints: Vec<i16> = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&s| i16::from_le_bytes(s))
            .collect();
        assert_eq!(ints, [i16::MAX, i16::MIN, i16::MAX]);
    }

    #[test]
    fn a_float_file_carries_a_fact_chunk_counting_its_frames() {
        let wav = write(&audio(2, &[0.0; 6]), Encoding::Float { bits: 32 }).unwrap();
        let chunks = chunks(&wav).unwrap();
        let fact = only(&chunks, b"fact").unwrap().unwrap();
        assert_eq!(u32_at(&wav, fact.body.start), 3);
    }

    /// `wav` with its plain 16-byte fmt chunk rewritten as `WAVE_FORMAT_EXTENSIBLE`
    /// over `sub_tag`, declaring `valid_bits`.
    fn extensible(wav: &[u8], valid_bits: u16, sub_tag: u16) -> Vec<u8> {
        let mut fmt = wav[20..36].to_vec();
        fmt[0..2].copy_from_slice(&WAVE_FORMAT_EXTENSIBLE.to_le_bytes());
        fmt.extend_from_slice(&EXTENSIBLE_CB_SIZE.to_le_bytes());
        fmt.extend_from_slice(&valid_bits.to_le_bytes());
        fmt.extend_from_slice(&0x3u32.to_le_bytes());
        fmt.extend_from_slice(&sub_tag.to_le_bytes());
        fmt.extend_from_slice(&SUBTYPE_TAIL);
        let mut out = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        out.extend_from_slice(&fmt);
        out.extend_from_slice(&wav[36..]);
        let riff = (out.len() - 8) as u32;
        out[4..8].copy_from_slice(&riff.to_le_bytes());
        out
    }

    #[test]
    fn extensible_files_read_as_their_sub_format() {
        let want = [0.5, -0.25];
        let pcm = write(&audio(2, &want), Encoding::Int { bits: 24 }).unwrap();
        assert_eq!(read(&extensible(&pcm, 20, 1)).unwrap().samples, want);

        let float = write(&audio(2, &want), Encoding::Float { bits: 32 }).unwrap();
        let mut plain = float[..36].to_vec();
        plain[16..20].copy_from_slice(&16u32.to_le_bytes());
        plain.extend_from_slice(&float[50..]); // drop cbSize and the fact chunk
        let riff = (plain.len() - 8) as u32;
        plain[4..8].copy_from_slice(&riff.to_le_bytes());
        assert_eq!(read(&extensible(&plain, 32, 3)).unwrap().samples, want);
    }

    #[test]
    fn encodings_this_crate_does_not_read_are_refused_by_name() {
        let wav = write(&audio(1, &[0.0, 0.0]), Encoding::Int { bits: 16 }).unwrap();
        let cases = [
            (extensible(&wav, 16, 2), "format 2"),
            (extensible(&wav, 17, 1), "17 valid bits"),
            (
                {
                    let mut w = wav.clone();
                    w[20] = 6; // A-law
                    w
                },
                "format 6",
            ),
            (
                {
                    let mut w = wav.clone();
                    w[20] = 3; // 16-bit float
                    w
                },
                "16-bit samples in format 3",
            ),
        ];
        for (wav, reason) in cases {
            let err = read(&wav).unwrap_err().to_string();
            assert!(err.contains(reason), "want {reason:?}, got {err}");
        }
    }

    #[test]
    fn malformed_files_are_refused() {
        let wav = write(&audio(1, &[0.0, 0.0]), Encoding::Int { bits: 16 }).unwrap();
        let edit = |at: usize, bytes: &[u8]| {
            let mut w = wav.clone();
            w[at..at + bytes.len()].copy_from_slice(bytes);
            w
        };
        let cases = [
            (b"not a wav at all".to_vec(), "not a RIFF/WAVE"),
            (edit(4, &99u32.to_le_bytes()), "RIFF declares"),
            (edit(40, &999u32.to_le_bytes()), "file ends first"),
            (
                {
                    let mut w = edit(40, &3u32.to_le_bytes());
                    w.pop();
                    let riff = w.len() as u32 - 8;
                    w[4..8].copy_from_slice(&riff.to_le_bytes());
                    w
                },
                "pad byte",
            ),
            (edit(22, &0u16.to_le_bytes()), "no channels"),
            (edit(24, &0u32.to_le_bytes()), "zero sample rate"),
            (edit(32, &4u16.to_le_bytes()), "block size 4"),
            (edit(36, b"junk"), "no data chunk"),
            (edit(12, b"junk"), "no fmt chunk"),
        ];
        for (wav, reason) in cases {
            let err = read(&wav).unwrap_err().to_string();
            assert!(err.contains(reason), "want {reason:?}, got {err}");
        }

        let mut two_data = wav.clone();
        two_data.extend_from_slice(&wav[36..]);
        let riff = (two_data.len() - 8) as u32;
        two_data[4..8].copy_from_slice(&riff.to_le_bytes());
        assert!(read(&two_data)
            .unwrap_err()
            .to_string()
            .contains("more than one data"));

        let stereo = edit(22, &2u16.to_le_bytes());
        let stereo = {
            let mut w = stereo;
            w[28..32].copy_from_slice(&(44_100u32 * 4).to_le_bytes());
            w[32..34].copy_from_slice(&4u16.to_le_bytes());
            w[40..44].copy_from_slice(&2u32.to_le_bytes());
            w.truncate(46);
            let riff = (w.len() - 8) as u32;
            w[4..8].copy_from_slice(&riff.to_le_bytes());
            w
        };
        assert!(read(&stereo)
            .unwrap_err()
            .to_string()
            .contains("whole 4-byte frame"));
    }

    #[test]
    fn new_audio_keeps_every_other_chunk_but_the_marks() {
        let take = write(&audio(1, &[0.25; 100]), Encoding::Int { bits: 24 }).unwrap();
        let marks = Marks {
            regions: vec![Region {
                start: 10,
                frames: 80,
                label: "060-b0-v00".into(),
            }],
            loops: vec![Loop::forward(40, 89)],
        };
        let mut bytes = with_marks(&take, &marks).unwrap();
        marks::push_chunk(&mut bytes, b"junk", b"abc");
        let riff = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff.to_le_bytes());

        let half = Audio {
            rate: 22_050,
            ..audio(1, &[0.25; 50])
        };
        let new = with_audio(&bytes, &half, Encoding::Float { bits: 32 }).unwrap();
        assert_eq!(read(&new).unwrap(), half);
        assert_eq!(read_marks(&new).unwrap(), Marks::default());
        let chunks = chunks(&new).unwrap();
        let ids: Vec<&[u8; 4]> = chunks.iter().map(|c| &c.id).collect();
        assert_eq!(ids, [b"fmt ", b"fact", b"data", b"smpl", b"junk"]);
        let smpl = only(&chunks, b"smpl").unwrap().unwrap().body.start;
        assert_eq!(
            u32_at(&new, smpl + 8),
            45_351,
            "nanoseconds a frame at 22,050 Hz"
        );
    }

    #[test]
    fn writes_that_cannot_form_a_file_are_refused() {
        assert!(write(&audio(0, &[]), Encoding::Int { bits: 16 }).is_err());
        assert!(write(&audio(2, &[0.0]), Encoding::Int { bits: 16 }).is_err());
        assert!(write(&audio(1, &[0.0]), Encoding::Int { bits: 12 }).is_err());
        let silent = Audio {
            rate: 0,
            ..audio(1, &[])
        };
        assert!(write(&silent, Encoding::Int { bits: 16 }).is_err());
    }
}
