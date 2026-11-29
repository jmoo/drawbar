//! Detect over a set of WAVs, handed to the work a few WAVs at a time: no more than
//! [`BATCH_BYTES`] of a set's audio is held at once, and what comes back of each WAV is
//! its marks and counts, never its audio.
//!
//! One note per WAV takes two passes: each WAV planned on its own for the hit it
//! strikes, then the set placed from those hits alone, then each WAV placed as a layer
//! planned again as that layer. Every other shape plans each WAV once, on its own.

use std::collections::{BTreeMap, BTreeSet};

use drawbar_format::note;
use drawbar_format::take::detect::Hit;
use drawbar_format::take::layers::Placed;
use drawbar_format::take::plan::{self, Fate, Plan, PlanOptions, SetLayer};
use drawbar_format::take::set;
use drawbar_format::wav::{self, Marks};
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::document::piano_project::Shape;
use crate::newpiano::SetDetected;
use crate::store::wire;
use crate::work::{self, Answer, Job, Progress, Task, Work};

/// How much of a set's audio one batch holds at most. A WAV larger than this goes in a
/// batch of its own.
pub const BATCH_BYTES: usize = 64 << 20;

/// How one WAV is planned in one pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Step {
    /// On its own as one note, for the hit it strikes, before the set places it.
    OneNote,
    /// As the `layer`th of the `of` layers of `note`, where the set placed it.
    Layer { note: u8, layer: usize, of: usize },
    /// As the `layer`th of the `of` takes of a set of layers, each playing every note.
    OfLayers { layer: usize, of: usize },
    /// On its own.
    Alone,
}

impl Step {
    /// The options a WAV is planned with in this step, of `base` as the set's shape
    /// gives them.
    fn options(self, base: &PlanOptions) -> PlanOptions {
        match self {
            Step::OneNote => set::one_note(base),
            Step::Layer { note, layer, of } => {
                let placed = Placed::Layer { note, layer, of };
                set::as_layer(base, Some(&placed)).unwrap_or_else(|| set::one_note(base))
            }
            Step::OfLayers { layer, of } => {
                let mut options = base.clone();
                options.set = Some(SetLayer { layer, of });
                options
            }
            Step::Alone => base.clone(),
        }
    }
}

/// A hit as it crosses from the work, its measures as their bits so they cross exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Struck {
    number: usize,
    onset: usize,
    next: usize,
    level_db: u64,
    pitch: Option<u64>,
}

impl Struck {
    fn of(hit: &Hit) -> Struck {
        Struck {
            number: hit.number,
            onset: hit.onset,
            next: hit.next,
            level_db: hit.level_db.to_bits(),
            pitch: hit.pitch.map(f64::to_bits),
        }
    }

    fn hit(self) -> Hit {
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
        Each {
            struck: (step == Step::OneNote)
                .then(|| set::struck(plan).as_ref().map(Struck::of))
                .flatten(),
            marks: (step != Step::OneNote && !marks.regions.is_empty())
                .then(|| crate::document::wav::detected_value(&marks)),
            kept: kept.len(),
            too_quiet: (plan.hits.iter())
                .filter(|p| matches!(p.fate, Fate::TooQuiet { .. }))
                .count(),
            notes: kept.iter().filter_map(|p| p.note).collect(),
        }
    }
}

/// One batch of a set's WAVs, each its name, bytes and step, planned with the set's
/// options; `first` is the first one's place among the set's `of`, for progress.
#[derive(Serialize, Deserialize)]
pub struct DetectEach {
    files: Vec<(String, wire::Handed, Step)>,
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
        (self.files.into_iter().enumerate())
            .map(|(at, (_, bytes, step))| {
                progress.say(format!("Detecting {} of {of}", first + at + 1));
                let bytes = bytes.into_inner().unwrap_or_default();
                if let Some(why) = crate::document::wav::web_refusal(bytes.len()) {
                    return Err(why);
                }
                let audio = wav::read(&bytes).map_err(|e| e.to_string())?;
                let plan = plan::plan(&plan::mono(&audio), audio.rate, &step.options(&base));
                Ok(Each::of(&plan, step))
            })
            .collect()
    }
}

/// The options a set of `shape` is planned with, as [`crate::newpiano::planned`] gives
/// them.
fn base(shape: Shape, min_snr_db: f64) -> PlanOptions {
    let mut options = PlanOptions::new(Vec::new(), None);
    options.min_snr_db = min_snr_db;
    if shape == Shape::PerNote {
        // ⚠️ With one WAV per note, every WAV with a hit is a layer of its note: one near
        // another's level may still differ in tone, as another stop or microphone does.
        options.min_layer_gap_db = 0.0;
    }
    options
}

/// A batch handed to the work, which answers with each of its WAVs.
type Batch = Job<Vec<Result<Each, String>>>;

/// One WAV of the set: its id, its name and the stamp of the bytes Detect read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wav {
    pub id: u64,
    pub name: String,
    pub stamp: u64,
}

/// What [`Detecting::poll`] says.
#[derive(Debug, PartialEq)]
pub enum Polled {
    /// Still going, with what it is doing.
    Running(String),
    Done(Result<SetDetected, String>),
}

/// Detect running over a set's WAVs, a batch at a time.
pub struct Detecting {
    wavs: Vec<Wav>,
    shape: Shape,
    min_snr_db: f64,
    /// How much audio a batch holds at most: [`BATCH_BYTES`].
    batch_bytes: usize,
    /// Each WAV's step in this pass, none where this pass leaves it be.
    steps: Vec<Option<Step>>,
    /// Whether this is the second pass of one note per WAV.
    placing: bool,
    /// The next WAV this pass has not handed over.
    next: usize,
    /// What the passes found of each WAV: the last pass that planned it wins.
    found: Vec<Option<Result<Each, String>>>,
    placed: Vec<Option<Placed>>,
    /// The batch running, and the WAVs in it.
    job: Option<(Batch, Vec<usize>)>,
}

