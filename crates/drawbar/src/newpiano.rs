//! New ▸ Piano from recordings…: a sheet the WAVs are chosen or dropped into, read in
//! the background, a row saying what was found in each, and Create, which copies them
//! into a new folder, the session the library is built from.
//!
//! One WAV is one recording of the whole instrument. Several are one of three shapes,
//! drawbar's guess preselected: a few recordings (layers or ranges, told apart by their
//! notes), one recording per note struck, or finished strokes. The rows report, and set
//! the note of each recording of one note; the rest is fixed in the session's tab.
//!
//! ⚠️ The originals are never written. Each copy carries the marks the dialog found, so the
//! session opens on them. A WAV left unmarked is copied without the strokes it marked, so a
//! build leaves it out; a finished stroke that marks its own keeps them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use drawbar_format::formats::npno::encode::{parse_stroke_name, Kind, LayerTag, Stem};
use drawbar_format::formats::npno::Bank;
use drawbar_format::note;
use drawbar_format::take;
use drawbar_format::take::detect::{Floor, Hit};
use drawbar_format::take::folder;
use drawbar_format::take::layers::Placed;
use drawbar_format::take::plan::{self, Fate, Plan, PlanOptions};
use drawbar_format::take::set;
use drawbar_format::wav::{self, Marks};
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::app::warn;
use crate::document::note_field;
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

    /// The choice's words and its hover hint.
    fn said(self) -> (&'static str, &'static str) {
        match self {
            Have::Few => (
                "Layers or key ranges",
                "a few takes of many notes: every note at one level, or some of the keys at \
                 every level",
            ),
            Have::PerNote => (
                "One note per WAV",
                "each WAV holds one note, struck once; its level sets its layer",
            ),
            Have::Strokes => (
                "Finished strokes",
                "cut and looped, named like 060-b0-l00.wav; kept as they are",
            ),
        }
    }
}

/// The options one recording per note is planned with, a hit less than `min_snr_db`
/// over the noise left out.
pub(crate) fn per_note_options(min_snr_db: f64) -> PlanOptions {
    let mut options = PlanOptions::new(Vec::new(), None);
    options.min_snr_db = min_snr_db;
    // ⚠️ With one WAV per note, every WAV with a hit is a layer of its note: one near
    // another's level may still differ in tone, as another stop or microphone does.
    options.min_layer_gap_db = 0.0;
    options
}

pub const MENU_ITEM: &str = "Piano from recordings…";
pub const MENU_HINT: &str = "copies WAVs into a new folder, a session to build a library from";
const UNMARKED: &str = "left unmarked";

/// What the recordings are, as **New ▸ Piano from recordings…** asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shape {
    /// One recording of the whole instrument.
    Take,
    /// A few recordings, each playing every note once at one level, which ranks them.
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

/// The sheet's WAVs, while it is open.
pub struct Setup {
    /// Which sheet this is: a pick answers only the sheet that asked for it.
    token: u64,
    /// The session's name: the first WAV's, until the user types one.
    pub name: String,
    /// The category every copy is made as: the first WAV's where it states one, until
    /// another is chosen.
    kind: Kind,
    /// Whether every copy's held notes decay from note-on as its category's do: as the
    /// first WAV states, until Don't decay long notes is changed.
    decays: bool,
    /// Skip hits: a hit this many dB or less over the noise is left out of the read.
    limit: f64,
    /// The Skip hits the read in flight or last answered was given.
    read_limit: f64,
    files: Vec<(String, Vec<u8>)>,
    /// What the user has, once drawbar has guessed it or the user chose. None for one WAV.
    have: Option<Have>,
    /// The note the user set each WAV of one note per WAV to, where they set one.
    pins: Vec<Option<u8>>,
    /// The notes the read in flight or last answered was given.
    read_with: Vec<Option<u8>>,
    /// What is known of each WAV as one note, so a read plans only what changed.
    known: Vec<Option<Known>>,
    job: Option<Job<Found>>,
    /// The files a note set in the dialog placed again, planned again as their layers.
    replanning: Option<Job<Replanned>>,
    found: Option<Found>,
    /// Counts the changes to the WAVs or the choice that make what was read stale.
    edition: u64,
    /// The edition the read or placing in flight was started at: an answer to an older
    /// one is let go, and the set is read again.
    asked: u64,
}

impl Setup {
    /// The sheet with no WAVs yet, told apart from other sheets by `token`.
    pub fn new(token: u64) -> Setup {
        Setup {
            token,
            name: String::new(),
            kind: Kind::default(),
            decays: true,
            limit: plan::MIN_SNR_DB,
            read_limit: plan::MIN_SNR_DB,
            files: Vec::new(),
            have: None,
            pins: Vec::new(),
            read_with: Vec::new(),
            known: Vec::new(),
            job: None,
            replanning: None,
            found: None,
            edition: 0,
            asked: 0,
        }
    }

    /// Which sheet this is.
    pub fn token(&self) -> u64 {
        self.token
    }

    /// Whether any WAV is in the sheet.
    pub fn has_wavs(&self) -> bool {
        !self.files.is_empty()
    }

    /// Add `files`, from any folder, and read the set again from the next frame. The
    /// first WAVs added name the session, unless the user named it, and give their
    /// category and whether held notes decay where they state them.
    pub fn add(&mut self, files: Vec<(String, Vec<u8>)>) {
        let Some((first, bytes)) = files.first() else {
            return;
        };
        if self.files.is_empty() {
            self.read_limit = self.limit;
            if self.name.trim().is_empty() {
                self.name = session_name(first);
            }
            let stated = wav::read_settings(bytes).unwrap_or_default();
            let kind = stated.kind.as_deref().and_then(Kind::from_word);
            self.kind = kind.unwrap_or(self.kind);
            self.decays = stated.decays.unwrap_or(self.decays);
        }
        self.pins.extend(files.iter().map(|_| None));
        self.known.extend(files.iter().map(|_| None));
        self.files.extend(files);
        self.forget();
    }

    /// Leave the WAV at `at` out, and read the rest again.
    fn remove(&mut self, at: usize) {
        if at >= self.files.len() {
            return;
        }
        self.files.remove(at);
        self.pins.remove(at);
        self.known.remove(at);
        if self.files.len() < 2 {
            self.have = None;
        }
        self.forget();
    }

    /// Drop what was read, so the set is read again once the read or placing in flight
    /// answers.
    ///
    /// ⚠️ The job in flight is let go only when it answers: a dropped job still runs to its
    /// end on desktop, holding its own copy of every WAV.
    fn forget(&mut self) {
        self.read_with = self.pins.clone();
        self.edition = self.edition.wrapping_add(1);
        self.found = None;
    }

    /// Start reading the files for the current choice, unless a read or placing is in
    /// flight or there is nothing to read.
    fn read(&mut self, ctx: &egui::Context) {
        if self.job.is_some() || self.replanning.is_some() || self.files.is_empty() {
            return;
        }
        self.asked = self.edition;
        let files = (self.files.iter())
            .map(|(path, bytes)| (path.clone(), wire::Handed::new(bytes.clone())))
            .collect();
        let have = match self.files.len() {
            1 => None,
            _ => self.have,
        };
        self.read_with = self.pins.clone();
        let read = ReadSet {
            files,
            have,
            pins: self.pins.clone(),
            limit: self.read_limit,
            known: self.known.clone(),
        };
        self.job = Some(work::hand(ctx, read));
    }

    /// Place the set again from what the read knows of each file where the notes set
    /// changed, as of one note per file, and plan again only the files whose place
    /// changed. Say whether it could, or the set must be read again.
    fn replace(&mut self, ctx: &egui::Context) -> bool {
        let Some(found) = self.found.as_mut() else {
            return false;
        };
        if found.shape != Shape::PerNote || found.known.len() != self.files.len() {
            return false;
        }
        let names: Vec<&str> = self.files.iter().map(|(path, _)| path.as_str()).collect();
        let options = per_note_options(self.read_limit);
        let proposed = proposed(&self.files);
        let struck = |pins: &[Option<u8>]| -> Vec<Option<Hit>> {
            (found.known.iter().zip(pins))
                .map(|(known, pin)| known.as_ref()?.struck(pin.is_some()))
                .collect()
        };
        let place = |pins: &[Option<u8>]| {
            let notes: Vec<Option<u8>> = (pins.iter().zip(&proposed))
                .map(|(pin, named)| pin.or(*named))
                .collect();
            set::place_notes(struck(pins), &names, &notes, &options)
        };
        let (before, after) = (place(&self.read_with), place(&self.pins));
        // A set whose names give a note no layer values is refused by a read, and read again.
        let (Ok(values), Ok(_)) = (
            set::named_values(&names, &after),
            set::named_values(&names, &before),
        ) else {
            return false;
        };
        let struck = struck(&self.pins);
        let mut files = Vec::new();
        for (at, (was, now)) in before.iter().zip(&after).enumerate() {
            let Some(known) = found.known[at].as_ref().filter(|_| was != now) else {
                continue;
            };
            found.marks[at] = None;
            found.notes[at] = unmarked_note(Some(known), &self.files[at].0);
            let Some(now) = now else {
                found.rows[at] = unplaced_row(known);
                continue;
            };
            found.rows[at] = placed_row(now, struck[at].as_ref(), &self.files);
            let pinned = self.pins[at].is_some();
            if let (Placed::Layer { note, layer, of }, Some(layered)) =
                (now, set::layer_options(&options, Some(now), pinned))
            {
                let (path, bytes) = &self.files[at];
                let bytes = wire::Handed::new(bytes.clone());
                let limit = layered.min_snr_db;
                let layer = (*note, *layer, *of);
                files.push((at, path.clone(), bytes, layer, limit, values[at]));
            }
        }
        self.read_with = self.pins.clone();
        if !files.is_empty() {
            self.asked = self.edition;
            self.replanning = Some(work::hand(ctx, Replan { files }));
        }
        true
    }

    /// Read the set where nothing is read yet or Skip hits changed, every WAV anew where it
    /// did, or place it again where a note set changed, once nothing is `held` and the read
    /// or placing in flight has answered; and say whether the set is read and nothing is
    /// read or placed again, as Create waits for.
    fn settled(&mut self, ctx: &egui::Context, held: bool) -> bool {
        let idle = |setup: &Setup| !held && setup.job.is_none() && setup.replanning.is_none();
        if self.limit != self.read_limit && idle(self) {
            self.read_limit = self.limit;
            self.known.fill(None);
            self.read(ctx);
        }
        if self.found.is_none() && idle(self) {
            self.read(ctx);
        }
        if self.pins != self.read_with && idle(self) && !self.replace(ctx) {
            self.read(ctx);
        }
        self.is_read() && self.replanning.is_none() && self.job.is_none()
    }

    /// The note the WAV at `at` is shown as: the one set, else the one found or its name
    /// proposes. None where none is.
    fn shown_note(&self, at: usize) -> Option<u8> {
        let found = self.found.as_ref();
        let row = found.and_then(|found| found.rows.get(at));
        let proposed = found.and_then(|found| found.notes.get(at).copied()?);
        self.pins[at].or(row.and_then(|row| row.note)).or(proposed)
    }

    /// Read the set again as `have`, every note set let go.
    fn choose(&mut self, have: Have) {
        self.have = Some(have);
        self.pins = vec![None; self.files.len()];
        self.forget();
    }

    /// Whether the set is read as it stands now: no note or Skip hits changed since, which
    /// Create needs, as a click on it would read the set again instead.
    fn is_read(&self) -> bool {
        let read = self.pins == self.read_with && self.limit == self.read_limit;
        self.found.is_some() && read
    }

