//! New ▸ Piano project…: picked WAVs read in the background, one dialog saying what was
//! found in each, and Create, which copies them into a new folder with the project.
//!
//! One WAV is one recording of the whole instrument. Several are one of three shapes,
//! drawbar's guess preselected: a few recordings (layers or ranges, told apart by their
//! notes), one recording per note struck, or finished strokes. The rows only report; what
//! is wrong is fixed in the long view the project opens in.
//!
//! ⚠️ The originals are never written. Each copy carries the marks the dialog found, so the
//! long view opens on them; a WAV nothing was found in is copied as it is and shown at the
//! end.

use std::collections::{BTreeMap, BTreeSet};

use drawbar_format::formats::npno::encode::{parse_stroke_name, Kind, LayerTag, Stem};
use drawbar_format::formats::npno::Bank;
use drawbar_format::note;
use drawbar_format::take::layers::Placed;
use drawbar_format::take::plan::{self, Fate, Plan, PlanOptions};
use drawbar_format::take::set;
use drawbar_format::wav::{self, Marks};
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::folders::Folders;
use crate::log::Log;
use crate::store::{names, wire, LibPath};
use crate::work::{self, Job, Progress, Task, Work};
use crate::workspace::{Origin, Workspace};

/// What several WAVs can be, as the dialog offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Have {
    /// One per layer or one per range of keys: which is read off their notes.
    Few,
    PerNote,
    Strokes,
}

impl Have {
    const ALL: [Have; 3] = [Have::Few, Have::PerNote, Have::Strokes];

    /// The choice's words and the hint under it.
    fn said(self) -> (&'static str, &'static str) {
        match self {
            Have::Few => (
                "A few recordings: one per layer, or one per range of keys",
                "each a take of many notes: every note at one level, or some of the keys at \
                 every level",
            ),
            Have::PerNote => (
                "One recording per note struck",
                "each WAV holds one note, struck once; its level sets its layer",
            ),
            Have::Strokes => (
                "Finished strokes, cut and looped",
                "named like 060-b0-l00.wav; kept as they are, to check and clean",
            ),
        }
    }
}

pub const MENU_ITEM: &str = "Piano project…";
pub const MENU_HINT: &str = "prepares WAVs for a piano library; copies them into a new folder";
const ONE_CAPTION: &str =
    "One recording of the whole instrument: its notes and layers are found from its hits.";
const SET_CAPTION: &str =
    "The WAVs are copied into a new folder with the project. Nothing is changed in the \
     originals.";
const ASKED: &str = "What do you have?";
const UNMARKED: &str = "left unmarked";

/// What the recordings are, as **New ▸ Piano project…** asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shape {
    /// One recording of the whole instrument.
    Take,
    /// A few recordings, each playing every note once at one level, the loudest first.
    PerLayer,
    /// A few recordings, each playing its own notes at every level.
    PerRange,
    /// One recording per note struck.
    PerNote,
    /// Finished strokes, cut and looped.
    Strokes,
}

impl From<Shape> for drawbar_format::take::folder::SetShape {
    fn from(shape: Shape) -> Self {
        use drawbar_format::take::folder::SetShape;
        match shape {
            Shape::Take => SetShape::Take,
            Shape::PerLayer => SetShape::PerLayer,
            Shape::PerRange => SetShape::PerRange,
            Shape::PerNote => SetShape::PerNote,
            Shape::Strokes => SetShape::Strokes,
        }
    }
}

impl From<drawbar_format::take::folder::SetShape> for Shape {
    fn from(shape: drawbar_format::take::folder::SetShape) -> Self {
        use drawbar_format::take::folder::SetShape;
        match shape {
            SetShape::Take => Shape::Take,
            SetShape::PerLayer => Shape::PerLayer,
            SetShape::PerRange => Shape::PerRange,
            SetShape::PerNote => Shape::PerNote,
            SetShape::Strokes => Shape::Strokes,
        }
    }
}

/// The picked WAVs, while the dialog is open.
pub struct Setup {
    pub name: String,
    /// The category every copy is made as: the first WAV's, until another is chosen.
    kind: Kind,
    files: Vec<(String, Vec<u8>)>,
    /// What the user has, once drawbar has guessed it or the user chose. None for one WAV.
    have: Option<Have>,
    job: Option<Job<Found>>,
    found: Option<Found>,
}

impl Setup {
    /// The dialog over `files`, read in the background from the next frame. None for an
    /// empty pick, as a canceled picker gives.
    pub fn of(files: Vec<(String, Vec<u8>)>) -> Option<Setup> {
        let (first, bytes) = files.first()?;
        let kind = (wav::read_settings(bytes).ok())
            .and_then(|settings| settings.kind)
            .and_then(|word| Kind::from_word(&word))
            .unwrap_or_default();
        Some(Setup {
            name: project_name(first),
            kind,
            files,
            have: None,
            job: None,
            found: None,
        })
    }

    /// Add `files` to the pick, from any folder, and read the set again.
    pub fn add(&mut self, files: Vec<(String, Vec<u8>)>) {
        self.files.extend(files);
        self.job = None;
        self.found = None;
    }

