//! Detect over a session's WAVs, handed to the work a few WAVs at a time: no more than
//! [`BATCH_BYTES`] of a session's audio is held at once, or one WAV larger than that, and
//! what comes back of each WAV is its marks and counts, never its audio.
//!
//! Only a WAV marking no hit is marked: the others stand as the notes and layers they
//! mark. One note per WAV takes two passes: each WAV planned on its own for the hit it
//! strikes, then the set placed from those hits alone, a marked WAV's as the note it
//! marks, then each unmarked WAV placed as a layer planned again as that layer. A set of
//! layers measures every WAV's level first and places each unmarked WAV by it. Finished
//! strokes are marked as their names say. Every other shape plans each unmarked WAV once,
//! on its own. Where new layers join a note's marked ones, the note's layer values are
//! set again so each layer has its own, in loudness order.

use std::collections::{BTreeMap, BTreeSet};

use drawbar_format::formats::npno::encode::{
    parse_stroke_name, stroke_name, LayerTag, Stem, FADE_SUFFIX,
};
use drawbar_format::formats::npno::Bank;
use drawbar_format::take;
use drawbar_format::take::detect::Hit;
use drawbar_format::take::layers::{self, Placed};
use drawbar_format::take::plan::{self, Fate, Plan, PlanOptions};
use drawbar_format::take::set;
use drawbar_format::wav::{self, Marks};
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::newpiano::SetDetected;
use crate::newpiano::Shape;
use crate::store::wire;
use crate::work::{self, Answer, Job, Progress, Task, Work};

/// How much of a session's audio one batch holds at most. A WAV larger than this goes in a
/// batch of its own.
pub const BATCH_BYTES: usize = 64 << 20;

/// The layer value of a note's quietest layer, as [`layers::v6_values`] spreads six or
/// more.
const QUIETEST: u8 = 100;

/// How one WAV is planned in one pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Step {
    /// On its own as one note, for the hit it strikes, before the set places it.
    OneNote,
    /// As the `layer`th of the `of` layers of `note`, where the set placed it, at the
    /// layer `value` its name gives it, where the names place the set.
    Layer {
        note: u8,
        layer: usize,
        of: usize,
        value: Option<u8>,
    },
    /// On its own, for its level, before a set of layers places it.
    Measure,
    /// As the `layer`th of the `of` takes of a set of layers, each playing every note.
    OfLayers { layer: usize, of: usize },
    /// On its own.
    Alone,
    /// As the stroke its name says, a finished stroke.
    Named,
}

impl Step {
    /// The options a WAV is planned with in this step, of `base` as the set's shape
    /// gives them.
    fn options(self, base: &PlanOptions) -> PlanOptions {
        match self {
            Step::OneNote => set::one_note(base),
            Step::Layer {
                note, layer, of, ..
            } => {
                let placed = Placed::Layer { note, layer, of };
                set::as_layer(base, Some(&placed)).unwrap_or_else(|| set::one_note(base))
            }
            Step::OfLayers { layer, of } => set::of_layers(base, layer, of),
            Step::Measure | Step::Alone | Step::Named => base.clone(),
        }
    }
}

/// A hit as it crosses from the work, its measures as their bits so they cross exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Struck {
    number: usize,
    onset: usize,
    next: usize,
    level_db: u64,
    pitch: Option<u64>,
}

impl Struck {
    pub(crate) fn of(hit: &Hit) -> Struck {
        Struck {
            number: hit.number,
            onset: hit.onset,
            next: hit.next,
            level_db: hit.level_db.to_bits(),
            pitch: hit.pitch.map(f64::to_bits),
        }
    }

    pub(crate) fn hit(self) -> Hit {
        Hit {
            number: self.number,
            onset: self.onset,
            next: self.next,
            level_db: f64::from_bits(self.level_db),
            pitch: self.pitch.map(f64::from_bits),
        }
    }
}

/// What one pass found in one WAV.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Each {
    /// The hit it strikes, planned as one note on its own.
    struck: Option<Struck>,
    /// Its [`level`], as the bits of its decibels, measured for a set of layers.
    level: Option<u64>,
    /// Its new marks, as a `detect` set's value, where it keeps a hit.
    marks: Option<String>,
    /// How many hits it keeps, and how many it left out as too quiet.
    kept: usize,
    too_quiet: usize,
    /// The notes it keeps a hit of.
    notes: BTreeSet<u8>,
}

impl Each {
    fn of(plan: &Plan, step: Step) -> Each {
        let kept: Vec<&plan::Planned> = (plan.hits.iter())
            .filter(|p| matches!(p.fate, Fate::Kept { .. }))
            .collect();
        let marks = Marks {
            regions: plan.regions(),
            loops: plan.loops(),
        };
        let marks_now = !matches!(step, Step::OneNote | Step::Measure);
        Each {
            struck: (step == Step::OneNote)
                .then(|| set::struck(plan).as_ref().map(Struck::of))
                .flatten(),
            level: (step == Step::Measure)
                .then(|| level(plan).map(f64::to_bits))
                .flatten(),
            marks: (marks_now && !marks.regions.is_empty())
                .then(|| crate::document::wav::detected_value(&marks)),
            kept: kept.len(),
            too_quiet: (plan.hits.iter())
                .filter(|p| matches!(p.fate, Fate::TooQuiet { .. }))
                .count(),
            notes: kept.iter().filter_map(|p| p.note).collect(),
        }
    }

    /// A finished stroke's marks, as its name says, or none where it says no stroke.
    fn named(name: &str, bytes: &[u8]) -> Each {
        let marks = crate::newpiano::named_whole(name, bytes);
        let notes = (marks.as_deref())
            .and_then(|value| crate::document::wav::detected_marks(value).ok())
            .map(|marks| strokes(&marks).map(|(root, _, _)| root).collect())
            .unwrap_or_default();
        Each {
            struck: None,
            level: None,
            kept: usize::from(marks.is_some()),
            marks,
            too_quiet: 0,
            notes,
        }
    }
}

/// The level a take of a set of layers is ranked by, in decibels: the median of the hits
/// `plan` keeps, none where it keeps none.
pub(crate) fn level(plan: &Plan) -> Option<f64> {
    let mut levels: Vec<f64> = (plan.hits.iter())
        .filter(|p| matches!(p.fate, Fate::Kept { .. }))
        .map(|p| p.hit.level_db)
        .collect();
    levels.sort_by(f64::total_cmp);
    levels.get(levels.len() / 2).copied()
}

/// The layer each take of a set of layers is, from the takes' [`level`]s, 0 the loudest
/// and takes of one level in their order. A take with no level is none.
pub(crate) fn by_level(levels: &[Option<f64>]) -> Vec<Option<usize>> {
    let mut ranked: Vec<(f64, usize)> = (levels.iter().enumerate())
        .filter_map(|(take, level)| Some(((*level)?, take)))
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut layers = vec![None; levels.len()];
    for (layer, (_, take)) in ranked.into_iter().enumerate() {
        layers[take] = Some(layer);
    }
    layers
}

/// The layer tags of a note's layers, `slots`, loudest first: each the tag a marked
/// layer holds, or none for a new one. Value tags are kept where every run of new
/// layers fits between its marked neighbors, the new ones spread evenly across the gap;
/// otherwise every layer takes its place's value from [`layers::v6_values`]. Index tags
/// are numbered in order.
fn layer_tags(slots: &[Option<LayerTag>]) -> Vec<LayerTag> {
    let indexed = slots
        .iter()
        .any(|slot| matches!(slot, Some(LayerTag::Index(_))));
    if indexed {
        return (0..slots.len())
            .map(|at| LayerTag::Index(at as u8))
            .collect();
    }
    let fitted = fit(slots).unwrap_or_else(|| layers::v6_values(slots.len()));
    fitted.into_iter().map(LayerTag::Value).collect()
}