    /// Take the read's or placing's answer once it is in, unless the WAVs or the choice
    /// changed since it was asked for.
    fn follow(&mut self) {
        let current = self.asked == self.edition;
        if let Some(job) = self.replanning.take() {
            match job.poll() {
                work::Answer::Running => self.replanning = Some(job),
                work::Answer::Answered(replanned) => {
                    if let Some(found) = self.found.as_mut().filter(|_| current) {
                        found.replanned(replanned);
                    }
                }
                work::Answer::Died => {
                    if let Some(found) = self.found.as_mut().filter(|_| current) {
                        found.refused = Some(job.died("placing the WAVs again"));
                    }
                }
            }
        }
        let Some(job) = self.job.take() else { return };
        let found = match job.poll() {
            work::Answer::Running => {
                self.job = Some(job);
                return;
            }
            work::Answer::Answered(found) => found,
            work::Answer::Died => Found::refused(self.files.len(), job.died("reading the WAVs")),
        };
        if !current {
            return;
        }
        if self.files.len() > 1 && self.have.is_none() {
            self.have = found.have;
        }
        if found.known.len() == self.files.len() {
            self.known = found.known.clone();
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
            return Some("the session needs a name".to_string());
        }
        None
    }

    /// The session's shape, as what was found says.
    fn shape(&self) -> Option<Shape> {
        self.found.as_ref().map(|found| found.shape)
    }

    /// Copy the WAVs, with what was found marked in each copy and the session's shape,
    /// category and decay stated in it, into a new folder in the library's root named
    /// after the session, and give the folder's id: the folder is the session.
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
            let copy = match (marks, shape) {
                (Some(value), _) => {
                    let marks = crate::document::wav::detected_marks(value)?;
                    wav::with_marks(bytes, &marks).map_err(error)?
                }
                // Left out of the set: a stroke it marked before would still build.
                (None, Shape::Take | Shape::PerLayer | Shape::PerRange | Shape::PerNote) => {
                    let mut held = wav::read_marks(bytes).map_err(error)?;
                    match crate::document::wav::marks_a_stroke(&held) {
                        false => bytes.clone(),
                        true => {
                            let stroke = crate::document::wav::names_a_stroke;
                            held.regions.retain(|region| !stroke(&region.label));
                            wav::with_marks(bytes, &held).map_err(error)?
                        }
                    }
                }
                // A finished stroke's own marks stand.
                (None, Shape::Strokes) => bytes.clone(),
            };
            // The shape line makes the folder a session of its WAVs, and the
            // category and decay are the session's, chosen once.
            let mut settings = wav::Settings {
                shape: Some(shape.into()),
                kind: Some(self.kind.word().to_string()),
                decays: Some(self.decays),
                ..wav::read_settings(&copy).map_err(error)?
            };
            settings.set_floor((shape == Shape::PerNote).then_some(Floor::OneNote));
            copies.push(wav::with_settings(&copy, &settings).map_err(error)?);
        }
        let name = names::portable(self.name.trim());
        let root = LibPath::root();
        let folder = folders.free(&root, &name, workspace);
        folders
            .named_or_made(&root, &folder, workspace)
            .ok_or_else(|| format!("“{folder}” is taken"))?;
        let dir = root.join(&folder);
        let count = copies.len();
        for (leaf, copy) in leaves.into_iter().zip(copies) {
            let wav = workspace.ingest(leaf.clone(), Origin::Fresh, copy, &mut Log::default());
            workspace.place(wav, dir.join(&leaf));
        }
        log.say(format!("{folder}: {count} WAVs"));
        folders
            .id_of(&dir)
            .ok_or_else(|| format!("“{folder}” was not made"))
    }
}

/// A session's starting name: the first WAV's stem, a stroke suffix, a trailing note and
/// the take numbers after it, or trailing numbers dropped, so `Grand-060-b0-l00.wav`,
/// `Grand-C3.wav`, `Grand_060_C4_2.wav` and `Grand-01.wav` start as `Grand`.
pub(crate) fn session_name(path: &str) -> String {
    let leaf = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem);
    let stem = match parse_stroke_name(stem, Stem::Any) {
        Some(_) => stem.rsplitn(4, '-').nth(3).unwrap_or_default(),
        None => folder::before_trailing_note(leaf).unwrap_or(stem),
    };
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit() || "-_ ".contains(c));
    let stem = stem.trim();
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
    /// The note the user set each file of one note per file to, where they set one.
    pins: Vec<Option<u8>>,
    /// Skip hits, in dB over the noise.
    limit: f64,
    /// What an earlier read at this limit knew of each file as one note.
    known: Vec<Option<Known>>,
}

/// What a read found of a file planned as one note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Known {
    /// Its loudest hit, and the note that is planned as.
    loudest: Option<(crate::detecting::Struck, Option<u8>)>,
    /// How far over the noise that hit stood, where that is too little.
    quiet: Option<f64>,
    layer: Option<KnownLayer>,
}

/// A file's marks planned as the layer `(note, layer, of)` it was placed as.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct KnownLayer {
    placed: (u8, usize, usize),
    /// The value its name gave the layer, as [`set::named_values`] does.
    value: Option<u8>,
    /// The Skip hits it was planned at.
    limit: f64,
    marks: Option<String>,
}

impl Known {
    fn of(plan: &Plan) -> Known {
        Known {
            loudest: set::loudest(plan).map(|p| (crate::detecting::Struck::of(&p.hit), p.note)),
            quiet: set::too_quiet(plan),
            layer: None,
        }
    }

    /// The hit the set places it by, as [`set::placing_hit`] says.
    fn struck(&self, pinned: bool) -> Option<Hit> {
        let loudest = self.loudest.map(|(hit, _)| hit.hit());
        set::placing_hit(loudest.as_ref(), self.quiet.is_some(), pinned)
    }
}

impl From<ReadSet> for Task {
    fn from(work: ReadSet) -> Task {
        Task::ReadSet(work)
    }
}

/// The files of one note per file whose place a note set in the dialog changed, each by
/// its place in the pick, planned again as the layer `(note, layer, of)` it now is.
#[derive(Serialize, Deserialize)]
pub struct Replan {
    files: Vec<Replaced>,
}

/// A file placed again: its place in the pick, its name and bytes, its new layer, the
/// Skip hits it is planned at, in dB over the noise, and the layer value its name states.
type Replaced = (
    usize,
    String,
    wire::Handed,
    (u8, usize, usize),
    f64,
    Option<u8>,
);

/// Each file planned again, by its place in the pick: its marks, or why it did not read.
type Replanned = Vec<(usize, Result<Option<String>, String>)>;

impl From<Replan> for Task {
    fn from(work: Replan) -> Task {
        Task::Replan(work)
    }
}

impl Work for Replan {
    type Answer = Replanned;

    fn run(self, _: &Progress) -> Replanned {
        (self.files.into_iter())
            .map(|(at, path, bytes, (note, layer, of), limit, value)| {
                let files = [(path, bytes.into_inner().unwrap_or_default())];
                let placed = Placed::Layer { note, layer, of };
                let options = per_note_options(limit);
                let options = set::as_layer(&options, Some(&placed)).unwrap_or(options);
                let replanned = read_mono(&files, 0).map(|(mono, rate)| {
                    marks_of(&set::valued(plan::plan(&mono, rate, &options), value))
                });
                (at, replanned)
            })
            .collect()
    }
}

/// What the read found: a row per file, the marks each copy gets, and the shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// What several WAVs were guessed or chosen to be. None for one.
    pub have: Option<Have>,
    pub shape: Shape,
    pub rows: Vec<Row>,
    /// Each copy's marks, as a `detect` set's value, or none where it is copied as is: of
    /// one note per file, with its regions dropped.
    pub marks: Vec<Option<String>>,
    /// Why the set cannot be made, where it cannot.
    pub refused: Option<String>,
    /// The note found in each file left unmarked, where one was: its loudest hit's, or
    /// the one its name states.
    pub notes: Vec<Option<u8>>,
    /// Of one note per file, what is known of each, for the next read, and from which a
    /// note set in the dialog places the set again.
    #[serde(default)]
    known: Vec<Option<Known>>,
}

impl Found {
    /// Take each WAV planned again: its marks, or a row saying it did not read, which
    /// stops Create.
    fn replanned(&mut self, replanned: Replanned) {
        for (at, marks) in replanned {
            match marks {
                Ok(marks) => self.marks[at] = marks,
                Err(why) => self.rows[at] = unread(&why),
            }
        }
        if self.refused.is_none() {
            self.refused = unread_refusal(&self.rows);
        }
    }

    fn refused(count: usize, why: String) -> Found {
        Found {
            have: None,
            shape: Shape::Take,
            rows: vec![Row::good(String::new()); count],
            marks: vec![None; count],
            refused: Some(why),
            notes: vec![None; count],
            known: Vec::new(),
        }
    }
}

/// One file's row: what was found in it, and whether that stops the session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub said: String,
    pub bad: bool,
    /// Whether its hit stood too little over the noise to be kept, so it is copied in
    /// unmarked.
    #[serde(default)]
    pub quiet: bool,
    /// Of a file of one note, the note it is placed as, which the user may set.
    #[serde(default)]
    pub note: Option<u8>,
    /// Of a file of one note, the note its pitch reads, where that is not `note`.
    #[serde(default)]
    pub heard: Option<u8>,
    /// Of a file of one note, whether it strikes a hit, so its note may be set.
    #[serde(default)]
    pub settable: bool,
}

impl Row {
    fn good(said: String) -> Row {
        Row {
            said,
            bad: false,
            quiet: false,
            note: None,
            heard: None,
            settable: false,
        }
    }

