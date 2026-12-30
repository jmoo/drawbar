//! The WAV document: the whole file's waveform, audition through the app's player, and a
//! gain edit.
//!
//! A WAV reads at any encoding a take arrives in (integer PCM of 8 to 32 bits, or float),
//! and is drawn and played as float. A gain rewrites the samples of the data chunk in the
//! file's own encoding and nothing else, so every other chunk the file holds survives it;
//! rounding to 16 bits happens only when a library is built.

use std::ops::{Range, RangeInclusive};

use drawbar_format::take::detect::{self, Envelope};
use drawbar_format::wav::{self, Audio, Encoding, Layout};
use eframe::egui;

use super::controls::Sets;
use super::header::Cell;
use super::{adding, audition, hit, sample, take};
use crate::app;
use crate::browser::Kind;
use crate::icon::Glyph;
use crate::workspace::{Bytes, LocalEntity, Workspace};
use drawbar_format::formats::npno::{self, encode, Bank};

mod detected;
mod edits;
mod laid;
mod limits;
#[cfg(test)]
mod tests;

pub(in crate::document) use detected::detect_loud;
pub(crate) use detected::said as detected_said;
pub use detected::Detect;
use detected::DETECT_ASK_WIDTH;
use detected::DETECT_REPLACES;
use edits::*;
pub(crate) use edits::{detected_marks, detected_value};
pub use laid::{Ground, Take};
pub(crate) use limits::web_refusal;
use limits::*;

/// The extension a WAV carries, and the tag it is kept under.
pub const EXTENSION: &str = "wav";

/// The path of a WAV's gain: its total in dB against the file as last saved.
pub const GAIN: &str = "gain";

/// The start of the path of a moved cut, `cut/060-b0-v22/attack-end`: the hit by its
/// attack's label, then the cut. Its value is the frame the cut moves to.
pub const CUT: &str = "cut/";

/// The path prefix of a set that adds the region it names, over the frames its value
/// gives as `start..end`.
pub const ADDED: &str = "add/";

/// The path prefix of a set that adds a loop, over the frames its value gives as
/// `start..end`, to the attack region it names.
pub const LOOPED: &str = "loop/";

/// The path prefix of a set that deletes, from the hit whose attack it names, the
/// piece after it: `hit`, `loop` or `release`.
pub const DELETED: &str = "delete/";

/// The path prefix of a set that renames the hit whose attack it names to the hit
/// whose attack label its value is, every region of it.
pub const RENAMED: &str = "rename/";

/// The path of a set that replaces every region and loop the take marks with what
/// Detect found. Its value holds a line per region, `<start> <frames> <label>`, and a
/// line per loop, `loop <start> <end>`, its end its last frame.
pub const DETECTED: &str = "detect";

/// The path that moves `cut` of the hit whose attack is labeled `label`.
pub fn cut_path(label: &str, cut: hit::Cut) -> String {
    format!("{CUT}{label}/{}", cut.slug())
}

/// The path of the kind of instrument a take is heard and built as, by the name
/// `drawbar-cli piano build --kind` takes: `wurlitzer`.
pub const KIND: &str = "kind";

/// The path of whether the build cleans a take: `on` or `off`.
pub const CLEAN: &str = "clean";

/// The path of whether a take's held notes decay from note-on as its kind's do: `on` or
/// `off`, which keeps each recording's own decay.
pub const DECAYS: &str = "decays";

/// The gains the control offers, in dB.
pub(in crate::document) const GAINS: RangeInclusive<f64> = -24.0..=24.0;

/// Whether these bytes are in a RIFF/WAVE container.
///
/// Tests the container only: a compressed WAV still opens as one, and its document says
/// why it does not read.
pub fn is_wav(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE"
}

/// Whether these bytes mark a region labeled as a stroke: a take `drawbar-cli piano prep` has
/// cut, against one as recorded.
pub fn is_take(bytes: &[u8]) -> bool {
    wav::read_marks(bytes).is_ok_and(|marks| marks_a_stroke(&marks))
}

/// Whether `marks` label a region as a stroke the build takes: an attack, resonance or
/// release, or an attack's fade.
pub(crate) fn marks_a_stroke(marks: &wav::Marks) -> bool {
    (marks.regions.iter()).any(|region| names_a_stroke(&region.label))
}

/// Whether a region labeled `label` is one [`marks_a_stroke`] counts.
pub(crate) fn names_a_stroke(label: &str) -> bool {
    take::mark(label, 0..0).hit.is_some()
}

/// What `db` multiplies a sample by, where the control offers that gain.
pub(super) fn factor(db: f64) -> Result<f64, String> {
    match GAINS.contains(&db) {
        true => Ok(10f64.powf(db / 20.0)),
        false => Err(format!(
            "a gain of {db} dB: the gain runs from {} to {} dB",
            GAINS.start(),
            GAINS.end()
        )),
    }
}

/// `current` with `sets` applied, and the gain in dB where one was set.
///
/// A gain is applied to `original`, and `current`'s marks and settings carried over where
/// they differ from its own. A moved cut moves it in `current`'s marks, and a kind or a
/// clean is written to its settings; neither changes the audio.
///
/// ⚠️ A gain is a total, never a step: each one is applied to `original`, so a second
/// gain replaces the first instead of stacking on it, and nothing the first clipped or
/// rounded is carried into the second.
pub fn apply(
    original: &[u8],
    current: &[u8],
    sets: &[(String, String)],
) -> Result<(Vec<u8>, Option<f64>), String> {
    let error = |e: drawbar_format::error::Error| e.to_string();
    let layout = wav::layout(original).map_err(error)?;
    let settings = wav::read_settings(current).map_err(error)?;
    let (marks, settings, total) = edited_take(
        || wav::read_marks(current).map_err(error),
        settings,
        || Ok(wav::layout(current).map_err(error)?.frames()),
        sets,
    )?;
    let mut out = match total {
        Some(db) => {
            let mut out = original.to_vec();
            wav::scale(&mut out[layout.data], layout.format.encoding, factor(db)?)
                .map_err(error)?;
            let now = wav::read_marks(current).ok();
            match (&marks, now) {
                (None, Some(now)) if wav::read_marks(original).ok() != Some(now.clone()) => {
                    wav::with_marks(&out, &now).map_err(error)?
                }
                _ => out,
            }
        }
        None => current.to_vec(),
    };
    if let Some(marks) = &marks {
        out = wav::with_marks(&out, marks).map_err(error)?;
    }
    if wav::read_settings(&out).ok().as_ref() != Some(&settings) {
        out = wav::with_settings(&out, &settings).map_err(error)?;
    }
    Ok((out, total))
}

/// `take` with `sets` made of it, over `frames` of audio. A gain is refused: it is no
/// edit of the take's marks and settings.
pub fn retake(take: &Take, frames: usize, sets: &[(String, String)]) -> Result<Take, String> {
    let (marks, settings, total) = edited_take(
        || Ok(take.marks.clone()),
        take.settings.clone(),
        || Ok(frames),
        sets,
    )?;
    if total.is_some() {
        return Err(format!("{GAIN}: a gain changes the take's audio"));
    }
    Ok(Take::new(
        marks.unwrap_or_else(|| take.marks.clone()),
        settings,
    ))
}