/// `slots`' values with the new layers spread across the gaps between the marked ones,
/// where every gap holds its new layers and the marked values rise. A new layer louder
/// than every marked one is 0.
fn fit(slots: &[Option<LayerTag>]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(slots.len());
    let mut below: i32 = -1;
    let mut waiting = 0;
    let place = |out: &mut Vec<u8>, below: i32, above: i32, count: usize| -> Option<()> {
        let room = above - below - 1;
        if room < count as i32 {
            return None;
        }
        for k in 1..=count as i32 {
            out.push((below + (above - below) * k / (count as i32 + 1)) as u8);
        }
        Some(())
    };
    for slot in slots {
        match slot {
            None if out.is_empty() && waiting == 0 => {
                out.push(0);
                below = 0;
            }
            None => waiting += 1,
            Some(tag) => {
                let value = i32::from(match tag {
                    LayerTag::Value(value) | LayerTag::Index(value) => *value,
                });
                place(&mut out, below, value, waiting)?;
                waiting = 0;
                out.push(value as u8);
                below = value;
            }
        }
    }
    place(&mut out, below, i32::from(QUIETEST) + 1, waiting)?;
    Some(out)
}

/// One layer of a note: its place among the note's layers, where this run placed it,
/// its WAV, and the tag it holds where it is marked.
type Slot = (Option<usize>, usize, Option<LayerTag>);

/// A note's `slots` loudest first, each its WAV and tag: by place, and a marked layer
/// this run did not place where its tag puts it among the other marked ones.
fn in_loudness_order(mut slots: Vec<Slot>) -> Vec<(usize, Option<LayerTag>)> {
    let (placed, loose): (Vec<Slot>, Vec<Slot>) =
        slots.drain(..).partition(|(place, _, _)| place.is_some());
    let mut out: Vec<(usize, Option<LayerTag>)> = {
        let mut placed = placed;
        placed.sort();
        placed.into_iter().map(|(_, wav, tag)| (wav, tag)).collect()
    };
    let loudness = |tag: &LayerTag| match tag {
        LayerTag::Index(n) | LayerTag::Value(n) => *n,
    };
    for (_, wav, tag) in loose {
        let quieter = |(_, other): &(usize, Option<LayerTag>)| {
            other
                .zip(tag)
                .is_some_and(|(other, tag)| loudness(&other) > loudness(&tag))
        };
        let at = out.iter().position(quieter).unwrap_or(out.len());
        out.insert(at, (wav, tag));
    }
    out
}

/// `slots` loudest first, each its WAV, the tag it holds and the tag [`layer_tags`] sets
/// it to, where new layers join marked ones or the layers are named both by index and by
/// value; none where they stand as they are.
fn renamed(slots: Vec<Slot>) -> Option<Vec<(usize, Option<LayerTag>, LayerTag)>> {
    let tagged = |kind: fn(&LayerTag) -> bool| {
        (slots.iter()).any(|(_, _, tag)| tag.as_ref().is_some_and(kind))
    };
    let joined = slots.iter().any(|(_, _, tag)| tag.is_none());
    let indexed = tagged(|tag| matches!(tag, LayerTag::Index(_)));
    let valued = tagged(|tag| matches!(tag, LayerTag::Value(_)));
    let held = indexed || valued;
    if !(joined && held || indexed && valued) {
        return None;
    }
    let slots = in_loudness_order(slots);
    let tags: Vec<Option<LayerTag>> = slots.iter().map(|(_, tag)| *tag).collect();
    let tagged = slots.into_iter().zip(layer_tags(&tags));
    Some(tagged.map(|((wav, was), to)| (wav, was, to)).collect())
}

/// `marks` with every region of a stroke a relabel names, by the note and layer it held,
/// named at the layer it moves to: each region once, from the tag it held.
pub fn relabel_all(marks: &mut Marks, relabels: &[Relabel]) {
    relabel(marks, |root, _, layer| {
        let moved = relabels
            .iter()
            .find(|(note, from, _)| (*note, *from) == (root, layer));
        moved.map(|(_, _, to)| *to)
    });
}

/// `marks` with every region of a stroke named at the layer `to` gives its root, bank and
/// layer, where it gives one: a fade with its stroke.
fn relabel(marks: &mut Marks, to: impl Fn(u8, Bank, LayerTag) -> Option<LayerTag>) {
    for region in &mut marks.regions {
        let (stroke, fade) = match region.label.strip_suffix(FADE_SUFFIX) {
            Some(stroke) => (stroke, FADE_SUFFIX),
            None => (region.label.as_str(), ""),
        };
        let Some((root, bank, layer)) = parse_stroke_name(stroke, Stem::None) else {
            continue;
        };
        if let Some(to) = to(root, bank, layer) {
            region.label = format!("{}{fade}", stroke_name(root, bank, to));
        }
    }
}

/// One batch of a session's WAVs, each its name, bytes and step, planned with the set's
/// options; `first` is the first one's place among the set's `of`, for progress.
#[derive(Serialize, Deserialize)]
pub struct DetectEach {
    /// Each WAV's name, bytes and step, and whether it is marked, so no hit of it is
    /// skipped as too quiet: its place is the one its marks hold.
    files: Vec<(String, wire::Handed, Step, bool)>,
    shape: Shape,
    /// The too-quiet limit's bits, so it crosses exact.
    min_snr_db: u64,
    first: usize,
    of: usize,
}

impl From<DetectEach> for Task {
    fn from(work: DetectEach) -> Task {
        Task::DetectEach(work)
    }
}

impl Work for DetectEach {
    type Answer = Vec<Result<Each, String>>;

    fn run(self, progress: &Progress) -> Vec<Result<Each, String>> {
        let base = base(self.shape, f64::from_bits(self.min_snr_db));
        let (first, of) = (self.first, self.of);
        let files: Vec<(String, Vec<u8>, Step, bool)> = (self.files.into_iter())
            .map(|(name, bytes, step, marked)| {
                (name, bytes.into_inner().unwrap_or_default(), step, marked)
            })
            .collect();
        let at_once = crate::newpiano::at_once_of(files.iter().map(|(_, bytes, _, _)| &bytes[..]));
        let started = std::sync::Mutex::new(first);
        take::each_on(at_once, files.len(), |at| {
            if let Ok(mut started) = started.lock() {
                *started += 1;
                progress.say(format!("Detecting {} of {of}", *started));
            }
            let (name, bytes, step, marked) = &files[at];
            if *step == Step::Named {
                return Ok(Each::named(name, bytes));
            }
            if let Some(why) = crate::document::wav::web_refusal(bytes.len()) {
                return Err(why);
            }
            let (mono, rate) = wav::read(bytes)
                .map(|audio| (plan::mono(&audio), audio.rate))
                .map_err(|e| e.to_string())?;
            let options = match marked {
                true => set::stated(&step.options(&base)),
                false => step.options(&base),
            };
            let plan = plan::plan(&mono, rate, &options);
            let value = match step {
                Step::Layer { value, .. } => *value,
                _ => None,
            };
            Ok(Each::of(&set::valued(plan, value), *step))
        })
    }
}

/// The options a set of `shape` is planned with, as the Piano from recordings sheet plans it.
fn base(shape: Shape, min_snr_db: f64) -> PlanOptions {
    if shape == Shape::PerNote {
        return crate::newpiano::per_note_options(min_snr_db);
    }
    let mut options = PlanOptions::new(Vec::new(), None);
    options.min_snr_db = min_snr_db;
    options
}