    /// The row of a file whose loudest hit stood `over_db` over the noise, too little.
    fn quiet(over_db: f64) -> Row {
        Row {
            said: format!("too quiet, only {over_db:.0} dB over noise: {UNMARKED}"),
            quiet: true,
            ..Row::good(String::new())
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

/// The line beside Create: how many WAVs, and how many of them were too quiet to mark.
fn summary_said(wavs: usize, quiet: usize) -> String {
    let wavs = match wavs {
        1 => "1 WAV".to_string(),
        n => format!("{n} WAVs"),
    };
    match quiet {
        0 => wavs,
        n => format!("{wavs}, {n} too quiet for Skip hits"),
    }
}

impl Work for ReadSet {
    type Answer = Found;

    fn run(self, progress: &Progress) -> Found {
        let files: Vec<(String, Vec<u8>)> = (self.files.into_iter())
            .map(|(path, bytes)| (path, bytes.into_inner().unwrap_or_default()))
            .collect();
        found_from(
            &files,
            self.have,
            &self.pins,
            self.limit,
            &self.known,
            progress,
        )
    }
}

/// What Detect found in a session's recordings: each one's new marks, as a `detect`
/// set's value, or none where it is left unmarked, and what became of the hits of all
/// of them, as Detect on one take counts them. `found.value` is empty.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetDetected {
    pub marks: Vec<Option<String>>,
    pub found: crate::work::Detected,
}

/// `files`, a session's recordings, planned as a set of `shape` for Detect, all at once.
/// Refused where one does not read or two ranges play one note.
///
/// [`crate::detecting`] plans a set a batch at a time and must find what this does.
#[cfg(test)]
pub(crate) fn detect_set(
    files: &[(String, Vec<u8>)],
    shape: Shape,
    options: &PlanOptions,
) -> Result<SetDetected, String> {
    let (planned, marks) = match shape {
        Shape::PerNote => {
            // Only stroke names place the set here, as Detect reads them.
            let mut names: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
            if set::named_strokes(&names).is_none() {
                names.clear();
            }
            let planned = set::per_note(files.len(), options, &names, |i| read_mono(files, i))
                .map_err(|why| why.to_string())?;
            let marks = placed_marks(files, &planned);
            (
                planned.into_iter().map(|p| p.map(|p| p.plan)).collect(),
                marks,
            )
        }
        _ => {
            let count = files.len();
            let planned = match shape {
                Shape::PerLayer => planned(files, &|| (), |i| set::of_layers(options, i, count)),
                _ => planned(files, &|| (), |_| options.clone()),
            };
            let marks = marks_each(&planned);
            (planned, marks)
        }
    };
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
    let keyoff = |at: usize| (shape == Shape::PerNote).then(|| set::named_release(&files[at].0));
    let (mut kept, mut too_quiet, mut notes) = (0, 0, BTreeSet::new());
    for (at, (plan, marked)) in planned.iter().zip(&marks).enumerate() {
        let Ok(plan) = plan else { continue };
        if let Some(Some((root, _))) = keyoff(at) {
            if marked.is_some() {
                kept += 1;
                notes.insert(root);
            }
            continue;
        }
        let quiet = |p: &&plan::Planned| matches!(p.fate, Fate::TooQuiet { .. });
        too_quiet += plan.hits.iter().filter(quiet).count();
        if marked.is_some() {
            kept += self::kept(plan).len();
            notes.extend(kept_notes(plan));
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

/// Counts a set's WAVs as they are read, each read `passes` times: "23 of 200 WAVs
/// processed".
struct Counted<'a> {
    progress: &'a Progress,
    wavs: usize,
    /// Until the shape is known, the most any shape reads each WAV, so the count never
    /// falls once it is.
    passes: AtomicUsize,
    reads: std::sync::Mutex<usize>,
}

impl Counted<'_> {
    /// Count a WAV read once more, and say how many are done.
    fn read(&self) {
        self.count(1);
    }

    /// Each WAV is read `passes` times in all, and say how many are done.
    fn read_each(&self, passes: usize) {
        self.passes.store(passes, Ordering::Relaxed);
        self.count(0);
    }

    fn count(&self, more: usize) {
        // Said under the lock, so threads reading at once never say a lower count last.
        let Ok(mut reads) = self.reads.lock() else {
            return;
        };
        *reads += more;
        let passes = self.passes.load(Ordering::Relaxed);
        let done = (*reads / passes.max(1)).min(self.wavs);
        self.progress
            .say(format!("{done} of {} WAVs processed", self.wavs));
    }
}

/// How many times each WAV of a set of `shape` is read, once more where each is first
/// read `alone`.
fn passes(shape: Shape, alone: bool) -> usize {
    let placed = match shape {
        Shape::PerNote => 2,
        Shape::PerLayer => 1,
        Shape::Take | Shape::PerRange | Shape::Strokes => 0,
    };
    usize::from(alone) + placed
}

/// How many of `files` are planned at once, as [`take::at_once`] says.
fn at_once(files: &[(String, Vec<u8>)]) -> usize {
    at_once_of(files.iter().map(|(_, bytes)| bytes.as_slice()))
}

/// How many of `wavs` are planned at once, as [`take::at_once`] says of the longest and
/// the fastest, read from their heads: a WAV whose head does not read counts as none.
pub(crate) fn at_once_of<'a>(wavs: impl IntoIterator<Item = &'a [u8]>) -> usize {
    let (frames, rate) = (wavs.into_iter())
        .filter_map(|bytes| wav::layout(bytes).ok())
        .fold((0, 0), |(frames, rate), layout| {
            (frames.max(layout.frames()), rate.max(layout.format.rate))
        });
    take::at_once(frames, rate)
}

/// The mono sum and rate of the file at `i`, as the planners read a take.
fn read_mono(files: &[(String, Vec<u8>)], i: usize) -> Result<(Vec<f64>, u32), String> {
    if let Some(why) = crate::document::wav::web_refusal(files[i].1.len()) {
        return Err(why);
    }
    let audio = wav::read(&files[i].1).map_err(|e| e.to_string())?;
    Ok((plan::mono(&audio), audio.rate))
}

/// Each of `files` planned with the `options` of its place, up to [`at_once`] at a time.
/// `reading` is called once each file is planned.
///
/// ⚠️ Two ranges playing one note are not refused here: [`clashed`] says so, so the
/// dialog can still show every row.
fn planned(
    files: &[(String, Vec<u8>)],
    reading: &(dyn Fn() + Sync),
    options: impl Fn(usize) -> PlanOptions + Sync,
) -> Vec<Result<Plan, String>> {
    take::each_on(at_once(files), files.len(), |i| {
        let plan = read_mono(files, i).map(|(mono, rate)| plan::plan(&mono, rate, &options(i)));
        reading();
        plan
    })
}

/// Why ranges `planned` from `files` cannot be one set, where two play one note: the
/// files named.
pub(crate) fn clashed(
    files: &[(String, Vec<u8>)],
    planned: &[Result<Plan, String>],
) -> Option<(String, [usize; 2])> {
    let notes = (planned.iter().enumerate())
        .filter_map(|(at, plan)| Some((at, kept_notes(plan.as_ref().ok()?))));
    let (note, [a, b]) = shared_note(BTreeMap::new(), notes)?;
    Some((shared_said(&files[a].0, &files[b].0, note), [a, b]))
}

/// Why two ranges cannot be one set: `a` and `b` both play `note`.
pub(crate) fn shared_said(a: &str, b: &str, note: u8) -> String {
    format!(
        "{a} and {b} both play {}; a range's notes are its own",
        note::name(note)
    )
}

/// The marks each of `planned` gets, as a `detect` set's value, or none where it keeps no
/// hit: such a file is left unmarked, where its name or else the end puts it.
fn marks_each(planned: &[Result<Plan, String>]) -> Vec<Option<String>> {
    (planned.iter())
        .map(|plan| marks_of(plan.as_ref().ok()?))
        .collect()
}

/// As [`marks_each`] of `files` of one note each, `planned` as the set places them: one
/// named as a key-off is that key-off over the whole file, and any other not placed as a
/// layer is left unmarked.
#[cfg(test)]
fn placed_marks(
    files: &[(String, Vec<u8>)],
    planned: &[Result<set::Planned, String>],
) -> Vec<Option<String>> {
    (planned.iter().zip(files))
        .map(|(planned, (path, bytes))| match planned.as_ref().ok()? {
            _ if set::named_release(path).is_some() => named_whole(path, bytes),
            set::Planned {
                plan,
                placed: Some(Placed::Layer { .. }),
                ..
            } => marks_of(plan),
            _ => None,
        })
        .collect()
}

/// As [`found_from`], nothing known yet.
#[cfg(test)]
fn found(
    files: &[(String, Vec<u8>)],
    have: Option<Have>,
    pins: &[Option<u8>],
    limit: f64,
    progress: &Progress,
) -> Found {
    found_from(files, have, pins, limit, &[], progress)
}

/// Each file read as `have` says, or as drawbar guesses where it says nothing, a file of
/// one note `pins` sets placed as that note, and what is `known` of one not read again.
fn found_from(
    files: &[(String, Vec<u8>)],
    have: Option<Have>,
    pins: &[Option<u8>],
    limit: f64,
    known: &[Option<Known>],
    progress: &Progress,
) -> Found {
    let mut found = found_each(files, have, pins, limit, known, progress);
    if found.refused.is_none() {
        found.refused = mixed(files);
    }
    found
}

/// Each file read as `have` says, a hit `limit` dB or less over the noise left out,
/// before the set's formats are compared. Of one note per file, the names propose each
/// file's note where they make a series, and `pins` set it.
fn found_each(
    files: &[(String, Vec<u8>)],
    have: Option<Have>,
    pins: &[Option<u8>],
    limit: f64,
    known: &[Option<Known>],
    progress: &Progress,
) -> Found {
    let count = files.len();
    let mut options = PlanOptions::new(Vec::new(), None);
    options.min_snr_db = limit;
    let is_stroke = |i: usize| {
        let (path, bytes) = &files[i];
        folder::named_stroke(path).is_some()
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
    let counted = Counted {
        progress,
        wavs: count,
        passes: passes(Shape::PerNote, needed).into(),
        reads: std::sync::Mutex::new(0),
    };
    let alone: Vec<Result<Plan, String>> = match needed {
        true => planned(files, &|| counted.read(), |_| options.clone()),
        false => Vec::new(),
    };
    let have = match count {
        1 => None,
        _ => Some(have.unwrap_or_else(|| guess(strokes, &alone))),
    };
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
            // A stroke that marks a region already is copied as it is.
            let marks = (files.iter())
                .map(|(path, bytes)| match wav::read_marks(bytes) {
                    Ok(held) if held.regions.is_empty() => named_whole(path, bytes),
                    _ => None,
                })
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
    counted.read_each(passes(shape, needed));
    let reading = || counted.read();
    if shape == Shape::PerNote {
        return one_each(files, have, pins, limit, known, &reading);
    }
    let layers = match shape {
        Shape::PerLayer => {
            let level = |plan: &Result<Plan, String>| crate::detecting::level(plan.as_ref().ok()?);
            crate::detecting::by_level(&alone.iter().map(level).collect::<Vec<_>>())
        }
        _ => vec![None; count],
    };
    let of = layers.iter().flatten().count();
    let layer = |i: usize| layers[i].map(|layer| (layer, of));
    let planned = match shape {
        Shape::PerLayer => planned(files, &reading, |i| match layer(i) {
            Some((layer, of)) => set::of_layers(&options, layer, of),
            None => options.clone(),
        }),
        _ => alone,
    };
    let rows = (planned.iter().enumerate())
        .map(|(i, planned)| match planned {
            Err(why) => unread(why),
            Ok(plan) => taken(plan, layer(i)),
        })
        .collect();
    let mut found = made(have, shape, rows, marks_each(&planned));
    found.notes = (planned.iter().zip(&found.marks).zip(files))
        .map(|((plan, marks), (path, _))| match marks {
            Some(_) => None,
            None => (plan.as_ref().ok())
                .and_then(|plan| set::loudest(plan)?.note)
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
pub(crate) fn first_differing(formats: &[(&str, u32, u16)]) -> Option<String> {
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
        "{other} is {at} Hz {}, but {first} is {rate} Hz {}; a session needs one rate and \
         channel count.",
        said(*with),
        said(*channels)
    ))
}

/// The marks a finished stroke gets from its name: one region over the whole file, named
/// as the stroke the file's name states (`060-b0-v00`), and the loops it holds kept.
/// None where its name states no stroke.
///
/// ⚠️ A finished stroke is never searched for hits: it is the stroke its name says, as
/// New ▸ Piano from recordings… builds it.
pub(crate) fn named_whole(path: &str, bytes: &[u8]) -> Option<String> {
    let (root, bank, layer) = folder::named_stroke(path)?;
    let held = wav::read_marks(bytes).ok()?;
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

/// The note each of `files` proposes by its name, where every one's name states a note:
/// a series of note names, which pitch misreads at the ends.
fn proposed(files: &[(String, Vec<u8>)]) -> Vec<Option<u8>> {
    let names: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    folder::proposed_notes(&names)
}

/// The row of a WAV that did not read.
fn unread(why: &str) -> Row {
    Row {
        bad: true,
        ..Row::good(format!("did not read: {why}"))
    }
}

/// Why `rows` cannot be made, where one did not read.
fn unread_refusal(rows: &[Row]) -> Option<String> {
    (rows.iter().any(|row| row.bad)).then(|| "a WAV did not read: leave it out".to_string())
}

/// The answer over `rows`, refused where a row is.
fn made(have: Option<Have>, shape: Shape, rows: Vec<Row>, marks: Vec<Option<String>>) -> Found {
    let refused = unread_refusal(&rows);
    let notes = vec![None; rows.len()];
    Found {
        have,
        shape,
        rows,
        marks,
        refused,
        notes,
        known: Vec::new(),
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

/// The first note two ranges both play, of each range's `notes` by its place, and which
/// two: a note `held` names is the range's at that place already.
pub(crate) fn shared_note(
    mut held: BTreeMap<u8, usize>,
    notes: impl IntoIterator<Item = (usize, BTreeSet<u8>)>,
) -> Option<(u8, [usize; 2])> {
    for (at, notes) in notes {
        for note in notes {
            match held.get(&note) {
                Some(&first) if first != at => return Some((note, [first, at])),
                _ => _ = held.insert(note, at),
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

/// `files` of one note each: each planned on its own for the hit it strikes, placed among
/// the others by that and by the note `pins` sets or its name proposes, then planned again
/// as the layer it is placed as, as [`set::per_note`] does. What is `known` of a file is
/// not planned again. `reading` is called twice for each file, once each pass is done
/// with it.
fn one_each(
    files: &[(String, Vec<u8>)],
    have: Option<Have>,
    pins: &[Option<u8>],
    limit: f64,
    known: &[Option<Known>],
    reading: &(dyn Fn() + Sync),
) -> Found {
    let options = per_note_options(limit);
    let threads = at_once(files);
    let pin = |at: usize| pins.get(at).copied().flatten();
    let alone = |at: usize| match known.get(at) {
        Some(Some(known)) => Ok(known.clone()),
        _ => read_mono(files, at)
            .map(|(mono, rate)| Known::of(&plan::plan(&mono, rate, &set::one_note(&options)))),
    };
    let mut known: Vec<Result<Known, String>> = take::each_on(threads, files.len(), |at| {
        let alone = alone(at);
        reading();
        alone
    });
    let struck: Vec<Option<Hit>> = (known.iter().enumerate())
        .map(|(at, known)| known.as_ref().ok()?.struck(pin(at).is_some()))
        .collect();
    let notes: Vec<Option<u8>> = (proposed(files).into_iter().enumerate())
        .map(|(at, named)| pin(at).or(named))
        .collect();
    let names: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    let placed = set::place_notes(struck.clone(), &names, &notes, &options);
    let (values, clash) = match set::named_values(&names, &placed) {
        Ok(values) => (values, None),
        Err(clash) => (vec![None; files.len()], Some(clash)),
    };
    let layer = |at: usize| {
        let known = known[at].as_ref().ok()?;
        let Some(Placed::Layer { note, layer, of }) = placed[at] else {
            return None;
        };
        let options = set::layer_options(&options, placed[at].as_ref(), pin(at).is_some())?;
        let same = |was: &&KnownLayer| {
            was.placed == (note, layer, of)
                && was.value == values[at]
                && was.limit == options.min_snr_db
        };
        if let Some(was) = known.layer.as_ref().filter(same) {
            return Some(Ok(was.clone()));
        }
        Some(read_mono(files, at).map(|(mono, rate)| KnownLayer {
            placed: (note, layer, of),
            value: values[at],
            limit: options.min_snr_db,
            marks: marks_of(&set::valued(plan::plan(&mono, rate, &options), values[at])),
        }))
    };
    let layers = take::each_on(threads, files.len(), |at| {
        let layer = layer(at);
        reading();
        layer
    });
    for (known, layer) in known.iter_mut().zip(layers) {
        match (known.as_mut(), layer) {
            (Ok(known), Some(Ok(layer))) => known.layer = Some(layer),
            (Ok(known), None) => known.layer = None,
            (Ok(_), Some(Err(why))) => *known = Err(why),
            (Err(_), _) => {}
        }
    }
    let keyoff = |path: &str| set::named_release(path).is_some();
    let rows: Vec<Row> = (known.iter().zip(&placed).zip(&struck).zip(files))
        .map(
            |(((known, placed), struck), (path, bytes))| match (known, placed) {
                (Err(why), _) => unread(why),
                (Ok(_), _) if keyoff(path) => Row::good(stroke_row(path, bytes)),
                (Ok(_), Some(placed)) => placed_row(placed, struck.as_ref(), files),
                (Ok(known), None) => unplaced_row(known),
            },
        )
        .collect();
    let marks: Vec<Option<String>> = (known.iter().zip(files))
        .map(|(known, (path, bytes))| match keyoff(path) {
            true => named_whole(path, bytes),
            false => known.as_ref().ok()?.layer.as_ref()?.marks.clone(),
        })
        .collect();
    let notes = (known.iter().zip(&marks).zip(files))
        .map(|((known, marks), (path, _))| match marks {
            Some(_) => None,
            None => unmarked_note(known.as_ref().ok(), path),
        })
        .collect();
    let mut found = Found {
        notes,
        known: known.into_iter().map(Result::ok).collect(),
        ..made(have, Shape::PerNote, rows, marks)
    };
    if let (None, Some(set::SetError::Layers(clash))) = (&found.refused, &clash) {
        for (row, placed) in found.rows.iter_mut().zip(&placed) {
            if matches!(placed, Some(Placed::Layer { note, .. }) if *note == clash.root) {
                row.bad = true;
            }
        }
        found.refused = Some(set::SetError::Layers(*clash).to_string());
    }
    found
}

/// The note of a one-note file at `path` left unmarked: its loudest hit's, else the one
/// its name states.
fn unmarked_note(known: Option<&Known>, path: &str) -> Option<u8> {
    (known.and_then(|known| known.loudest?.1)).or_else(|| folder::named_note(path))
}

/// The row of a one-note file the set did not place: too quiet, or with no note found.
fn unplaced_row(known: &Known) -> Row {
    match known.quiet {
        Some(over_db) => Row {
            settable: true,
            ..Row::quiet(over_db)
        },
        None => Row::good(format!("no note found: {UNMARKED}")),
    }
}

/// The row of a one-note file the set placed as `placed`, the hit it strikes `struck`.
fn placed_row(placed: &Placed, struck: Option<&Hit>, files: &[(String, Vec<u8>)]) -> Row {
    let unmarked = |what: String| Row::good(format!("{what}: {UNMARKED}"));
    let row = match placed {
        Placed::Layer { note, layer, of } => Row::good(format!(
            "{}, layer {} of {of}",
            note::name(*note),
            layer + 1
        )),
        Placed::Duplicate { note, of } => {
            let other = (files.get(*of)).map_or("", |(path, _)| path.as_str());
            unmarked(format!("{}, same level as {other}", note::name(*note)))
        }
        Placed::Extra { note } => {
            unmarked(format!("{}, more takes than layers", note::name(*note)))
        }
        Placed::NoPitch => unmarked("no note found".to_string()),
    };
    let note = match placed {
        Placed::Layer { note, .. } | Placed::Duplicate { note, .. } | Placed::Extra { note } => {
            Some(*note)
        }
        Placed::NoPitch => None,
    };
    let heard = (struck.and_then(|hit| hit.pitch))
        .map(|pitch| pitch.round().clamp(0.0, 127.0) as u8)
        .filter(|heard| note.is_some_and(|note| note != *heard));
    Row {
        note,
        heard,
        settable: true,
        ..row
    }
}

/// A finished stroke's row: "C4 attack, layer 1", or for a take already marked "marked:
/// 10 notes (C2 – C4) with 3 velocity layers each".
fn stroke_row(path: &str, bytes: &[u8]) -> String {
    if let Some((root, bank, layer)) = folder::named_stroke(path) {
        let layer = match layer {
            LayerTag::Index(n) => format!("layer {}", u16::from(n) + 1),
            LayerTag::Value(n) => format!("layer value {n}"),
        };
        return format!("{} {}, {layer}", note::name(root), bank.name());
    }
    let marks = wav::read_marks(bytes).unwrap_or_default();
    let hits: BTreeSet<(u8, LayerTag)> = crate::detecting::strokes(&marks)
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

/// The width of a row's file name.
const NAME_WIDTH: f32 = 220.0;

/// The width of a row's note.
const NOTE_WIDTH: f32 = 48.0;

/// The width of a row's button that leaves it out, and the scroll bar beside it.
const LEAVE_WIDTH: f32 = 32.0;

/// The height of the list, and of the empty sheet's drop zone.
const LIST_HEIGHT: f32 = 280.0;

/// The New ▸ Piano from recordings… sheet, while one is open, and the session's folder's
/// id once it is made.
pub fn dialog(
    ctx: &egui::Context,
    workspace: &mut Workspace,
    folders: &mut Folders,
    log: &mut Log,
) -> Option<u64> {
    let setup = workspace.piano_setup_mut()?;
    setup.follow();
    let reading = setup.job.is_some() || setup.replanning.is_some();
    let progress = setup.job.as_ref().map(Job::progress).unwrap_or_default();
    let (mut chose, mut removed) = (None, None);
    let (mut make, mut cancel, mut pick, mut editing) = (false, false, false, false);
    egui::Modal::new(egui::Id::new("new_piano_library"))
        .frame(crate::sheet::frame(&ctx.style().visuals))
        .show(ctx, |ui| {
            ui.set_width(crate::sheet::width(ui.ctx(), 680.0));
            crate::sheet::section(ui, |ui| {
                crate::sheet::heading(ui, "Piano from recordings", None);
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut setup.name).desired_width(260.0));
                    ui.add_space(16.0);
                    if let Some(kind) = crate::document::audition::category(ui, setup.kind) {
                        setup.kind = kind;
                    }
                    ui.add_space(16.0);
                    let mut held = !setup.decays;
                    ui.checkbox(&mut held, crate::pianobuild::NO_DECAY)
                        .on_hover_text(crate::pianobuild::NO_DECAY_HINT);
                    setup.decays = !held;
                });
                ui.add_space(crate::sheet::GAP);
                ui.horizontal(|ui| {
                    let limit = crate::document::skip_hits(ui, &mut setup.limit);
                    editing = limit.has_focus() || limit.dragged();
                    if setup.files.len() > 1 {
                        ui.add_space(16.0);
                        chose = read_as(ui, setup.have, setup.have.is_some() || !reading);
                    }
                });
                ui.add_space(crate::sheet::GAP * 2.0);
                match setup.files.is_empty() {
                    true => pick = drop_zone(ui),
                    false => {
                        let typing;
                        (removed, typing) = rows(ui, setup, reading);
                        editing |= typing;
                        ui.add_space(crate::sheet::GAP);
                        pick = ui.button("Add WAVs…").clicked();
                    }
                }
                if let (Some(why), false) = (setup.refusal(), reading) {
                    ui.add_space(crate::sheet::GAP);
                    ui.colored_label(crate::app::bad(ui.visuals()), why);
                }
            });
            crate::sheet::foot(
                ui,
                |ui| match reading {
                    true => {
                        ui.spinner();
                        ui.label(egui::RichText::new(&progress).small().weak());
                    }
                    false => {
                        if let Some(said) = summary(setup) {
                            ui.label(egui::RichText::new(said).small().weak());
                        }
                    }
                },
                |ui| {
                    let ready = !reading && setup.is_read() && setup.refusal().is_none();
                    let create = ui.add_enabled_ui(ready, |ui| {
                        crate::sheet::primary(ui, None, "Create").clicked()
                    });
                    make = create.inner;
                    cancel = crate::sheet::secondary(ui, None, "Cancel").clicked();
                },
            );
        });
    if let Some(have) = chose {
        setup.choose(have);
    }
    if let Some(at) = removed {
        setup.remove(at);
    }
    // A note or Skip hits is read once it is let go: a drag ended, or typing left.
    let held = editing || ctx.input(|input| input.pointer.any_down());
    let settled = setup.settled(ctx, held);
    let create = make && !pick && settled && setup.refusal().is_none();
    if pick {
        workspace.pick_piano_wavs();
    }
    if cancel {
        workspace.take_piano_setup();
        return None;
    }
    if !create {
        return None;
    }
    let setup = workspace.take_piano_setup()?;
    match setup.make(workspace, folders, log) {
        Ok(made) => Some(made),
        Err(why) => {
            log.error(format!("new session: {why}"));
            log.trouble("Could not make a session out of those files.");
            None
        }
    }
}

/// "Read as [One note per WAV]", and the choice where the user made another.
fn read_as(ui: &mut egui::Ui, have: Option<Have>, enabled: bool) -> Option<Have> {
    let quiet = crate::app::caption(ui.visuals());
    ui.label(egui::RichText::new("Read as").color(quiet));
    let shown = have.map_or("…", |have| have.said().0);
    let mut chosen = have;
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt("new_piano_have")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for each in Have::ALL {
                    let (words, hint) = each.said();
                    ui.selectable_value(&mut chosen, Some(each), words)
                        .on_hover_text(hint);
                }
            });
    });
    chosen.filter(|_| chosen != have)
}

/// The empty sheet's list: where WAVs are dropped, and Choose WAVs…. Says whether it was
/// clicked.
fn drop_zone(ui: &mut egui::Ui) -> bool {
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    egui::Frame::new()
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::same(8))
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(ui.available_width(), LIST_HEIGHT));
            ui.vertical_centered(|ui| {
                ui.add_space(LIST_HEIGHT / 2.0 - 28.0);
                let quiet = crate::app::caption(ui.visuals());
                ui.label(egui::RichText::new("Drop WAVs here").color(quiet));
                ui.add_space(crate::sheet::GAP * 2.0);
                ui.button("Choose WAVs…").clicked()
            })
            .inner
        })
        .inner
}