    /// Start reading the files for the current choice, unless a read is running.
    fn read(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            return;
        }
        let files = (self.files.iter())
            .map(|(path, bytes)| (path.clone(), wire::Handed::new(bytes.clone())))
            .collect();
        let have = match self.files.len() {
            1 => None,
            _ => self.have,
        };
        self.job = Some(work::hand(ctx, ReadSet { files, have }));
    }

    /// Take the read's answer once it is in.
    fn follow(&mut self) {
        let Some(job) = &self.job else { return };
        let found = match job.poll() {
            work::Answer::Running => return,
            work::Answer::Answered(found) => found,
            work::Answer::Died => Found::refused(self.files.len(), job.died("reading the WAVs")),
        };
        self.job = None;
        if self.files.len() > 1 && self.have.is_none() {
            self.have = found.have;
        }
        self.found = Some(found);
    }

    /// Why Create is not offered yet, if it is not.
    fn refusal(&self) -> Option<String> {
        let found = self.found.as_ref()?;
        if let Some(why) = &found.refused {
            return Some(why.clone());
        }
        if self.name.trim().is_empty() {
            return Some("the project needs a name".to_string());
        }
        None
    }

    /// The project's shape, as what was found says.
    fn shape(&self) -> Option<Shape> {
        self.found.as_ref().map(|found| found.shape)
    }

    /// Copy the WAVs, with what was found marked in each copy and the set's shape and
    /// category stated in it, into a new folder in the library's root named after the
    /// project, and give the folder's id: the folder is the project.
    fn make(
        &self,
        workspace: &mut Workspace,
        folders: &mut Folders,
        log: &mut Log,
    ) -> Result<u64, String> {
        let found = (self.found.as_ref()).ok_or("the WAVs are still being read")?;
        let shape = self.shape().ok_or("the WAVs are still being read")?;
        let leaves = leaves(&self.files);
        let mut copies = Vec::with_capacity(self.files.len());
        for ((path, bytes), marks) in self.files.iter().zip(&found.marks) {
            let error = |e: drawbar_format::error::Error| format!("{path}: {e}");
            let copy = match marks {
                Some(value) => {
                    let marks = crate::document::wav::detected_marks(value)?;
                    wav::with_marks(bytes, &marks).map_err(error)?
                }
                None => bytes.clone(),
            };
            // The shape line makes the project's folder a set of its WAVs, and the
            // category is the set's, chosen once.
            let settings = wav::Settings {
                shape: Some(shape.into()),
                kind: Some(self.kind.word().to_string()),
                ..wav::read_settings(&copy).map_err(error)?
            };
            copies.push(wav::with_settings(&copy, &settings).map_err(error)?);
        }
        let name = names::portable(self.name.trim());
        let root = LibPath::root();
        let folder = folders.free(&root, &name, workspace);
        folders
            .named_or_made(&root, &folder, workspace)
            .ok_or_else(|| format!("“{folder}” is taken"))?;
        let dir = root.join(&folder);
        for (leaf, copy) in leaves.into_iter().zip(copies) {
            let wav = workspace.ingest(leaf.clone(), Origin::Fresh, copy, log);
            workspace.place(wav, dir.join(&leaf));
        }
        folders
            .id_of(&dir)
            .ok_or_else(|| format!("“{folder}” was not made"))
    }
}

/// A project's starting name: the first WAV's stem, a stroke suffix or a trailing number
/// dropped, so `Grand-060-b0-l00.wav` and `Grand-01.wav` start as `Grand`.
fn project_name(path: &str) -> String {
    let leaf = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem);
    let stem = match parse_stroke_name(stem, Stem::Any) {
        Some(_) => stem.rsplitn(4, '-').nth(3).unwrap_or_default(),
        None => stem,
    };
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let stem = stem.trim_end_matches(['-', '_', ' ']).trim();
    match stem {
        "" => "Untitled".to_string(),
        stem => stem.to_string(),
    }
}

/// Each picked file's leaf in the new folder: its own name made portable, numbered where
/// two picks would share one.
fn leaves(files: &[(String, Vec<u8>)]) -> Vec<String> {
    let mut filed: Vec<String> = Vec::new();
    (files.iter())
        .map(|(path, _)| {
            let picked = path.rsplit(['/', '\\']).next().unwrap_or_default();
            let wanted = names::portable(picked);
            let leaf = names::free(&wanted, |taken| {
                filed.iter().any(|leaf| names::key(leaf) == taken)
            });
            filed.push(leaf.clone());
            leaf
        })
        .collect()
}

/// The read of a pick: each file, and what it is said to be. None for one WAV, or for
/// several before drawbar has guessed.
#[derive(Serialize, Deserialize)]
pub struct ReadSet {
    files: Vec<(String, wire::Handed)>,
    have: Option<Have>,
}

impl From<ReadSet> for Task {
    fn from(work: ReadSet) -> Task {
        Task::ReadSet(work)
    }
}

/// What the read found: a row per file, the marks each copy gets, and the shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// What several WAVs were guessed or chosen to be. None for one.
    pub have: Option<Have>,
    pub shape: Shape,
    pub rows: Vec<Row>,
    /// Each copy's marks, as a `detect` set's value, or none where it is copied as is.
    pub marks: Vec<Option<String>>,
    /// Why the set cannot be made, where it cannot.
    pub refused: Option<String>,
    /// The note found in each file left unmarked, where one was: its loudest hit's, or
    /// the one its name states.
    pub notes: Vec<Option<u8>>,
}

impl Found {
    fn refused(count: usize, why: String) -> Found {
        Found {
            have: None,
            shape: Shape::Take,
            rows: vec![Row::good(String::new()); count],
            marks: vec![None; count],
            refused: Some(why),
            notes: vec![None; count],
        }
    }
}

/// One file's row: what was found in it, and whether that stops the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub said: String,
    pub bad: bool,
    /// Whether its hit stood too little over the noise to be kept, so it is copied in
    /// unmarked.
    #[serde(default)]
    pub quiet: bool,
}

impl Row {
    fn good(said: String) -> Row {
        Row {
            said,
            bad: false,
            quiet: false,
        }
    }

    /// The row of a file whose loudest hit stood `over_db` over the noise, too little.
    fn quiet(over_db: f64) -> Row {
        Row {
            said: format!("too quiet, only {over_db:.0} dB over noise: {UNMARKED}"),
            bad: false,
            quiet: true,
        }
    }
}

/// How far over the noise the loudest of `plan`'s hits left out as too quiet stood,
/// where one was.
fn loudest_too_quiet(plan: &Plan) -> Option<f64> {
    (plan.hits.iter())
        .filter_map(|p| match p.fate {
            Fate::TooQuiet { over_db } => Some(over_db),
            _ => None,
        })
        .reduce(f64::max)
}

/// The line above Create where `quiet` of the `count` files were too quiet to mark, and
/// how Detect in the project's tab finds more at a lower limit.
fn quiet_said(quiet: usize, count: usize) -> Option<String> {
    (quiet > 0).then(|| {
        format!(
            "{quiet} of {count} hits have insufficient gain above a default {:.0} dB noise \
             threshold; run Detect again in the project's tab at a lower limit to find more \
             hits.",
            plan::MIN_SNR_DB
        )
    })
}

impl Work for ReadSet {
    type Answer = Found;

    fn run(self, progress: &Progress) -> Found {
        let files: Vec<(String, Vec<u8>)> = (self.files.into_iter())
            .map(|(path, bytes)| (path, bytes.into_inner().unwrap_or_default()))
            .collect();
        found(&files, self.have, progress)
    }
}

/// What Detect found in a project's recordings: each one's new marks, as a `detect`
/// set's value, or none where it is left unmarked, and what became of the hits of all
/// of them, as Detect on one take counts them. `found.value` is empty.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetDetected {
    pub marks: Vec<Option<String>>,
    pub found: crate::work::Detected,
}