/// A batch handed to the work, which answers with each of its WAVs.
type Batch = Job<Vec<Result<Each, String>>>;

/// One WAV of the session: its id, its name and the [`LocalEntity::bytes_stamp`] of the
/// bytes Detect read.
///
/// [`LocalEntity::bytes_stamp`]: crate::workspace::LocalEntity::bytes_stamp
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wav {
    pub id: u64,
    pub name: String,
    pub stamp: u64,
    /// How many bytes it is.
    pub size: u64,
    /// Whether Detect leaves it as it is.
    pub marked: bool,
    /// The note and layer of each attack it marks.
    pub held: Vec<(u8, LayerTag)>,
    /// The note and layer of each key-off it marks.
    pub released: Vec<(u8, LayerTag)>,
}

/// The root, bank and layer of each stroke `marks` name, in their order: a region whose
/// label names no stroke is left out.
pub(crate) fn strokes(marks: &Marks) -> impl Iterator<Item = (u8, Bank, LayerTag)> + '_ {
    (marks.regions.iter()).filter_map(|region| parse_stroke_name(&region.label, Stem::None))
}

/// A marked WAV's layer of `note` named again, from one tag to another.
pub type Relabel = (u8, LayerTag, LayerTag);

/// What Detect found: each unmarked WAV's new marks, and each marked WAV's layers named
/// again.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub set: SetDetected,
    pub relabels: Vec<Vec<Relabel>>,
}

/// What [`Detecting::poll`] says.
#[derive(Debug, PartialEq)]
pub enum Polled {
    /// Still going, with what it is doing.
    Running(String),
    Done(Result<Found, String>),
}

/// Detect running over a session's WAVs, a batch at a time.
pub struct Detecting {
    wavs: Vec<Wav>,
    shape: Shape,
    min_snr_db: f64,
    /// How much audio a batch holds at most: [`BATCH_BYTES`].
    batch_bytes: usize,
    /// Each WAV's step in this pass, none where this pass leaves it be.
    steps: Vec<Option<Step>>,
    /// Whether this is the second pass of one note per WAV or of layers.
    placing: bool,
    /// The next WAV this pass has not handed over.
    next: usize,
    /// What the passes found of each WAV: the last pass that planned it wins.
    found: Vec<Option<Result<Each, String>>>,
    /// Each WAV's place among the layers of its notes: of one note per WAV, its layer
    /// there; of a set of layers, its rank by level, loudest first.
    places: Vec<Option<usize>>,
    placed: Vec<Option<Placed>>,
    /// Each WAV's layer value its name gives it among the whole set, where the names place
    /// the set.
    named: Vec<Option<u8>>,
    /// The batch running, and the WAVs in it.
    job: Option<(Batch, Vec<usize>)>,
}

impl Detecting {
    pub fn start(wavs: Vec<Wav>, shape: Shape, min_snr_db: f64) -> Detecting {
        let count = wavs.len();
        let steps = (wavs.iter())
            .map(|wav| match (shape, wav.marked) {
                // A WAV named as a key-off is that key-off, the whole file.
                (Shape::PerNote, false) if set::named_release(&wav.name).is_some() => {
                    Some(Step::Named)
                }
                (Shape::PerNote, false) => Some(Step::OneNote),
                (Shape::PerNote, true) => (!wav.held.is_empty()).then_some(Step::OneNote),
                (Shape::PerLayer, false) => Some(Step::Measure),
                (Shape::PerLayer, true) => (!wav.held.is_empty()).then_some(Step::Measure),
                (_, true) => None,
                (Shape::Strokes, false) => Some(Step::Named),
                (Shape::Take | Shape::PerRange, false) => Some(Step::Alone),
            })
            .collect();
        Detecting {
            wavs,
            shape,
            min_snr_db,
            batch_bytes: BATCH_BYTES,
            steps,
            placing: false,
            next: 0,
            found: vec![None; count],
            places: vec![None; count],
            placed: vec![None; count],
            named: vec![None; count],
            job: None,
        }
    }

    /// The WAVs Detect reads, each with the stamp it read.
    pub fn wavs(&self) -> &[Wav] {
        &self.wavs
    }

    /// Take in a batch that answered and hand over the next, each WAV's bytes read by
    /// `read`, or finish once every pass is done. `read` answers none for a WAV not read
    /// yet, whose read it asks for: the batch waits for it.
    pub fn poll(
        &mut self,
        ctx: &egui::Context,
        mut read: impl FnMut(&Wav) -> Result<Option<Vec<u8>>, String>,
    ) -> Polled {
        if let Some((job, batch)) = &self.job {
            let answered = match job.poll() {
                Answer::Running => return Polled::Running(job.progress()),
                Answer::Answered(answered) => answered,
                Answer::Died => return Polled::Done(Err(job.died("Detect"))),
            };
            for (wav, each) in batch.iter().zip(answered) {
                self.found[*wav] = Some(each);
            }
            self.job = None;
        }
        loop {
            let pending = self.pending();
            if !pending.is_empty() {
                let first = pending[0];
                let said = format!("Detecting {} of {}", first + 1, self.wavs.len());
                return match self.hand(ctx, pending, &mut read) {
                    Ok(()) => Polled::Running(said),
                    Err(why) => Polled::Done(Err(why)),
                };
            }
            let two_passes = matches!(self.shape, Shape::PerNote | Shape::PerLayer);
            if two_passes && !self.placing {
                if let Err(why) = self.place() {
                    return Polled::Done(Err(why));
                }
                continue;
            }
            return Polled::Done(self.finish());
        }
    }

    /// The WAVs this pass has still to plan, in order.
    fn pending(&self) -> Vec<usize> {
        (self.next..self.wavs.len())
            .filter(|wav| self.steps[*wav].is_some())
            .collect()
    }

    /// Read the first of `pending` and hand them to the work, stopping at a WAV that would
    /// take them past [`BATCH_BYTES`] or is not read yet: the rest go in the next batch.
    fn hand(
        &mut self,
        ctx: &egui::Context,
        pending: Vec<usize>,
        read: &mut impl FnMut(&Wav) -> Result<Option<Vec<u8>>, String>,
    ) -> Result<(), String> {
        let first = pending[0];
        let (mut files, mut taken, mut held) = (Vec::new(), Vec::new(), 0);
        for wav in pending {
            let of = &self.wavs[wav];
            if !files.is_empty() && held + of.size > self.batch_bytes as u64 {
                break;
            }
            let Some(bytes) = read(of).map_err(|e| format!("{} did not read: {e}", of.name))?
            else {
                break;
            };
            held += of.size;
            let step = self.steps[wav].unwrap_or(Step::Alone);
            files.push((of.name.clone(), wire::Handed::new(bytes), step, of.marked));
            taken.push(wav);
            self.next = wav + 1;
        }
        if files.is_empty() {
            ctx.request_repaint();
            return Ok(());
        }
        let work = DetectEach {
            files,
            shape: self.shape,
            min_snr_db: self.min_snr_db.to_bits(),
            first,
            of: self.wavs.len(),
        };
        self.job = Some((work::hand(ctx, work), taken));
        Ok(())
    }

    /// Place the set from what the first pass found, and make the second pass plan each
    /// unmarked WAV as the layer it was placed as.
    fn place(&mut self) -> Result<(), String> {
        match self.shape {
            Shape::PerLayer => self.place_layers()?,
            _ => self.place_notes()?,
        }
        self.placing = true;
        self.next = 0;
        Ok(())
    }