/// What `sets` make of a take that marks what `marks` reads, which is read only where a
/// set moves a mark, states `settings`, and holds as many frames as `frames` reads: the
/// marks where a set moved one, the settings, and the gain in dB where one was set.
fn edited_take(
    marks: impl Fn() -> Result<wav::Marks, String>,
    mut settings: wav::Settings,
    frames: impl Fn() -> Result<usize, String>,
    sets: &[(String, String)],
) -> Result<(Option<wav::Marks>, wav::Settings, Option<f64>), String> {
    let mut total = None;
    let mut made: Option<wav::Marks> = None;
    for (path, value) in sets {
        if path == KIND {
            if encode::Kind::from_word(value).is_none() {
                return Err(format!("{KIND}: {value} is no kind of instrument"));
            }
            settings.kind = Some(value.clone());
            continue;
        }
        if path == CLEAN {
            settings.clean = Some(match value.as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(format!("{CLEAN}: {value} is not on or off")),
            });
            continue;
        }
        if path == DECAYS {
            settings.decays = Some(match value.as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(format!("{DECAYS}: {value} is not on or off")),
            });
            continue;
        }
        if path == GAIN {
            let db: f64 = value
                .trim()
                .parse()
                .map_err(|_| format!("{GAIN}: {value} is not a number of dB"))?;
            factor(db)?;
            total = Some(db);
            continue;
        }
        let held = match made.take() {
            Some(held) => Some(held),
            None if is_piece(path) => Some(marks()?),
            None => None,
        };
        if let Some(held) = &held {
            if let Some(pieced) = pieced(held, path, value) {
                made = Some(pieced?);
                continue;
            }
        }
        made = held;
        let Some((label, slug)) = path
            .strip_prefix(CUT)
            .and_then(|rest| rest.rsplit_once('/'))
        else {
            return Err(format!(
                "{path}: a WAV's edits are its {GAIN}, its cuts, its {KIND}, {CLEAN} and {DECAYS}"
            ));
        };
        let (Some(hit), Some(cut)) = (take::mark(label, 0..0).hit, hit::Cut::from_slug(slug))
        else {
            return Err(format!("{path}: names no cut of a hit"));
        };
        let frame: u32 = value
            .trim()
            .parse()
            .map_err(|_| format!("{path}: {value} is not a frame"))?;
        let held = match made.take() {
            Some(held) => held,
            None => marks()?,
        };
        let frames = frames()?;
        let frames = u32::try_from(frames).map_err(|_| {
            format!("{path}: the take's {frames} frames are more than a cue can mark")
        })?;
        made = Some(hit::moved(&held, hit, cut, frame, frames)?);
    }
    if let Some(made) = &made {
        refused_by_build(&marks()?, frames()?, made)?;
    }
    Ok((made, settings, total))
}

/// What an edit of a WAV makes of it: a take, where it moves only marks and settings, or
/// new bytes, and the total gain they hold against its original.
pub enum Edited {
    Take(Take),
    Bytes(Vec<u8>, f64),
}

/// `entity`'s working copy with `sets` made of it, `take` the take held over its bytes
/// and `held` the document open on it, where they are. An edit of marks and settings
/// only is made of the take, where the bytes read as one; any other, of the bytes with
/// the take laid in. A gain that clips is warned of.
pub fn edited(
    held: Option<&State>,
    entity: &LocalEntity,
    take: Option<&Take>,
    sets: &[(String, String)],
    log: &mut crate::log::Log,
) -> Result<Edited, String> {
    let gains = sets.iter().any(|(path, _)| path == GAIN);
    let now = match take {
        Some(take) => Some(std::borrow::Cow::Borrowed(take)),
        None => Take::of(&entity.bytes).ok().map(std::borrow::Cow::Owned),
    };
    if let (false, Some(now), Ok(layout)) = (gains, now, wav::layout(&entity.bytes)) {
        return retake(&now, layout.frames(), sets).map(Edited::Take);
    }
    let current = match take {
        Some(take) => std::borrow::Cow::Owned(take.lay(&entity.bytes)?),
        None => std::borrow::Cow::Borrowed(&entity.bytes[..]),
    };
    let original = held.map_or(&current[..], State::original);
    let (out, db) = apply(original, &current, sets)?;
    if let (Some(db), Some(Ok(Some(clipped)))) =
        (db, held.zip(db).map(|(held, db)| held.clipping(db)))
    {
        log.warn(format!("{}: at {db:+.1} dB {clipped}", entity.name));
    }
    // An edit that sets no gain keeps the one the bytes hold.
    Ok(Edited::Bytes(
        out,
        db.unwrap_or_else(|| held.map_or(0.0, State::applied)),
    ))
}

/// Refuse `marks` for a take that marks `before` over `frames` where the build would
/// refuse them, as [`drawbar_format::take::build::cuts`] checks, but would build the take
/// as it is: an edit never breaks a take that builds, and a take that does not yet can
/// still be mended. Marks with no region and no loop are let be: the WAV is a recording
/// again.
fn refused_by_build(before: &wav::Marks, frames: usize, marks: &wav::Marks) -> Result<(), String> {
    if *marks == wav::Marks::default() {
        return Ok(());
    }
    let builds =
        |marks: &wav::Marks| drawbar_format::take::build::cuts("", marks, frames).map(|_| ());
    let Err(why) = builds(marks) else {
        return Ok(());
    };
    match builds(before) {
        Ok(_) => Err(format!(
            "the build would refuse this: {}",
            why.to_string().trim_start_matches(": ")
        )),
        Err(_) => Ok(()),
    }
}

/// The identity cells a WAV puts on the header: the rate, channels, encoding and length
/// its container declares, and what the take marks, `held` where it holds one over its
/// bytes, read without copying its samples.
pub fn stated(entity: &LocalEntity, held: Option<&Take>) -> Vec<Cell> {
    if Kind::of(entity) != Kind::Wav {
        return Vec::new();
    }
    let Ok(layout) = wav::layout(&entity.bytes) else {
        return Vec::new();
    };
    let marked = match held {
        Some(held) => Ok(take::Marked::from_marks(&held.marks)),
        None => take::Marked::of(&entity.bytes),
    };
    let take = match marked {
        Ok(marked) => marked.stated(),
        Err(_) => "its regions do not read".to_string(),
    };
    vec![
        Cell {
            label: "Audio",
            value: facts(&layout),
            hint: "the rate, channels, bit depth and length the file declares",
        },
        Cell {
            label: "Take",
            value: take,
            hint: "the hits, regions and loops the file marks; a raw take, as recorded, has none",
        },
    ]
}

/// `44100 Hz · stereo · 24-bit · 1.500 s`.
fn facts(layout: &Layout) -> String {
    let format = layout.format;
    let channels = match format.channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        n => format!("{n} channels"),
    };
    let encoding = match format.encoding {
        Encoding::Int { bits } => format!("{bits}-bit"),
        Encoding::Float { bits } => format!("{bits}-bit float"),
    };
    let seconds = layout.frames() as f64 / f64::from(format.rate.max(1));
    format!(
        "{} Hz · {channels} · {encoding} · {seconds:.3} s",
        format.rate
    )
}