impl Detecting {
    pub fn start(wavs: Vec<Wav>, shape: Shape, min_snr_db: f64) -> Detecting {
        let count = wavs.len();
        let steps = (0..count)
            .map(|layer| match shape {
                Shape::PerNote => Some(Step::OneNote),
                Shape::PerLayer => Some(Step::OfLayers { layer, of: count }),
                Shape::Take | Shape::PerRange | Shape::Strokes => Some(Step::Alone),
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
            placed: vec![None; count],
            job: None,
        }
    }

    /// The WAVs Detect reads, each with the stamp it read.
    pub fn wavs(&self) -> &[Wav] {
        &self.wavs
    }

    /// Take in a batch that answered and hand over the next, each WAV's bytes read by
    /// `read`, or finish once every pass is done.
    pub fn poll(
        &mut self,
        ctx: &egui::Context,
        mut read: impl FnMut(&Wav) -> Result<Vec<u8>, String>,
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
                return match self.hand(ctx, pending, &mut read) {
                    Ok(()) => {
                        Polled::Running(format!("Detecting {} of {}", first + 1, self.wavs.len()))
                    }
                    Err(why) => Polled::Done(Err(why)),
                };
            }
            if self.shape == Shape::PerNote && !self.placing {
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

    /// Read the first of `pending` and hand them to the work, stopping once they hold
    /// [`BATCH_BYTES`]: the rest go in the next batch.
    fn hand(
        &mut self,
        ctx: &egui::Context,
        pending: Vec<usize>,
        read: &mut impl FnMut(&Wav) -> Result<Vec<u8>, String>,
    ) -> Result<(), String> {
        let first = pending[0];
        let (mut files, mut taken, mut held) = (Vec::new(), Vec::new(), 0);
        for wav in pending {
            if held >= self.batch_bytes {
                break;
            }
            let of = &self.wavs[wav];
            let bytes = read(of).map_err(|e| format!("{} did not read: {e}", of.name))?;
            held += bytes.len();
            let step = self.steps[wav].unwrap_or(Step::Alone);
            files.push((of.name.clone(), wire::Handed::new(bytes), step));
            taken.push(wav);
            self.next = wav + 1;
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

    /// Place the set from the hits its WAVs strike, and make the second pass plan each
    /// WAV placed as a layer.
    fn place(&mut self) -> Result<(), String> {
        let struck = (0..self.wavs.len())
            .map(|wav| Ok(self.each(wav)?.struck.map(Struck::hit)))
            .collect::<Result<Vec<_>, String>>()?;
        let names: Vec<&str> = self.wavs.iter().map(|wav| wav.name.as_str()).collect();
        let base = base(self.shape, self.min_snr_db);
        self.placed = set::place_notes(struck, &names, &base);
        self.steps = (self.placed.iter())
            .map(|placed| match placed {
                Some(Placed::Layer { note, layer, of }) => Some(Step::Layer {
                    note: *note,
                    layer: *layer,
                    of: *of,
                }),
                _ => None,
            })
            .collect();
        self.placing = true;
        self.next = 0;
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

    /// The set's marks and counts, as [`crate::newpiano::detect_set`] gives them.
    fn finish(&self) -> Result<SetDetected, String> {
        let found = (0..self.wavs.len())
            .map(|wav| self.each(wav))
            .collect::<Result<Vec<_>, String>>()?;
        if self.shape == Shape::PerRange {
            let mut owner: BTreeMap<u8, usize> = BTreeMap::new();
            for (wav, each) in found.iter().enumerate() {
                for note in &each.notes {
                    match owner.get(note) {
                        Some(&first) if first != wav => {
                            return Err(format!(
                                "{} and {} both play {}; a range's notes are its own",
                                self.wavs[first].name,
                                self.wavs[wav].name,
                                note::name(*note)
                            ));
                        }
                        _ => {
                            owner.insert(*note, wav);
                        }
                    }
                }
            }
        }
        // Of one note per WAV, a WAV not placed as a layer keeps its first pass, which
        // marks nothing: it is left unmarked.
        let marks: Vec<Option<String>> = found.iter().map(|each| each.marks.clone()).collect();
        let (mut kept, mut too_quiet, mut notes) = (0, 0, BTreeSet::<u8>::new());
        for (each, marked) in found.iter().zip(&marks) {
            too_quiet += each.too_quiet;
            if marked.is_some() {
                kept += each.kept;
                notes.extend(&each.notes);
            }
        }
        Ok(SetDetected {
            marks,
            found: work::Detected {
                value: String::new(),
                kept,
                too_quiet,
                notes: notes.len(),
            },
        })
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
    ) -> (Result<SetDetected, String>, usize) {
        let ctx = egui::Context::default();
        let mut most = 0;
        loop {
            let mut handed = 0;
            let polled = detecting.poll(&ctx, |wav| {
                let bytes = files[wav.id as usize].1.clone();
                handed += bytes.len();
                Ok(bytes)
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
            .map(|(id, (name, _))| Wav {
                id: id as u64,
                name: name.clone(),
                stamp: 0,
            })
            .collect()
    }

    fn named(files: &[(&str, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
        (files.iter())
            .map(|(name, bytes)| (name.to_string(), bytes.clone()))
            .collect()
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
        for (files, shape) in [
            (&per_note, Shape::PerNote),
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
            assert_eq!(batched, whole, "{shape:?}");
            assert!(most <= 2 * one, "{shape:?}: {most} bytes in one batch");
        }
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