    /// Of one note per WAV: place each WAV by the hit it strikes, its pitch alone, and a
    /// marked WAV as the note it marks; or, where every WAV's name states its stroke, by
    /// the names.
    fn place_notes(&mut self) -> Result<(), String> {
        let struck = (0..self.wavs.len())
            .map(|wav| match self.steps[wav] {
                Some(_) => Ok(self.each(wav)?.struck.map(Struck::hit)),
                None => Ok(None),
            })
            .collect::<Result<Vec<_>, String>>()?;
        let pinned: Vec<Option<u8>> = (self.wavs.iter())
            .map(|wav| {
                (wav.held.first())
                    .filter(|_| wav.marked)
                    .map(|(note, _)| *note)
            })
            .collect();
        let base = base(self.shape, self.min_snr_db);
        // Only stroke names place the set here: Detect reads no other name.
        let mut names: Vec<&str> = self.wavs.iter().map(|wav| wav.name.as_str()).collect();
        if set::named_strokes(&names).is_none() {
            names.clear();
        }
        self.placed = set::place_notes(struck, &names, &pinned, &base);
        let values = set::named_values(&names, &self.placed).map_err(|why| why.to_string())?;
        self.places = (self.placed.iter())
            .map(|placed| match placed {
                Some(Placed::Layer { layer, .. }) => Some(*layer),
                _ => None,
            })
            .collect();
        self.steps = (self.placed.iter().zip(&self.wavs).zip(&values))
            .map(|((placed, wav), value)| match placed {
                Some(Placed::Layer { note, layer, of }) if !wav.marked => Some(Step::Layer {
                    note: *note,
                    layer: *layer,
                    of: *of,
                    value: *value,
                }),
                _ => None,
            })
            .collect();
        self.named = values;
        Ok(())
    }

    /// Of a set of layers: rank every WAV measured by its level, loudest first, each
    /// unmarked one then planned as the layer its rank gives it.
    fn place_layers(&mut self) -> Result<(), String> {
        let levels = (0..self.wavs.len())
            .map(|wav| match self.steps[wav] {
                Some(_) => Ok(self.each(wav)?.level.map(f64::from_bits)),
                None => Ok(None),
            })
            .collect::<Result<Vec<_>, String>>()?;
        self.places = by_level(&levels);
        let of = self.places.iter().flatten().count();
        self.steps = (self.places.iter().zip(&self.wavs))
            .map(|(place, wav)| match (place, wav.marked) {
                (Some(layer), false) => Some(Step::OfLayers { layer: *layer, of }),
                _ => None,
            })
            .collect();
        Ok(())
    }

    /// What the last pass found of `wav`, or why it did not read.
    fn each(&self, wav: usize) -> Result<&Each, String> {
        let name = &self.wavs[wav].name;
        match &self.found[wav] {
            Some(Ok(each)) => Ok(each),
            Some(Err(why)) => Err(format!("{name} did not read: {why}")),
            None => Err(format!("{name} was not read")),
        }
    }

    /// The set's marks and counts, as [`crate::newpiano::detect_set`] gives them, none
    /// for a marked WAV, with the layers of each note new layers joined named again.
    fn finish(&self) -> Result<Found, String> {
        let found = (0..self.wavs.len())
            .map(|wav| match self.wavs[wav].marked {
                true => Ok(None),
                false => self.each(wav).map(Some),
            })
            .collect::<Result<Vec<_>, String>>()?;
        if self.shape == Shape::PerRange {
            let held = (self.wavs.iter().enumerate())
                .filter(|(_, each)| each.marked)
                .flat_map(|(wav, each)| each.held.iter().map(move |(note, _)| (*note, wav)))
                .collect();
            let notes = (found.iter().enumerate())
                .filter_map(|(wav, each)| Some((wav, (*each)?.notes.clone())));
            if let Some((note, [a, b])) = crate::newpiano::shared_note(held, notes) {
                let (a, b) = (&self.wavs[a].name, &self.wavs[b].name);
                return Err(crate::newpiano::shared_said(a, b, note));
            }
        }
        // Of one note per WAV, a WAV not placed as a layer keeps its first pass, which
        // marks nothing: it is left unmarked.
        let mut marks = (found.iter())
            .map(
                |each| match (*each).and_then(|each| each.marks.as_deref()) {
                    Some(value) => crate::document::wav::detected_marks(value).map(Some),
                    None => Ok(None),
                },
            )
            .collect::<Result<Vec<Option<Marks>>, String>>()?;
        let relabels = self.retag(&mut marks);
        let (mut kept, mut too_quiet, mut notes) = (0, 0, BTreeSet::<u8>::new());
        for (each, marked) in found.iter().zip(&marks) {
            let Some(each) = *each else { continue };
            too_quiet += each.too_quiet;
            if marked.is_some() {
                kept += each.kept;
                notes.extend(&each.notes);
            }
        }
        let marks = (marks.iter())
            .map(|marks| marks.as_ref().map(crate::document::wav::detected_value))
            .collect();
        Ok(Found {
            set: SetDetected {
                marks,
                found: work::Detected {
                    value: String::new(),
                    kept,
                    too_quiet,
                    notes: notes.len(),
                },
            },
            relabels,
        })
    }

    /// Set again the layer values of every note where new layers, in `marks`, join
    /// marked ones, or its layers are named both by index and by value, as
    /// [`layer_tags`] sets them: the new marks are named so in place, and what each marked
    /// WAV's layers become is answered. A note's key-offs follow its attacks, unless its
    /// marked key-offs are named in the other form: those are set again among themselves.
    fn retag(&self, marks: &mut [Option<Marks>]) -> Vec<Vec<Relabel>> {
        let mut relabels = vec![Vec::new(); self.wavs.len()];
        // Each note's layers in each bank, by place where they have one: the marked ones'
        // tags, and the new ones' WAVs.
        let mut by_note: BTreeMap<(u8, Bank), Vec<Slot>> = BTreeMap::new();
        for (wav, each) in self.wavs.iter().enumerate() {
            let place = self.places[wav];
            match (&marks[wav], each.marked, place) {
                (_, true, _) => {
                    let held = (each.held.iter().map(|held| (Bank::Attack, held)))
                        .chain(each.released.iter().map(|held| (Bank::Release, held)));
                    for (bank, (note, tag)) in held {
                        by_note
                            .entry((*note, bank))
                            .or_default()
                            .push((place, wav, Some(*tag)));
                    }
                }
                (Some(found), false, Some(_)) => {
                    let banks: BTreeSet<(u8, Bank)> =
                        strokes(found).map(|(root, bank, _)| (root, bank)).collect();
                    // A new layer valued by its name keeps that value, as a marked one does.
                    let tag = match self.steps[wav] {
                        Some(Step::Layer { value, .. }) => value.map(LayerTag::Value),
                        _ => None,
                    };
                    for key in banks {
                        by_note.entry(key).or_default().push((place, wav, tag));
                    }
                }
                _ => {}
            }
        }
        let notes: BTreeSet<u8> = by_note.keys().map(|(note, _)| *note).collect();
        for note in notes {
            let mut bank = |bank| by_note.remove(&(note, bank)).unwrap_or_default();
            let (attacks, releases) = (bank(Bank::Attack), bank(Bank::Release));
            let attacks = self.by_names(&attacks).or_else(|| renamed(attacks));
            let indexed = |tag: &LayerTag| matches!(tag, LayerTag::Index(_));
            // Whether a new key-off that follows its attack ends named by index: where the
            // attacks stand, it keeps the value it was detected at.
            let follows = (attacks.iter().flatten()).any(|(_, _, to)| indexed(to));
            let apart = (releases.iter()).any(|(_, wav, tag)| {
                self.wavs[*wav].marked && tag.is_some_and(|tag| indexed(&tag) != follows)
            });
            for (wav, was, to) in attacks.into_iter().flatten() {
                match (self.wavs[wav].marked, was, &mut marks[wav]) {
                    (true, Some(was), _) if was != to => {
                        // Every stroke of that layer in its WAV moves with it, and a
                        // release of it marked in a WAV of its own.
                        let marking = self.wavs.iter().enumerate().filter(|(other, each)| {
                            let alone = !each.held.contains(&(note, was))
                                && each.released.contains(&(note, was));
                            *other == wav || (each.marked && alone)
                        });
                        for (other, _) in marking {
                            relabels[other].push((note, was, to));
                        }
                    }
                    (false, _, Some(found)) => relabel(found, |root, bank, _| {
                        (root == note && !(apart && bank == Bank::Release)).then_some(to)
                    }),
                    _ => {}
                }
            }
            if !apart {
                continue;
            }
            for (wav, was, to) in renamed(releases).into_iter().flatten() {
                match (self.wavs[wav].marked, was, &mut marks[wav]) {
                    (true, Some(was), _) if was != to => relabels[wav].push((note, was, to)),
                    (false, _, Some(found)) => relabel(found, |root, bank, _| {
                        (root == note && bank == Bank::Release).then_some(to)
                    }),
                    _ => {}
                }
            }
        }
        relabels
    }