/// A release marked for another hit, in this WAV or another of the session, cut to its
/// region.
pub(crate) struct Borrowed {
    /// The WAV it is cut from, the [`Workspace::kept_stamp`] of the working copy cut, and
    /// the hit it is marked for.
    pub(crate) from: (u64, u64, take::Hit),
    pub(crate) audio: Audio,
    /// How many decibels under its root's loudest attack the build plays it: see
    /// [`super::overview::release_unders`].
    pub(crate) under: f64,
}

/// The release the WAV `id` marks for `hit` in its working copy, cut to its region, as
/// [`Borrowed`] from it. None where it does not read or marks none.
///
/// ⚠️ Reads the whole file: run when the pick or the WAV changes, not per frame.
pub(crate) fn borrow(workspace: &Workspace, id: u64, hit: take::Hit) -> Option<Borrowed> {
    let bytes = workspace.whole(id).ok()?;
    let audio = wav::read(&bytes).ok()?;
    let marked = take::Marked::of(&bytes).ok()?;
    let span = hit::Cuts::of(&marked, hit).release?;
    let channels = usize::from(audio.channels.max(1));
    let at = |frame: u32| (frame as usize * channels).min(audio.samples.len());
    Some(Borrowed {
        from: (id, workspace.kept_stamp(id)?, hit),
        audio: Audio {
            rate: audio.rate,
            channels: audio.channels,
            samples: audio.samples[at(span.start)..at(span.end)].to_vec(),
        },
        under: encode::RELEASE_UNDER_ATTACK,
    })
}

/// Of `releases` marked in a session, each with the WAV by id, the one for `hit`, of the
/// session's attacks `attacks`: its note's at the layer value the hit plays at, or else
/// the nearest, the louder of two as near. A note's attacks and its releases are each
/// valued as a format 6 library values them, an `l` layer by its rank among the note's.
pub(crate) fn release_for(
    hit: take::Hit,
    attacks: &[take::Hit],
    releases: &[(take::Hit, u64)],
) -> Option<(take::Hit, u64)> {
    let struck = layers_of(hit.0, attacks.iter().copied().chain([hit]));
    let lent = layers_of(hit.0, releases.iter().map(|(hit, _)| *hit));
    let at = layer_value(&struck, hit.1);
    (releases.iter().copied())
        .filter(|((root, _), _)| *root == hit.0)
        .min_by_key(|((_, layer), _)| {
            let value = layer_value(&lent, *layer);
            ((value - at).abs(), value)
        })
}

/// The layers of the note `root` that `hits` name, each once, in order.
fn layers_of(root: u8, hits: impl Iterator<Item = take::Hit>) -> Vec<encode::LayerTag> {
    let layers = hits.filter(|(at, _)| *at == root).map(|(_, layer)| layer);
    let layers: std::collections::BTreeSet<_> = layers.collect();
    layers.into_iter().collect()
}

/// The value `layer` plays at among a note's `layers` in a format 6 library, or its number
/// where they mix `l` and `v` layers, which no library values.
fn layer_value(layers: &[encode::LayerTag], layer: encode::LayerTag) -> i32 {
    let strokes: Vec<_> = (layers.iter()).map(|tag| (0, Bank::Attack, *tag)).collect();
    let values = encode::layer_values(&strokes, npno::Version::V6).ok();
    let at = layers.iter().position(|tag| *tag == layer);
    match (values, at) {
        (Some(values), Some(at)) => i32::from(values[at]),
        _ => match layer {
            encode::LayerTag::Index(n) | encode::LayerTag::Value(n) => i32::from(n),
        },
    }
}

/// What a WAV's document keeps between frames: the gain asked for, the bytes every gain
/// is applied to, and a read of the bytes it is open on.
///
/// Nothing here outlives the document: what the working copy holds against the saved
/// file is worked out again from the two whenever the document opens, so a WAV closed
/// unsaved, or kept unsaved across a restart, opens on its gain.
pub struct State {
    /// Whether it is shown under its session's overview, which stands in for its lane: only
    /// its picked hit's editor is drawn, and no gain.
    pub(crate) in_session: bool,
    /// In a session, the hits its other WAVs mark, each with the file name of the WAV that
    /// marks it.
    pub(crate) taken: Vec<(take::Hit, String)>,
    /// In a session, the key-off of another hit the picked hit plays with, where its take
    /// marks it none: see [`State::lender`].
    pub(crate) borrowed: Option<Borrowed>,
    /// In a session, whether its held notes decay, as the session's row says, in place of
    /// what the take states.
    pub(crate) session_decays: Option<bool>,
    /// Which way ← or → stepped past the take's first or last hit, in a session: on to
    /// the session's WAV before or after it.
    pub(crate) stepped: Option<bool>,
    /// The total gain asked for against `original`, in dB to one decimal.
    pub gain: f64,
    /// The total gain the bytes hold against `original`.
    applied: f64,
    /// The total gain the audio `read` holds against `original`.
    read_gain: f64,
    /// The file as last saved, which Revert goes back to; or, where those bytes cannot
    /// be had or the working copy is not a gain of them, the working copy itself.
    original: Bytes,
    /// The stamps of the bytes made here from `original`, and the gain each holds, so a
    /// revert to one of them shows its gain again.
    made: Vec<(u64, f64)>,
    /// The stamp of the saved file `original` was taken against, so a save of any edit,
    /// a gain or not, makes the saved file the new original.
    saved_at: u64,
    notes: Notes,
    read: Read,
    /// What the take's lane shows, kept across new bytes.
    pub view: take::View,
    /// What the picked hit's lane shows, kept across new bytes.
    pub close: hit::Close,
    /// Both lanes as they were before this frame's menu edit moved the pick, put back if
    /// the edit is refused, so the pick never names a hit the take does not mark.
    pub(super) before_edit: Option<(take::View, hit::Close)>,
    /// What the take is heard as, kept across new bytes.
    pub audition: audition::Audition,
    /// What Detect asks for and found, kept across new bytes.
    pub detect: Detect,
    /// The note found for each stretch of the take, by its frames, where one was: a
    /// session's recordings each by the note found in it or its name states, which
    /// a hit added there is named after when its own pitch is not read.
    pub(crate) found_notes: Vec<(std::ops::Range<u32>, u8)>,
    /// The WAV's file name, which gives the note of a key-off that is the whole WAV, and
    /// the note and layer of a hit added to it.
    name: String,
}

/// The notes of the original, each by its quietest and loudest integer sample, so the
/// notes a gain clips are counted before it is applied.
///
/// A note runs from its onset, as `drawbar-cli piano prep` finds it, to the next one; what comes
/// before the first belongs to the first. A file with no onset is one note. A note clips
/// where its loudest sample of either sign does.
#[derive(Default)]
struct Notes {
    bits: u16,
    peaks: Vec<(i32, i32)>,
}