/// `files`, a project's recordings, planned as a set of `shape` for Detect, all at once.
/// Refused where one does not read or two ranges play one note.
///
/// [`crate::detecting`] plans a set a batch at a time and must find what this does.
#[cfg(test)]
pub(crate) fn detect_set(
    files: &[(String, Vec<u8>)],
    shape: Shape,
    options: &PlanOptions,
) -> Result<SetDetected, String> {
    let planned = planned(files, shape, options, None)?;
    for ((path, _), planned) in files.iter().zip(&planned) {
        if let Err(why) = planned {
            return Err(format!("{path} did not read: {why}"));
        }
    }
    if shape == Shape::PerRange {
        if let Some((why, _)) = clashed(files, &planned) {
            return Err(why);
        }
    }
    let marks = marks_by(shape, &planned);
    let (mut kept, mut too_quiet, mut notes) = (0, 0, BTreeSet::new());
    for (planned, marked) in planned.iter().zip(&marks) {
        let Ok(planned) = planned else { continue };
        let quiet = |p: &&plan::Planned| matches!(p.fate, Fate::TooQuiet { .. });
        too_quiet += planned.plan.hits.iter().filter(quiet).count();
        if marked.is_some() {
            kept += self::kept(&planned.plan).len();
            notes.extend(kept_notes(&planned.plan));
        }
    }
    Ok(SetDetected {
        marks,
        found: crate::work::Detected {
            value: String::new(),
            kept,
            too_quiet,
            notes: notes.len(),
        },
    })
}

/// The mono sum and rate of the file at `i`, as the planners read a take.
fn read_mono(files: &[(String, Vec<u8>)], i: usize) -> Result<(Vec<f64>, u32), String> {
    if let Some(why) = crate::document::wav::web_refusal(files[i].1.len()) {
        return Err(why);
    }
    let audio = wav::read(&files[i].1).map_err(|e| e.to_string())?;
    Ok((plan::mono(&audio), audio.rate))
}

/// Each of `files` planned as a set of `shape`: as the set places it for layers and one
/// note per file, and on its own for one take, ranges and finished strokes. `alone` is
/// each file's plan on its own where it is made already, which ranges reuse.
///
/// ⚠️ Two ranges playing one note are not refused here: [`clashed`] says so, so the
/// dialog can still show every row.
pub(crate) fn planned(
    files: &[(String, Vec<u8>)],
    shape: Shape,
    options: &PlanOptions,
    alone: Option<Vec<Result<Plan, String>>>,
) -> Result<Vec<Result<set::Planned, String>>, String> {
    let names: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    // ⚠️ With one WAV per note, every WAV with a hit is a layer of its note: one near
    // another's level may still differ in tone, as another stop or microphone does.
    let mut one_each = options.clone();
    one_each.min_layer_gap_db = 0.0;
    let as_set = |shape| {
        let options = match shape {
            set::Shape::PerNote => &one_each,
            _ => options,
        };
        set::plan_named(files.len(), shape, options, &[], &names, |i| {
            read_mono(files, i)
        })
        .map_err(|why| why.to_string())
    };
    let each_alone = |alone: Option<Vec<Result<Plan, String>>>| {
        let alone = alone.unwrap_or_else(|| {
            (0..files.len())
                .map(|i| read_mono(files, i).map(|(mono, rate)| plan::plan(&mono, rate, options)))
                .collect()
        });
        (alone.into_iter())
            .map(|plan| plan.map(|plan| set::Planned { plan, placed: None }))
            .collect()
    };
    Ok(match shape {
        Shape::PerLayer => as_set(set::Shape::PerLayer)?,
        Shape::PerNote => as_set(set::Shape::PerNote)?,
        Shape::Take | Shape::PerRange | Shape::Strokes => each_alone(alone),
    })
}

/// Why ranges `planned` from `files` cannot be one set, where two play one note: the
/// files named.
pub(crate) fn clashed(
    files: &[(String, Vec<u8>)],
    planned: &[Result<set::Planned, String>],
) -> Option<(String, [usize; 2])> {
    let (note, [a, b]) = clash(planned)?;
    let why = format!(
        "{} and {} both play {}; a range's notes are its own",
        files[a].0,
        files[b].0,
        note::name(note)
    );
    Some((why, [a, b]))
}

/// The marks each file of a set of `shape` gets from `planned`, as a `detect` set's
/// value, or none where it keeps no hit or, of one note per file, was not placed as a
/// layer: such a file is left unmarked, where its name or else the end puts it.
pub(crate) fn marks_by(
    shape: Shape,
    planned: &[Result<set::Planned, String>],
) -> Vec<Option<String>> {
    (planned.iter())
        .map(|planned| {
            let planned = planned.as_ref().ok()?;
            match (shape, &planned.placed) {
                (Shape::PerNote, Some(Placed::Layer { .. })) => marks_of(&planned.plan),
                (Shape::PerNote, _) => None,
                _ => marks_of(&planned.plan),
            }
        })
        .collect()
}

/// Each file read as `have` says, or as drawbar guesses where it says nothing.
fn found(files: &[(String, Vec<u8>)], have: Option<Have>, progress: &Progress) -> Found {
    let mut found = found_each(files, have, progress);
    if found.refused.is_none() {
        found.refused = mixed(files);
    }
    found
}