    /// A note's attack `slots` each set to the value its name gives it among the whole
    /// set, where new layers join marked ones and every layer's name gives one: a name's
    /// `l` index is spread over all of the note's layers, the marked ones' too.
    fn by_names(&self, slots: &[Slot]) -> Option<Vec<(usize, Option<LayerTag>, LayerTag)>> {
        let marked = (slots.iter())
            .filter(|(_, wav, _)| self.wavs[*wav].marked)
            .count();
        if marked == 0 || marked == slots.len() {
            return None;
        }
        (slots.iter())
            .map(|(_, wav, was)| Some((*wav, *was, LayerTag::Value(self.named[*wav]?))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newpiano::detect_set;
    use crate::newpiano::tests::take;

    /// `detecting` run to its end over `files`, and the most bytes one batch was handed.
    fn run(
        mut detecting: Detecting,
        files: &[(String, Vec<u8>)],
    ) -> (Result<Found, String>, usize) {
        let ctx = egui::Context::default();
        let mut most = 0;
        loop {
            let mut handed = 0;
            let polled = detecting.poll(&ctx, |wav| {
                let bytes = files[wav.id as usize].1.clone();
                handed += bytes.len();
                Ok(Some(bytes))
            });
            most = most.max(handed);
            match polled {
                Polled::Done(done) => return (done, most),
                Polled::Running(_) => std::thread::sleep(std::time::Duration::from_millis(1)),
            }
        }
    }

    fn wavs(files: &[(String, Vec<u8>)]) -> Vec<Wav> {
        (files.iter().enumerate())
            .map(|(id, (name, bytes))| Wav {
                id: id as u64,
                name: name.clone(),
                stamp: 0,
                size: bytes.len() as u64,
                marked: false,
                held: Vec::new(),
                released: Vec::new(),
            })
            .collect()
    }

    /// A take of one strike of `note` at `level` dB, held 2 s and then damped at its
    /// key-up, over faint hiss, as a 32-bit float WAV.
    fn released(note: u8, level: f64) -> Vec<u8> {
        let rate = 44_100u32;
        let db = |db: f64| 10f64.powf(db / 20.0);
        let f = 440.0 * 2f64.powf((f64::from(note) - 69.0) / 12.0);
        let mut seed = 0x2545_f491_u32;
        let samples = (0..rate as usize * 5)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let hiss = (f64::from(seed) / f64::from(u32::MAX) - 0.5) * db(-110.0);
                let s = t - 0.5;
                if s < 0.0 {
                    return hiss as f32;
                }
                let damp = (-(s - 2.0).max(0.0) * 90.0).exp();
                let env = (-s * 0.7).exp() * damp * (1.0 - (-s * 2_000.0).exp());
                let w = std::f64::consts::TAU * f * s;
                let tone = 0.7 * w.sin() + 0.2 * (2.0 * w).sin() + 0.1 * (3.0 * w).sin();
                (hiss + db(level) * env * tone) as f32
            })
            .collect();
        let audio = wav::Audio {
            rate,
            channels: 1,
            samples,
        };
        wav::write(&audio, wav::Encoding::Float { bits: 32 }).unwrap()
    }

    fn named(files: &[(&str, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
        (files.iter())
            .map(|(name, bytes)| (name.to_string(), bytes.clone()))
            .collect()
    }

    /// The WAVs of each batch Detect hands over of `files`, holding at most `limit` bytes.
    fn batches(files: &[(String, Vec<u8>)], limit: usize) -> Vec<Vec<usize>> {
        let ctx = egui::Context::default();
        let mut detecting = Detecting::start(wavs(files), Shape::PerRange, plan::MIN_SNR_DB);
        detecting.batch_bytes = limit;
        let mut batches: Vec<Vec<usize>> = Vec::new();
        while let Polled::Running(_) =
            detecting.poll(&ctx, |wav| Ok(Some(files[wav.id as usize].1.clone())))
        {
            if let Some((_, batch)) = &detecting.job {
                if batches.last() != Some(batch) {
                    batches.push(batch.clone());
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        batches
    }

    #[test]
    fn two_wavs_that_together_pass_the_limit_go_in_separate_batches() {
        let files = named(&[
            ("Low.wav", take(&[(48, -6.0)])),
            ("High.wav", take(&[(60, -6.0)])),
        ]);
        let both = files[0].1.len() + files[1].1.len();
        assert_eq!(batches(&files, both - 1), [[0], [1]]);
        assert_eq!(batches(&files, both), [[0, 1]]);
    }

    #[test]
    fn a_wav_over_the_limit_goes_in_a_batch_of_its_own() {
        let files = named(&[
            ("Low.wav", take(&[(48, -6.0)])),
            ("Long.wav", take(&[(55, -6.0), (57, -6.0), (59, -6.0)])),
            ("High.wav", take(&[(72, -6.0)])),
        ]);
        let limit = files[1].1.len() - 1;
        assert!(files[0].1.len() < limit, "the first WAV leaves room");
        assert_eq!(batches(&files, limit), [[0], [1], [2]]);
    }

    /// Detect a batch at a time finds what Detect on every WAV at once finds, whatever the
    /// shape, with no batch past its limit but for a WAV alone.
    #[test]
    fn a_set_detected_a_batch_at_a_time_is_the_set_detected_whole() {
        let per_note = named(&[
            ("Grand-C3v1.wav", take(&[(48, -6.0)])),
            ("Grand-C3v2.wav", take(&[(48, -20.0)])),
            ("Grand-D3v1.wav", take(&[(50, -8.0)])),
            ("Grand-E3v1.wav", take(&[(52, -75.0)])),
            ("Grand-F3v1.wav", take(&[(53, -10.0)])),
        ]);
        let per_layer = named(&[
            ("Loud.wav", take(&[(48, -6.0), (50, -6.0)])),
            ("Soft.wav", take(&[(48, -24.0), (50, -24.0)])),
        ]);
        let per_range = named(&[
            ("Low.wav", take(&[(48, -6.0), (48, -24.0)])),
            ("High.wav", take(&[(60, -6.0), (60, -24.0)])),
        ]);
        let strokes = named(&[
            ("048-b0-v00.wav", take(&[(48, -20.0)])),
            ("048-b0-v40.wav", take(&[(48, -6.0)])),
            ("050-b0-l00.wav", take(&[(50, -8.0)])),
            ("050-b0-l01.wav", take(&[(50, -6.0)])),
            ("048-b2-v00.wav", take(&[(48, -12.0)])),
        ]);
        for (files, shape) in [
            (&per_note, Shape::PerNote),
            (&strokes, Shape::PerNote),
            (&per_layer, Shape::PerLayer),
            (&per_range, Shape::PerRange),
        ] {
            let limit = plan::MIN_SNR_DB;
            let whole = detect_set(files, shape, &base(shape, limit));
            let kept = whole.as_ref().map(|whole| whole.found.kept);
            assert!(kept.is_ok_and(|kept| kept > 0), "{shape:?}: {kept:?}");
            let one = files[0].1.len();
            let mut detecting = Detecting::start(wavs(files), shape, limit);
            detecting.batch_bytes = one + 1;
            let (batched, most) = run(detecting, files);
            assert_eq!(batched.map(|found| found.set), whole, "{shape:?}");
            let longest = files.iter().map(|(_, bytes)| bytes.len()).max();
            assert!(
                Some(most) <= longest.max(Some(one + 1)),
                "{shape:?}: {most} bytes in one batch"
            );
        }
    }

    /// The labels of `value`'s regions.
    fn labels(value: Option<&str>) -> Vec<String> {
        let marks = crate::document::wav::detected_marks(value.unwrap()).unwrap();
        marks
            .regions
            .into_iter()
            .map(|region| region.label)
            .collect()
    }

    /// WAVs named as strokes are placed by their names, not their levels, and a value a
    /// name states is the value its marks carry, beside a marked layer too.
    #[test]
    fn wavs_named_as_strokes_are_detected_as_their_names_say() {
        let files = named(&[
            ("J-048-b0-v85.wav", take(&[(48, -6.0)])),
            ("J-048-b0-v00.wav", take(&[(48, -24.0)])),
            ("J-048-b0-v30.wav", take(&[(48, -12.0)])),
        ]);
        let (found, _) = run(
            Detecting::start(wavs(&files), Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let marks = found.unwrap().set.marks;
        let attack = |at: usize| labels(marks[at].as_deref())[0].clone();
        assert_eq!(
            [attack(0), attack(1), attack(2)],
            ["048-b0-v85", "048-b0-v00", "048-b0-v30"]
        );

        let mut wavs = wavs(&files);
        wavs[1].marked = true;
        wavs[1].held = vec![(48, LayerTag::Value(0))];
        let (found, _) = run(
            Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let found = found.unwrap();
        let marks = found.set.marks;
        assert!(marks[1].is_none(), "the marked is left be");
        assert!(
            found.relabels.iter().all(Vec::is_empty),
            "{:?}",
            found.relabels
        );
        assert_eq!(labels(marks[0].as_deref())[0], "048-b0-v85");
        assert_eq!(labels(marks[2].as_deref())[0], "048-b0-v30");
    }

    /// Names `piano build` would refuse, one note's layers named both by index and by
    /// value, refuse Detect over one note per WAV.
    #[test]
    fn wavs_named_with_layers_a_build_refuses_are_not_detected() {
        let files = named(&[
            ("048-b0-l00.wav", take(&[(48, -6.0)])),
            ("048-b0-v30.wav", take(&[(48, -12.0)])),
        ]);
        let (found, _) = run(
            Detecting::start(wavs(&files), Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let why = found.unwrap_err();
        assert!(why.contains("root C3 attack"), "{why}");
    }

    /// A WAV named as a layer by index beside one already marked so, detected, leaves its
    /// note's layers as a build accepts them, at the values they build to where neither
    /// was marked.
    #[test]
    fn a_wav_named_by_index_beside_a_marked_one_builds_as_both_detected() {
        use drawbar_format::formats::npno::{encode::layer_values, Bank, Version};
        let files = named(&[
            ("060-b0-l00.wav", take(&[(60, -6.0)])),
            ("060-b0-l01.wav", take(&[(60, -24.0)])),
        ]);
        let attack = |marks: &Option<String>| -> LayerTag {
            let marks = crate::document::wav::detected_marks(marks.as_deref().unwrap()).unwrap();
            let (_, _, tag) = strokes(&marks).find(|s| s.1 == Bank::Attack).unwrap();
            tag
        };
        let built = |tags: [LayerTag; 2]| {
            layer_values(&tags.map(|tag| (60, Bank::Attack, tag)), Version::V6)
        };
        let (both, _) = run(
            Detecting::start(wavs(&files), Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let both = both.unwrap().set.marks;
        let unmarked = built([attack(&both[0]), attack(&both[1])]).unwrap();

        let mut wavs = wavs(&files);
        wavs[0].marked = true;
        wavs[0].held = vec![(60, LayerTag::Index(0))];
        let (found, _) = run(
            Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let found = found.unwrap();
        let held = (found.relabels[0].iter()).fold(LayerTag::Index(0), |tag, &(_, from, to)| {
            match tag == from {
                true => to,
                false => tag,
            }
        });
        let tags = [held, attack(&found.set.marks[1])];
        assert_eq!(built(tags), Ok(unmarked), "{tags:?}");
    }

    /// A WAV named as a layer by index, detected beside two its set's earlier Detect marked
    /// by value, leaves the note's layers at the values Detect over all three gives.
    #[test]
    fn a_third_layer_named_by_index_is_detected_as_the_three_together() {
        use drawbar_format::formats::npno::{encode::layer_values, Bank, Version};
        let files = named(&[
            ("060-b0-l00.wav", take(&[(60, -6.0)])),
            ("060-b0-l01.wav", take(&[(60, -18.0)])),
            ("060-b0-l02.wav", take(&[(60, -30.0)])),
        ]);
        let attack = |marks: &Option<String>| -> LayerTag {
            let marks = crate::document::wav::detected_marks(marks.as_deref().unwrap()).unwrap();
            let (_, _, tag) = strokes(&marks).find(|s| s.1 == Bank::Attack).unwrap();
            tag
        };
        let detected = |files: &[(String, Vec<u8>)], wavs: Vec<Wav>| {
            run(
                Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB),
                files,
            )
            .0
            .unwrap()
        };
        let together = detected(&files, wavs(&files)).set.marks;
        let together: Vec<LayerTag> = together.iter().map(attack).collect();

        let first = detected(&files[..2], wavs(&files[..2])).set.marks;
        let mut wavs = wavs(&files);
        for at in 0..2 {
            wavs[at].marked = true;
            wavs[at].held = vec![(60, attack(&first[at]))];
        }
        let found = detected(&files, wavs.clone());
        let mut tags: Vec<LayerTag> = (0..2)
            .map(|at| {
                let held = wavs[at].held[0].1;
                let moved = found.relabels[at].iter().find(|(_, from, _)| *from == held);
                moved.map_or(held, |(_, _, to)| *to)
            })
            .collect();
        tags.push(attack(&found.set.marks[2]));
        assert_eq!(tags, together, "first two detected as {first:?}");
        let strokes: Vec<_> = tags.iter().map(|tag| (60, Bank::Attack, *tag)).collect();
        assert!(layer_values(&strokes, Version::V6).is_ok(), "{tags:?}");
    }

    /// A WAV detected beside a marked one whose attack and key-off are named in different
    /// forms leaves every bank of its note as a build accepts it.
    #[test]
    fn a_new_layer_leaves_each_bank_of_its_note_in_one_form() {
        use drawbar_format::formats::npno::{encode::layer_values, Bank, Version};
        let (l, v) = (LayerTag::Index, LayerTag::Value);
        for (names, attack, release) in [
            (["060-b0-l00.wav", "060-b0-l01.wav"], l(0), v(0)),
            (["060-b0-v00.wav", "060-b0-v40.wav"], v(0), l(0)),
            (["a.wav", "b.wav"], l(0), v(0)),
            (["a.wav", "b.wav"], v(0), l(0)),
        ] {
            let files = named(&[
                (names[0], released(60, -6.0)),
                (names[1], released(60, -24.0)),
            ]);
            let mut wavs = wavs(&files);
            wavs[0].marked = true;
            wavs[0].held = vec![(60, attack)];
            wavs[0].released = vec![(60, release)];
            let (found, _) = run(
                Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB),
                &files,
            );
            let found = found.unwrap();
            let moved = |(root, bank, tag): (u8, Bank, LayerTag)| {
                let relabel = (found.relabels[0].iter())
                    .find(|(note, from, _)| (*note, *from) == (root, tag));
                (root, bank, relabel.map_or(tag, |(_, _, to)| *to))
            };
            let added = found.set.marks[1].as_deref().unwrap();
            let added = crate::document::wav::detected_marks(added).unwrap();
            let all: Vec<_> = [(60, Bank::Attack, attack), (60, Bank::Release, release)]
                .map(moved)
                .into_iter()
                .chain(strokes(&added))
                .collect();
            let releases = all.iter().filter(|(_, bank, _)| *bank == Bank::Release);
            assert_eq!(releases.count(), 2, "{names:?}: {all:?}");
            assert!(
                layer_values(&all, Version::V6).is_ok(),
                "{names:?}: {all:?}"
            );
        }
    }

    /// Detect over one note per WAV takes a WAV named as a key-off as that key-off over
    /// the whole file, as the dialog does, and places the rest by their names.
    #[test]
    fn a_wav_named_as_a_key_off_is_detected_as_that_key_off() {
        let files = named(&[
            ("Toy-055-b0-v00.wav", take(&[(55, -24.0)])),
            ("Toy-055-b0-v40.wav", take(&[(55, -6.0)])),
            ("Toy-055-b2-v00.wav", take(&[(55, -12.0)])),
        ]);
        let (found, _) = run(
            Detecting::start(wavs(&files), Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let marks = found.unwrap().set.marks;
        assert_eq!(labels(marks[2].as_deref()), ["055-b2-v00"]);
        assert_eq!(labels(marks[0].as_deref())[0], "055-b0-v00");
        assert_eq!(labels(marks[1].as_deref())[0], "055-b0-v40");
    }

    /// A marked WAV is left as it is and stands as its note's layer: a WAV of that note
    /// with no hits is placed as another layer of it, by its level.
    #[test]
    fn a_marked_wav_is_left_be_and_the_unmarked_placed_beside_it() {
        let files = named(&[
            ("a.wav", take(&[(48, -6.0)])),
            ("b.wav", take(&[(48, -24.0)])),
            ("c.wav", take(&[(50, -6.0)])),
        ]);
        let mut wavs = wavs(&files);
        wavs[0].marked = true;
        wavs[0].held = vec![(48, LayerTag::Value(0))];
        wavs[2].marked = true;
        let detecting = Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB);
        let (found, _) = run(detecting, &files);
        let found = found.unwrap();
        let marks = found.set.marks;
        assert!(
            marks[0].is_none() && marks[2].is_none(),
            "the marked are left be"
        );
        assert!(
            found.relabels.iter().all(Vec::is_empty),
            "{:?}",
            found.relabels
        );
        assert!(labels(marks[1].as_deref()).contains(&"048-b0-v50".to_string()));
    }

    /// The attack layer of note 48 each WAV marks, once Detect has run over a take of it at
    /// each of `levels` and then again on the WAV `again`.
    fn detected_again(levels: &[f64], again: usize) -> Vec<LayerTag> {
        let files: Vec<(String, Vec<u8>)> = (levels.iter().enumerate())
            .map(|(at, level)| (format!("Ivy-{at}.wav"), take(&[(48, *level)])))
            .collect();
        let detect = |wavs| {
            let detecting = Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB);
            run(detecting, &files).0.unwrap()
        };
        let layer = |found: &Found, at: usize| {
            let marks = found.set.marks[at].as_deref().expect("marked");
            let marks = crate::document::wav::detected_marks(marks).unwrap();
            let attack = strokes(&marks).find(|(_, bank, _)| *bank == Bank::Attack);
            attack.expect("an attack").2
        };
        let first = detect(wavs(&files));
        let mut held: Vec<LayerTag> = (0..files.len()).map(|at| layer(&first, at)).collect();
        let mut wavs = wavs(&files);
        for (at, wav) in wavs.iter_mut().enumerate() {
            wav.marked = at != again;
            wav.held = vec![(48, held[at])];
        }
        let found = detect(wavs);
        held[again] = layer(&found, again);
        for (at, relabels) in found.relabels.iter().enumerate() {
            assert!(
                relabels.is_empty(),
                "Ivy-{at} was named again: {relabels:?}"
            );
        }
        held
    }

    #[test]
    fn detect_again_on_a_note_s_loudest_wav_leaves_every_layer_where_it_was() {
        let v = LayerTag::Value;
        assert_eq!(detected_again(&[-6.0, -24.0], 0), [v(0), v(40)]);
        assert_eq!(
            detected_again(&[-6.0, -18.0, -30.0], 0),
            [v(0), v(20), v(70)]
        );
    }

    /// A new WAV louder than a marked `v00` has no value above it: the note's layers are
    /// named again in loudness order, the marked one's label too.
    #[test]
    fn a_new_layer_louder_than_v00_names_the_note_s_layers_again() {
        let files = named(&[
            ("soft.wav", take(&[(48, -24.0)])),
            ("loud.wav", take(&[(48, -6.0)])),
        ]);
        let mut wavs = wavs(&files);
        wavs[0].marked = true;
        wavs[0].held = vec![(48, LayerTag::Value(0))];
        let (found, _) = run(
            Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let found = found.unwrap();
        let v = LayerTag::Value;
        assert_eq!(found.relabels[0], [(48, v(0), v(40))]);
        assert!(labels(found.set.marks[1].as_deref()).contains(&"048-b0-v00".to_string()));
    }

    /// Where new layers fit between the marked ones they are spread across the gap, the
    /// marked kept; where they do not, the note's layers take its places' values; layers
    /// named by index are numbered in order.
    #[test]
    fn a_note_s_layer_values_stay_distinct_and_in_loudness_order() {
        let (v, l) = (LayerTag::Value, LayerTag::Index);
        assert_eq!(
            layer_tags(&[Some(v(0)), None, None, Some(v(40))]),
            [v(0), v(13), v(26), v(40)],
            "two in one gap"
        );
        assert_eq!(
            layer_tags(&[Some(v(0)), None, Some(v(1))]),
            [v(0), v(20), v(70)],
            "adjacent values leave no room"
        );
        assert_eq!(
            layer_tags(&[None, Some(v(0))]),
            [v(0), v(40)],
            "louder than v00"
        );
        assert_eq!(
            layer_tags(&[None, None, Some(v(40))]),
            [v(0), v(20), v(40)],
            "the loudest is v00"
        );
        assert_eq!(layer_tags(&[Some(v(0)), None]), [v(0), v(50)]);
        assert_eq!(
            layer_tags(&[Some(l(0)), None, Some(l(1))]),
            [l(0), l(1), l(2)],
            "index layers numbered in order"
        );
    }

    /// A WAV's layers named again each move once, from the layer they held: one moved
    /// onto the layer another leaves does not move on with it.
    #[test]
    fn layers_named_again_move_once_each() {
        let region = |label: &str| wav::Region {
            start: 0,
            frames: 10,
            label: label.to_string(),
        };
        let mut marks = Marks {
            regions: vec![
                region("060-b0-l00"),
                region("060-b0-l01"),
                region("060-b0-l01-fade"),
            ],
            loops: Vec::new(),
        };
        let l = LayerTag::Index;
        relabel_all(&mut marks, &[(60, l(0), l(1)), (60, l(1), l(2))]);
        let labels: Vec<&str> = marks.regions.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["060-b0-l01", "060-b0-l02", "060-b0-l02-fade"]);
    }

    /// A marked layer this run's Skip hits would leave out still holds its place, and a
    /// release marked in a WAV of its own moves with its layer.
    #[test]
    fn a_quiet_marked_layer_and_its_release_elsewhere_move_with_the_note() {
        let files = named(&[
            ("soft.wav", take(&[(48, -60.0)])),
            ("soft-release.wav", take(&[(48, -70.0)])),
            ("loud.wav", take(&[(48, -6.0)])),
        ]);
        let v = LayerTag::Value;
        let mut wavs = wavs(&files);
        wavs[0].marked = true;
        wavs[0].held = vec![(48, v(0))];
        wavs[1].marked = true;
        wavs[1].released = vec![(48, v(0))];
        let limit = 70.0;
        let (found, _) = run(Detecting::start(wavs, Shape::PerNote, limit), &files);
        let found = found.unwrap();
        assert_eq!(
            found.relabels[0],
            [(48, v(0), v(40))],
            "the quiet layer moves"
        );
        assert_eq!(
            found.relabels[1],
            [(48, v(0), v(40))],
            "its release with it"
        );
        assert!(labels(found.set.marks[2].as_deref()).contains(&"048-b0-v00".to_string()));
    }

    /// Every region of a stroke takes its new layer, its fade included.
    #[test]
    fn a_stroke_named_again_keeps_its_fade_a_fade() {
        let region = |label: &str| wav::Region {
            start: 0,
            frames: 10,
            label: label.to_string(),
        };
        let mut marks = Marks {
            regions: vec![
                region("060-b0-v50"),
                region("060-b0-v50-fade"),
                region("060-b2-v50"),
                region("062-b0-v50"),
            ],
            loops: Vec::new(),
        };
        relabel_all(
            &mut marks,
            &[(60, LayerTag::Value(50), LayerTag::Value(20))],
        );
        let labels: Vec<&str> = marks.regions.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            ["060-b0-v20", "060-b0-v20-fade", "060-b2-v20", "062-b0-v50"]
        );
    }

    /// A WAV added to a set of layers is placed by its level among the marked takes,
    /// whatever its name.
    #[test]
    fn a_new_take_of_a_set_of_layers_is_placed_by_its_level() {
        let files = named(&[
            ("a.wav", take(&[(48, -6.0), (50, -6.0)])),
            ("b.wav", take(&[(48, -30.0), (50, -30.0)])),
            ("c.wav", take(&[(48, -18.0), (50, -18.0)])),
        ]);
        let mut wavs = wavs(&files);
        for (at, value) in [(0, 0), (1, 40)] {
            wavs[at].marked = true;
            wavs[at].held = vec![(48, LayerTag::Value(value)), (50, LayerTag::Value(value))];
        }
        let (found, _) = run(
            Detecting::start(wavs, Shape::PerLayer, plan::MIN_SNR_DB),
            &files,
        );
        let found = found.unwrap();
        let labels = labels(found.set.marks[2].as_deref());
        assert!(labels.contains(&"048-b0-v20".to_string()), "{labels:?}");
        assert!(found.relabels.iter().all(Vec::is_empty));
    }

    /// Of two marked WAVs on one layer, each is named again as its own place says: they
    /// do not move together.
    #[test]
    fn two_marked_wavs_on_one_layer_are_named_again_each_as_its_own() {
        let files = named(&[
            ("a.wav", take(&[(48, -6.0)])),
            ("b.wav", take(&[(48, -18.0)])),
            ("c.wav", take(&[(48, -30.0)])),
        ]);
        let mut wavs = wavs(&files);
        for wav in &mut wavs[..2] {
            wav.marked = true;
            wav.held = vec![(48, LayerTag::Value(0))];
        }
        let (found, _) = run(
            Detecting::start(wavs, Shape::PerNote, plan::MIN_SNR_DB),
            &files,
        );
        let found = found.unwrap();
        let moved = |at: usize| {
            found.relabels[at]
                .iter()
                .map(|(_, _, to)| *to)
                .collect::<Vec<_>>()
        };
        assert_ne!(moved(0), moved(1), "{:?}", found.relabels);
    }

    /// A finished stroke is marked as its name says, without reading its pitch.
    #[test]
    fn a_finished_stroke_is_marked_as_its_name_says() {
        let files = named(&[("Grand-064-b2-l00.wav", take(&[(60, -6.0)]))]);
        let (found, _) = run(
            Detecting::start(wavs(&files), Shape::Strokes, plan::MIN_SNR_DB),
            &files,
        );
        let marks = found.unwrap().set.marks;
        assert_eq!(labels(marks[0].as_deref()), ["064-b2-l00"]);
    }

    /// Detect again on a finished stroke already marked marks it again as its name
    /// says, its loops kept.
    #[test]
    fn a_marked_finished_stroke_detected_again_is_marked_as_its_name_says() {
        let marks = Marks {
            regions: vec![wav::Region {
                start: 10,
                frames: 100,
                label: "064-b2-l01".into(),
            }],
            loops: vec![wav::Loop::forward(20, 90)],
        };
        let bytes = wav::with_marks(&take(&[(60, -6.0)]), &marks).unwrap();
        let files = named(&[("Grand-064-b2-l00.wav", bytes)]);
        let (found, _) = run(
            Detecting::start(wavs(&files), Shape::Strokes, plan::MIN_SNR_DB),
            &files,
        );
        let marks = found.unwrap().set.marks;
        assert_eq!(labels(marks[0].as_deref()), ["064-b2-l00"]);
        let kept = crate::document::wav::detected_marks(marks[0].as_deref().unwrap()).unwrap();
        assert_eq!(kept.loops, [wav::Loop::forward(20, 90)]);
    }

    /// A range that plays a note a marked range marks is refused as well.
    #[test]
    fn a_range_sharing_a_note_with_a_marked_range_is_refused() {
        let files = named(&[
            ("Low.wav", take(&[(48, -6.0), (50, -6.0)])),
            ("Over.wav", take(&[(50, -6.0), (60, -6.0)])),
        ]);
        let mut wavs = wavs(&files);
        wavs[0].marked = true;
        wavs[0].held = vec![(48, LayerTag::Index(0)), (50, LayerTag::Index(0))];
        let detecting = Detecting::start(wavs, Shape::PerRange, plan::MIN_SNR_DB);
        let (refused, _) = run(detecting, &files);
        assert_eq!(
            refused.unwrap_err(),
            "Low.wav and Over.wav both play D3; a range's notes are its own"
        );
    }

    #[test]
    fn ranges_that_share_a_note_are_refused_as_whole() {
        let files = named(&[
            ("Low.wav", take(&[(48, -6.0), (50, -6.0)])),
            ("Over.wav", take(&[(50, -6.0), (60, -6.0)])),
        ]);
        let detecting = Detecting::start(wavs(&files), Shape::PerRange, plan::MIN_SNR_DB);
        let (refused, _) = run(detecting, &files);
        assert_eq!(
            refused.unwrap_err(),
            "Low.wav and Over.wav both play D3; a range's notes are its own"
        );
    }

    #[test]
    fn a_wav_that_does_not_read_stops_detect_by_name() {
        let files = named(&[
            ("Grand-C3.wav", take(&[(48, -6.0)])),
            ("Bad.wav", b"RIFF".to_vec()),
        ]);
        let detecting = Detecting::start(wavs(&files), Shape::PerNote, plan::MIN_SNR_DB);
        let (refused, _) = run(detecting, &files);
        assert!(refused.unwrap_err().starts_with("Bad.wav did not read"));
    }
}