impl Notes {
    fn of(bytes: &[u8], audio: &Audio) -> Notes {
        let Ok(layout) = wav::layout(bytes) else {
            return Notes::default();
        };
        let Encoding::Int { bits } = layout.format.encoding else {
            return Notes::default();
        };
        let Ok(samples) = wav::int_samples(bytes, layout.data, bits) else {
            return Notes::default();
        };
        let x = detect::highpassed(&drawbar_format::take::plan::mono(audio), audio.rate);
        let env = Envelope::of(&x, audio.rate);
        // ⚠️ A file shorter than one envelope frame has no floor to find onsets over.
        let onsets = match env.db.is_empty() {
            true => Vec::new(),
            false => detect::onsets(&env),
        };
        let mut starts: Vec<usize> = onsets.iter().map(|onset| onset * env.width).collect();
        match starts.first_mut() {
            Some(first) => *first = 0,
            None => starts.push(0),
        }
        let channels = usize::from(layout.format.channels);
        let mut peaks = vec![(0, 0); starts.len()];
        let mut note = 0;
        for (at, sample) in samples.enumerate() {
            while starts
                .get(note + 1)
                .is_some_and(|next| at / channels >= *next)
            {
                note += 1;
            }
            let (low, high) = &mut peaks[note];
            *low = sample.min(*low);
            *high = sample.max(*high);
        }
        Notes { bits, peaks }
    }

    /// How many notes a gain of `factor` clips.
    fn clipped(&self, factor: f64) -> usize {
        let clips = |sample: i32| wav::scaled(sample, factor, self.bits).1;
        self.peaks
            .iter()
            .filter(|(low, high)| clips(*low) || clips(*high))
            .count()
    }
}

/// One set of a WAV's bytes, read.
///
/// ⚠️ Reading copies every sample, so it happens when the bytes change and never per
/// frame.
struct Read {
    /// The [`LocalEntity::stamp`] of the bytes read.
    stamp: u64,
    /// The stamp of the take held over them that the marks and settings were read from,
    /// or 0 where they were read from the bytes.
    take: u64,
    /// The audio as float, or why the bytes do not read.
    source: Result<Audio, String>,
    /// Whether `source` was not read because the browser cannot spare the memory, so
    /// its error is said as it stands.
    too_large: bool,
    /// The regions and loops the file marks, as it holds them and as the lanes draw them,
    /// or why they do not read.
    marks: Result<wav::Marks, String>,
    marked: Result<take::Marked, String>,
    /// The hits `marked` marks, in take order, for the arrows that step through them.
    order: Vec<take::Hit>,
    /// What the take states about its build, nothing where it states nothing or its
    /// settings do not read.
    settings: wav::Settings,
    summary: take::Summary,
    drawn: take::Drawn,
    /// The envelopes last drawn on the hit's lane.
    close: take::Drawn,
}

/// A read of nothing, only to stand in while a read is moved out.
impl Default for Read {
    fn default() -> Read {
        Read {
            stamp: 0,
            take: 0,
            source: Err(String::new()),
            too_large: false,
            marks: Err(String::new()),
            marked: Err(String::new()),
            order: Vec::new(),
            settings: wav::Settings::default(),
            summary: take::Summary::default(),
            drawn: take::Drawn::default(),
            close: take::Drawn::default(),
        }
    }
}

/// What a WAV's bytes mark and state, or the take held over them and its stamp.
fn marked(
    entity: &LocalEntity,
    held: Option<(&Take, u64)>,
) -> (Result<wav::Marks, String>, wav::Settings, u64) {
    match held {
        Some((held, stamp)) => (Ok(held.marks.clone()), held.settings.clone(), stamp),
        None => (
            wav::read_marks(&entity.bytes).map_err(|e| e.to_string()),
            wav::read_settings(&entity.bytes).unwrap_or_default(),
            0,
        ),
    }
}

impl Read {
    /// `entity`'s bytes read as `old` read its audio: the marks and settings read again,
    /// from `held` where it is, the audio, its summary and the lanes drawn of it kept.
    fn again(entity: &LocalEntity, held: Option<(&Take, u64)>, old: Read) -> Read {
        let (marks, settings, take) = marked(entity, held);
        let marked = marks
            .as_ref()
            .map(take::Marked::from_marks)
            .map_err(Clone::clone);
        Read {
            stamp: entity.stamp,
            take,
            order: marked.as_ref().map(take::Marked::order).unwrap_or_default(),
            marked,
            marks,
            settings,
            ..old
        }
    }

    fn of(entity: &LocalEntity, held: Option<(&Take, u64)>) -> Read {
        let refused = web_refusal(entity.bytes.len());
        let too_large = refused.is_some();
        let source = match refused {
            Some(why) => Err(why),
            None => wav::read(&entity.bytes)
                .map_err(|e| e.to_string())
                .and_then(heard_rate),
        };
        let (marks, settings, take) = marked(entity, held);
        let marked = marks
            .as_ref()
            .map(take::Marked::from_marks)
            .map_err(Clone::clone);
        Read {
            stamp: entity.stamp,
            take,
            too_large,
            order: marked.as_ref().map(take::Marked::order).unwrap_or_default(),
            summary: source.as_ref().map(take::Summary::of).unwrap_or_default(),
            source,
            marked,
            marks,
            settings,
            drawn: take::Drawn::default(),
            close: take::Drawn::default(),
        }
    }
}

/// The file `entity` was last saved as, where it is not the working copy: held, or read
/// back from its file. `None` where neither has it.
///
/// ⚠️ Reading it back reads the whole file, on this thread.
fn saved(entity: &LocalEntity) -> Option<Bytes> {
    let held = entity.saved.bytes();
    if !held.is_empty() {
        return Some(held.clone());
    }
    let file = entity.saved.file()?;
    file.read(0..file.len).ok().map(Bytes::from)
}

/// The gain in dB, to the control's step, that makes `edited` of `original`, where one
/// does.
///
/// Measured on the loudest sample the gain left unclipped, then proved: the original's
/// samples at that gain must be the edited file's exactly, so an edit that is not a gain,
/// or a gain off the control's steps, is never taken for one. Only the samples are
/// proved: the marks and settings a gain carries over may sit in other chunks, in
/// whatever order the edits wrote them.
fn held_gain(original: (&[u8], &Audio), edited: (&[u8], &Audio)) -> Option<f64> {
    let ((was, before), (now, after)) = (original, edited);
    if before.samples.len() != after.samples.len() {
        return None;
    }
    let (from, to) = before
        .samples
        .iter()
        .zip(&after.samples)
        .filter(|(_, to)| to.abs() < 0.99)
        .max_by(|(a, _), (b, _)| a.abs().total_cmp(&b.abs()))?;
    let ratio = f64::from(*to) / f64::from(*from);
    if ratio.is_nan() || ratio <= 0.0 {
        return None;
    }
    let db = (20.0 * ratio.log10() * 10.0).round() / 10.0;
    let (from, to) = (wav::layout(was).ok()?, wav::layout(now).ok()?);
    if from.format.encoding != to.format.encoding {
        return None;
    }
    let mut data = was[from.data].to_vec();
    wav::scale(&mut data, from.format.encoding, factor(db).ok()?).ok()?;
    (data[..] == now[to.data]).then_some(db)
}