/// Each file read as `have` says, before the set's formats are compared.
fn found_each(files: &[(String, Vec<u8>)], have: Option<Have>, progress: &Progress) -> Found {
    let count = files.len();
    let options = PlanOptions::new(Vec::new(), None);
    let unread = |why: &str| Row {
        said: format!("did not read: {why}"),
        bad: true,
        quiet: false,
    };
    let is_stroke = |i: usize| {
        let (path, bytes) = &files[i];
        stroke_of(path).is_some()
            || wav::read_marks(bytes)
                .is_ok_and(|marks| crate::document::wav::marks_a_stroke(&marks))
    };

    // A single WAV, or several the user said nothing of yet, is first planned file by
    // file: what a take on its own is, and what the guess is read from.
    let strokes = count > 1 && (0..count).all(is_stroke);
    let needed = match have {
        _ if count == 1 => true,
        None => !strokes,
        Some(have) => have == Have::Few,
    };
    let alone: Vec<Result<Plan, String>> = match needed {
        true => (0..count)
            .map(|i| {
                progress.say(format!("reading {} of {count}", i + 1));
                read_mono(files, i).map(|(mono, rate)| plan::plan(&mono, rate, &options))
            })
            .collect(),
        false => Vec::new(),
    };
    let have = match count {
        1 => None,
        _ => Some(have.unwrap_or_else(|| guess(strokes, &alone))),
    };
    progress.say("finding the notes");
    let shape = match have {
        None => Shape::Take,
        Some(Have::Few) => match layered(&alone) {
            true => Shape::PerLayer,
            false => Shape::PerRange,
        },
        Some(Have::PerNote) => Shape::PerNote,
        Some(Have::Strokes) => {
            let rows = (files.iter())
                .map(|(path, bytes)| match wav::layout(bytes) {
                    Err(e) => unread(&e.to_string()),
                    Ok(_) => Row::good(stroke_row(path, bytes)),
                })
                .collect();
            let marks = files
                .iter()
                .map(|(path, bytes)| named_whole(path, bytes))
                .collect();
            let mut found = made(have, Shape::Strokes, rows, marks);
            found.notes = (files.iter().zip(&found.marks))
                .map(|((path, _), marks)| match marks {
                    Some(_) => None,
                    None => drawbar_format::take::folder::named_note(path),
                })
                .collect();
            return found;
        }
    };
    let planned = match planned(files, shape, &options, Some(alone)) {
        Ok(planned) => planned,
        Err(why) => return Found::refused(count, why),
    };
    let layer = |i| (shape == Shape::PerLayer).then_some((i, count));
    let rows = (planned.iter().enumerate())
        .map(|(i, planned)| match planned {
            Err(why) => unread(why),
            Ok(planned) if shape == Shape::PerNote => struck(planned, files),
            Ok(planned) => taken(&planned.plan, layer(i)),
        })
        .collect();
    let mut found = made(have, shape, rows, marks_by(shape, &planned));
    found.notes = (planned.iter().zip(&found.marks).zip(files))
        .map(|((planned, marks), (path, _))| match marks {
            Some(_) => None,
            None => (planned.as_ref().ok())
                .and_then(|planned| set::loudest(&planned.plan)?.note)
                .or_else(|| drawbar_format::take::folder::named_note(path)),
        })
        .collect();
    if found.refused.is_none() && shape == Shape::PerRange {
        if let Some((why, both)) = clashed(files, &planned) {
            for at in both {
                found.rows[at].bad = true;
            }
            found.refused = Some(why);
        }
    }
    found
}

/// Why `files` cannot be one set where their rates or channel counts differ, read from
/// their headers only. A file that does not read is its own row's reason.
fn mixed(files: &[(String, Vec<u8>)]) -> Option<String> {
    let formats: Vec<(&str, u32, u16)> = (files.iter())
        .filter_map(|(path, bytes)| {
            let layout = wav::layout(bytes).ok()?;
            Some((path.as_str(), layout.format.rate, layout.format.channels))
        })
        .collect();
    first_differing(&formats)
}

/// Why recordings of different rates or channel counts cannot be one set, naming the
/// first that differs from the first: each its name, rate and channels.
fn first_differing(formats: &[(&str, u32, u16)]) -> Option<String> {
    let (first, rate, channels) = formats.first()?;
    let (other, at, with) = formats
        .iter()
        .find(|(_, r, c)| (r, c) != (rate, channels))?;
    let said = |channels: u16| match channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        n => format!("{n} channels"),
    };
    Some(format!(
        "{other} is {at} Hz {}, but {first} is {rate} Hz {}; a set needs one rate and \
         channel count.",
        said(*with),
        said(*channels)
    ))
}

/// The marks a finished stroke's copy gets from its name: one region over the whole
/// file, named as the stroke the file's name states (`060-b0-v00`), and the loops it
/// holds kept. None where its name states no stroke, or it marks a region already: it
/// is copied as it is.
///
/// ⚠️ A finished stroke is never searched for hits: it is the stroke its name says, as
/// New ▸ Piano library builds it.
fn named_whole(path: &str, bytes: &[u8]) -> Option<String> {
    let (root, bank, layer) = stroke_of(path)?;
    let held = wav::read_marks(bytes).ok()?;
    if !held.regions.is_empty() {
        return None;
    }
    let frames = u32::try_from(wav::layout(bytes).ok()?.frames()).ok()?;
    let marks = Marks {
        regions: vec![wav::Region {
            start: 0,
            frames,
            label: drawbar_format::formats::npno::encode::stroke_name(root, bank, layer),
        }],
        loops: held.loops,
    };
    Some(crate::document::wav::detected_value(&marks))
}

/// The answer over `rows`, refused where a row is.
fn made(have: Option<Have>, shape: Shape, rows: Vec<Row>, marks: Vec<Option<String>>) -> Found {
    let refused = rows.iter().any(|row| row.bad).then(|| {
        "a WAV that did not read can't be part of the project; leave it out and pick again"
            .to_string()
    });
    let notes = vec![None; rows.len()];
    Found {
        have,
        shape,
        rows,
        marks,
        refused,
        notes,
    }
}

/// drawbar's guess at what several WAVs are: finished strokes where all are named as
/// strokes or already marked, one per note where most hold one hit, else a few
/// recordings.
fn guess(strokes: bool, alone: &[Result<Plan, String>]) -> Have {
    if strokes {
        return Have::Strokes;
    }
    let read: Vec<&Plan> = alone.iter().filter_map(|plan| plan.as_ref().ok()).collect();
    let one_hit = read.iter().filter(|plan| kept(plan).len() <= 1).count();
    match one_hit * 2 >= read.len() && !read.is_empty() {
        true => Have::PerNote,
        false => Have::Few,
    }
}

/// Whether a few recordings are layers, not ranges: every one that found notes shares at
/// least half of them with the others.
fn layered(alone: &[Result<Plan, String>]) -> bool {
    let notes: Vec<BTreeSet<u8>> = (alone.iter())
        .map(|plan| plan.as_ref().map(kept_notes).unwrap_or_default())
        .collect();
    let mut any = false;
    for (i, own) in notes.iter().enumerate() {
        if own.is_empty() {
            continue;
        }
        any = true;
        let others: BTreeSet<u8> = (notes.iter().enumerate())
            .filter(|(j, _)| *j != i)
            .flat_map(|(_, notes)| notes.iter().copied())
            .collect();
        if own.intersection(&others).count() * 2 < own.len() {
            return false;
        }
    }
    any
}

/// The first note two recordings of ranges both keep, and which two, by their places.
fn clash(planned: &[Result<set::Planned, String>]) -> Option<(u8, [usize; 2])> {
    let mut owner = BTreeMap::new();
    for (i, planned) in planned.iter().enumerate() {
        let Ok(planned) = planned else { continue };
        for note in kept_notes(&planned.plan) {
            match owner.get(&note) {
                Some(&first) if first != i => return Some((note, [first, i])),
                _ => {
                    owner.insert(note, i);
                }
            }
        }
    }
    None
}

/// The hits `plan` keeps.
fn kept(plan: &Plan) -> Vec<&plan::Planned> {
    (plan.hits.iter())
        .filter(|p| matches!(p.fate, Fate::Kept { .. }))
        .collect()
}