/// A row per WAV: its name, its note where it may be set, what was found, and a button
/// that leaves it out. Gives the row left out, if one was, and whether a note is being
/// typed or dragged.
fn rows(ui: &mut egui::Ui, setup: &mut Setup, reading: bool) -> (Option<usize>, bool) {
    let shown: Vec<Option<u8>> = (0..setup.files.len())
        .map(|at| setup.shown_note(at))
        .collect();
    let (mut removed, mut editing) = (None, false);
    let height = ui.spacing().interact_size.y;
    let spacing = ui.spacing().item_spacing.x;
    let found = ui.available_width() - NAME_WIDTH - NOTE_WIDTH - LEAVE_WIDTH - 4.0 * spacing;
    let found = found.max(0.0);
    egui::ScrollArea::vertical()
        .max_height(LIST_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("new_piano_rows")
                .num_columns(4)
                .striped(true)
                .show(ui, |ui| {
                    for (i, (path, _)) in setup.files.iter().enumerate() {
                        let row = (setup.found.as_ref()).and_then(|found| found.rows.get(i));
                        let leaf = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(egui::vec2(NAME_WIDTH, height), leaf, |ui| {
                            ui.set_min_width(NAME_WIDTH);
                            ui.add(egui::Label::new(path).truncate());
                        });
                        let note = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(egui::vec2(NOTE_WIDTH, height), note, |ui| {
                            ui.set_min_width(NOTE_WIDTH);
                            if row.is_some_and(|row| row.settable) {
                                let (picked, field) =
                                    note_field(ui, ("new_piano_note", i), shown[i]);
                                editing |= field.has_focus() || field.dragged();
                                if let Some(set) = picked {
                                    setup.pins[i] = Some(set);
                                }
                            }
                        });
                        let line = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(egui::vec2(found, height), line, |ui| {
                            ui.set_min_width(found);
                            found_cell(ui, row, reading);
                        });
                        let leave = egui::Button::image(crate::icon::sized(
                            crate::icon::Glyph::X,
                            12.0,
                            crate::app::caption(ui.visuals()),
                        ))
                        .frame(false);
                        if ui.add(leave).on_hover_text("leave out").clicked() {
                            removed = Some(i);
                        }
                        ui.end_row();
                    }
                });
        });
    (removed, editing)
}