impl State {
    /// ⚠️ Reads the working copy and, where it is unsaved, the saved file, and finds the
    /// notes of the whole file, so it runs when the bytes come from elsewhere and never
    /// per frame.
    pub fn new(entity: &LocalEntity, held: Option<(&Take, u64)>) -> State {
        let read = Read::of(entity, held);
        let mut original = (entity.bytes.clone(), 0.0);
        let mut heard = None;
        let apart = entity.stamp != entity.saved.stamp();
        if let (true, Some(saved), Ok(now)) = (apart, saved(entity), &read.source) {
            if let Ok(before) = wav::read(&saved) {
                if let Some(db) = held_gain((&saved, &before), (&entity.bytes, now)) {
                    heard = Some(before);
                    original = (saved, db);
                }
            }
        }
        let (original, applied) = original;
        let notes = match (&heard, &read.source) {
            (Some(audio), _) | (None, Ok(audio)) => Notes::of(&original, audio),
            (None, Err(_)) => Notes::default(),
        };
        State {
            in_session: false,
            taken: Vec::new(),
            borrowed: None,
            session_decays: None,
            stepped: None,
            gain: applied,
            applied,
            read_gain: applied,
            original,
            made: vec![(entity.stamp, applied)],
            saved_at: entity.saved.stamp(),
            notes,
            read,
            view: take::View::default(),
            close: hit::Close::default(),
            before_edit: None,
            audition: audition::Audition::default(),
            detect: Detect::default(),
            found_notes: Vec::new(),
            name: entity.name.clone(),
        }
    }

    /// Take the WAV's name as it is now, and read the bytes again where they, or the take
    /// `held` over them, are no longer the ones read. Bytes this document made keep the
    /// original and show their gain. Any others, and a saved baseline that moved, which
    /// every gain is measured against, open the document again.
    pub fn follow(&mut self, entity: &LocalEntity, held: Option<(&Take, u64)>) {
        self.name.clone_from(&entity.name);
        let saved = entity.saved.stamp() != self.saved_at;
        let take = held.map_or(0, |(_, stamp)| stamp);
        if self.read.stamp == entity.stamp && self.read.take == take && !saved {
            return;
        }
        match self.made.iter().find(|(stamp, _)| *stamp == entity.stamp) {
            Some(&(_, total)) if !saved => {
                // Bytes made here at the gain the audio already holds differ from it in
                // their marks and settings only, so the audio read is kept, not decoded
                // again for each moved cut.
                let same_audio = total == self.read_gain;
                self.read_gain = total;
                self.applied = total;
                self.gain = total;
                self.read = match same_audio {
                    true => Read::again(entity, held, std::mem::take(&mut self.read)),
                    false => Read::of(entity, held),
                };
            }
            _ => {
                let (view, close, audition, detect) = (
                    std::mem::take(&mut self.view),
                    std::mem::take(&mut self.close),
                    std::mem::take(&mut self.audition),
                    std::mem::take(&mut self.detect),
                );
                *self = State::new(entity, held);
                (self.view, self.close, self.audition, self.detect) =
                    (view, close, audition, detect);
            }
        }
        if self
            .view
            .picked
            .is_some_and(|hit| !self.read.order.contains(&hit))
        {
            self.view.picked = None;
        }
    }

    /// The bytes every gain is applied to.
    pub fn original(&self) -> &[u8] {
        &self.original
    }

    /// The total gain the bytes hold against the original.
    pub fn applied(&self) -> f64 {
        self.applied
    }

    /// Put both lanes back as they were before this frame's menu edit, which was refused.
    pub fn refused(&mut self) {
        if let Some((view, close)) = self.before_edit.take() {
            (self.view, self.close) = (view, close);
        }
    }

    /// Forget the lanes kept before this frame's menu edit, which was taken: a later
    /// refusal has nothing of it to put back.
    pub fn taken(&mut self) {
        self.before_edit = None;
    }

    /// Note that the bytes stamped `stamp` hold `total` against the original.
    pub fn made(&mut self, stamp: u64, total: f64) {
        self.made.retain(|(made, _)| *made != stamp);
        self.made.push((stamp, total));
        self.applied = total;
    }

    /// What Play plays: the picked hit as recorded, from its first cut to its last;
    /// where a place is clicked instead, what the lane under the take shows about it; or
    /// the whole file where neither is.
    pub fn heard(&self) -> Option<&[f32]> {
        let audio = self.audio()?;
        let channels = usize::from(audio.channels.max(1));
        let len = audio.samples.len();
        let picked = self
            .view
            .picked
            .zip(self.read.marked.as_ref().ok())
            .and_then(|(hit, marked)| marked.extent(hit));
        let placed = || {
            let place = self.view.place.filter(|_| self.view.picked.is_none())?;
            let rate = f64::from(audio.rate.max(1));
            let about = self.close.about(place, (len / channels) as f64, rate);
            Some(about.start.floor() as u32..about.end.ceil() as u32)
        };
        let span = picked.or_else(placed);
        Some(match span {
            Some(span) => {
                let at = |frame: u32| (frame as usize * channels).min(len);
                &audio.samples[at(span.start)..at(span.end)]
            }
            None => &audio.samples,
        })
    }

    /// The picked hit, where its take marks its attack and no release: in a session it
    /// plays with a key-off marked for another hit.
    pub(crate) fn wants_release(&self) -> Option<take::Hit> {
        let cuts = self.cuts()?;
        (cuts.attack.is_some() && cuts.release.is_none()).then_some(self.view.picked?)
    }

    /// The key-off the picked hit plays with where it [wants one](Self::wants_release), as
    /// [`release_for`] gives it, with the WAV holding it by id: of its session's attacks,
    /// its own and the hits `taken` in the session's other WAVs, and of the key-offs its
    /// session marks, its own, as WAV `id`, and the `releases` of its other WAVs.
    pub(crate) fn lender(
        &self,
        id: u64,
        taken: &[take::Hit],
        releases: &[(take::Hit, u64)],
    ) -> Option<(take::Hit, u64)> {
        let hit = self.wants_release()?;
        let attacks: Vec<_> = (self.attacks().into_iter())
            .chain(taken.iter().copied())
            .collect();
        let own = (self.read.marked.as_ref()).map_or_else(|_| Vec::new(), take::Marked::releases);
        let releases: Vec<_> = (own.into_iter().map(|hit| (hit, id)))
            .chain(releases.iter().copied())
            .collect();
        release_for(hit, &attacks, &releases)
    }

    /// The hits whose attacks its take marks, where its marks read.
    pub(crate) fn attacks(&self) -> Vec<take::Hit> {
        let Ok(marked) = self.read.marked.as_ref() else {
            return Vec::new();
        };
        let mut hits = marked.order();
        hits.retain(|hit| marked.attacks(*hit));
        hits
    }

    /// The picked hit's cuts, where one is picked in marks that read.
    pub fn cuts(&self) -> Option<hit::Cuts> {
        let marked = self.read.marked.as_ref().ok()?;
        Some(hit::Cuts::of(marked, self.view.picked?))
    }

    /// Start finding the take's noise where it is cleaned, or take it once found.
    pub fn follow_noise(&mut self, ctx: &egui::Context) {
        let clean = self.cleaned();
        if let Ok(audio) = &self.read.source {
            self.audition.follow(audio, clean, ctx);
        }
    }