fn kept_notes(plan: &Plan) -> BTreeSet<u8> {
    kept(plan).into_iter().filter_map(|p| p.note).collect()
}

/// The marks a copy gets from `plan`, where it keeps a hit.
fn marks_of(plan: &Plan) -> Option<String> {
    let marks = Marks {
        regions: plan.regions(),
        loops: plan.loops(),
    };
    (!marks.regions.is_empty()).then(|| crate::document::wav::detected_value(&marks))
}

/// A take's row: "detected 10 notes (C2 – C4) with 3 velocity layers each", and for one
/// of a set of layers ", layer 2 of 3".
fn taken(plan: &Plan, layer: Option<(usize, usize)>) -> Row {
    let mut per_note: BTreeMap<u8, usize> = BTreeMap::new();
    for hit in kept(plan) {
        if let Some(note) = hit.note {
            *per_note.entry(note).or_default() += 1;
        }
    }
    let (Some((&low, _)), Some((&high, _))) =
        (per_note.first_key_value(), per_note.last_key_value())
    else {
        return match loudest_too_quiet(plan) {
            Some(over_db) => Row::quiet(over_db),
            None => Row::good(format!("no note found: {UNMARKED}")),
        };
    };
    let mut said = format!("detected {}", notes_span(per_note.len(), low, high));
    said.push_str(&layers_each(per_note.values().copied()));
    if let Some((at, of)) = layer {
        said.push_str(&format!(", layer {} of {of}", at + 1));
    }
    Row::good(said)
}

/// "10 notes (C2 – C4)", "1 note (C2)".
fn notes_span(notes: usize, low: u8, high: u8) -> String {
    match notes {
        1 => format!("1 note ({})", note::name(low)),
        n => format!("{n} notes ({} – {})", note::name(low), note::name(high)),
    }
}

/// " with 3 velocity layers each", " with 1 velocity layer each", or " with a mix of
/// velocity layers".
fn layers_each(counts: impl Iterator<Item = usize>) -> String {
    let counts: BTreeSet<usize> = counts.collect();
    match counts.iter().collect::<Vec<_>>()[..] {
        [1] => " with 1 velocity layer each".to_string(),
        [n] => format!(" with {n} velocity layers each"),
        _ => " with a mix of velocity layers".to_string(),
    }
}

/// A one-note file's row, as the set placed it.
fn struck(planned: &set::Planned, files: &[(String, Vec<u8>)]) -> Row {
    let unmarked = |what: String| Row::good(format!("{what}: {UNMARKED}"));
    match &planned.placed {
        Some(Placed::Layer { note, layer, of }) => Row::good(format!(
            "{}, layer {} of {of}",
            note::name(*note),
            layer + 1
        )),
        Some(Placed::Duplicate { note, of }) => {
            let other = (files.get(*of)).map_or("", |(path, _)| path.as_str());
            unmarked(format!("{}, same level as {other}", note::name(*note)))
        }
        Some(Placed::Extra { note }) => {
            unmarked(format!("{}, more takes than layers", note::name(*note)))
        }
        Some(Placed::NoPitch) => unmarked("no note found".to_string()),
        None => match set::loudest(&planned.plan).map(|p| &p.fate) {
            Some(Fate::TooQuiet { over_db }) => Row::quiet(*over_db),
            _ => unmarked("no note found".to_string()),
        },
    }
}

/// The stroke a WAV's name states: `060-b0-l00`, or `<stem>-060-b0-l00`.
fn stroke_of(path: &str) -> Option<(u8, Bank, LayerTag)> {
    let leaf = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem);
    parse_stroke_name(stem, Stem::Any)
}

/// A finished stroke's row: "C4 attack, layer 1", or for a take already marked "marked:
/// 10 notes (C2 – C4) with 3 velocity layers each".
fn stroke_row(path: &str, bytes: &[u8]) -> String {
    if let Some((root, bank, layer)) = stroke_of(path) {
        let layer = match layer {
            LayerTag::Index(n) => format!("layer {}", u16::from(n) + 1),
            LayerTag::Value(n) => format!("layer value {n}"),
        };
        return format!("{} {}, {layer}", note::name(root), bank.name());
    }
    let marks = wav::read_marks(bytes).unwrap_or_default();
    let hits: BTreeSet<(u8, LayerTag)> = (marks.regions.iter())
        .filter_map(|region| parse_stroke_name(&region.label, Stem::None))
        .filter(|(_, bank, _)| *bank != Bank::Release)
        .map(|(root, _, layer)| (root, layer))
        .collect();
    let mut per_note: BTreeMap<u8, usize> = BTreeMap::new();
    for (root, _) in &hits {
        *per_note.entry(*root).or_default() += 1;
    }
    match (per_note.first_key_value(), per_note.last_key_value()) {
        (Some((&low, _)), Some((&high, _))) => format!(
            "marked: {}{}",
            notes_span(per_note.len(), low, high),
            layers_each(per_note.values().copied())
        ),
        _ => format!("no note found: {UNMARKED}"),
    }
}