/// What was found in one WAV: a pitch that disagrees with its note, then the row's words.
fn found_cell(ui: &mut egui::Ui, row: Option<&Row>, reading: bool) {
    let Some(row) = row.filter(|_| !reading) else {
        return;
    };
    if let Some(heard) = row.heard {
        let said = format!("pitch reads {}", note::name(heard));
        let said = egui::RichText::new(said).small().color(warn(ui.visuals()));
        ui.add(egui::Label::new(said).truncate());
    }
    let said = egui::RichText::new(&row.said).small();
    let said = match row.bad {
        true => said.color(crate::app::bad(ui.visuals())),
        false => said.weak(),
    };
    ui.add(egui::Label::new(said).truncate());
}

/// The foot's line once the set is read.
fn summary(setup: &Setup) -> Option<String> {
    let found = setup.found.as_ref()?;
    let quiet = found.rows.iter().filter(|row| row.quiet).count();
    Some(summary_said(setup.files.len(), quiet))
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
                "Grand-02.wav is 44100 Hz stereo, but Grand-01.wav is 48000 Hz mono; a \
                 session needs one rate and channel count."
            )
        );
        let same = [("a.wav", 44_100, 2), ("b.wav", 44_100, 2)];
        assert_eq!(first_differing(&same), None);
    }

    /// What the count says once `files` are read as `have`.
    fn counted(files: &[(String, Vec<u8>)], have: Option<Have>) -> (Shape, String) {
        let progress = Progress::default();
        let found = super::found(files, have, &[], plan::MIN_SNR_DB, &progress);
        (found.shape, progress.said())
    }

    #[test]
    fn the_count_reaches_the_one_wav_of_a_take() {
        let files = picked(&[("Wurli.wav", take(&[(48, -6.0), (55, -6.0)]))]);
        let said = (Shape::Take, "1 of 1 WAVs processed".to_string());
        assert_eq!(counted(&files, None), said);
    }

    #[test]
    fn the_count_reaches_every_wav_of_ranges() {
        let files = picked(&[
            ("Low.wav", take(&[(48, -6.0), (50, -6.0)])),
            ("High.wav", take(&[(60, -6.0), (62, -6.0)])),
        ]);
        let said = (Shape::PerRange, "2 of 2 WAVs processed".to_string());
        assert_eq!(counted(&files, None), said, "guessed");
        assert_eq!(counted(&files, Some(Have::Few)), said, "chosen");
    }

    #[test]
    fn the_count_reaches_every_wav_of_layers() {
        let files = picked(&[
            ("Loud.wav", take(&[(48, -6.0), (55, -6.0)])),
            ("Soft.wav", take(&[(48, -24.0), (55, -24.0)])),
        ]);
        let said = (Shape::PerLayer, "2 of 2 WAVs processed".to_string());
        assert_eq!(counted(&files, None), said, "guessed");
        assert_eq!(counted(&files, Some(Have::Few)), said, "chosen");
    }

    #[test]
    fn the_count_reaches_every_wav_of_one_note_each() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(50, -6.0)])),
            ("Grand-03.wav", take(&[(52, -60.0)])),
        ]);
        let said = (Shape::PerNote, "3 of 3 WAVs processed".to_string());
        assert_eq!(counted(&files, None), said, "guessed");
        assert_eq!(counted(&files, Some(Have::PerNote)), said, "chosen");
    }

    #[test]
    fn the_count_reaches_every_wav_of_one_note_each_some_known_from_the_last_read() {
        let mut files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(50, -6.0)])),
        ]);
        let have = Some(Have::PerNote);
        let last = super::found(&files, have, &[], plan::MIN_SNR_DB, &Progress::default());
        files.extend(picked(&[("Grand-03.wav", take(&[(52, -6.0)]))]));
        let mut known = last.known;
        known.push(None);
        let progress = Progress::default();
        found_from(&files, have, &[], plan::MIN_SNR_DB, &known, &progress);
        assert_eq!(progress.said(), "3 of 3 WAVs processed");
    }

    #[test]
    fn a_session_is_named_after_its_first_wav() {
        assert_eq!(session_name("Grand-060-b0-l00.wav"), "Grand");
        assert_eq!(session_name("Grand-01.wav"), "Grand");
        assert_eq!(session_name("Ivy-C3.wav"), "Ivy");
        assert_eq!(session_name("Ivy_Bb2.wav"), "Ivy");
        assert_eq!(session_name("SteelDrum_083__B5_4.wav"), "SteelDrum");
        assert_eq!(session_name("Ivy C3 v2.wav"), "Ivy");
        assert_eq!(session_name("C3.wav"), "Untitled");
        assert_eq!(session_name("dir/Wurli take.wav"), "Wurli take");
        assert_eq!(session_name("060-b0-l00.wav"), "Untitled");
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
        let found = super::found(&files, None, &[], plan::MIN_SNR_DB, &Progress::default());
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
        let found = super::found(&files, None, &[], plan::MIN_SNR_DB, &Progress::default());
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

    /// A sample set leveled layer by layer, its soft hits as loud as its hard ones, named
    /// as strokes: chosen as one note per WAV, its names place it, louder levels or not,
    /// and a value its name states is the value its marks carry. Its hits, loops and
    /// releases are still found.
    #[test]
    fn wavs_named_as_strokes_are_placed_by_their_names_as_one_note_each() {
        let files = picked(&[
            ("Rhodes-048-b0-v00.wav", take(&[(48, -24.0)])),
            ("Rhodes-048-b0-v30.wav", take(&[(48, -12.0)])),
            ("Rhodes-048-b0-v85.wav", take(&[(48, -6.0)])),
            ("Rhodes-055-b0-l01.wav", take(&[(55, -6.0)])),
            ("Rhodes-055-b0-l00.wav", take(&[(55, -24.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(found.shape, Shape::PerNote);
        assert_eq!(
            said(&found),
            [
                "C3, layer 1 of 3",
                "C3, layer 2 of 3",
                "C3, layer 3 of 3",
                "G3, layer 2 of 2",
                "G3, layer 1 of 2",
            ]
        );
        let labels: Vec<String> = (found.marks.iter())
            .map(|marks| {
                let marks = crate::document::wav::detected_marks(marks.as_deref().unwrap());
                let marks = marks.unwrap();
                let attack = marks
                    .regions
                    .iter()
                    .find(|r| r.label.contains("-b0-"))
                    .unwrap();
                attack.label.clone()
            })
            .collect();
        assert_eq!(labels[..3], ["048-b0-v00", "048-b0-v30", "048-b0-v85"]);
        // `l01` of two is the value `piano build` gives it, as Finished strokes builds it.
        let softer = drawbar_format::formats::npno::encode::layer_value(
            1,
            2,
            drawbar_format::formats::npno::Version::V6,
        );
        assert_eq!(labels[3], format!("055-b0-v{softer:02}"));
        assert_eq!(labels[4], "055-b0-v00");
    }

    /// WAVs whose names `piano build` would refuse, one note's layers named both by
    /// index and by value, refuse the set as one note per WAV, their rows marked.
    #[test]
    fn wavs_named_with_layers_a_build_refuses_refuse_one_note_per_wav() {
        let files = picked(&[
            ("Rhodes-048-b0-l00.wav", take(&[(48, -6.0)])),
            ("Rhodes-048-b0-v30.wav", take(&[(48, -12.0)])),
            ("Rhodes-055-b0-l00.wav", take(&[(55, -6.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        let refused = found.refused.as_deref().unwrap_or_default();
        assert!(refused.contains("root C3 attack"), "{refused}");
        let bad: Vec<bool> = found.rows.iter().map(|row| row.bad).collect();
        assert_eq!(bad, [true, true, false]);
    }

    /// A note set in the sheet that makes two WAVs name one layer of it is not placed
    /// again in place: the set is read again, and refused.
    #[test]
    fn a_note_set_that_names_one_layer_twice_refuses_one_note_per_wav() {
        let mut setup = Setup::over(picked(&[
            ("Rhodes-048-b0-v00.wav", take(&[(48, -6.0)])),
            ("Rhodes-050-b0-v00.wav", take(&[(50, -6.0)])),
        ]));
        setup.have = Some(Have::PerNote);
        read_through(&mut setup);
        assert_eq!(setup.found.as_ref().unwrap().refused, None);

        setup.pins[1] = Some(48);
        assert!(!setup.replace(&crate::testing::context()), "read again");
        read_through(&mut setup);
        let refused = setup.found.as_ref().unwrap().refused.clone();
        assert!(refused.is_some_and(|why| why.contains("twice")));

        setup.pins[1] = None;
        assert!(!setup.replace(&crate::testing::context()), "read again");
        read_through(&mut setup);
        assert_eq!(setup.found.as_ref().unwrap().refused, None);
    }

    /// A WAV named as a key-off, chosen as one note per WAV, is that key-off over the
    /// whole file: never searched for a hit, nor a layer of its note, and the WAVs named
    /// as attacks are still placed by their names.
    #[test]
    fn a_wav_named_as_a_key_off_is_that_key_off_as_one_note_each() {
        let files = picked(&[
            ("Toy-055-b0-v00.wav", take(&[(55, -24.0)])),
            ("Toy-055-b0-v40.wav", take(&[(55, -6.0)])),
            ("Toy-055-b2-v00.wav", take(&[(55, -12.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(
            said(&found),
            [
                "G3, layer 1 of 2",
                "G3, layer 2 of 2",
                "G3 release, layer value 0"
            ]
        );
        let regions = |at: usize| {
            let value = found.marks[at].as_deref().unwrap();
            crate::document::wav::detected_marks(value).unwrap().regions
        };
        let keyoff = regions(2);
        assert_eq!(keyoff.len(), 1);
        assert_eq!(keyoff[0].label, "055-b2-v00");
        assert_eq!(keyoff[0].start, 0);
        let frames = wav::layout(&files[2].1).unwrap().frames();
        assert_eq!(u64::from(keyoff[0].frames), frames as u64, "the whole file");
        assert!(regions(0).iter().any(|r| r.label == "055-b0-v00"));
        assert!(regions(1).iter().any(|r| r.label == "055-b0-v40"));
    }

    /// A WAV set to another note in the dialog is placed as that note, and its row says
    /// the note its pitch reads.
    #[test]
    fn a_wav_set_to_a_note_is_placed_as_it_and_flagged() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(48, -24.0)])),
        ]);
        let unset = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        let notes: Vec<_> = unset.rows.iter().map(|row| (row.note, row.heard)).collect();
        assert_eq!(notes, [(Some(48), None), (Some(48), None)]);

        let pins = [None, Some(50)];
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &pins,
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(said(&found), ["C3, layer 1 of 1", "D3, layer 1 of 1"]);
        assert_eq!(
            (found.rows[1].note, found.rows[1].heard),
            (Some(50), Some(48))
        );
        let marks = wav::read_marks(
            &wav::with_marks(
                &files[1].1,
                &crate::document::wav::detected_marks(found.marks[1].as_deref().unwrap()).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(marks
            .regions
            .iter()
            .all(|region| region.label.starts_with("050-")));
    }

    /// A note set in the dialog places the set again from the hits already found, and
    /// plans again only the WAVs whose place changed, without reading the set again.
    #[test]
    fn a_note_set_places_the_set_again_from_the_hits_found() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(48, -24.0)])),
        ]);
        let mut setup = Setup::over(files);
        setup.have = Some(Have::PerNote);
        let found = super::found(
            &setup.files,
            setup.have,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        setup.found = Some(found);
        setup.pins[1] = Some(50);
        let ctx = egui::Context::default();
        assert!(setup.replace(&ctx), "placed again from the hits found");
        assert!(setup.job.is_none(), "the set is not read again");
        while setup.replanning.is_some() {
            setup.follow();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let found = setup.found.as_ref().unwrap();
        assert_eq!(said(found), ["C3, layer 1 of 1", "D3, layer 1 of 1"]);
        let marks = crate::document::wav::detected_marks(found.marks[1].as_deref().unwrap());
        assert!(marks
            .unwrap()
            .regions
            .iter()
            .all(|r| r.label.starts_with("050-")));
        assert!(found.marks[0].is_some(), "its first layer marked again too");
    }

    /// A per-note pick of two WAVs of C3, read, the second's note then set to D3.
    fn moved() -> Setup {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(48, -24.0)])),
        ]);
        let mut setup = Setup::over(files);
        setup.have = Some(Have::PerNote);
        let found = super::found(
            &setup.files,
            setup.have,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        setup.found = Some(found);
        setup.pins[1] = Some(50);
        setup
    }

    /// Names that state notes propose them, and a row whose pitch reads another note is
    /// flagged.
    #[test]
    fn note_names_propose_their_notes_and_flag_a_pitch_that_disagrees() {
        let files = picked(&[
            ("Ivy-B3.wav", take(&[(47, -6.0)])),
            ("Ivy-C4.wav", take(&[(60, -6.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        let notes: Vec<(Option<u8>, Option<u8>)> =
            found.rows.iter().map(|row| (row.note, row.heard)).collect();
        assert_eq!(notes, [(Some(59), Some(47)), (Some(60), None)]);
    }

    /// A note a name proposes does not mark a WAV too quiet to mark: only a note set by
    /// hand does.
    #[test]
    fn a_name_proposes_no_note_for_a_quiet_wav_but_a_note_set_by_hand_marks_it() {
        let files = picked(&[
            ("Ivy-C3.wav", take(&[(48, -6.0)])),
            ("Ivy-D3.wav", take(&[(50, -60.0)])),
            ("Ivy-E3.wav", take(&[(52, -60.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        let quiet: Vec<bool> = found.rows.iter().map(|row| row.quiet).collect();
        assert_eq!(quiet, [false, true, true]);
        assert!(
            found.marks[1].is_none() && found.marks[2].is_none(),
            "left unmarked"
        );

        let pins = [None, Some(50), None];
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &pins,
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert!(found.marks[1].is_some(), "set by hand: marked");
        assert!(found.rows[2].quiet && found.marks[2].is_none());
    }

    /// A WAV too quiet to mark may have its note set, and is then marked as that note.
    #[test]
    fn a_quiet_wav_set_to_a_note_is_marked_as_it() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(50, -60.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert!(
            found.rows[1].quiet && found.rows[1].settable,
            "{:?}",
            found.rows[1]
        );
        let pins = [None, Some(50)];
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &pins,
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(found.rows[1].note, Some(50));
        assert!(found.marks[1].is_some(), "marked");
    }

    /// A quiet strike in a 150 Hz WAV, which has no band to read a pitch in.
    fn unpitched() -> Vec<u8> {
        let rate = 150;
        let mut seed = 0x2545_f491_u32;
        let samples = (0..rate * 60)
            .map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let hiss = (f64::from(seed) / f64::from(u32::MAX) - 0.5) * 2e-4;
                let t = (f64::from(i) / f64::from(rate) - 1.0).max(0.0);
                let tone = 10f64.powf(-56.0 / 20.0) * (-t * 0.7).exp() * (t * 50.0).sin();
                (hiss + f64::from(u8::from(i >= rate)) * tone) as f32
            })
            .collect();
        let audio = wav::Audio {
            rate,
            channels: 1,
            samples,
        };
        wav::write(&audio, wav::Encoding::Float { bits: 32 }).unwrap()
    }

    /// A quiet WAV whose pitch cannot be read is not placed by the note its name proposes,
    /// but one set by hand places and marks it.
    #[test]
    fn a_quiet_wav_with_no_pitch_is_marked_only_as_a_note_set_by_hand() {
        let files = picked(&[("Ivy-C1.wav", unpitched()), ("Ivy-D1.wav", unpitched())]);
        let found = |pins: &[Option<u8>]| {
            let have = Some(Have::PerNote);
            super::found(&files, have, pins, plan::MIN_SNR_DB, &Progress::default())
        };
        let named = found(&[]);
        assert!(named.rows.iter().all(|row| row.quiet), "{:?}", named.rows);
        assert_eq!(named.marks, [None, None]);
        let set = found(&[Some(24), None]);
        assert_eq!(said(&set)[0], "C1, layer 1 of 1");
        assert!(set.marks[0].is_some(), "marked as the note set");
        assert!(
            set.rows[1].quiet && set.marks[1].is_none(),
            "{:?}",
            set.rows[1]
        );
    }

    #[test]
    fn the_summary_counts_wavs_and_those_too_quiet_for_skip_hits() {
        assert_eq!(summary_said(1, 0), "1 WAV");
        assert_eq!(summary_said(17, 0), "17 WAVs");
        assert_eq!(summary_said(17, 2), "17 WAVs, 2 too quiet for Skip hits");
    }

    /// A WAV of one note whose note nothing found shows no note until one is set.
    #[test]
    fn a_wav_with_no_note_found_shows_none_until_one_is_set() {
        let silence = wav::Audio {
            rate: 44_100,
            channels: 1,
            samples: vec![0.0; 88_200],
        };
        let silence = wav::write(&silence, wav::Encoding::Int { bits: 16 }).unwrap();
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", silence),
        ]);
        let mut setup = Setup::over(files);
        setup.have = Some(Have::PerNote);
        let found = super::found(
            &setup.files,
            setup.have,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(found.rows[1].note, None);
        setup.found = Some(found);
        assert_eq!(setup.shown_note(1), None);
        setup.pins[1] = Some(60);
        assert_eq!(setup.shown_note(1), Some(60));
    }

    /// A note set places WAVs again before the sheet settles, so none is made unmarked.
    #[test]
    fn a_note_set_places_its_wavs_again_before_the_sheet_settles() {
        let mut setup = moved();
        let ctx = egui::Context::default();
        assert!(
            !setup.settled(&ctx, false),
            "the moved WAV is planned first"
        );
        let settles = (0..100_000).any(|_| {
            setup.follow();
            std::thread::sleep(std::time::Duration::from_millis(1));
            setup.settled(&ctx, false)
        });
        assert!(settles, "the moved WAV is planned in time");
        let found = setup.found.as_ref().unwrap();
        assert!(found.marks.iter().all(Option::is_some), "every WAV marked");
    }

    /// Choosing what the user has while WAVs are placed again lets that plan's answer go,
    /// and the set is read as chosen once it is in.
    #[test]
    fn a_choice_made_while_wavs_are_placed_again_lets_that_plan_go() {
        let mut setup = moved();
        let ctx = egui::Context::default();
        assert!(setup.replace(&ctx));
        assert!(setup.replanning.is_some());
        setup.choose(Have::Strokes);
        assert_eq!(setup.pins, [None, None]);
        assert!(setup.job.is_none(), "the read waits for the plan in flight");
        while setup.replanning.is_some() {
            setup.follow();
        }
        assert!(setup.found.is_none(), "the stale plan's answer is let go");
        setup.read(&ctx);
        while setup.job.is_some() {
            setup.follow();
        }
        assert_eq!(
            setup.found.as_ref().map(|found| found.shape),
            Some(Shape::Strokes)
        );
    }

    /// ⚠️ With one WAV per note none is dropped for its level: a WAV near another's level
    /// may differ in tone, as another stop or microphone does, so each is a layer.
    #[test]
    fn a_wav_of_the_same_level_as_another_is_a_layer_of_its_own() {
        let files = picked(&[
            ("Grand.wav", take(&[(48, -6.0)])),
            ("Spinet.wav", take(&[(48, -6.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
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
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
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

    /// ⚠️ A take of the same level is kept as a layer where the names show one series.
    #[test]
    fn a_take_of_the_same_level_in_one_named_series_is_a_layer() {
        let files = picked(&[
            ("Grand-C3v01.wav", take(&[(48, -6.0)])),
            ("Grand-C3v02.wav", take(&[(48, -6.0)])),
        ]);
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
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
        let found = super::found(&files, None, &[], plan::MIN_SNR_DB, &Progress::default());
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

    /// The names sort soft first, as a file picker gives them, and the quiet take that
    /// marks nothing is no layer.
    #[test]
    fn layers_are_ranked_by_level_whatever_order_the_takes_come_in() {
        let files = picked(&[
            ("Grand-0-quiet.wav", take(&[(48, -70.0), (55, -70.0)])),
            ("Grand-1-soft.wav", take(&[(48, -24.0), (55, -24.0)])),
            ("Grand-2-loud.wav", take(&[(48, -6.0), (55, -6.0)])),
        ]);
        let few = Some(Have::Few);
        let found = super::found(&files, few, &[], plan::MIN_SNR_DB, &Progress::default());
        assert_eq!(found.shape, Shape::PerLayer);
        assert_eq!(found.marks[0], None);
        let first = |at: usize| {
            let marks = found.marks[at].as_deref().expect("marked");
            let marks = crate::document::wav::detected_marks(marks).unwrap();
            marks.regions[0].label.clone()
        };
        assert_eq!([first(1), first(2)], ["048-b0-v40", "048-b0-v00"]);
        let rows = said(&found);
        assert!(rows[0].ends_with(UNMARKED), "{rows:?}");
        assert!(rows[1].ends_with("layer 2 of 2"), "{rows:?}");
        assert!(rows[2].ends_with("layer 1 of 2"), "{rows:?}");
    }

    #[test]
    fn takes_over_other_notes_are_ranges_and_a_shared_note_is_refused() {
        let low = take(&[(48, -6.0), (48, -24.0), (50, -6.0), (50, -24.0)]);
        let high = take(&[(60, -6.0), (60, -24.0), (62, -6.0), (62, -24.0)]);
        let files = picked(&[("Low.wav", low.clone()), ("High.wav", high)]);
        let found = super::found(&files, None, &[], plan::MIN_SNR_DB, &Progress::default());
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
        let found = super::found(
            &files,
            Some(Have::Few),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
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
        let found = super::found(&files, None, &[], plan::MIN_SNR_DB, &Progress::default());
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
        let found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert!(found.rows[1].bad, "{:?}", found.rows);
        assert!(found.rows[1].said.starts_with("did not read: "));
        assert!(found.refused.is_some());
    }

    /// Add WAVs… adds to the pick, from any folder, and the set is read again with them.
    #[test]
    fn more_wavs_join_the_pick_and_the_set_is_read_again() {
        let mut setup = Setup::over(picked(&[("a/Grand-01.wav", take(&[(48, -6.0)]))]));
        setup.found = Some(super::found(
            &setup.files,
            None,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        ));
        setup.add(picked(&[("b/Grand-02.wav", take(&[(50, -6.0)]))]));
        let names: Vec<&str> = setup.files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["a/Grand-01.wav", "b/Grand-02.wav"]);
        assert!(setup.found.is_none(), "read again");
    }

    impl Setup {
        /// The sheet with `files` added.
        fn over(files: Vec<(String, Vec<u8>)>) -> Setup {
            let mut setup = Setup::new(0);
            setup.add(files);
            setup
        }
    }

    #[test]
    fn a_canceled_pick_leaves_the_sheet_as_it_was() {
        let mut setup = Setup::new(0);
        setup.name = "Ivy".to_string();
        setup.add(Vec::new());
        assert!(setup.files.is_empty());
        assert_eq!(setup.name, "Ivy");
    }

    #[test]
    fn the_first_wavs_name_the_session_unless_the_user_named_it() {
        let grand = picked(&[("Grand-01.wav", take(&[(48, -6.0)]))]);
        assert_eq!(Setup::over(grand.clone()).name, "Grand");
        let mut named = Setup::new(0);
        named.name = "Ivy".to_string();
        named.add(grand.clone());
        assert_eq!(named.name, "Ivy");
        let mut more = Setup::over(grand);
        more.name = "Ivy".to_string();
        more.remove(0);
        more.add(picked(&[("Fern-01.wav", take(&[(48, -6.0)]))]));
        assert_eq!(more.name, "Ivy", "a name in the box is kept");
    }

    #[test]
    fn a_wav_left_out_takes_its_note_with_it_and_the_rest_are_read_again() {
        let files = picked(&[
            ("Grand-C3.wav", take(&[(48, -6.0)])),
            ("Grand-D3.wav", take(&[(50, -6.0)])),
            ("Grand-E3.wav", take(&[(52, -6.0)])),
        ]);
        let mut setup = Setup::over(files);
        setup.have = Some(Have::PerNote);
        setup.found = Some(super::found(
            &setup.files,
            setup.have,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        ));
        setup.pins[2] = Some(53);
        setup.remove(1);
        let names: Vec<&str> = setup.files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Grand-C3.wav", "Grand-E3.wav"]);
        assert_eq!(setup.pins, [None, Some(53)]);
        assert!(setup.found.is_none(), "read again");
        assert_eq!(setup.have, Some(Have::PerNote), "two WAVs keep the choice");
        setup.remove(0);
        assert_eq!(setup.have, None, "one WAV is one take");
        setup.remove(5);
        assert_eq!(setup.files.len(), 1, "a row already gone is no change");
    }

    /// Wait until `setup` has read what it holds.
    fn read_through(setup: &mut Setup) {
        setup.read(&crate::testing::context());
        let start = std::time::Instant::now();
        while setup.job.is_some() && start.elapsed().as_secs() < 120 {
            setup.follow();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(setup.found.is_some(), "read");
    }

    /// Two WAVs of one note each and one too quiet to mark, read as one note per WAV.
    fn read_set() -> Setup {
        let mut setup = Setup::over(picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(50, -6.0)])),
            ("Grand-03.wav", take(&[(52, -60.0)])),
        ]));
        setup.have = Some(Have::PerNote);
        read_through(&mut setup);
        setup
    }

    /// Spoil the audio of the WAV at `at`, its head still read as the formats are
    /// compared, so reading it again would show.
    fn spoil(setup: &mut Setup, at: usize) {
        let bytes = &mut setup.files[at].1;
        let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        bytes[start..].fill(0);
    }

    fn marks(setup: &Setup) -> Vec<Option<String>> {
        setup.found.as_ref().unwrap().marks.clone()
    }

    #[test]
    fn a_wav_left_out_reads_no_other_again() {
        let mut setup = read_set();
        let before = marks(&setup);
        spoil(&mut setup, 0);
        setup.remove(1);
        read_through(&mut setup);
        assert_eq!(marks(&setup)[0], before[0], "left as read");
        assert!(setup.found.as_ref().unwrap().rows[1].quiet);
    }

    #[test]
    fn a_wav_added_is_read_and_no_other_again() {
        let mut setup = read_set();
        let before = marks(&setup);
        spoil(&mut setup, 0);
        setup.add(picked(&[("Grand-04.wav", take(&[(55, -6.0)]))]));
        read_through(&mut setup);
        assert_eq!(marks(&setup)[0], before[0], "left as read");
        let row = &setup.found.as_ref().unwrap().rows[3];
        assert_eq!(row.note, Some(55), "the new one is read: {row:?}");
    }

    #[test]
    fn a_note_set_on_a_quiet_wav_marks_it_and_reads_no_other_again() {
        let mut setup = read_set();
        let before = marks(&setup);
        assert!(before[..2].iter().all(Option::is_some) && before[2].is_none());
        spoil(&mut setup, 0);
        spoil(&mut setup, 1);
        setup.pins[2] = Some(52);
        read_through(&mut setup);
        let after = marks(&setup);
        assert_eq!(after[..2], before[..2], "left as read");
        assert!(after[2].is_some(), "marked as the note set");
    }

    #[test]
    fn a_quiet_wav_set_to_a_note_or_let_go_is_placed_again_without_a_read() {
        let mut setup = read_set();
        let ctx = crate::testing::context();
        let settle = |setup: &mut Setup| {
            assert!(!setup.settled(&ctx, false));
            assert!(setup.job.is_none(), "the set is not read again");
            while setup.replanning.is_some() {
                setup.follow();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(setup.settled(&ctx, false));
        };
        setup.pins[2] = Some(52);
        settle(&mut setup);
        let found = setup.found.as_ref().unwrap();
        assert!(found.marks[2].is_some(), "{:?}", found.rows[2]);

        setup.pins[2] = None;
        assert!(setup.replace(&ctx), "placed again");
        assert!(setup.replanning.is_none(), "nothing to plan");
        let found = setup.found.as_ref().unwrap();
        assert!(
            found.rows[2].quiet && found.marks[2].is_none(),
            "{:?}",
            found.rows[2]
        );
    }

    #[test]
    fn a_marked_quiet_wav_whose_note_is_let_go_still_shows_its_note() {
        let mut setup = read_set();
        setup.pins[2] = Some(52);
        read_through(&mut setup);
        assert!(setup.found.as_ref().unwrap().marks[2].is_some());
        setup.pins[2] = None;
        assert!(setup.replace(&crate::testing::context()), "placed again");
        assert_eq!(setup.shown_note(2), Some(52));
    }

    /// One frame of the sheet `setup` in `ctx`, open over a workspace, given `events`.
    fn sheet_frame(
        ctx: &egui::Context,
        setup: &mut Setup,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut workspace = Workspace::new(ctx.clone());
        workspace.new_piano_setup();
        std::mem::swap(workspace.piano_setup_mut().unwrap(), setup);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let (mut folders, mut log) = (Folders::default(), Log::default());
        let output = ctx.run(input, |ctx| {
            dialog(ctx, &mut workspace, &mut folders, &mut log);
        });
        std::mem::swap(workspace.piano_setup_mut().unwrap(), setup);
        output
    }

    #[test]
    fn a_set_not_read_yet_is_read_at_the_skip_hits_set_since() {
        let ctx = crate::testing::context();
        let mut setup = Setup::over(picked(&[("Grand-01.wav", take(&[(48, -6.0)]))]));
        setup.limit = 20.0;
        sheet_frame(&ctx, &mut setup, Vec::new());
        assert_eq!(setup.read_limit, 20.0);
        assert!(setup.job.is_some(), "read");
    }

    #[test]
    fn a_note_being_typed_is_placed_once_it_is_left() {
        let ctx = crate::testing::context();
        let mut setup = read_set();
        sheet_frame(&ctx, &mut setup, Vec::new());
        let output = sheet_frame(&ctx, &mut setup, Vec::new());
        let picker = (output.shapes.iter())
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "C3" => Some(text.pos),
                _ => None,
            })
            .expect("the first row's note");
        let at = picker + egui::vec2(4.0, 4.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        sheet_frame(&ctx, &mut setup, vec![egui::Event::PointerMoved(at)]);
        sheet_frame(&ctx, &mut setup, vec![button(true)]);
        sheet_frame(&ctx, &mut setup, vec![button(false)]);
        sheet_frame(&ctx, &mut setup, vec![egui::Event::Text("6".into())]);
        assert_eq!(setup.pins[0], Some(6), "typed");
        assert!(
            setup.replanning.is_none() && setup.job.is_none(),
            "nothing placed while typing"
        );
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        sheet_frame(&ctx, &mut setup, vec![egui::Event::Text("0".into())]);
        sheet_frame(&ctx, &mut setup, vec![enter]);
        sheet_frame(&ctx, &mut setup, Vec::new());
        assert_eq!(setup.pins[0], Some(60));
        assert!(
            setup.replanning.is_some() || setup.job.is_some(),
            "placed once left"
        );
    }

    #[test]
    fn a_new_skip_hits_reads_every_wav_again() {
        let mut setup = read_set();
        spoil(&mut setup, 0);
        setup.limit = 20.0;
        assert!(!setup.settled(&crate::testing::context(), false));
        read_through(&mut setup);
        assert_eq!(marks(&setup)[0], None, "read again");
    }

    /// With no note set, one note per WAV places, describes and marks each WAV as the
    /// set's own planner does, WAVs named as strokes and key-offs too.
    #[test]
    fn one_note_per_wav_places_and_marks_as_the_set_planner_does() {
        let levels = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(48, -24.0)])),
            ("Grand-03.wav", take(&[(50, -60.0)])),
            ("Grand-04.wav", take(&[(52, -6.0)])),
            ("Grand-05.wav", take(&[(55, -12.0)])),
        ]);
        let named = picked(&[
            ("Toy-055-b0-l00.wav", take(&[(55, -24.0)])),
            ("Toy-055-b0-l01.wav", take(&[(55, -6.0)])),
            ("Toy-055-b2-v00.wav", take(&[(55, -12.0)])),
            ("Toy-057-b0-v30.wav", take(&[(57, -6.0)])),
        ]);
        for (files, quiet) in [(levels, Some(2)), (named, None)] {
            let names: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
            let options = per_note_options(plan::MIN_SNR_DB);
            let planned = set::per_note(files.len(), &options, &names, |i| read_mono(&files, i));
            let planned = planned.unwrap();
            let found = one_each(
                &files,
                Some(Have::PerNote),
                &[],
                plan::MIN_SNR_DB,
                &[],
                &|| (),
            );
            if let Some(at) = quiet {
                assert!(found.rows[at].quiet, "{:?}", found.rows[at]);
            }
            for (at, planned) in planned.iter().enumerate() {
                let planned = planned.as_ref().unwrap();
                match &planned.placed {
                    Some(placed) => assert_eq!(
                        found.rows[at],
                        placed_row(placed, planned.struck.as_ref(), &files),
                        "{at}"
                    ),
                    None => assert_eq!(found.rows[at].note, None, "{at}"),
                }
            }
            assert_eq!(found.marks, placed_marks(&files, &planned), "{names:?}");
        }
    }

    /// A WAV whose layer another's leaving changes is planned again as the one it now is.
    #[test]
    fn a_wav_left_out_renumbers_its_notes_other_layers() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(48, -24.0)])),
        ]);
        let mut three = files.clone();
        three.extend(picked(&[("Grand-03.wav", take(&[(50, -6.0)]))]));
        let mut setup = Setup::over(three);
        setup.have = Some(Have::PerNote);
        read_through(&mut setup);
        setup.remove(0);
        read_through(&mut setup);
        let whole = super::found(
            &setup.files,
            setup.have,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(setup.found.as_ref(), Some(&whole));
        assert_eq!(said(&whole)[0], "C3, layer 1 of 1");
    }

    /// A WAV added that states no stroke stops the others' names placing the set, and their
    /// marks carry the values their levels give them, as if all were read at once.
    #[test]
    fn a_wav_added_without_a_stroke_name_values_the_named_ones_by_level() {
        let named = picked(&[
            ("Rhodes-048-b0-v00.wav", take(&[(48, -6.0)])),
            ("Rhodes-048-b0-v85.wav", take(&[(48, -24.0)])),
        ]);
        let other = picked(&[("Other.wav", take(&[(50, -6.0)]))]);
        let mut setup = Setup::over(named.clone());
        setup.have = Some(Have::PerNote);
        read_through(&mut setup);
        setup.add(other.clone());
        read_through(&mut setup);
        let whole = super::found(
            &[named, other].concat(),
            setup.have,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(setup.found.as_ref().unwrap().marks, whole.marks);
    }

    #[test]
    fn a_pinned_wav_too_quiet_for_skip_hits_keeps_its_marks_when_placed_again() {
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(48, -70.0)])),
        ]);
        let mut setup = Setup::over(files);
        setup.have = Some(Have::PerNote);
        setup.pins[1] = Some(48);
        read_through(&mut setup);
        assert_eq!(said(setup.found.as_ref().unwrap())[1], "C3, layer 2 of 2");

        setup.pins[0] = Some(50);
        assert!(setup.replace(&crate::testing::context()), "placed again");
        while setup.replanning.is_some() {
            setup.follow();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let found = setup.found.as_ref().unwrap();
        assert_eq!(said(found)[1], "C3, layer 1 of 1");
        assert!(found.marks[1].is_some(), "{:?}", found.rows[1]);
    }

    #[test]
    fn a_wav_that_does_not_read_when_placed_again_stops_create() {
        let files = picked(&[
            ("Grand-C3.wav", take(&[(48, -6.0)])),
            ("Grand-D3.wav", take(&[(50, -6.0)])),
        ]);
        let mut found = super::found(
            &files,
            Some(Have::PerNote),
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        );
        assert_eq!(found.refused, None);
        found.replanned(vec![(1, Err("truncated".to_string()))]);
        assert!(found.rows[1].bad, "{:?}", found.rows[1]);
        assert_eq!(
            found.refused.as_deref(),
            Some("a WAV did not read: leave it out")
        );
    }

    #[test]
    fn a_sheet_with_nothing_read_is_not_settled() {
        let ctx = egui::Context::default();
        assert!(!Setup::new(0).settled(&ctx, false), "no WAVs");
        let mut setup = Setup::over(picked(&[("Grand-C3.wav", take(&[(48, -6.0)]))]));
        setup.found = Some(super::found(
            &setup.files,
            None,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        ));
        assert!(setup.settled(&ctx, false));
        setup.add(picked(&[("Grand-D3.wav", take(&[(50, -6.0)]))]));
        assert!(!setup.settled(&ctx, true), "the set is not read again yet");
    }

    #[test]
    fn a_lower_skip_hits_marks_a_wav_the_default_leaves_unmarked() {
        let files = picked(&[
            ("Grand-C3.wav", take(&[(48, -6.0)])),
            ("Grand-D3.wav", take(&[(50, -70.0)])),
        ]);
        let read = |limit| {
            super::found(
                &files,
                Some(Have::PerNote),
                &[],
                limit,
                &Progress::default(),
            )
        };
        let default = read(plan::MIN_SNR_DB);
        assert!(
            default.rows[1].quiet && default.marks[1].is_none(),
            "{:?}",
            default.rows[1]
        );
        let lower = read(10.0);
        assert!(
            !lower.rows[1].quiet && lower.marks[1].is_some(),
            "{:?}",
            lower.rows[1]
        );
    }

    #[test]
    fn a_changed_skip_hits_reads_the_set_again_once_it_is_let_go() {
        let ctx = egui::Context::default();
        let files = picked(&[
            ("Grand-C3.wav", take(&[(48, -6.0)])),
            ("Grand-D3.wav", take(&[(50, -70.0)])),
        ]);
        let mut setup = Setup::over(files);
        setup.read(&ctx);
        while setup.job.is_some() {
            setup.follow();
        }
        assert!(setup.settled(&ctx, false));
        // As typing 10 passes through 1.
        for typed in [1.0, 10.0] {
            setup.limit = typed;
            assert!(!setup.settled(&ctx, true), "Create waits while it is held");
            assert!(setup.job.is_none(), "nothing read while held");
        }
        assert!(!setup.settled(&ctx, false), "Create waits for the read");
        assert_eq!(setup.read_limit, 10.0);
        assert!(setup.job.is_some(), "read once let go");
        while setup.job.is_some() {
            setup.follow();
        }
        assert!(setup.settled(&ctx, false));
        let found = setup.found.as_ref().unwrap();
        assert!(found.marks[1].is_some(), "{:?}", found.rows[1]);
    }

    #[test]
    fn a_note_set_while_a_read_runs_is_placed_once_the_read_answers() {
        let ctx = egui::Context::default();
        let files = picked(&[
            ("Grand-01.wav", take(&[(48, -6.0)])),
            ("Grand-02.wav", take(&[(50, -6.0)])),
        ]);
        let mut setup = Setup::over(files);
        setup.have = Some(Have::PerNote);
        setup.read(&ctx);
        setup.pins[1] = Some(53);
        assert!(!setup.settled(&ctx, false));
        assert_eq!(
            setup.read_with,
            [None, None],
            "the read in flight is not dropped"
        );
        let start = std::time::Instant::now();
        while !setup.settled(&ctx, false) && start.elapsed().as_secs() < 120 {
            setup.follow();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let state = (
            setup.job.is_some(),
            setup.replanning.is_some(),
            setup.read_with.clone(),
        );
        assert!(
            setup.settled(&ctx, false),
            "job, replanning, read_with: {state:?}"
        );
        let found = setup.found.as_ref().unwrap();
        assert_eq!(found.rows[1].note, Some(53), "{:?}", found.rows[1]);
    }

    #[test]
    fn create_copies_the_wavs_marked_into_a_folder_that_is_the_session() {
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
        let mut setup = Setup::over(files);
        assert_eq!(setup.name, "Grand");
        setup.kind = Kind::Upright;
        setup.decays = false;
        setup.found = Some(super::found(
            &setup.files,
            None,
            &[],
            plan::MIN_SNR_DB,
            &Progress::default(),
        ));
        assert_eq!(setup.refusal(), None);
        let made = setup.make(&mut workspace, &mut folders, &mut log).unwrap();
        assert_eq!(log.status().1, "Grand: 3 WAVs");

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
            "the WAVs and nothing else: the folder is the session"
        );
        for ((_, copy), original) in filed.iter().zip([&one, &two, &three]) {
            assert_ne!(copy, original, "the copy carries the marks");
            assert!(crate::document::wav::marks_a_stroke(
                &wav::read_marks(copy).unwrap()
            ));
            assert_eq!(
                wav::read_settings(copy).unwrap().shape,
                Some(drawbar_format::take::folder::SetShape::PerNote),
                "the shape line makes the folder a session"
            );
            let kind = wav::read_settings(copy).unwrap().kind;
            assert_eq!(
                kind.as_deref(),
                Some(Kind::Upright.word()),
                "the session's category"
            );
            assert_eq!(
                wav::read_settings(copy).unwrap().decays,
                Some(false),
                "the session's Don't decay long notes"
            );
            assert_eq!(
                wav::read_settings(copy).unwrap().floor,
                Some(Floor::OneNote),
                "one note per WAV reads its floor as one note's"
            );
            let (a, b) = (wav::read(copy).unwrap(), wav::read(original).unwrap());
            assert_eq!(a.samples, b.samples, "and the same audio");
        }

        let again = setup.make(&mut workspace, &mut folders, &mut log).unwrap();
        assert_eq!(
            folders.path_of(again),
            Some(&LibPath::parse("Grand 2").unwrap()),
            "a second session of one name gets a folder of its own"
        );
    }

    /// A WAV the sheet says is left unmarked is copied with none of the strokes it marked
    /// before, so a build leaves it out, whatever the set's shape.
    #[test]
    fn a_wav_left_unmarked_is_copied_without_its_old_strokes() {
        let region = |label: &str| wav::Region {
            start: 0,
            frames: 44_100,
            label: label.into(),
        };
        let old = Marks {
            regions: ["050-b0-v00", "050-b0-v00-fade", "noise"]
                .map(region)
                .to_vec(),
            loops: Vec::new(),
        };
        let marked = |hits: &[(u8, f64)]| wav::with_marks(&take(hits), &old).unwrap();
        let quiet = marked(&[(50, -70.0), (55, -70.0)]);
        let (few, per_note) = (Some(Have::Few), Some(Have::PerNote));
        let sets = [
            (
                Shape::PerNote,
                per_note,
                vec![take(&[(48, -6.0)]), marked(&[(50, -70.0)])],
            ),
            (
                Shape::PerLayer,
                few,
                vec![
                    take(&[(50, -6.0), (55, -6.0)]),
                    take(&[(50, -24.0), (55, -24.0)]),
                    quiet.clone(),
                ],
            ),
            (
                Shape::PerRange,
                few,
                vec![take(&[(48, -6.0), (52, -6.0)]), quiet.clone()],
            ),
            (Shape::Take, None, vec![quiet]),
        ];
        for (shape, have, wavs) in sets {
            let mut workspace = Workspace::new(crate::testing::context());
            let mut folders = Folders::default();
            let last = wavs.len() - 1;
            let files = (wavs.into_iter().enumerate())
                .map(|(at, bytes)| (format!("Take {at}.wav"), bytes))
                .collect();
            let mut setup = Setup::over(files);
            setup.found = Some(super::found(
                &setup.files,
                have,
                &[],
                plan::MIN_SNR_DB,
                &Progress::default(),
            ));
            let found = setup.found.as_ref().unwrap();
            assert_eq!(found.shape, shape);
            let row = &found.rows[last];
            assert!(row.said.ends_with(UNMARKED), "{shape:?}: {row:?}");
            setup
                .make(&mut workspace, &mut folders, &mut Log::default())
                .unwrap();
            let copy = (workspace.listed())
                .find(|entity| entity.name == format!("Take {last}.wav"))
                .map(|entity| entity.bytes.to_vec())
                .unwrap();
            let marks = wav::read_marks(&copy).unwrap();
            assert_eq!(marks.regions, [region("noise")], "{shape:?}");
        }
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

    /// [`take`] strikes 0.5 s in: a WAV named as a stroke, marked as New marks it and
    /// cut as a build cuts it, keeps the partials it was recorded with.
    #[test]
    fn a_wav_named_as_a_stroke_and_struck_late_keeps_its_partials() {
        use drawbar_format::formats::npno::Version;
        use drawbar_format::take::build::{prepared, Take};
        let (name, bytes) = ("048-b0-v00.wav", take(&[(48, -6.0)]));
        let marks = super::named_whole(name, &bytes).unwrap();
        let marks = crate::document::wav::detected_marks(&marks).unwrap();
        let audio = wav::read(&bytes).unwrap();
        let settings = wav::Settings::default();
        let built = prepared(
            &[Take::stated(name, &audio, &marks, &settings).unwrap()],
            Version::V6,
            true,
        )
        .unwrap();
        let stroke = built.iter().find(|p| p.stroke.shift == 0).unwrap();
        let level = |x: &[f32], k: u32| {
            let rate = 44_100;
            let f = 440.0 * 2f64.powf((48.0 - 69.0) / 12.0) * f64::from(k);
            let x = &x[rate * 6 / 10..][..rate / 2];
            let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
                let turn = std::f64::consts::TAU * i as f64;
                let v = f64::from(*v) * (1.0 - (turn / x.len() as f64).cos());
                let w = turn * f / rate as f64;
                (re + v * w.cos(), im + v * w.sin())
            });
            20.0 * f64::hypot(re, im).log10()
        };
        let change: Vec<f64> = (1..=4)
            .map(|k| level(&stroke.stroke.audio, k) - level(&audio.samples, k))
            .collect();
        assert!(
            change.iter().all(|db| db.abs() < 1.0),
            "partials 1 to 4 changed {change:.1?} dB"
        );
    }
}