    /// Make the picked hit ready to play, again only where the bytes, the pick, the
    /// kind or the cleaning changed, so a key is heard as soon as it goes down. Nothing
    /// while the take's noise is still being found.
    pub fn prepare(&mut self) {
        let (Some(hit), Ok(audio)) = (self.view.picked, &self.read.source) else {
            return;
        };
        let clean = self.clean();
        let lent = (self.borrowed.as_ref())
            .map(|borrowed| (borrowed.from, (borrowed.under * 10.0).round() as i64));
        let made = (
            (self.read.stamp, self.read.take),
            hit,
            self.kind(),
            clean,
            self.decays(),
            lent,
        );
        if self
            .audition
            .ready
            .as_ref()
            .is_some_and(|(at, _)| *at == made)
        {
            return;
        }
        let sounding = match self.audition.cleaning(audio, self.cleaned()) {
            audition::Cleaning::Off => self.sounding(None),
            audition::Cleaning::Ready(noise) => self.sounding(noise),
            audition::Cleaning::Finding => return,
        };
        self.audition.ready = Some((made, sounding));
    }

    /// Whether the take's held notes decay from note-on as its kind's do: as its session's
    /// row says, or else as they do unless the take says not.
    pub fn decays(&self) -> bool {
        self.session_decays
            .unwrap_or(self.read.settings.decays != Some(false))
    }

    /// The kind of instrument the take states it is, grand where it states none.
    pub fn kind(&self) -> encode::Kind {
        self.read
            .settings
            .kind
            .as_deref()
            .and_then(encode::Kind::from_word)
            .unwrap_or_default()
    }

    /// Whether the take is cleaned of its hum and hiss, as it is unless it says not.
    pub fn clean(&self) -> bool {
        self.read.settings.clean.unwrap_or(true)
    }

    /// How the take's noise floor is read where it is cleaned, as prep read it.
    pub fn cleaned(&self) -> Option<drawbar_format::take::detect::Floor> {
        self.clean()
            .then(|| self.read.settings.floor.unwrap_or_default())
    }

    /// The picked hit as the instrument will play it, heard as the take's kind, and
    /// cleaned of `noise` where it is given.
    ///
    /// ⚠️ Shapes the hit's audio: run when it is asked to play, not per frame.
    pub fn sounding(
        &self,
        noise: Option<&drawbar_format::take::clean::Noise>,
    ) -> Option<audition::Sounding> {
        let (cuts, audio, root) = (self.cuts()?, self.audio()?, self.view.picked?.0);
        let rules = audition::Sounding::rules(self.kind()).decaying(self.decays());
        let marked = self.read.marked.as_ref().ok()?;
        let channels = usize::from(audio.channels.max(1));
        let loudest = marked
            .regions
            .iter()
            .filter(|mark| {
                mark.hit.is_some_and(|hit| hit.0 == root)
                    && matches!(mark.part, take::Part::Attack | take::Part::Resonance)
            })
            .flat_map(|mark| {
                let at = |frame: u32| (frame as usize * channels).min(audio.samples.len());
                &audio.samples[at(mark.frames.start)..at(mark.frames.end)]
            })
            .fold(0.0f32, |most, v| most.max(v.abs()));
        // A release in its attack's own recording keeps its recorded balance with it: a
        // WAV is one recording.
        let balanced = true;
        let borrowed = (self.borrowed.as_ref()).map(|borrowed| (&borrowed.audio, borrowed.under));
        audition::Sounding::of(
            audio, &cuts, root, &rules, noise, loudest, balanced, borrowed,
        )
    }

    /// The shape of the session the take was made in, as its settings state it.
    pub(crate) fn shape(&self) -> Option<drawbar_format::take::folder::SetShape> {
        self.read.settings.shape
    }

    /// Whether the file marks hits, so the take's cards show.
    pub fn marks_hits(&self) -> bool {
        self.read.marks.as_ref().is_ok_and(marks_a_stroke)
    }

    /// Start Detect on the take, where its audio reads: at once on a take that marks no
    /// region, and on one that does once the user confirms it may replace them.
    pub fn start_detect(&mut self, ctx: &egui::Context) {
        let marks_regions = (self.read.marks.as_ref()).is_ok_and(|marks| !marks.regions.is_empty());
        match marks_regions {
            true => self.detect.asking = true,
            false => self.detect_now(ctx),
        }
    }

    fn detect_now(&mut self, ctx: &egui::Context) {
        if let Ok(audio) = &self.read.source {
            self.detect.start(ctx, audio);
        }
    }

    /// While Detect waits for the user to confirm it may replace the take's regions, ask,
    /// and start it on Confirm.
    pub fn confirm_detect(&mut self, ctx: &egui::Context) {
        if !self.detect.asking {
            return;
        }
        let mut answer = None;
        egui::Modal::new(egui::Id::new("detect_confirm"))
            .frame(crate::sheet::frame(&ctx.style().visuals))
            .show(ctx, |ui| {
                ui.set_width(crate::sheet::width(ui.ctx(), DETECT_ASK_WIDTH));
                ui.add_space(crate::sheet::GAP * 4.0);
                crate::sheet::section(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(DETECT_REPLACES).strong()).wrap());
                });
                crate::sheet::foot(
                    ui,
                    |_| {},
                    |ui| {
                        // Right to left: Confirm at the far right, Cancel at the left.
                        if crate::sheet::primary(ui, None, "Confirm").clicked() {
                            answer = Some(true);
                        }
                        if crate::sheet::secondary(ui, None, "Cancel").clicked() {
                            answer = Some(false);
                        }
                    },
                );
                if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        if let Some(confirmed) = answer {
            self.detect.asking = false;
            if confirmed {
                self.detect_now(ctx);
            }
        }
    }

    /// The audio as float, whatever the file stores it as.
    pub fn audio(&self) -> Option<&Audio> {
        self.read.source.as_ref().ok()
    }

    /// How the picked hit's lane is zoomed, where the WAV read.
    pub(crate) fn zoom(&self) -> Option<hit::Zoom> {
        let rate = f64::from(self.audio()?.rate);
        Some(self.close.zoom_of(rate))
    }

    /// Zoom the picked hit's lane as `zoom` says, where the WAV read.
    pub(crate) fn zoom_to(&mut self, zoom: hit::Zoom) {
        if let Some(rate) = self.audio().map(|audio| f64::from(audio.rate)) {
            self.close.zoom_to(zoom, rate);
        }
    }

    /// What a total gain of `db` would clip, in strikes, or `None` where nothing clips.
    pub fn clipping(&self, db: f64) -> Result<Option<String>, String> {
        let clipped = self.notes.clipped(factor(db)?);
        let notes = self.notes.peaks.len();
        Ok(match (clipped, notes) {
            (0, _) => None,
            (_, 1) => Some("it clips".to_string()),
            (1, _) => Some(format!("1 of {notes} strikes clips")),
            _ => Some(format!("{clipped} of {notes} strikes clip")),
        })
    }
}

impl State {
    /// Pick the take's first hit where nothing is picked, or where it marks none, its
    /// first frame: a WAV Detect left unmarked still shows close up, to add a hit to.
    pub(crate) fn pick_first(&mut self) {
        if self.view.picked.is_some() || self.view.place.is_some() {
            return;
        }
        let first =
            (self.read.marked.as_ref().ok()).and_then(|marked| marked.order().first().copied());
        (self.view.picked, self.view.place) = match first {
            Some(hit) => (Some(hit), None),
            None => (None, Some(0)),
        };
    }