/// The New ▸ Piano project… dialog, while a pick is open, and the project's folder's id
/// once it is made.
pub fn dialog(
    ctx: &egui::Context,
    workspace: &mut Workspace,
    folders: &mut Folders,
    log: &mut Log,
) -> Option<u64> {
    let setup = workspace.piano_setup_mut()?;
    setup.follow();
    if setup.found.is_none() {
        setup.read(ctx);
    }
    let reading = setup.job.is_some();
    let progress = setup.job.as_ref().map(Job::progress).unwrap_or_default();
    let several = setup.files.len() > 1;
    let mut chose = None;
    let mut make = false;
    let mut cancel = false;
    let mut add = false;
    egui::Modal::new(egui::Id::new("new_piano_project")).show(ctx, |ui| {
        ui.set_width(620.0);
        ui.heading("New piano project");
        let caption = match several {
            true => SET_CAPTION,
            false => ONE_CAPTION,
        };
        ui.label(egui::RichText::new(caption).small().weak());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut setup.name).desired_width(240.0));
            ui.add_space(16.0);
            if let Some(kind) = crate::document::audition::category(ui, setup.kind) {
                setup.kind = kind;
            }
        });
        if several {
            ui.add_space(8.0);
            ui.label(ASKED);
            ui.add_enabled_ui(setup.have.is_some() || !reading, |ui| {
                for have in Have::ALL {
                    let (words, hint) = have.said();
                    if ui.radio(setup.have == Some(have), words).clicked()
                        && setup.have != Some(have)
                    {
                        chose = Some(have);
                    }
                    ui.indent(("have_hint", have as usize), |ui| {
                        ui.label(egui::RichText::new(hint).small().weak());
                    });
                }
            });
        }
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .show(ui, |ui| {
                for (i, (path, _)) in setup.files.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [200.0, ui.spacing().interact_size.y],
                            egui::Label::new(path).halign(egui::Align::LEFT).truncate(),
                        );
                        let row = (setup.found.as_ref()).and_then(|found| found.rows.get(i));
                        match (row, reading) {
                            (_, true) => {}
                            (Some(row), false) if row.bad => {
                                ui.label(
                                    egui::RichText::new(&row.said)
                                        .small()
                                        .color(crate::app::bad(ui.visuals())),
                                );
                            }
                            (Some(row), false) => {
                                ui.label(egui::RichText::new(&row.said).small().weak());
                            }
                            (None, false) => {}
                        }
                    });
                }
            });
        ui.add_space(4.0);
        add = ui
            .button("Add WAVs…")
            .on_hover_text("adds more WAVs, from any folder")
            .clicked();
        let refusal = setup.refusal();
        if let (Some(why), false) = (&refusal, reading) {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(why).color(crate::app::bad(ui.visuals())));
        }
        let quiet = (setup.found.as_ref())
            .filter(|_| !reading && refusal.is_none())
            .and_then(|found| {
                let quiet = found.rows.iter().filter(|row| row.quiet).count();
                quiet_said(quiet, found.rows.len())
            });
        if let Some(said) = quiet {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(said).small().weak());
        }
        ui.add_space(8.0);
        ui.separator();
        ui.horizontal(|ui| {
            cancel = ui.button("Cancel").clicked();
            make = ui
                .add_enabled(
                    !reading && setup.found.is_some() && refusal.is_none(),
                    egui::Button::new(egui::RichText::new("Create").strong()),
                )
                .clicked();
            if reading {
                ui.spinner();
                ui.label(egui::RichText::new(&progress).small().weak());
            }
        });
    });
    if let Some(have) = chose {
        setup.have = Some(have);
        setup.found = None;
        setup.job = None;
        setup.read(ctx);
    }
    if add {
        workspace.pick_more_piano_wavs();
    }
    if cancel {
        workspace.take_piano_setup();
        return None;
    }
    if !make {
        return None;
    }
    let setup = workspace.take_piano_setup()?;
    match setup.make(workspace, folders, log) {
        Ok(made) => Some(made),
        Err(why) => {
            log.error(format!("new piano project: {why}"));
            log.trouble("Could not make a piano project out of those files.");
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_set_of_mixed_rates_or_channels_is_refused_by_name() {
        let formats = [("Grand-01.wav", 48_000, 1), ("Grand-02.wav", 44_100, 2)];
        assert_eq!(
            first_differing(&formats).as_deref(),
            Some(
                "Grand-02.wav is 44100 Hz stereo, but Grand-01.wav is 48000 Hz mono; a set \
                 needs one rate and channel count."
            )
        );
        let same = [("a.wav", 44_100, 2), ("b.wav", 44_100, 2)];
        assert_eq!(first_differing(&same), None);
    }

    #[test]
    fn a_project_is_named_after_its_first_wav() {
        assert_eq!(project_name("Grand-060-b0-l00.wav"), "Grand");
        assert_eq!(project_name("Grand-01.wav"), "Grand");
        assert_eq!(project_name("dir/Wurli take.wav"), "Wurli take");
        assert_eq!(project_name("060-b0-l00.wav"), "Untitled");
    }

    #[test]
    fn a_take_s_row_counts_its_notes_and_layers() {
        assert_eq!(notes_span(10, 36, 60), "10 notes (C2 – C4)");
        assert_eq!(notes_span(1, 36, 36), "1 note (C2)");
        assert_eq!(
            layers_each([3, 3].into_iter()),
            " with 3 velocity layers each"
        );
        assert_eq!(layers_each([1].into_iter()), " with 1 velocity layer each");
        assert_eq!(
            layers_each([1, 3].into_iter()),
            " with a mix of velocity layers"
        );
    }

    #[test]
    fn a_stroke_s_row_says_its_note_bank_and_layer() {
        let row = stroke_row("Grand-060-b0-l00.wav", b"");
        assert_eq!(row, "C4 attack, layer 1");
    }

    /// A take of `strikes`, each a MIDI note and its level in dB, 4 s apart, over a
    /// faint hum and hiss, as a 32-bit float WAV.
    pub(crate) fn take(strikes: &[(u8, f64)]) -> Vec<u8> {
        let rate = 44_100u32;
        let spacing = 4.0;
        let frames = (f64::from(rate) * (1.0 + spacing * strikes.len() as f64)) as usize;
        let db = |db: f64| 10f64.powf(db / 20.0);
        let mut seed = 0x2545_f491_u32;
        let mut samples = Vec::with_capacity(frames);
        for i in 0..frames {
            let t = i as f64 / f64::from(rate);
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let hiss = (f64::from(seed) / f64::from(u32::MAX) - 0.5) * db(-110.0);
            let hum = db(-105.0) * (std::f64::consts::TAU * 50.0 * t).sin();
            let mut v = hiss + hum;
            for (k, (note, level)) in strikes.iter().enumerate() {
                let at = 0.5 + spacing * k as f64;
                if t >= at {
                    let f = 440.0 * 2f64.powf((f64::from(*note) - 69.0) / 12.0);
                    let s = t - at;
                    let tone: f64 = (1..=4)
                        .map(|h| {
                            (std::f64::consts::TAU * f * f64::from(h) * s).sin() / f64::from(h)
                        })
                        .sum();
                    v += db(*level) * 0.5 * (-s * 4.0).exp() * tone;
                }
            }
            samples.push(v as f32);
        }
        let audio = wav::Audio {
            rate,
            channels: 1,
            samples,
        };
        wav::write(&audio, wav::Encoding::Float { bits: 32 }).unwrap()
    }

    fn picked(files: &[(&str, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
        (files.iter())
            .map(|(path, bytes)| (path.to_string(), bytes.clone()))
            .collect()
    }

    fn said(found: &Found) -> Vec<&str> {
        found.rows.iter().map(|row| row.said.as_str()).collect()
    }

    #[test]
    fn one_wav_is_one_recording_of_the_whole_instrument() {
        let files = picked(&[(
            "Wurli.wav",
            take(&[(48, -6.0), (48, -24.0), (55, -6.0), (55, -24.0)]),
        )]);
        let found = super::found(&files, None, &Progress::default());
        assert_eq!((found.have, found.shape), (None, Shape::Take));
        assert_eq!(
            said(&found),
            ["detected 2 notes (C3 – G3) with 2 velocity layers each"]
        );
        assert!(found.marks[0].is_some(), "its copy is marked");
        assert_eq!(found.refused, None);
    }

    #[test]
    fn wavs_of_one_hit_each_are_guessed_one_per_note_and_placed_as_layers() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(48, -24.0)])),
            ("Grand-03.wav", take(&[(55, -6.0)])),
        ]);
        let found = super::found(&files, None, &Progress::default());
        assert_eq!(
            (found.have, found.shape),
            (Some(Have::PerNote), Shape::PerNote)
        );
        assert_eq!(
            said(&found),
            ["C3, layer 1 of 2", "C3, layer 2 of 2", "G3, layer 1 of 1"]
        );
        assert!(found.marks.iter().all(Option::is_some));
    }

    /// ⚠️ With one WAV per note none is dropped for its level: a WAV near another's level
    /// may differ in tone, as another stop or microphone does, so each is a layer.
    #[test]
    fn a_wav_of_the_same_level_as_another_is_a_layer_of_its_own() {
        let files = picked(&[
            ("Grand.wav", take(&[(48, -6.0)])),
            ("Spinet.wav", take(&[(48, -6.0)])),
        ]);
        let found = super::found(&files, Some(Have::PerNote), &Progress::default());
        let mut rows = said(&found);
        rows.sort_unstable();
        assert_eq!(rows, ["C3, layer 1 of 2", "C3, layer 2 of 2"]);
        assert!(found.marks.iter().all(Option::is_some));
    }

    #[test]
    fn a_wav_left_unmarked_keeps_its_note_to_name_a_hit_added_there() {
        let files = picked(&[
            ("Organ-01.wav", take(&[(48, -6.0)])),
            ("Organ-02.wav", take(&[(55, -70.0)])),
        ]);
        let found = super::found(&files, Some(Have::PerNote), &Progress::default());
        let quiet = &found.rows[1];
        assert!(quiet.quiet && !found.rows[0].quiet);
        let over = (quiet.said.strip_prefix("too quiet, only "))
            .and_then(|rest| rest.strip_suffix(" dB over noise: left unmarked"))
            .and_then(|db| db.parse::<f64>().ok());
        assert!(
            over.is_some_and(|db| db < plan::MIN_SNR_DB),
            "says how far over the noise: {}",
            quiet.said
        );
        assert_eq!(found.notes, [None, Some(55)]);
    }

    /// The line above Create counts the WAVs too quiet to mark, says they are copied in
    /// all the same, and where to find them; none where every one is marked.
    #[test]
    fn the_line_above_create_counts_the_wavs_too_quiet_to_mark() {
        assert_eq!(
            quiet_said(45, 69).as_deref(),
            Some(
                "45 of 69 hits have insufficient gain above a default 54 dB noise threshold; \
                 run Detect again in the project's tab at a lower limit to find more hits."
            )
        );
        assert_eq!(quiet_said(0, 69), None);
    }

    /// ⚠️ A take of the same level is kept as a layer where the names show one series.
    #[test]
    fn a_take_of_the_same_level_in_one_named_series_is_a_layer() {
        let files = picked(&[
            ("Grand-C3v01.wav", take(&[(48, -6.0)])),
            ("Grand-C3v02.wav", take(&[(48, -6.0)])),
        ]);
        let found = super::found(&files, Some(Have::PerNote), &Progress::default());
        let mut rows = said(&found);
        rows.sort_unstable();
        assert_eq!(rows, ["C3, layer 1 of 2", "C3, layer 2 of 2"]);
        assert!(found.marks.iter().all(Option::is_some));
    }

    #[test]
    fn takes_over_the_same_notes_are_layers() {
        let files = picked(&[
            ("Loud.wav", take(&[(48, -6.0), (55, -6.0), (60, -6.0)])),
            ("Soft.wav", take(&[(48, -24.0), (55, -24.0), (60, -24.0)])),
        ]);
        let found = super::found(&files, None, &Progress::default());
        assert_eq!(
            (found.have, found.shape),
            (Some(Have::Few), Shape::PerLayer)
        );
        assert_eq!(
            said(&found),
            [
                "detected 3 notes (C3 – C4) with 1 velocity layer each, layer 1 of 2",
                "detected 3 notes (C3 – C4) with 1 velocity layer each, layer 2 of 2",
            ]
        );
    }

    #[test]
    fn takes_over_other_notes_are_ranges_and_a_shared_note_is_refused() {
        let low = take(&[(48, -6.0), (48, -24.0), (50, -6.0), (50, -24.0)]);
        let high = take(&[(60, -6.0), (60, -24.0), (62, -6.0), (62, -24.0)]);
        let files = picked(&[("Low.wav", low.clone()), ("High.wav", high)]);
        let found = super::found(&files, None, &Progress::default());
        assert_eq!(
            (found.have, found.shape),
            (Some(Have::Few), Shape::PerRange)
        );
        assert_eq!(
            said(&found),
            [
                "detected 2 notes (C3 – D3) with 2 velocity layers each",
                "detected 2 notes (C4 – D4) with 2 velocity layers each",
            ]
        );
        assert_eq!(found.refused, None);

        let over = take(&[(50, -6.0), (50, -24.0), (60, -6.0), (60, -24.0)]);
        let wide = take(&[(52, -6.0), (52, -24.0), (64, -6.0), (64, -24.0)]);
        let files = picked(&[("Low.wav", low), ("Over.wav", over), ("Wide.wav", wide)]);
        let found = super::found(&files, Some(Have::Few), &Progress::default());
        assert_eq!(found.shape, Shape::PerRange);
        assert_eq!(
            found.refused.as_deref(),
            Some("Low.wav and Over.wav both play D3; a range's notes are its own")
        );
        assert!(found.rows[0].bad && found.rows[1].bad && !found.rows[2].bad);
    }

    #[test]
    fn wavs_named_as_strokes_are_guessed_finished_and_marked_whole_by_name() {
        let looped = {
            let bytes = take(&[(48, -6.0)]);
            let marks = Marks {
                regions: Vec::new(),
                loops: vec![wav::Loop::forward(30_000, 60_000)],
            };
            wav::with_marks(&bytes, &marks).unwrap()
        };
        let frames = |bytes: &[u8]| wav::layout(bytes).unwrap().frames() as u32;
        let release = take(&[(48, -24.0)]);
        let files = picked(&[
            ("Grand-048-b0-l00.wav", looped.clone()),
            ("Grand-048-b2-l01.wav", release.clone()),
        ]);
        let found = super::found(&files, None, &Progress::default());
        assert_eq!(
            (found.have, found.shape),
            (Some(Have::Strokes), Shape::Strokes)
        );
        assert_eq!(said(&found), ["C3 attack, layer 1", "C3 release, layer 2"]);
        let marks: Vec<Marks> = (found.marks.iter())
            .map(|value| crate::document::wav::detected_marks(value.as_deref().unwrap()).unwrap())
            .collect();
        assert_eq!(
            marks[0].regions,
            [wav::Region {
                start: 0,
                frames: frames(&looped),
                label: "048-b0-l00".into()
            }]
        );
        assert_eq!(
            marks[0].loops,
            [wav::Loop::forward(30_000, 60_000)],
            "its loop kept"
        );
        assert_eq!(marks[1].regions[0].label, "048-b2-l01");
        assert_eq!(marks[1].regions[0].frames, frames(&release));
        assert!(marks[1].loops.is_empty());
    }

    #[test]
    fn a_wav_that_does_not_read_is_a_red_row_and_stops_create() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Broken.wav", b"RIFF\0\0\0\0WAVE".to_vec()),
        ]);
        let found = super::found(&files, Some(Have::PerNote), &Progress::default());
        assert!(found.rows[1].bad, "{:?}", found.rows);
        assert!(found.rows[1].said.starts_with("did not read: "));
        assert!(found.refused.is_some());
    }

    /// Add WAVs… adds to the pick, from any folder, and the set is read again with them.
    #[test]
    fn more_wavs_join_the_pick_and_the_set_is_read_again() {
        let mut setup = Setup::of(picked(&[("a/Grand-01.wav", take(&[(48, -6.0)]))])).unwrap();
        setup.found = Some(super::found(&setup.files, None, &Progress::default()));
        setup.add(picked(&[("b/Grand-02.wav", take(&[(50, -6.0)]))]));
        let names: Vec<&str> = setup.files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["a/Grand-01.wav", "b/Grand-02.wav"]);
        assert!(setup.found.is_none(), "read again");
    }

    #[test]
    fn create_copies_the_wavs_marked_into_a_folder_that_is_the_project() {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut folders = Folders::default();
        let mut log = Log::default();
        let one = take(&[(48, -6.0)]);
        let two = take(&[(48, -24.0)]);
        let three = take(&[(55, -6.0)]);
        let files = picked(&[
            ("Grand-03.wav", three.clone()),
            ("Grand-02.wav", two.clone()),
            ("Grand-01.wav", one.clone()),
        ]);
        let mut setup = Setup::of(files).unwrap();
        assert_eq!(setup.name, "Grand");
        setup.kind = Kind::Upright;
        setup.found = Some(super::found(&setup.files, None, &Progress::default()));
        assert_eq!(setup.refusal(), None);
        let made = setup.make(&mut workspace, &mut folders, &mut log).unwrap();

        let dir = LibPath::parse("Grand").unwrap();
        assert_eq!(folders.id_of(&dir), Some(made), "a folder of its own");
        let mut filed: Vec<(String, Vec<u8>)> = (workspace.listed())
            .filter(|entity| entity.path.as_ref().is_some_and(|at| at.parent() == dir))
            .map(|entity| (entity.name.clone(), entity.bytes.to_vec()))
            .collect();
        filed.sort();
        let names: Vec<&str> = filed.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            ["Grand-01.wav", "Grand-02.wav", "Grand-03.wav"],
            "the WAVs and no project file: the folder is the project"
        );
        for ((_, copy), original) in filed.iter().zip([&one, &two, &three]) {
            assert_ne!(copy, original, "the copy carries the marks");
            assert!(crate::document::wav::marks_a_stroke(
                &wav::read_marks(copy).unwrap()
            ));
            assert_eq!(
                wav::read_settings(copy).unwrap().shape,
                Some(drawbar_format::take::folder::SetShape::PerNote),
                "the shape line makes the folder a set"
            );
            let kind = wav::read_settings(copy).unwrap().kind;
            assert_eq!(
                kind.as_deref(),
                Some(Kind::Upright.word()),
                "the set's category"
            );
            let (a, b) = (wav::read(copy).unwrap(), wav::read(original).unwrap());
            assert_eq!(a.samples, b.samples, "and the same audio");
        }

        let again = setup.make(&mut workspace, &mut folders, &mut log).unwrap();
        assert_eq!(
            folders.path_of(again),
            Some(&LibPath::parse("Grand 2").unwrap()),
            "a second project of one name gets a folder of its own"
        );
    }

    /// ⚠️ A quiet take the default limit leaves out is found by Detect run again with a
    /// lower limit, as the take editor's limit beside Detect sets it.
    #[test]
    fn detect_with_a_lower_limit_finds_a_take_the_default_left_out() {
        let files = picked(&[
            ("Organ-01.wav", take(&[(48, -6.0)])),
            ("Organ-02.wav", take(&[(55, -70.0)])),
        ]);
        let mut options = PlanOptions::new(Vec::new(), None);
        let strict = detect_set(&files, Shape::PerNote, &options).unwrap();
        assert!(strict.marks[0].is_some());
        assert!(strict.marks[1].is_none(), "too quiet at the default limit");
        options.min_snr_db = 20.0;
        let lenient = detect_set(&files, Shape::PerNote, &options).unwrap();
        assert!(lenient.marks[1].is_some(), "found under a lower limit");
    }

    /// Detect on ranges that share a note is refused, naming the two recordings, as
    /// the dialog refuses them.
    #[test]
    fn detect_on_ranges_that_share_a_note_is_refused_by_name() {
        let low = take(&[(48, -6.0), (48, -24.0), (50, -6.0), (50, -24.0)]);
        let over = take(&[(50, -6.0), (50, -24.0), (60, -6.0), (60, -24.0)]);
        let files = picked(&[("Low.wav", low.clone()), ("Over.wav", over)]);
        let options = PlanOptions::new(Vec::new(), None);
        let why = detect_set(&files, Shape::PerRange, &options).unwrap_err();
        assert_eq!(
            why,
            "Low.wav and Over.wav both play D3; a range's notes are its own"
        );

        let high = take(&[(60, -6.0), (60, -24.0)]);
        let files = picked(&[("Low.wav", low), ("High.wav", high)]);
        let found = detect_set(&files, Shape::PerRange, &options).unwrap();
        assert!(found.marks.iter().all(Option::is_some));
        assert_eq!((found.found.kept, found.found.notes), (6, 3));
    }

    #[test]
    fn two_picks_of_one_name_are_copied_under_two() {
        let files = vec![
            ("a/Grand.wav".to_string(), Vec::new()),
            ("b/Grand.wav".to_string(), Vec::new()),
        ];
        let leaves = leaves(&files);
        assert_eq!(leaves[0], "Grand.wav");
        assert_ne!(leaves[0], leaves[1]);
    }
}