    /// Pick a hit, or a place to add one, as a click in the session's overview asks.
    pub(crate) fn pick(&mut self, pick: crate::document::overview::Pick) {
        use crate::document::overview::Pick;
        let order = || self.read.marked.as_ref().ok().map(take::Marked::order);
        (self.view.picked, self.view.place) = match pick {
            Pick::Hit(hit) => (Some(hit), None),
            Pick::Place(frame) => (None, Some(frame)),
            Pick::First => (order().and_then(|hits| hits.first().copied()), None),
            Pick::Last => (order().and_then(|hits| hits.last().copied()), None),
        };
    }
}

/// Draw the document: the gain over the take's lane, the picked hit's lane and Play under
/// it where the bytes read,
/// and why not where they do not. `true` once the operator has asked to play the file, or
/// to stop it where it is playing.
pub fn ui(
    ui: &mut egui::Ui,
    state: &mut State,
    playing: bool,
    played: impl Fn(usize) -> Option<f64>,
    sets: &mut Sets,
) -> (bool, Option<audition::Ask>) {
    let mut audition = false;
    let mut asked = None;
    state.before_edit = None;
    let audio = state.read.source.as_ref().ok();
    state.detect.follow(sets, audio);
    if let Some(said) = state.detect.said() {
        let ink = match state.detect.found {
            Some(Err(_)) => crate::app::bad(ui.visuals()),
            _ => ui.visuals().weak_text_color(),
        };
        ui.label(egui::RichText::new(said).small().color(ink));
    }
    if state.marks_hits() {
        // From the take's opening, so its samples are ready to hear by the time one is
        // picked.
        state.follow_noise(ui.ctx());
    }
    // ⚠️ The gain sits over the take, not by Play: it is applied to the whole file, never
    // to the picked hit alone.
    if state.audio().is_some() && !state.in_session {
        ui.horizontal(|ui| {
            gain(ui, state, sets);
            if state.marks_hits() {
                ui.add_space(12.0);
                if let Some(kind) = audition::category(ui, state.kind()) {
                    sets.push((KIND.to_string(), kind.word().to_string()));
                }
                ui.add_space(12.0);
                let mut held = !state.decays();
                if ui
                    .checkbox(&mut held, crate::pianobuild::NO_DECAY)
                    .on_hover_text(crate::pianobuild::NO_DECAY_HINT)
                    .changed()
                {
                    let word = if held { "off" } else { "on" };
                    sets.push((DECAYS.to_string(), word.to_string()));
                }
            }
        });
        ui.add_space(6.0);
    }
    let read = &mut state.read;
    match &read.source {
        Ok(audio) => {
            let picked = state.view.picked;
            let place = state.view.place;
            // Both lanes draw a dragged cut where it is now; the file moves it when the
            // drag ends.
            // A take read holds no more frames than a u32 counts, as `heard_rate` asks.
            let frames = (audio.samples.len() / usize::from(audio.channels.max(1))) as u32;
            let dragged = match (&read.marks, picked, state.close.dragging(picked)) {
                (Ok(marks), Some(hit), Some((cut, frame))) => {
                    hit::moved(marks, hit, cut, frame, frames)
                        .ok()
                        .map(|moved| Ok(take::Marked::from_marks(&moved)))
                }
                _ => None,
            };
            let marked = dragged.as_ref().unwrap_or(&read.marked);
            let heard = take::Heard {
                audio,
                summary: &read.summary,
            };
            if !state.in_session {
                take::ui(ui, &heard, &mut read.drawn, marked, &mut state.view, &[]);
                ui.add_space(10.0);
            }
            let keyoff = whole_keyoff(&state.name, marked, &state.taken);
            let (dropped, wanted) = hit::ui(
                ui,
                audio,
                &read.summary,
                &mut read.close,
                marked,
                picked,
                place,
                &mut state.close,
                &state.taken,
                keyoff,
            );
            if wanted.is_some() {
                state.before_edit = Some((state.view.clone(), state.close.clone()));
            }
            if let (Some(hit::Wanted::Rename(to)), Some(from), Ok(held)) =
                (wanted, picked, &read.marked)
            {
                let from = hit::Cuts::of(held, from);
                sets.push((format!("{RENAMED}{}", from.label), adding::attack_label(to)));
                state.view.picked = Some(to);
                state.close.renamed(to);
            } else if let (Some(wanted), Ok(held)) = (wanted, &read.marked) {
                let note = (state.view.place)
                    .and_then(|at| {
                        state
                            .found_notes
                            .iter()
                            .find(|(span, _)| span.contains(&at))
                    })
                    .map(|(_, note)| *note);
                let one_note = state.detect.one_note;
                let keyoff = whole_keyoff(&state.name, &read.marked, &state.taken).ok();
                let named = adding::stated(&state.name, &state.taken);
                pieces(
                    wanted,
                    audio,
                    held,
                    note,
                    named,
                    one_note,
                    keyoff,
                    &mut state.view,
                    sets,
                );
            }
            if let (Some((cut, frame)), Some(hit), Ok(held)) = (dropped, picked, &read.marked) {
                let cuts = hit::Cuts::of(held, hit);
                let was = cuts.points().into_iter().find(|(each, _)| *each == cut);
                if was.is_some_and(|(_, at)| at != frame) {
                    sets.push((cut_path(&cuts.label, cut), frame.to_string()));
                }
            }
        }
        Err(why) => {
            let said = match read.too_large {
                true => why.clone(),
                false => format!("This WAV does not read: {why}"),
            };
            ui.label(egui::RichText::new(said).color(app::bad(ui.visuals())));
        }
    }
    if state.audio().is_some() {
        ui.add_space(6.0);
        // In a session, a WAV marking no hit still steps on to the WAV before or after it.
        let stepping = state.marks_hits() || state.in_session;
        let mut found = None;
        // Only what shows: a row over this one wider than the card widens `ui` past it.
        let shows = ui.max_rect().intersect(ui.clip_rect()).width();
        let fits = ui.horizontal(|ui| {
            ui.set_max_width(shows);
            let shown = state.view.picked.is_some() || state.view.place.is_some();
            let (label, glyph) = match (playing, shown) {
                (true, _) => ("Stop", Glyph::X),
                (false, true) => (PLAY_ORIGINAL, Glyph::AudioLines),
                (false, false) => ("Play", Glyph::AudioLines),
            };
            audition = sample::action(ui, label, glyph, app::accent(ui.visuals()));
            if state.marks_hits() {
                (asked, found) = audition::controls(ui, state, played);
            }
            let fits = ui.available_width() >= STEPS_ROOM;
            if stepping && fits {
                steps(ui, state, found.take());
            }
            fits
        });
        if stepping && !fits.inner {
            ui.horizontal(|ui| {
                ui.set_max_width(shows);
                steps(ui, state, found);
            });
        }
    }
    if let Some(audition::Ask::Clean(on)) = asked {
        sets.push((CLEAN.to_string(), if on { "on" } else { "off" }.to_string()));
    }
    (audition, asked)
}

/// The key-off a WAV named `name`, marking `marked`, is as a whole: the note and layer
/// its name states as a key-off (`077-b2-v00`), or the note it names at the loudest
/// layer, by value or index as the session's other hits, `taken`, are named. Why it can
/// be none where the take marks any stroke, or the name states no note.
fn whole_keyoff(
    name: &str,
    marked: &Result<take::Marked, String>,
    taken: &[(take::Hit, String)],
) -> Result<take::Hit, &'static str> {
    if marked
        .as_ref()
        .map_or(true, |marked| !marked.regions.is_empty())
    {
        return Err(hit::KEYOFF_MARKED);
    }
    if let Some(named) = drawbar_format::take::set::named_release(name) {
        return Ok(named);
    }
    let note = drawbar_format::take::folder::named_note(name).ok_or(hit::KEYOFF_UNNAMED)?;
    let layer = match taken.first() {
        Some(((_, encode::LayerTag::Index(_)), _)) => encode::LayerTag::Index(0),
        _ => encode::LayerTag::Value(0),
    };
    Ok((note, layer))
}

/// The sets that do what the close lane's menus asked of the picked hit, or of the
/// place clicked: a hit added there is picked, and a hit deleted leaves its place. A hit
/// added takes the attack the WAV's name states, `named`, while the take marks nothing of
/// its note. A hit added in a recording of `one_note` finds its key-up as Detect does in one.
/// Where none is picked, Add ▸ Release marks the whole take as `keyoff`.
#[allow(clippy::too_many_arguments)]
fn pieces(
    wanted: hit::Wanted,
    audio: &Audio,
    marked: &take::Marked,
    note: Option<u8>,
    named: Option<take::Hit>,
    one_note: bool,
    keyoff: Option<take::Hit>,
    view: &mut take::View,
    sets: &mut Sets,
) {
    use hit::{Piece, Wanted};
    if let (Wanted::Add(Piece::Release), None, Some(keyoff)) = (wanted, view.picked, keyoff) {
        let frames = (audio.samples.len() / usize::from(audio.channels.max(1))) as u32;
        sets.push((
            format!("{ADDED}{}", adding::release_label(keyoff)),
            span_value(&(0..frames)),
        ));
        // Picked, as an added hit is, so its lane shows it at once.
        (view.picked, view.place) = (Some(keyoff), None);
        return;
    }
    if let (Wanted::Add(Piece::Hit), Some(place)) = (wanted, view.place) {
        let added = adding::hit_named(audio, marked, place, note, named, one_note);
        sets.push((format!("{ADDED}{}", added.label), span_value(&added.attack)));
        if let Some(release) = &added.release {
            sets.push((
                format!("{ADDED}{}", adding::release_label(added.hit)),
                span_value(release),
            ));
        }
        (view.picked, view.place) = (Some(added.hit), None);
        return;
    }
    let Some(hit) = view.picked else {
        return;
    };
    let cuts = hit::Cuts::of(marked, hit);
    // A key-off alone in its WAV has no attack, and is only deleted.
    let attack = match (cuts.attack.clone(), wanted) {
        (Some(attack), _) => attack,
        (None, Wanted::Delete(Piece::Release)) if cuts.release.is_some() => {
            sets.push((format!("{DELETED}{}/release", cuts.label), String::new()));
            view.picked = None;
            return;
        }
        (None, _) => return,
    };
    match wanted {
        Wanted::Add(Piece::Release) => {
            if let Some(release) = adding::bounded_release(audio, marked, attack.clone()) {
                sets.push((
                    format!("{ADDED}{}", adding::release_label(hit)),
                    span_value(&release),
                ));
            }
        }
        Wanted::Add(Piece::Loop) => sets.push((
            format!("{LOOPED}{}", cuts.label),
            span_value(&adding::found_loop(audio, &attack, hit.0)),
        )),
        Wanted::Add(Piece::Fade) => sets.push((
            format!("{ADDED}{}{}", cuts.label, encode::FADE_SUFFIX),
            span_value(&adding::found_fade(audio, &attack, hit.0)),
        )),
        Wanted::Add(Piece::Hit) | Wanted::Rename(_) => {}
        Wanted::Delete(piece) => {
            sets.push((
                format!("{DELETED}{}/{}", cuts.label, piece_slug(piece)),
                String::new(),
            ));
            if piece == Piece::Hit {
                (view.picked, view.place) = (None, Some(attack.start));
            }
        }
    }
}

/// What the arrow that picks the hit before the picked one says, on hover.
pub const BEFORE: &str = "Previous hit";

/// What the arrow that picks the hit after the picked one says, on hover.
pub const AFTER: &str = "Next hit";

/// The least width left in the controls' row for the arrows, and some of what is said
/// beside them, to go there: with less they take a row of their own.
const STEPS_ROOM: f32 = 120.0;

/// The small arrows at the far right of the row under the picked hit, which pick the
/// hit before and after it in the take.
///
/// `found`, what Clean audio found, is said in the room the arrows leave, cut short where
/// it does not fit and whole on hover.
fn steps(ui: &mut egui::Ui, state: &mut State, found: Option<String>) {
    let Some((total, rate)) = state.audio().map(|audio| {
        let channels = usize::from(audio.channels.max(1));
        (
            (audio.samples.len() / channels) as f64,
            f64::from(audio.rate.max(1)),
        )
    }) else {
        return;
    };
    let Ok(marked) = &state.read.marked else {
        return;
    };
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        // ⚠️ Right to left: the later arrow is added first.
        for (word, hint, forward) in [("→", AFTER, true), ("←", BEFORE, false)] {
            let next = state.view.beside(&state.read.order, forward);
            if ui
                .add_enabled(
                    next.is_some() || state.in_session,
                    egui::Button::new(word).small(),
                )
                .on_hover_text(hint)
                .clicked()
            {
                match next {
                    Some(hit) => state.view.pick(hit, marked, total, rate),
                    // Past the take's ends, a session steps on to its next WAV.
                    None => state.stepped = Some(forward),
                }
            }
        }
        if let Some(found) = found {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let said = egui::RichText::new(found)
                    .small()
                    .color(app::caption(ui.visuals()));
                ui.add(egui::Label::new(said).truncate());
            });
        }
    });
}

/// The label of Play while a hit is picked: it plays that hit as the take holds it,
/// from its first cut to its last, unshaped.
pub const PLAY_ORIGINAL: &str = "Play original";

/// The label of the button that applies the gain.
pub const APPLY_GAIN: &str = "Apply gain";

/// The gain control, the notes it would clip, and the button that applies it.
///
/// ⚠️ Applied by a click and not as the control moves: every sample is written again.
fn gain(ui: &mut egui::Ui, state: &mut State, sets: &mut Sets) {
    ui.label("Gain");
    ui.add(
        egui::DragValue::new(&mut state.gain)
            .range(GAINS)
            .speed(0.1)
            .fixed_decimals(1)
            .suffix(" dB"),
    );
    state.gain = (state.gain * 10.0).round() / 10.0;
    let apply = ui.add_enabled(state.gain != state.applied, egui::Button::new(APPLY_GAIN));
    if apply.clicked() {
        sets.push((GAIN.to_string(), format!("{:.1}", state.gain)));
        return;
    }
    let (said, ink) = match state.clipping(state.gain) {
        Ok(None) => ("nothing clips".to_string(), app::caption(ui.visuals())),
        Ok(Some(clipped)) => (clipped, app::warn(ui.visuals())),
        Err(why) => (why, app::bad(ui.visuals())),
    };
    ui.label(egui::RichText::new(said).small().color(ink));
}
