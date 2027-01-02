//! Build piano library…: a sheet over the WAVs of a session, or over a WAV in
//! none, whose choices hold for that build only, and the library built from them in the
//! background and saved beside them. Rebuild opens the same sheet over the WAVs a library
//! was built from, or over its session read again, and saves over that library.
//!
//! A build reads each WAV three times, one at a time, and never holds a WAV's audio past
//! its turn: first its marks, which every stroke's name is checked by before anything
//! is cut; then its strokes measured, which sets every stroke's layer value, gain and
//! release balance; then its strokes cut and coded. What it keeps between WAVs is the
//! marks, the measures and the coded strokes.

use std::collections::{BTreeMap, BTreeSet};

use drawbar_format::formats::npno::encode::{
    self, build_coded, code_recording, CodedStroke, Kind, LayerTag, Options, Rules,
};
use drawbar_format::formats::npno::{self, Bank, Loop, Version};
use drawbar_format::note;
use drawbar_format::take::build::{self as take_build, Measured, Setting};
use drawbar_format::take::clean::Noise;
use drawbar_format::take::hum::Hum;
use drawbar_format::wav;
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::document::piano::library_says;
use crate::log::Log;
use crate::sessions::Sessions;
use crate::store::{names, wire, LibPath};
use crate::strings::counted;
use crate::work::{self, Answer, Job, Progress, Task, Work};
use crate::workspace::{BuiltFrom, Origin, Workspace};

/// The labels of what opens the sheet that builds a piano library, and of what builds
/// one again over itself.
pub const BUILD_PIANO: &str = "Build piano library…";
pub const REBUILD: &str = "Rebuild";

/// The words of the choice that held notes keep their recording's own decay.
pub const NO_DECAY: &str = "Sustained sound (organ, pad)";

/// The sheet: the WAVs a library is built from, the folder it is saved in, and the
/// choices for this build.
pub struct Sheet {
    dir: LibPath,
    pub(crate) wavs: Vec<u64>,
    /// The names of the WAVs left out, as they mark no stroke.
    left_out: Vec<String>,
    /// The library a rebuild saves over, by id, with the names of the WAVs it was built
    /// from that are gone.
    rebuilds: Option<(u64, Vec<String>)>,
    /// The [`LocalEntity::bytes_stamp`] of the library a rebuild saves over when the sheet
    /// read its format, category and gain from it.
    ///
    /// [`LocalEntity::bytes_stamp`]: crate::workspace::LocalEntity::bytes_stamp
    read_over: Option<u64>,
    pub name: String,
    kind: Kind,
    version: Version,
    clean: bool,
    pub(crate) decays: bool,
    /// The library's own gain, in tenths of a decibel.
    gain: i8,
    building: Option<Building>,
    /// Why the last build failed.
    refused: Option<String>,
}

impl Sheet {
    /// The sheet Build piano library… opens on the WAV `id`: over the WAVs of its
    /// session, saved in the session's folder, or over the WAV alone where it is in none,
    /// saved beside it. Why not, where it cannot open yet.
    ///
    /// Over a session that `held` names by folder, Sustained sound starts as that
    /// session's row holds it, in place of what its WAVs state.
    pub fn over(
        id: u64,
        workspace: &Workspace,
        sessions: &Sessions,
        held: &[(LibPath, bool)],
    ) -> Result<Sheet, String> {
        let entity = workspace.get(id).ok_or("The WAV is gone")?;
        let dir = (entity.path.as_ref()).map_or_else(LibPath::root, LibPath::parent);
        let session = session_in(&dir, workspace, sessions)?;
        let (name, wavs, decays) = match session.filter(|session| session.wavs.contains(&id)) {
            Some(session) => {
                let decays = (held.iter()).find(|(at, _)| *at == dir).map(|(_, on)| *on);
                (dir.leaf().to_string(), session.wavs, decays)
            }
            None => (crate::newpiano::session_name(&entity.name), vec![id], None),
        };
        let (wavs, left_out, stated) = sources(&wavs, workspace, sessions);
        let sheet = Sheet::of(dir, &name, wavs, left_out, stated);
        Ok(Sheet {
            decays: decays.unwrap_or(sheet.decays),
            ..sheet
        })
    }

    /// The sheet Rebuild opens on the piano library `library`, saved over it, its name,
    /// format, category and gain as it states them: over the WAVs it was built from that
    /// are still here, or, where it sits in a session holding one of them, over the
    /// session's WAVs as Build piano library… takes them, and any of those WAVs outside
    /// it. None for a library that names no WAV it was built from; why not, while the
    /// session is still being read.
    pub fn rebuild(
        library: u64,
        workspace: &Workspace,
        sessions: &Sessions,
    ) -> Result<Option<Sheet>, String> {
        let Some(entity) = workspace.get(library) else {
            return Ok(None);
        };
        let from = workspace.built_from(library);
        if from.is_empty() {
            return Ok(None);
        }
        let here = |wav: &BuiltFrom| wav.wav.filter(|id| workspace.get(*id).is_some());
        let (present, gone): (Vec<&BuiltFrom>, Vec<&BuiltFrom>) =
            from.iter().partition(|wav| here(wav).is_some());
        let noted: Vec<u64> = present.into_iter().filter_map(here).collect();
        let dir = (entity.path.as_ref()).map_or_else(LibPath::root, LibPath::parent);
        let in_dir = |id: &u64| {
            let at = workspace.get(*id).and_then(|wav| wav.path.as_ref());
            at.is_some_and(|at| at.parent() == dir)
        };
        let session = match noted.iter().any(in_dir) {
            true => session_in(&dir, workspace, sessions)?,
            false => None,
        };
        let holds_noted =
            |session: &crate::sessions::Session| noted.iter().any(|id| session.wavs.contains(id));
        let ids = match session.filter(holds_noted) {
            Some(mut session) => {
                let outside = noted.iter().filter(|id| !session.wavs.contains(id));
                let outside: Vec<u64> = outside.copied().collect();
                session.wavs.extend(outside);
                session.wavs
            }
            None => noted,
        };
        let (wavs, left_out, stated) = sources(&ids, workspace, sessions);
        let named = crate::document::piano::named(entity).and_then(Result::ok);
        let name = named.map_or_else(
            || crate::newpiano::session_name(&entity.name),
            |named| named.name,
        );
        let gone = gone.into_iter().map(|wav| wav.name.clone()).collect();
        let fresh = Sheet::of(dir, &name, wavs, left_out, stated);
        let kind = library_says(entity, |library| Kind::from_code(library.kind_code())).flatten();
        Ok(Some(Sheet {
            version: crate::document::piano::version(entity).unwrap_or_default(),
            kind: kind.unwrap_or(fresh.kind),
            gain: library_says(entity, |library| library.gain()).unwrap_or(fresh.gain),
            rebuilds: Some((library, gone)),
            read_over: Some(entity.bytes_stamp),
            ..fresh
        }))
    }

    /// Open the sheet, asking the library again for each WAV it could not read, to read
    /// it or refuse with why.
    pub fn open_in(self, workspace: &mut Workspace) {
        for id in &self.wavs {
            workspace.retry(*id);
        }
        workspace.piano_build = Some(self);
    }

    /// The sheet over `wavs`, its library named `name` and saved in `dir`,
    /// with the names of the WAVs `left_out` of it. The category, cleaning and decay
    /// start as the WAVs' settings, `stated` by each name, say where they agree.
    fn of(
        dir: LibPath,
        name: &str,
        wavs: Vec<u64>,
        left_out: Vec<String>,
        stated: Vec<(String, wav::Settings)>,
    ) -> Sheet {
        let named = (stated.iter()).map(|(name, settings)| (name.as_str(), settings));
        let kind = take_build::stated_kind(named).ok().flatten();
        let settings = || stated.iter().map(|(_, settings)| settings);
        let name = name.trim().to_string();
        Sheet {
            dir,
            wavs,
            left_out,
            rebuilds: None,
            read_over: None,
            name,
            kind: kind.unwrap_or(Kind::Grand),
            version: Version::default(),
            clean: agreed(settings(), |settings| settings.clean).unwrap_or(true),
            decays: stated_decays(settings()),
            gain: encode::DEFAULT_GAIN,
            building: None,
            refused: None,
        }
    }

    /// Why the library cannot be built yet, in words for the user: no WAV is here or
    /// marks a hit, the library it rebuilds cannot be built over now, or its name holds
    /// nothing the library's name field takes.
    fn refusal(&self, workspace: &Workspace) -> Option<String> {
        if self.wavs.is_empty() {
            let why = match self.left_out.is_empty() {
                true => "None of its WAVs are here",
                false => "Detect first, or mark the hits by hand",
            };
            return Some(why.to_string());
        }
        if let Some(why) =
            (self.rebuilds.as_ref()).and_then(|(id, _)| blocked(workspace, *id, self.read_over))
        {
            return Some(why);
        }
        let name = self.library_name();
        if name.is_empty() {
            return Some(match self.name.trim().chars().next() {
                None => "Name the library".to_string(),
                Some(refused) => format!(
                    "A piano library's name field can't hold {}",
                    shown_char(refused)
                ),
            });
        }
        encode::check_options(&Options::new(&name), self.version)
            .err()
            .map(|e| e.to_string())
    }

    /// The name the library is built under: the typed one without the characters its name
    /// field cannot hold, cut to fit.
    fn library_name(&self) -> String {
        npno::fitted_name(self.name.trim()).trim().to_string()
    }

    fn rules(&self) -> Rules {
        Rules {
            gain: self.gain,
            ..Rules::new(self.version, self.kind).decaying(self.decays)
        }
    }
}

/// What those of `stated` that say anything of `of` say, where they agree.
fn agreed<'s>(
    stated: impl IntoIterator<Item = &'s wav::Settings>,
    of: fn(&wav::Settings) -> Option<bool>,
) -> Option<bool> {
    let said: BTreeSet<bool> = stated.into_iter().filter_map(of).collect();
    match said.len() {
        1 => said.first().copied(),
        _ => None,
    }
}

/// Whether held notes decay, as the WAVs' settings `stated` say where they agree: they do
/// where those that say disagree, or none says.
pub(crate) fn stated_decays<'s>(stated: impl IntoIterator<Item = &'s wav::Settings>) -> bool {
    agreed(stated, |settings| settings.decays).unwrap_or(true)
}

/// The session `dir` is, none where it is no session, as the library's top level never
/// is. Why not, while what one of its WAVs states is still being read.
fn session_in(
    dir: &LibPath,
    workspace: &Workspace,
    sessions: &Sessions,
) -> Result<Option<crate::sessions::Session>, String> {
    if *dir == LibPath::root() {
        return Ok(None);
    }
    match crate::sessions::made_in(dir, workspace, sessions) {
        Some(crate::sessions::Made::Session(session)) => Ok(Some(session)),
        Some(crate::sessions::Made::Plain | crate::sessions::Made::Mixed(_)) => Ok(None),
        None => {
            crate::sessions::read_unknown(dir, workspace, sessions);
            Err(format!("“{}” is still being read", dir.leaf()))
        }
    }
}

/// Why the library `id` cannot be built over now: it is gone; it holds unsaved edits,
/// which a save over it would leave held over the new library; a save of it is yet to
/// land, whose answer would let go of what a rebuild asks it to name; or it holds other
/// bytes than those of `stamp` the sheet read its settings from.
fn blocked(workspace: &Workspace, id: u64, stamp: Option<u64>) -> Option<String> {
    let Some(library) = workspace.get(id) else {
        return Some("The library is gone".to_string());
    };
    if library.is_unsaved() {
        return Some(format!("Save or revert {} first", library.name));
    }
    if workspace.unfiled(id) || workspace.saves_asked(id) {
        return Some(format!("{} is still saving", library.name));
    }
    (stamp != Some(library.bytes_stamp))
        .then(|| format!("{} changed. Rebuild it again.", library.name))
}

/// Of the WAVs `ids`, those a build reads, the names of those it leaves out as they mark
/// no stroke, and what the settings of those it reads say. One whose marks are not known
/// yet, or that does not read as a WAV, is read, to be built from or refused with why.
fn sources(
    ids: &[u64],
    workspace: &Workspace,
    sessions: &Sessions,
) -> (Vec<u64>, Vec<String>, Vec<(String, wav::Settings)>) {
    let (mut wavs, mut left_out, mut stated) = (Vec::new(), Vec::new(), Vec::new());
    for entity in ids.iter().filter_map(|id| workspace.get(*id)) {
        match sessions
            .of(workspace, entity)
            .filter(|said| said.audio.is_some())
        {
            Some(said) if crate::detecting::strokes(&said.take.marks).next().is_none() => {
                left_out.push(entity.name.clone());
            }
            Some(said) => {
                wavs.push(entity.id);
                stated.push((entity.name.clone(), said.take.settings));
            }
            None => wavs.push(entity.id),
        }
    }
    (wavs, left_out, stated)
}

/// `c` as a refusal names it: quoted, or by its code point where it draws as a space or
/// as nothing.
fn shown_char(c: char) -> String {
    // The format characters that draw as nothing: soft hyphen, zero-width and direction
    // marks, word joiners, directional isolates and the byte order mark.
    let unseen = match u32::from(c) {
        0xad | 0x61c | 0xfeff => true,
        0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2069 => true,
        _ => c.is_whitespace() || c.is_control(),
    };
    match unseen {
        true => format!("U+{:04X}", u32::from(c)),
        false => format!("“{c}”"),
    }
}

/// A WAV as the build reads it: its file, and how it is built.
#[derive(Serialize, Deserialize)]
struct Read {
    name: String,
    bytes: wire::Handed,
    clean: bool,
    pitches: Vec<(u8, u8)>,
}

impl Read {
    /// The take in the WAV's bytes, as the build reads it, handed to `f`.
    fn with<T>(
        self,
        f: impl FnOnce(&take_build::Take) -> drawbar_format::error::Result<T>,
    ) -> Result<T, String> {
        let bytes = self.bytes.into_inner().unwrap_or_default();
        if let Some(why) = crate::document::wav::web_refusal(bytes.len()) {
            return Err(format!("{}: {why}", self.name));
        }
        let named = |e: drawbar_format::error::Error| format!("{}: {e}", self.name);
        let audio = wav::read(&bytes).map_err(named)?;
        let marks = wav::read_marks(&bytes).map_err(named)?;
        let settings = wav::read_settings(&bytes).map_err(named)?;
        drop(bytes);
        let take = take_build::Take {
            clean: self.clean,
            ..take_build::Take::stated(&self.name, &audio, &marks, &settings).map_err(named)?
        };
        f(&take).map_err(named)
    }
}

/// The second read of a WAV: its strokes measured.
#[derive(Serialize, Deserialize)]
pub struct MeasureWav(Read);

impl From<MeasureWav> for Task {
    fn from(work: MeasureWav) -> Task {
        Task::MeasureWav(work)
    }
}

impl Work for MeasureWav {
    type Answer = Result<(Vec<Measure>, Option<Heard>), String>;

    fn run(self, _: &Progress) -> Self::Answer {
        let pitches = self.0.pitches.clone();
        self.0.with(|take| {
            let noise = take_build::noise(take);
            let measured = take_build::measured(take, noise.as_ref(), &pitches)?;
            let measures = measured.iter().map(Measure::of).collect();
            Ok((measures, noise.as_ref().map(Heard::of)))
        })
    }
}

/// The third read of a WAV: its strokes cut as `settings` says, each by its label and
/// shift, and coded.
#[derive(Serialize, Deserialize)]
pub struct CutWav {
    read: Read,
    settings: Settings,
    /// The noise its measure found.
    noise: Option<Heard>,
}

impl From<CutWav> for Task {
    fn from(work: CutWav) -> Task {
        Task::CutWav(work)
    }
}

impl Work for CutWav {
    type Answer = Result<(Vec<Coded>, usize), String>;

    fn run(self, _: &Progress) -> Self::Answer {
        let (pitches, settings) = (self.read.pitches.clone(), self.settings);
        let noise = self.noise.map(Heard::noise);
        let set = |label: &str, shift: i32| {
            (settings.iter())
                .find(|(at, by, _)| at == label && *by == shift)
                .map(|(_, _, set)| set.setting())
        };
        let mut coded = Vec::new();
        let clipped = (self.read).with(|take| {
            take_build::recordings(take, noise.as_ref(), &pitches, set, |recording| {
                coded.push(Coded::of(code_recording(&recording)?));
                Ok(())
            })
        })?;
        Ok((coded, clipped))
    }
}

/// A built library, and what the build reports about it.
#[derive(Debug)]
pub struct Built {
    bytes: Vec<u8>,
    /// How many strokes of the attack bank it holds.
    hits: usize,
    roots: usize,
}

/// A stroke's measures as they cross from the work, its numbers as their bits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Measure {
    label: String,
    shift: i32,
    root: u8,
    bank: u8,
    /// Its layer tag: whether by index, and its number.
    layer: (bool, u8),
    peak: u32,
    level: Option<u64>,
}

impl Measure {
    fn of(measured: &Measured) -> Measure {
        Measure {
            label: measured.label.clone(),
            shift: measured.shift,
            root: measured.root,
            bank: measured.bank.code(),
            layer: match measured.layer {
                LayerTag::Index(n) => (true, n),
                LayerTag::Value(n) => (false, n),
            },
            peak: measured.peak.to_bits(),
            level: measured.level.map(f64::to_bits),
        }
    }

    fn measured(&self, file: &str) -> Result<Measured, String> {
        Ok(Measured {
            file: file.to_string(),
            label: self.label.clone(),
            shift: self.shift,
            root: self.root,
            bank: Bank::from_code(self.bank).ok_or("a stroke of no bank")?,
            layer: match self.layer {
                (true, n) => LayerTag::Index(n),
                (false, n) => LayerTag::Value(n),
            },
            peak: f32::from_bits(self.peak),
            level: self.level.map(f64::from_bits),
        })
    }
}

/// A hum's mains, each harmonic over the hiss, and the mains through the take.
type HumBits = (u32, Vec<(u32, u64)>, Vec<(u64, u64)>);

/// A WAV's noise as it crosses to and from the work, its numbers as their bits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Heard {
    rate: u32,
    hum: Option<HumBits>,
    hiss: Option<Vec<u64>>,
}

impl Heard {
    fn of(noise: &Noise) -> Heard {
        let bits = |(a, b): &(f64, f64)| (a.to_bits(), b.to_bits());
        Heard {
            rate: noise.rate,
            hum: noise.hum.as_ref().map(|hum| {
                let harmonics = hum.harmonics.iter().map(|(k, db)| (*k, db.to_bits()));
                (
                    hum.mains,
                    harmonics.collect(),
                    hum.track.iter().map(bits).collect(),
                )
            }),
            hiss: (noise.hiss.as_ref()).map(|hiss| hiss.iter().map(|p| p.to_bits()).collect()),
        }
    }

    fn noise(self) -> Noise {
        let float = |(a, b): (u64, u64)| (f64::from_bits(a), f64::from_bits(b));
        Noise {
            rate: self.rate,
            hum: self.hum.map(|(mains, harmonics, track)| Hum {
                mains,
                harmonics: (harmonics.into_iter())
                    .map(|(k, db)| (k, f64::from_bits(db)))
                    .collect(),
                track: track.into_iter().map(float).collect(),
            }),
            hiss: (self.hiss).map(|hiss| hiss.into_iter().map(f64::from_bits).collect()),
        }
    }
}

/// The settings of a WAV's strokes, each by its label and shift.
type Settings = Vec<(String, i32, Set)>;

/// A stroke's [`Setting`], its numbers as their bits.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Set {
    value: u8,
    gain: u32,
    under: Option<u64>,
}

impl Set {
    fn of(setting: Setting) -> Set {
        Set {
            value: setting.value,
            gain: setting.gain.to_bits(),
            under: setting.under_attack.map(f64::to_bits),
        }
    }

    fn setting(self) -> Setting {
        Setting {
            value: self.value,
            gain: f32::from_bits(self.gain),
            under_attack: self.under.map(f64::from_bits),
        }
    }
}

/// A coded stroke as it crosses from the work, its numbers as their bits.
#[derive(Debug, Serialize, Deserialize)]
pub struct Coded {
    root: u8,
    bank: u8,
    layer: u8,
    channels: u16,
    sustain: Option<(u32, u32)>,
    under: Option<u64>,
    shift: i32,
    level: Option<u64>,
    seeds: [[i16; 4]; 2],
    #[serde(with = "wire::bytes")]
    audio: Vec<u8>,
    owned: usize,
    starts: Vec<usize>,
    marks: [u32; 4],
}

impl Coded {
    fn of(stroke: CodedStroke) -> Coded {
        Coded {
            root: stroke.root,
            bank: stroke.bank.code(),
            layer: stroke.layer,
            channels: stroke.channels,
            sustain: (stroke.sustain).map(|held| (held.start(), held.length())),
            under: stroke.under_attack.map(f64::to_bits),
            shift: stroke.shift,
            level: stroke.level.map(f64::to_bits),
            seeds: stroke.seeds,
            audio: stroke.audio,
            owned: stroke.owned,
            starts: stroke.starts,
            marks: stroke.marks,
        }
    }

    fn stroke(self) -> Result<CodedStroke, String> {
        Ok(CodedStroke {
            root: self.root,
            bank: Bank::from_code(self.bank).ok_or("a stroke of no bank")?,
            layer: self.layer,
            channels: self.channels,
            sustain: match self.sustain {
                Some((start, length)) => Some(Loop::new(start, length).ok_or("an empty loop")?),
                None => None,
            },
            under_attack: self.under.map(f64::from_bits),
            shift: self.shift,
            level: self.level.map(f64::from_bits),
            seeds: self.seeds,
            audio: self.audio,
            owned: self.owned,
            starts: self.starts,
            marks: self.marks,
        })
    }
}

/// A build in flight, a WAV at a time.
struct Building {
    /// Each WAV by id, with its name and the stamp of the bytes and take first read.
    wavs: Vec<(u64, String, Option<crate::sessions::Said>)>,
    clean: bool,
    pass: Pass,
    /// The next WAV to read in this pass.
    next: usize,
    /// Each WAV's strokes, by file, root, bank and layer, as its marks name them.
    named: Vec<(usize, u8, Bank, LayerTag)>,
    pitches: Vec<(u8, u8)>,
    measured: Vec<Measured>,
    /// Each WAV's noise, by file, from its measure to its cut.
    noises: BTreeMap<String, Heard>,
    /// Each stroke's setting, by file, once every WAV is measured.
    settings: BTreeMap<String, Settings>,
    coded: Vec<CodedStroke>,
    /// Samples that saturated at int16 while resampling.
    clipped: usize,
    job: Option<Step>,
}

/// The read a build is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Marks,
    Measure,
    Cut,
}

enum Step {
    Measure(Job<<MeasureWav as Work>::Answer>),
    Cut(Job<<CutWav as Work>::Answer>),
}

/// What [`Building::poll`] says.
enum Polled {
    Running(String),
    Done(Result<Built, String>),
}

impl Building {
    fn start(sheet: &Sheet) -> Building {
        Building {
            wavs: (sheet.wavs.iter())
                .map(|id| (*id, String::new(), None))
                .collect(),
            clean: sheet.clean,
            pass: Pass::Marks,
            next: 0,
            named: Vec::new(),
            pitches: Vec::new(),
            measured: Vec::new(),
            noises: BTreeMap::new(),
            settings: BTreeMap::new(),
            coded: Vec::new(),
            clipped: 0,
            job: None,
        }
    }

    /// Take in the step that answered and start the next: the next WAV of this pass
    /// once it is read, or the library once every WAV is coded.
    fn poll(&mut self, ctx: &egui::Context, sheet: &Sheet, workspace: &Workspace) -> Polled {
        if let Some(job) = self.job.take() {
            match self.take_in(job) {
                Ok(true) => {}
                Ok(false) => return Polled::Running(self.said()),
                Err(why) => return Polled::Done(Err(why)),
            }
        }
        while self.next == self.wavs.len() {
            let next = match self.pass {
                Pass::Marks => self.checked(sheet).map(|()| Pass::Measure),
                Pass::Measure => self.set(sheet.version).map(|()| Pass::Cut),
                Pass::Cut => return Polled::Done(self.built(sheet)),
            };
            match next {
                Ok(pass) => (self.pass, self.next) = (pass, 0),
                Err(why) => return Polled::Done(Err(why)),
            }
        }
        if self.pass == Pass::Marks {
            return match self.name_strokes(workspace) {
                Ok(()) => {
                    ctx.request_repaint();
                    Polled::Running(self.said())
                }
                Err(why) => Polled::Done(Err(why)),
            };
        }
        let bytes = match self.read(workspace) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                ctx.request_repaint();
                return Polled::Running(self.said());
            }
            Err(why) => return Polled::Done(Err(why)),
        };
        let at = self.next;
        self.next += 1;
        let name = self.wavs[at].1.clone();
        let settings = self.settings.get(&name).cloned().unwrap_or_default();
        let read = Read {
            name,
            bytes: wire::Handed::new(bytes),
            clean: self.clean,
            pitches: self.pitches.clone(),
        };
        self.job = Some(match self.pass {
            Pass::Measure => Step::Measure(work::hand(ctx, MeasureWav(read))),
            _ => {
                let noise = self.noises.remove(&read.name);
                let cut = CutWav {
                    read,
                    settings,
                    noise,
                };
                Step::Cut(work::hand(ctx, cut))
            }
        });
        Polled::Running(self.said())
    }

    /// What the build is doing: "Measuring 3 of 200".
    fn said(&self) -> String {
        let doing = match self.pass {
            Pass::Marks => "Reading",
            Pass::Measure => "Measuring",
            Pass::Cut => "Cutting",
        };
        format!("{doing} {} of {}", self.next.max(1), self.wavs.len())
    }

    /// The next WAV, once it is read, whose read is asked for meanwhile. Its bytes are
    /// the ones the build first read, let go of for room or not.
    fn next_read<'w>(
        &mut self,
        workspace: &'w Workspace,
    ) -> Result<Option<&'w crate::workspace::LocalEntity>, String> {
        let (id, name, stamp) = &mut self.wavs[self.next];
        let entity = workspace.get(*id).ok_or("a WAV left the library")?;
        *name = entity.name.clone();
        let said = crate::sessions::said_stamp(workspace, entity);
        if stamp.is_some_and(|stamp| stamp != said) {
            return Err(format!("{name} changed while the library was built"));
        }
        *stamp = Some(said);
        if let Some(why) = crate::sessions::not_read(entity) {
            return Err(format!("Could not read {name}: {why}"));
        }
        if entity.unread() {
            workspace.hurry(*id);
            return Ok(None);
        }
        Ok(Some(entity))
    }

    /// The bytes of the next WAV, or none while it is read.
    fn read(&mut self, workspace: &Workspace) -> Result<Option<Vec<u8>>, String> {
        let Some(entity) = self.next_read(workspace)? else {
            return Ok(None);
        };
        let bytes = (workspace.whole(entity.id))
            .map_err(|e| format!("Could not read {}: {e}", entity.name))?;
        Ok(Some(bytes.into_owned()))
    }

    /// Keep the strokes the marks of the next WAV name, from its chunks alone, once it is
    /// read.
    fn name_strokes(&mut self, workspace: &Workspace) -> Result<(), String> {
        let Some(entity) = self.next_read(workspace)? else {
            return Ok(());
        };
        let name = entity.name.clone();
        let skim = (crate::sessions::said(workspace, entity))
            .unwrap_or_else(|| Err("not read".to_string()))
            .map_err(|e| format!("{name}: {e}"))?;
        let cuts = take_build::cuts(&name, &skim.marks, skim.frames).map_err(|e| e.to_string())?;
        let at = self.next;
        self.named
            .extend(cuts.iter().map(|cut| (at, cut.root, cut.bank, cut.layer)));
        self.next += 1;
        Ok(())
    }

    /// Refuse, before any WAV is measured, WAVs that share a name, which each is kept by
    /// between the reads, and a library whose strokes clash: two WAVs that mark one
    /// stroke, or layers the library cannot state. Otherwise, find the roots
    /// pitched out to reach every key.
    fn checked(&mut self, sheet: &Sheet) -> Result<(), String> {
        let mut names = BTreeSet::new();
        if let Some((_, name, _)) = (self.wavs.iter()).find(|(_, name, _)| !names.insert(name)) {
            return Err(format!("Two WAVs are named {name}"));
        }
        let mut seen: BTreeMap<(u8, u8, LayerTag), usize> = BTreeMap::new();
        for (wav, root, bank, layer) in &self.named {
            if let Some(first) = seen.insert((*root, bank.code(), *layer), *wav) {
                return Err(format!(
                    "{} is in {} and {}",
                    crate::document::overview::hit_name((*root, *layer)),
                    self.wavs[first].1,
                    self.wavs[*wav].1
                ));
            }
        }
        let named: Vec<(u8, Bank, LayerTag)> = (self.named.iter())
            .map(|(_, root, bank, layer)| (*root, *bank, *layer))
            .collect();
        let values = encode::layer_values(&named, sheet.version)
            .map_err(|clash| format!("{} mixes l and v layers", note::name(clash.root)))?;
        let highest = sheet.version.highest_played_layer();
        if let Some(((wav, root, _, layer), _)) = (self.named.iter())
            .zip(&values)
            .find(|(_, value)| **value > highest)
        {
            return Err(format!(
                "{}: {} is past the {} layers",
                self.wavs[*wav].1,
                crate::document::overview::hit_name((*root, *layer)),
                sheet.version
            ));
        }
        let roots: BTreeSet<u8> = named.iter().map(|(root, _, _)| *root).collect();
        self.pitches = take_build::pitches(&roots, sheet.version == Version::V6);
        Ok(())
    }

    /// Take in `job` where it answered: a WAV's measures, or its coded strokes. Say
    /// whether it did.
    fn take_in(&mut self, job: Step) -> Result<bool, String> {
        let name = self.wavs[self.next - 1].1.clone();
        match job {
            Step::Measure(job) => match job.poll() {
                Answer::Running => self.job = Some(Step::Measure(job)),
                Answer::Died => return Err(job.died("Measuring")),
                Answer::Answered(measures) => {
                    let (measures, noise) = measures?;
                    for measure in measures {
                        self.measured.push(measure.measured(&name)?);
                    }
                    if let Some(noise) = noise {
                        self.noises.insert(name, noise);
                    }
                    return Ok(true);
                }
            },
            Step::Cut(job) => match job.poll() {
                Answer::Running => self.job = Some(Step::Cut(job)),
                Answer::Died => return Err(job.died("Cutting")),
                Answer::Answered(coded) => {
                    let (coded, clipped) = coded?;
                    for stroke in coded {
                        self.coded.push(stroke.stroke()?);
                    }
                    self.clipped += clipped;
                    return Ok(true);
                }
            },
        }
        Ok(false)
    }

    /// Set every stroke measured, as a `version` library builds it, for the pass that
    /// cuts them.
    fn set(&mut self, version: Version) -> Result<(), String> {
        let measured = std::mem::take(&mut self.measured);
        let settings = take_build::settings(&measured, version, version == Version::V6)
            .map_err(|e| e.to_string())?;
        for (stroke, setting) in measured.into_iter().zip(settings) {
            let set = (stroke.label, stroke.shift, Set::of(setting));
            self.settings.entry(stroke.file).or_default().push(set);
        }
        Ok(())
    }

    /// The library the coded strokes make, under the sheet's rules.
    fn built(&mut self, sheet: &Sheet) -> Result<Built, String> {
        let coded = std::mem::take(&mut self.coded);
        let options = Options::new(&sheet.library_name());
        let library = build_coded(&sheet.rules(), &options, coded).map_err(|e| e.to_string())?;
        let roots = library.roots().len();
        let hits = (library.strokes().iter())
            .filter(|stroke| stroke.bank_code() == Bank::Attack.code())
            .count();
        let mut file = std::io::Cursor::new(Vec::new());
        library.write_to(&mut file).map_err(|e| e.to_string())?;
        Ok(Built {
            bytes: file.into_inner(),
            hits,
            roots,
        })
    }
}

/// Save `built`, the library built over `sheet`'s WAVs: over the library it rebuilds,
/// or else in the sheet's folder under its name, numbered past a file there of that
/// name. Say what was built, and how many samples resampling `clipped`. This is where a
/// build becomes part of the library, as one change with what it names.
fn commit(
    sheet: &Sheet,
    built: Built,
    clipped: usize,
    workspace: &mut Workspace,
    log: &mut Log,
) -> Result<u64, String> {
    let (id, outside) = match &sheet.rebuilds {
        Some((id, _)) => {
            if let Some(why) = blocked(workspace, *id, sheet.read_over) {
                return Err(why);
            }
            let name = workspace.get(*id).map_or("", |library| &library.name);
            let name = name.to_string();
            if !workspace.save_rebuilt(*id, built.bytes, log) {
                log.say(format!("“{name}” is unchanged."));
                if names_others(workspace, *id, &sheet.wavs) {
                    workspace.note_built_from(*id, sheet.wavs.clone());
                    workspace.save_again(*id);
                }
                return Ok(*id);
            }
            (*id, workspace.note_built_from(*id, sheet.wavs.clone()))
        }
        None => {
            let wanted = names::portable(&format!(
                "{}.{}",
                sheet.name.trim(),
                drawbar_format::formats::npno::FORMAT
            ));
            let taken: BTreeSet<String> = (workspace.entities().iter())
                .filter_map(|entity| entity.path.as_ref())
                .filter(|at| at.parent() == sheet.dir)
                .map(|at| names::key(at.leaf()))
                .collect();
            let leaf = names::free(&wanted, |key| taken.contains(key));
            let id = workspace.ingest_undecoded(leaf.clone(), Origin::Fresh, built.bytes);
            let outside = workspace.note_built_from(id, sheet.wavs.clone());
            workspace.place(id, sheet.dir.join(&leaf));
            (id, outside)
        }
    };
    if clipped > 0 {
        log.warn("The sound clipped. Lower the recording's level and rebuild.");
    }
    log.say(format!(
        "Built {} over {}.",
        counted(built.hits, "hit", "hits"),
        counted(built.roots, "note", "notes")
    ));
    match outside {
        0 => {}
        1 => log.say("1 WAV outside the library isn't listed."),
        n => log.say(format!("{n} WAVs outside the library aren't listed.")),
    }
    Ok(id)
}

/// Whether the piano library `id` names other WAVs than those of `wavs` in the library.
fn names_others(workspace: &Workspace, id: u64, wavs: &[u64]) -> bool {
    let named: BTreeSet<Option<u64>> = (workspace.built_from(id).iter())
        .map(|wav| wav.wav)
        .collect();
    let kept = wavs
        .iter()
        .filter(|wav| workspace.get(**wav).is_some_and(|wav| wav.kept));
    named != kept.map(|wav| Some(*wav)).collect()
}

/// What the dock asks a build sheet for: over a WAV, or again over a piano library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Over(u64),
    Rebuild(u64),
}

impl Ask {
    /// Whether a folder it builds from is one of `detecting`, whose marks a build would
    /// read from before Detect writes them: the WAV's, or the library's and those of the
    /// WAVs it was built from.
    fn waits(self, workspace: &Workspace, detecting: &[LibPath]) -> bool {
        let ids: Vec<u64> = match self {
            Ask::Over(id) => vec![id],
            Ask::Rebuild(id) => (workspace.built_from(id).iter())
                .filter_map(|wav| wav.wav)
                .chain([id])
                .collect(),
        };
        (ids.iter())
            .filter_map(|id| workspace.get(*id)?.path.as_ref())
            .any(|at| detecting.contains(&at.parent()))
    }
}

/// Open the sheet the dock asked for, from the library as it is now: not while a sheet is
/// open, nor over a folder whose Detect runs in one of `detecting`. A session's decay
/// starts as `held` holds it, as in [`Sheet::over`].
fn open_asked(
    workspace: &mut Workspace,
    sessions: &Sessions,
    detecting: &[LibPath],
    held: &[(LibPath, bool)],
    log: &mut Log,
) {
    let Some(ask) = workspace.take_piano_ask() else {
        return;
    };
    if workspace.piano_build.is_some() {
        return;
    }
    if ask.waits(workspace, detecting) {
        return log.say("Detect is running");
    }
    let sheet = match ask {
        Ask::Over(id) => Sheet::over(id, workspace, sessions, held).map(Some),
        Ask::Rebuild(id) => Sheet::rebuild(id, workspace, sessions),
    };
    match sheet {
        Ok(Some(sheet)) => sheet.open_in(workspace),
        Ok(None) => {}
        Err(why) => log.say(why),
    }
}

/// The Build piano library sheet the dock asked for, while one is open, and the library
/// once it is built and saved, by id. A sheet over a folder whose Detect runs in one of
/// `detecting` does not open; one over a session `held` names starts with its decay.
pub fn dialog(
    ctx: &egui::Context,
    workspace: &mut Workspace,
    sessions: &Sessions,
    detecting: &[LibPath],
    held: &[(LibPath, bool)],
    log: &mut Log,
) -> Option<u64> {
    open_asked(workspace, sessions, detecting, held, log);
    let mut sheet = workspace.piano_build.take()?;
    let mut said = None;
    if let Some(mut building) = sheet.building.take() {
        match building.poll(ctx, &sheet, workspace) {
            Polled::Running(now) => {
                said = Some(now);
                sheet.building = Some(building);
            }
            Polled::Done(Ok(built)) => {
                match commit(&sheet, built, building.clipped, workspace, log) {
                    Ok(id) => return Some(id),
                    Err(why) => refuse(&mut sheet, why, log),
                }
            }
            Polled::Done(Err(why)) => refuse(&mut sheet, why, log),
        }
    }
    let (mut build, mut cancel) = (false, false);
    egui::Modal::new(egui::Id::new("build_piano"))
        .frame(crate::sheet::frame(&ctx.style().visuals))
        .show(ctx, |ui| {
            ui.set_width(crate::sheet::width(ui.ctx(), 480.0));
            let (title, verb, replaces) = match &sheet.rebuilds {
                Some((id, _)) => {
                    let library = workspace.get(*id);
                    let replaces = library.map(|library| format!("Replaces {}", library.name));
                    ("Rebuild piano library", REBUILD, replaces)
                }
                None => ("Build piano library", "Build", None),
            };
            crate::sheet::heading(ui, title, Some(sheet.dir.as_str()));
            crate::sheet::section(ui, |ui| {
                ui.add_enabled_ui(sheet.building.is_none(), |ui| sheet.choices(ui));
                let quiet = crate::app::caption(ui.visuals());
                let gone = sheet.rebuilds.as_ref().map_or(&[][..], |(_, gone)| gone);
                for (why, names) in [("No hits", &sheet.left_out[..]), ("Missing", gone)] {
                    if !names.is_empty() {
                        ui.label(egui::RichText::new(left_out_said(why, names)).color(quiet));
                    }
                }
                if let Some(replaces) = replaces {
                    ui.colored_label(crate::app::warn(ui.visuals()), replaces);
                }
                let refusal = sheet.refusal(workspace);
                if let Some(why) = refusal.as_deref().or(sheet.refused.as_deref()) {
                    ui.colored_label(crate::app::bad(ui.visuals()), why);
                }
            });
            crate::sheet::foot(
                ui,
                |ui| {
                    if let Some(said) = &said {
                        ui.spinner();
                        ui.label(egui::RichText::new(said).small().weak());
                    }
                },
                |ui| {
                    let ready = sheet.building.is_none() && sheet.refusal(workspace).is_none();
                    let primary = ui.add_enabled_ui(ready, |ui| {
                        crate::sheet::primary(ui, None, verb).clicked()
                    });
                    build = primary.inner;
                    cancel = crate::sheet::secondary(ui, None, "Cancel").clicked();
                },
            );
        });
    if cancel {
        return None;
    }
    if build {
        sheet.refused = None;
        sheet.building = Some(Building::start(&sheet));
        ctx.request_repaint();
    }
    workspace.piano_build = Some(sheet);
    None
}

/// Say why the build stopped, in the log and on the sheet.
fn refuse(sheet: &mut Sheet, why: String, log: &mut Log) {
    log.error(format!("build piano library: {why}"));
    sheet.refused = Some(why);
}

/// "No hits, left out: a.wav, b.wav and 3 more", for `why` "No hits".
fn left_out_said(why: &str, names: &[String]) -> String {
    const SHOWN: usize = 2;
    let shown = names[..names.len().min(SHOWN)].join(", ");
    match names.len().checked_sub(SHOWN) {
        Some(more) if more > 0 => format!("{why}, left out: {shown} and {more} more"),
        _ => format!("{why}, left out: {shown}"),
    }
}

impl Sheet {
    /// The sheet's choices: name, category, format, cleaning, decay and gain.
    fn choices(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("build_piano_choices")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(240.0));
                ui.end_row();
                ui.label(crate::document::audition::CATEGORY);
                egui::ComboBox::from_id_salt("build_piano_category")
                    .selected_text(crate::document::piano::kind_name(self.kind.code()))
                    .show_ui(ui, |ui| {
                        for kind in Kind::ALL {
                            let name = crate::document::piano::kind_name(kind.code());
                            ui.selectable_value(&mut self.kind, kind, name);
                        }
                    });
                ui.end_row();
                ui.label("Format");
                egui::ComboBox::from_id_salt("build_piano_format")
                    .selected_text(self.version.to_string())
                    .show_ui(ui, |ui| {
                        for version in Version::ALL {
                            ui.selectable_value(&mut self.version, version, version.to_string());
                        }
                    })
                    .response
                    .on_hover_text("5.x for older instruments");
                ui.end_row();
                ui.label("Gain");
                let mut db = f64::from(self.gain) / 10.0;
                let gain = egui::DragValue::new(&mut db)
                    .range(-12.8..=12.7)
                    .speed(0.1)
                    .fixed_decimals(1)
                    .suffix(" dB");
                if ui.add(gain).changed() {
                    self.gain = (db * 10.0).round().clamp(-128.0, 127.0) as i8;
                }
                ui.end_row();
            });
        ui.checkbox(&mut self.clean, crate::document::audition::CLEAN_AUDIO);
        let mut held = !self.decays;
        ui.checkbox(&mut held, NO_DECAY);
        self.decays = !held;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newpiano::tests::take;
    use crate::workspace::Cause;
    use drawbar_format::formats::npno::encode::{build, Recording};
    use drawbar_format::Entity;

    /// A take of `note`, its one hit marked as the stroke `label`, stating `settings`.
    fn marked(note: u8, label: &str, settings: &wav::Settings) -> Vec<u8> {
        let rate = 44_100;
        let marks = wav::Marks {
            regions: vec![wav::Region {
                start: rate / 2,
                frames: 3 * rate,
                label: label.to_string(),
            }],
            loops: Vec::new(),
        };
        let bytes = wav::with_marks(&take(&[(note, -6.0)]), &marks).unwrap();
        wav::with_settings(&bytes, settings).unwrap()
    }

    /// A library holding `files` in `Ivy/`, and their ids.
    fn library(files: Vec<(&str, Vec<u8>)>) -> (Workspace, Vec<u64>, LibPath) {
        let mut workspace = Workspace::new(crate::testing::context());
        let dir = LibPath::parse("Ivy").unwrap();
        let ids = (files.into_iter())
            .map(|(name, bytes)| {
                let id = workspace.ingest(name.into(), Origin::Fresh, bytes, &mut Log::default());
                workspace.place(id, dir.join(name));
                id
            })
            .collect();
        (workspace, ids, dir)
    }

    /// What the settings of every WAV of `workspace` say, by name.
    fn stated(workspace: &Workspace) -> Vec<(String, wav::Settings)> {
        (workspace.listed())
            .filter_map(|entity| {
                let skim = crate::sessions::skim(entity)?.ok()?;
                Some((entity.name.clone(), skim.settings))
            })
            .collect()
    }

    fn built(sheet: &Sheet, workspace: &Workspace) -> Result<Built, String> {
        let ctx = egui::Context::default();
        let mut building = Building::start(sheet);
        for _ in 0..100_000 {
            match building.poll(&ctx, sheet, workspace) {
                Polled::Running(_) => std::thread::sleep(std::time::Duration::from_millis(1)),
                Polled::Done(done) => return done,
            }
        }
        panic!("the build never ends");
    }

    /// A WAV the library could not read stops the build with the reason.
    #[test]
    fn a_wav_that_failed_to_read_stops_the_build() {
        let settings = wav::Settings::default();
        let (mut workspace, mut ids, dir) =
            library(vec![("Ivy_C4.wav", marked(60, "060-b0-v00", &settings))]);
        let saved = crate::workspace::Saved {
            id: 100,
            name: "Ivy_E4.wav".into(),
            path: Some(dir.join("Ivy_E4.wav")),
            origin: Origin::Fresh,
            content: crate::workspace::Content::unread(1),
            unsaved: None,
        };
        workspace.restore(vec![saved], None, &mut Log::default());
        workspace.unreadable(100, "it is too big".into(), &mut Log::default());
        ids.push(100);
        let sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated(&workspace));
        let refused = built(&sheet, &workspace).unwrap_err();
        assert_eq!(refused, "Could not read Ivy_E4.wav: it is too big");
    }

    /// A WAV stating a value this version does not know still reads, and stops the build
    /// by name.
    #[test]
    fn a_wav_stating_an_unknown_value_stops_the_build() {
        for line in [
            "floor=loud",
            "clean=light",
            "decays=slow",
            "shape=per-pedal",
        ] {
            let settings = wav::Settings::parse(line).unwrap();
            let bytes = marked(60, "060-b0-v00", &settings);
            let (workspace, ids, dir) = library(vec![("Ivy_C4.wav", bytes)]);
            let stated = stated(&workspace);
            assert_eq!(stated[0].1, settings, "read");
            let sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated);
            let refused = built(&sheet, &workspace).unwrap_err();
            assert!(
                refused.starts_with("Ivy_C4.wav: ") && refused.contains(line),
                "{refused}"
            );
        }
    }

    /// Built a WAV at a time, a session's library is the one built from all its WAVs at
    /// once, with the sheet's category, cleaning, decay and gain.
    #[test]
    fn a_library_built_a_wav_at_a_time_is_the_one_built_whole() {
        let settings = wav::Settings::default();
        let files = vec![
            ("Ivy_C4.wav", marked(60, "060-b0-v00", &settings)),
            ("Ivy_E4.wav", marked(64, "064-b0-v00", &settings)),
        ];
        let (workspace, ids, dir) = library(files.clone());
        let mut sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated(&workspace));
        (sheet.kind, sheet.clean, sheet.decays, sheet.gain) = (Kind::Upright, false, false, -10);
        let streamed = built(&sheet, &workspace).unwrap();

        let read: Vec<(wav::Audio, wav::Marks)> = (files.iter())
            .map(|(_, bytes)| (wav::read(bytes).unwrap(), wav::read_marks(bytes).unwrap()))
            .collect();
        let takes: Vec<take_build::Take> = (files.iter().zip(&read))
            .map(|((name, _), (audio, marks))| take_build::Take {
                file: name,
                audio,
                marks,
                clean: false,
                floor: Default::default(),
            })
            .collect();
        let recordings: Vec<Recording> = (take_build::prepared(&takes, Version::V6, true).unwrap())
            .iter()
            .map(|prepared| prepared.recording().unwrap().0)
            .collect();
        let rules = Rules {
            gain: -10,
            ..Rules::new(Version::V6, Kind::Upright).decaying(false)
        };
        let library = build(&rules, &Options::new("Ivy"), &recordings).unwrap();
        let whole = drawbar_format::to_bytes(&Entity::Piano(library.to_piano().unwrap())).unwrap();
        assert!(streamed.bytes == whole, "the same library");
        let attacks = (library.strokes().iter())
            .filter(|stroke| stroke.bank_code() == Bank::Attack.code())
            .count();
        assert_eq!(
            (streamed.hits, streamed.roots),
            (attacks, library.roots().len())
        );
    }

    /// Each step of a build answers the same through a message, as a browser's worker
    /// runs it, as it does in place.
    #[test]
    fn a_build_answers_the_same_through_a_message() {
        let through = |task: Task| {
            let sent = wire::encode(&task).unwrap();
            let task: Task = wire::decode(sent).unwrap();
            crate::work::answer(task, &Progress::default()).unwrap()
        };
        let read = || Read {
            name: "a.wav".into(),
            bytes: wire::Handed::new(marked(60, "060-b0-v00", &wav::Settings::default())),
            clean: true,
            pitches: vec![(60, 48)],
        };
        let (here, noise) = MeasureWav(read()).run(&Progress::default()).unwrap();
        let there: <MeasureWav as Work>::Answer =
            wire::decode(through(MeasureWav(read()).into())).unwrap();
        assert_eq!(
            format!("{:?}", there.unwrap()),
            format!("{:?}", (&here, &noise))
        );

        let measured: Vec<Measured> = here.iter().map(|m| m.measured("a.wav").unwrap()).collect();
        let settings = take_build::settings(&measured, Version::V6, true).unwrap();
        let settings: Settings = (measured.into_iter().zip(settings))
            .map(|(m, set)| (m.label, m.shift, Set::of(set)))
            .collect();
        let cut = || CutWav {
            read: read(),
            settings: settings.clone(),
            noise: noise.clone(),
        };
        let (here, _) = cut().run(&Progress::default()).unwrap();
        let there: <CutWav as Work>::Answer = wire::decode(through(cut().into())).unwrap();
        let (there, _) = there.unwrap();
        assert_eq!(here.len(), 2, "the stroke and its pitched copy");
        assert_eq!(format!("{there:?}"), format!("{here:?}"));
    }

    /// The sheet starts from what the WAVs state, its name made one the library's name
    /// field holds.
    #[test]
    fn the_sheet_starts_from_what_the_wavs_state() {
        let settings = wav::Settings {
            kind: Some(Kind::Wurlitzer.word().to_string()),
            clean: Some(false),
            decays: Some(false),
            ..wav::Settings::default()
        };
        let files = vec![
            ("a.wav", marked(60, "060-b0-v00", &settings)),
            ("b.wav", marked(64, "064-b0-v00", &settings)),
        ];
        let (workspace, ids, dir) = library(files);
        let sheet = |name: &str| {
            Sheet::of(
                dir.clone(),
                name,
                ids.clone(),
                Vec::new(),
                stated(&workspace),
            )
        };
        let wurlitzer = sheet("Ivy");
        assert_eq!(
            (wurlitzer.kind, wurlitzer.clean, wurlitzer.decays),
            (Kind::Wurlitzer, false, false)
        );
    }

    /// The sheet takes a name as typed and builds the library under it cut to what the
    /// name field holds, saved in a file of the name as typed. A name of nothing the field
    /// holds is refused, naming a character that draws as a space or nothing by its code.
    #[test]
    fn the_sheet_takes_a_name_as_typed_and_fits_it_to_the_name_field() {
        let files = vec![("a.wav", marked(60, "060-b0-v00", &wav::Settings::default()))];
        let (mut workspace, ids, dir) = library(files);
        let mut sheet = Sheet::of(dir, "Flügel #2", ids, Vec::new(), stated(&workspace));
        assert_eq!(sheet.name, "Flügel #2");
        let typed = "Flügel Grand #2, the long one\u{a0}too, really";
        sheet.name = typed.to_string();
        assert_eq!(sheet.refusal(&workspace), None);
        let built = built(&sheet, &workspace).unwrap();
        let library = drawbar_format::from_stream(&mut std::io::Cursor::new(&built.bytes));
        let named = crate::document::piano::snapshot(&library.unwrap()).unwrap();
        assert_eq!(named.unwrap().name, "Flgel Grand 2, the long onetoo");
        let id = commit(&sheet, built, 0, &mut workspace, &mut Log::default()).unwrap();
        let leaf = &workspace.get(id).unwrap().name;
        assert_eq!(*leaf, names::portable(&format!("{typed}.npno")));

        sheet.name = "  ".to_string();
        assert_eq!(
            sheet.refusal(&workspace).as_deref(),
            Some("Name the library")
        );
        for (refused, character) in [
            ("ü", "“ü”"),
            ("##", "“#”"),
            ("\u{200b}", "U+200B"),
            ("\u{2068}ü", "U+2068"),
        ] {
            sheet.name = refused.to_string();
            assert_eq!(
                sheet.refusal(&workspace),
                Some(format!(
                    "A piano library's name field can't hold {character}"
                )),
                "{refused:?}"
            );
        }
    }

    /// Two WAVs marking one stroke, or a layer no velocity selects, are refused once
    /// their marks are read, before any WAV is measured.
    #[test]
    fn a_build_refuses_clashing_strokes_before_measuring() {
        let settings = wav::Settings::default();
        let files = vec![
            ("a.wav", marked(60, "060-b0-v00", &settings)),
            ("b.wav", marked(60, "060-b0-v00", &settings)),
        ];
        let (workspace, ids, dir) = library(files);
        let sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated(&workspace));
        let ctx = egui::Context::default();
        let mut building = Building::start(&sheet);
        let refused = loop {
            match building.poll(&ctx, &sheet, &workspace) {
                Polled::Running(_) => assert!(building.job.is_none(), "nothing measured"),
                Polled::Done(done) => break done.unwrap_err(),
            }
        };
        assert_eq!(refused, "C4 v00 is in a.wav and b.wav");
    }

    /// A WAV let go of for room during a build is read again, not taken for an edit.
    #[test]
    fn a_wav_let_go_of_during_a_build_is_read_again() {
        let settings = wav::Settings::default();
        let files = [
            ("a.wav", marked(60, "060-b0-v00", &settings)),
            ("b.wav", marked(64, "064-b0-v00", &settings)),
        ];
        let mut workspace = Workspace::new(crate::testing::context());
        let dir = LibPath::parse("Ivy").unwrap();
        let saved = (files.iter().enumerate())
            .map(|(at, (name, bytes))| crate::workspace::Saved {
                id: at as u64 + 1,
                name: name.to_string(),
                path: Some(dir.join(name)),
                origin: Origin::Fresh,
                content: crate::workspace::Content::whole(bytes.clone()),
                unsaved: None,
            })
            .collect();
        workspace.restore(saved, None, &mut Log::default());
        let ids = vec![1, 2];
        let sheet = Sheet::of(dir, "Ivy", ids.clone(), Vec::new(), stated(&workspace));
        let ctx = egui::Context::default();
        let mut building = Building::start(&sheet);
        let mut evicted = false;
        let done = loop {
            match building.poll(&ctx, &sheet, &workspace) {
                Polled::Running(_) => {}
                Polled::Done(done) => break done,
            }
            if building.pass == Pass::Measure && !evicted {
                evicted = workspace.evict(ids[1]).is_some();
            }
            if workspace.get(ids[1]).unwrap().unread() {
                let bytes = files[1].1.clone();
                workspace.took(ids[1], Some(bytes), None);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!(evicted, "the WAV was let go of");
        assert!(done.is_ok(), "{done:?}");
    }

    /// A library built is saved in the sheet's folder, under a name of its own beside an
    /// earlier build of the same name.
    #[test]
    fn a_built_library_is_saved_beside_its_wavs() {
        let files = vec![("a.wav", marked(60, "060-b0-v00", &wav::Settings::default()))];
        let (mut workspace, ids, dir) = library(files);
        let sheet = Sheet::of(dir.clone(), "Ivy", ids, Vec::new(), stated(&workspace));
        let mut log = Log::default();
        let first = built(&sheet, &workspace).unwrap();
        let second = built(&sheet, &workspace).unwrap();
        let one = commit(&sheet, first, 0, &mut workspace, &mut log).unwrap();
        let two = commit(&sheet, second, 0, &mut workspace, &mut log).unwrap();
        let path = |id| workspace.get(id).unwrap().path.clone().unwrap();
        assert_eq!(path(one), dir.join("Ivy.npno"));
        assert_ne!(path(two), path(one));
        assert_eq!(path(two).parent(), dir);
    }

    /// Build piano library… on a WAV of a session opens the sheet over the session's
    /// WAVs, named for its folder and saved in it, a member that marks no hit left out by
    /// name. On a WAV of no session, the library's top level included, it opens over that
    /// WAV alone, named for it.
    #[test]
    fn build_piano_library_opens_over_the_session_or_the_wav_alone() {
        let per_note = wav::Settings {
            shape: Some(drawbar_format::take::folder::SetShape::PerNote),
            ..wav::Settings::default()
        };
        let files = vec![
            ("Ivy_C4.wav", marked(60, "060-b0-v00", &per_note)),
            ("Ivy_E4.wav", marked(64, "064-b0-v00", &per_note)),
            (
                "Ivy_G4.wav",
                wav::with_settings(&take(&[(67, -6.0)]), &per_note).unwrap(),
            ),
        ];
        let (mut workspace, ids, dir) = library(files);
        let bytes = marked(60, "060-b0-v00", &wav::Settings::default());
        let lone = workspace.ingest(
            "Wurli take.wav".into(),
            Origin::Fresh,
            bytes,
            &mut Log::default(),
        );
        let takes = LibPath::parse("Takes").unwrap();
        workspace.place(lone, takes.join("Wurli take.wav"));
        let sessions = Sessions::default();

        let session = Sheet::over(ids[1], &workspace, &sessions, &[]).unwrap();
        assert_eq!(session.wavs, ids[..2]);
        assert_eq!(session.left_out, ["Ivy_G4.wav"]);
        assert_eq!((session.name.as_str(), &session.dir), ("Ivy", &dir));
        let alone = Sheet::over(lone, &workspace, &sessions, &[]).unwrap();
        assert_eq!(alone.wavs, [lone]);
        assert_eq!((alone.name.as_str(), &alone.dir), ("Wurli take", &takes));

        let bytes = marked(62, "062-b0-v00", &per_note);
        let top = workspace.ingest(
            "Ivy_D4.wav".into(),
            Origin::Fresh,
            bytes,
            &mut Log::default(),
        );
        workspace.place(top, LibPath::root().join("Ivy_D4.wav"));
        let top_level = Sheet::over(top, &workspace, &sessions, &[]).unwrap();
        assert_eq!(top_level.wavs, [top], "the top level is no session");
    }

    /// A WAV that marks no hit opens a sheet that names it left out and does not build.
    #[test]
    fn a_sheet_over_no_marked_hit_does_not_build() {
        let bytes = wav::with_settings(&take(&[(60, -6.0)]), &wav::Settings::default()).unwrap();
        let (workspace, ids, _) = library(vec![("Raw take.wav", bytes)]);
        let sheet = Sheet::over(ids[0], &workspace, &Sessions::default(), &[]).unwrap();
        assert_eq!(sheet.left_out, ["Raw take.wav"]);
        assert_eq!(
            sheet.refusal(&workspace).as_deref(),
            Some("Detect first, or mark the hits by hand")
        );
    }

    /// Rebuild builds a library again over itself, from the WAVs it was built from that
    /// are still here, under the name and format it states; those gone are named. The
    /// library keeps its id and saves naming the WAVs it was rebuilt from.
    #[test]
    fn rebuild_saves_over_the_library_from_the_wavs_still_here() {
        let settings = wav::Settings::default();
        let files = vec![
            ("a.wav", marked(60, "060-b0-v00", &settings)),
            ("b.wav", marked(64, "064-b0-v00", &settings)),
        ];
        let (mut workspace, ids, dir) = library(files);
        let mut log = Log::default();
        let mut sheet = Sheet::of(
            dir.clone(),
            "Ivy",
            ids.clone(),
            Vec::new(),
            stated(&workspace),
        );
        sheet.version = Version::V5;
        let first = built(&sheet, &workspace).unwrap();
        let id = commit(&sheet, first, 0, &mut workspace, &mut log).unwrap();
        let gone = BuiltFrom {
            name: "b.wav".into(),
            wav: None,
        };
        let here = BuiltFrom {
            name: "a.wav".into(),
            wav: Some(ids[0]),
        };
        workspace.follow_built([(id, vec![here, gone])].into());
        workspace.read_now([id], &mut log);
        workspace.take_file_asks();

        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        workspace.mark_pending(id, true);
        assert_eq!(
            rebuild.refusal(&workspace).as_deref(),
            Some("Save or revert Ivy.npno first")
        );
        let refused = built(&rebuild, &workspace).unwrap();
        assert_eq!(
            commit(&rebuild, refused, 0, &mut workspace, &mut log),
            Err("Save or revert Ivy.npno first".to_string()),
            "a library edited during the build is not built over"
        );
        workspace.mark_pending(id, false);
        assert_eq!(rebuild.wavs, [ids[0]]);
        assert_eq!(rebuild.rebuilds, Some((id, vec!["b.wav".to_string()])));
        assert_eq!(
            (rebuild.name.as_str(), rebuild.version),
            ("Ivy", Version::V5)
        );
        assert_eq!(rebuild.dir, dir);

        let again = built(&rebuild, &workspace).unwrap();
        let bytes = again.bytes.clone();
        let assets = workspace.entities().len();
        assert_eq!(commit(&rebuild, again, 0, &mut workspace, &mut log), Ok(id));
        assert_eq!(workspace.entities().len(), assets, "no new library");
        assert!(workspace.whole(id).unwrap() == bytes, "the rebuilt library");
        assert!(!workspace.get(id).unwrap().is_unsaved(), "saved");
        let library = workspace.get(id).unwrap();
        assert_eq!(crate::document::piano::version(library), Some(Version::V5));
        assert_eq!(
            workspace.built_from_asked(id),
            Some(vec![(ids[0], "a.wav".into())])
        );

        assert_eq!(
            rebuild.refusal(&workspace).as_deref(),
            Some("Ivy.npno is still saving"),
            "one rebuild's save at a time"
        );
        workspace.take_file_asks();
        workspace.send_save(id, true);
        workspace.save_landed(id);
        follow_noted(&mut workspace, id);
        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        let same = built(&rebuild, &workspace).unwrap();
        assert_eq!(commit(&rebuild, same, 0, &mut workspace, &mut log), Ok(id));
        assert_eq!(
            workspace.built_from_asked(id),
            None,
            "nothing waits on a save"
        );
        assert!(!workspace.saves_asked(id), "nor is one asked");
        let unchanged = log
            .iter()
            .filter(|entry| entry.text == "“Ivy.npno” is unchanged.");
        assert_eq!(unchanged.count(), 1);
    }

    /// Show the WAVs the library `id` was last noted as built from as the library's own
    /// answer, as its save would.
    fn follow_noted(workspace: &mut Workspace, id: u64) {
        let noted = workspace
            .built_from_asked(id)
            .expect("a build notes its WAVs");
        let from = (noted.into_iter())
            .map(|(wav, name)| BuiltFrom {
                name,
                wav: Some(wav),
            })
            .collect();
        workspace.follow_built([(id, from)].into());
        workspace.drop_built_from(id);
    }

    /// A library holding `files`, a piano library built over the first by Build piano
    /// library…, read and following the WAVs it was built from: its id, and the WAVs'.
    fn built_over_first(files: Vec<(&str, Vec<u8>)>) -> (Workspace, u64, Vec<u64>) {
        let (mut workspace, ids, _) = library(files);
        let mut log = Log::default();
        let sheet = Sheet::over(ids[0], &workspace, &Sessions::default(), &[]).unwrap();
        let first = built(&sheet, &workspace).unwrap();
        let id = commit(&sheet, first, 0, &mut workspace, &mut log).unwrap();
        follow_noted(&mut workspace, id);
        workspace.read_now([id], &mut log);
        workspace.take_file_asks();
        (workspace, id, ids)
    }

    fn per_note() -> wav::Settings {
        wav::Settings {
            shape: Some(drawbar_format::take::folder::SetShape::PerNote),
            ..wav::Settings::default()
        }
    }

    /// Rebuild of a library built in a session reads the session again: a WAV that had no
    /// hit at the build and has one now is built, and none is left out.
    #[test]
    fn rebuild_in_a_session_takes_a_wav_given_a_hit_since() {
        let files = vec![
            ("Ivy_C4.wav", marked(60, "060-b0-v00", &per_note())),
            ("Ivy_E4.wav", marked(64, "064-b0-v00", &per_note())),
            (
                "Ivy_G4.wav",
                wav::with_settings(&take(&[(67, -6.0)]), &per_note()).unwrap(),
            ),
        ];
        let (mut workspace, id, ids) = built_over_first(files);
        assert_eq!(
            workspace.built_from(id).len(),
            2,
            "built from the two marked"
        );
        let hit = marked(67, "067-b0-v00", &per_note());
        workspace.replace_bytes(ids[2], hit, Cause::User, &mut Log::default());
        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        assert_eq!(rebuild.wavs, ids);
        assert!(rebuild.left_out.is_empty(), "{:?}", rebuild.left_out);
    }

    /// A WAV whose last hit is deleted is left out of a rebuild, and is built again by the
    /// rebuild after it is given a hit back.
    #[test]
    fn a_wav_left_out_of_a_rebuild_comes_back_with_a_hit() {
        let files = vec![
            ("Ivy_C4.wav", marked(60, "060-b0-v00", &per_note())),
            ("Ivy_E4.wav", marked(64, "064-b0-v00", &per_note())),
        ];
        let (mut workspace, id, ids) = built_over_first(files);
        let mut log = Log::default();
        let bare = wav::with_settings(&take(&[(64, -6.0)]), &per_note()).unwrap();
        workspace.replace_bytes(ids[1], bare, Cause::User, &mut log);
        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        assert_eq!(rebuild.left_out, ["Ivy_E4.wav"]);
        let without = built(&rebuild, &workspace).unwrap();
        assert_eq!(
            commit(&rebuild, without, 0, &mut workspace, &mut log),
            Ok(id)
        );
        follow_noted(&mut workspace, id);
        assert_eq!(workspace.built_from(id).len(), 1, "noted without it");

        let hit = marked(64, "064-b0-v00", &per_note());
        workspace.replace_bytes(ids[1], hit, Cause::User, &mut log);
        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        assert_eq!(rebuild.wavs, ids);
        assert!(rebuild.left_out.is_empty(), "{:?}", rebuild.left_out);
    }

    /// A rebuild that makes the same library from other WAVs names the WAVs it was rebuilt
    /// from, with a save that writes nothing over it.
    #[test]
    fn a_rebuild_of_the_same_bytes_from_other_wavs_names_them() {
        let moved = marked(64, "064-b0-v00", &per_note());
        let files = vec![
            ("Ivy_C4.wav", marked(60, "060-b0-v00", &per_note())),
            ("Ivy_E4.wav", moved.clone()),
        ];
        let (mut workspace, id, ids) = built_over_first(files);
        let mut log = Log::default();
        let before = workspace.whole(id).unwrap().into_owned();
        let bare = wav::with_settings(&take(&[(64, -6.0)]), &per_note()).unwrap();
        workspace.replace_bytes(ids[1], bare, Cause::User, &mut log);
        let copy = workspace.ingest("Ivy_E4 copy.wav".into(), Origin::Fresh, moved, &mut log);
        workspace.place(copy, LibPath::parse("Ivy").unwrap().join("Ivy_E4 copy.wav"));
        workspace.take_file_asks();

        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        let again = built(&rebuild, &workspace).unwrap();
        assert!(again.bytes == before, "the same library");
        assert_eq!(commit(&rebuild, again, 0, &mut workspace, &mut log), Ok(id));
        assert_eq!(
            workspace.built_from_asked(id),
            Some(vec![
                (ids[0], "Ivy_C4.wav".into()),
                (copy, "Ivy_E4 copy.wav".into())
            ])
        );
        assert!(workspace.saves_asked(id), "a save names them");
    }

    /// Rebuild of a library built from a WAV in no session takes only the WAVs it was
    /// built from, though another WAV beside them marks a hit.
    #[test]
    fn rebuild_outside_a_session_takes_only_the_wavs_it_was_built_from() {
        let settings = wav::Settings::default();
        let files = vec![
            ("Wurli take.wav", marked(60, "060-b0-v00", &settings)),
            ("Other take.wav", marked(64, "064-b0-v00", &settings)),
        ];
        let (workspace, id, ids) = built_over_first(files);
        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        assert_eq!(rebuild.wavs, [ids[0]]);
        assert!(rebuild.left_out.is_empty());
    }

    /// Rebuild keeps the category and gain the library states, though its WAVs state
    /// another category.
    #[test]
    fn rebuild_keeps_the_category_and_gain_of_the_library() {
        let files = vec![("a.wav", marked(60, "060-b0-v00", &wav::Settings::default()))];
        let (mut workspace, ids, dir) = library(files);
        let mut log = Log::default();
        let mut sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated(&workspace));
        assert_eq!(sheet.kind, Kind::Grand, "what the WAV states");
        (sheet.kind, sheet.gain) = (Kind::Upright, -25);
        let first = built(&sheet, &workspace).unwrap();
        let id = commit(&sheet, first, 0, &mut workspace, &mut log).unwrap();
        follow_noted(&mut workspace, id);
        workspace.read_now([id], &mut log);
        workspace.take_file_asks();

        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        assert_eq!((rebuild.kind, rebuild.gain), (Kind::Upright, -25));
        let again = built(&rebuild, &workspace).unwrap();
        let entity = drawbar_format::from_stream(&mut std::io::Cursor::new(again.bytes));
        let Ok(Entity::Piano(piano)) = entity else {
            panic!("the rebuilt bytes are no piano library: {entity:?}");
        };
        let library = piano.library().unwrap();
        assert_eq!(
            (Kind::from_code(library.kind_code()), library.gain()),
            (Some(Kind::Upright), -25)
        );
    }

    /// A rebuild whose library a newer saved revision replaced while its sheet was open
    /// is refused, as it would save the old revision's category and gain over the new.
    #[test]
    fn a_rebuild_over_a_library_changed_since_its_sheet_opened_is_refused() {
        let files = vec![("a.wav", marked(60, "060-b0-v00", &wav::Settings::default()))];
        let (mut workspace, ids, dir) = library(files);
        let mut log = Log::default();
        let mut sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated(&workspace));
        (sheet.kind, sheet.gain) = (Kind::Upright, -25);
        let first = built(&sheet, &workspace).unwrap();
        let id = commit(&sheet, first, 0, &mut workspace, &mut log).unwrap();
        follow_noted(&mut workspace, id);
        workspace.read_now([id], &mut log);
        workspace.take_file_asks();
        workspace.send_save(id, true);
        workspace.save_landed(id);

        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        (sheet.kind, sheet.gain) = (Kind::Wurlitzer, 0);
        let newer = built(&sheet, &workspace).unwrap().bytes;
        workspace.adopt(id, newer.clone(), &mut log);
        assert!(!workspace.get(id).unwrap().is_unsaved(), "a clean revision");
        let why = "Ivy.npno changed. Rebuild it again.";
        assert_eq!(rebuild.refusal(&workspace).as_deref(), Some(why));
        let stale = built(&rebuild, &workspace).unwrap();
        assert_eq!(
            commit(&rebuild, stale, 0, &mut workspace, &mut log),
            Err(why.to_string())
        );
        assert!(
            workspace.whole(id).unwrap() == newer,
            "the newer revision stays"
        );
    }

    /// A sheet over a WAV in a folder whose Detect runs does not open, as it would build
    /// from the marks from before Detect, nor a rebuild of a library built from one,
    /// though the library is elsewhere; a sheet over a folder Detect is not in opens.
    #[test]
    fn a_sheet_does_not_open_while_detect_runs_in_its_folder() {
        let files = vec![("a.wav", marked(60, "060-b0-v00", &wav::Settings::default()))];
        let (mut workspace, ids, dir) = library(files);
        let (sessions, mut log) = (Sessions::default(), Log::default());
        let (detecting, elsewhere) = ([dir], [LibPath::parse("Fern").unwrap()]);
        let piano = crate::testing::piano(1);
        let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, &mut log);
        workspace.place(grand, LibPath::parse("Pianos").unwrap().join("Grand.npno"));
        let here = BuiltFrom {
            name: "a.wav".into(),
            wav: Some(ids[0]),
        };
        workspace.follow_built([(grand, vec![here])].into());
        for ask in [Ask::Over(ids[0]), Ask::Rebuild(grand)] {
            workspace.ask_piano_build(ask);
            open_asked(&mut workspace, &sessions, &detecting, &[], &mut log);
            assert!(workspace.piano_build.is_none(), "{ask:?}");
            workspace.ask_piano_build(ask);
            open_asked(&mut workspace, &sessions, &elsewhere, &[], &mut log);
            assert!(workspace.piano_build.take().is_some(), "{ask:?}");
        }
        let said = log.iter().filter(|entry| entry.text == "Detect is running");
        assert_eq!(said.count(), 2);
    }

    /// A rebuild none of whose WAVs is here does not build, and says so.
    #[test]
    fn a_rebuild_with_no_wav_here_does_not_build() {
        let files = vec![("a.wav", marked(60, "060-b0-v00", &wav::Settings::default()))];
        let (mut workspace, ids, dir) = library(files);
        let sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated(&workspace));
        let first = built(&sheet, &workspace).unwrap();
        let id = commit(&sheet, first, 0, &mut workspace, &mut Log::default()).unwrap();
        let gone = BuiltFrom {
            name: "a.wav".into(),
            wav: None,
        };
        workspace.follow_built([(id, vec![gone])].into());
        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        assert_eq!(
            rebuild.refusal(&workspace).as_deref(),
            Some("None of its WAVs are here")
        );
    }

    /// A rebuild whose library goes while its sheet is open does not build.
    #[test]
    fn a_rebuild_whose_library_is_gone_does_not_build() {
        let files = vec![("a.wav", marked(60, "060-b0-v00", &wav::Settings::default()))];
        let (mut workspace, ids, dir) = library(files);
        let sheet = Sheet::of(dir, "Ivy", ids.clone(), Vec::new(), stated(&workspace));
        let first = built(&sheet, &workspace).unwrap();
        let mut log = Log::default();
        let id = commit(&sheet, first, 0, &mut workspace, &mut log).unwrap();
        let here = BuiltFrom {
            name: "a.wav".into(),
            wav: Some(ids[0]),
        };
        workspace.follow_built([(id, vec![here])].into());
        let rebuild = Sheet::rebuild(id, &workspace, &Sessions::default())
            .unwrap()
            .unwrap();
        workspace.remove(id, &mut log);
        assert_eq!(
            rebuild.refusal(&workspace).as_deref(),
            Some("The library is gone")
        );
    }

    /// WAVs of one name in two folders, as a rebuild may take, are refused by name before
    /// any is measured, as the build keeps each by its name.
    #[test]
    fn a_build_refuses_two_wavs_of_one_name() {
        let settings = wav::Settings::default();
        let files = vec![("a.wav", marked(60, "060-b0-v00", &settings))];
        let (mut workspace, mut ids, dir) = library(files);
        let bytes = marked(64, "064-b0-v00", &settings);
        let other = workspace.ingest("a.wav".into(), Origin::Fresh, bytes, &mut Log::default());
        workspace.place(other, LibPath::parse("Fern").unwrap().join("a.wav"));
        ids.push(other);
        let sheet = Sheet::of(dir, "Ivy", ids, Vec::new(), stated(&workspace));
        assert_eq!(
            built(&sheet, &workspace).unwrap_err(),
            "Two WAVs are named a.wav"
        );
    }

    /// Build piano library… and Rebuild open their sheet from the dock's acts, and a
    /// sheet already open stays: a Rebuild held while its library is read does not
    /// replace a build started meanwhile.
    #[test]
    fn the_dock_opens_the_build_sheet_and_an_open_one_stays() {
        let mut bench = crate::testing::Bench::new();
        let mut log = Log::default();
        let bytes = marked(60, "060-b0-v00", &wav::Settings::default());
        let take = bench
            .workspace
            .ingest("Wurli take.wav".into(), Origin::Fresh, bytes, &mut log);
        bench.workspace.place(
            take,
            LibPath::parse("Takes").unwrap().join("Wurli take.wav"),
        );
        let piano = crate::testing::piano(1);
        let grand = bench
            .workspace
            .ingest("Grand.npno".into(), Origin::Fresh, piano, &mut log);
        let here = BuiltFrom {
            name: "Wurli take.wav".into(),
            wav: Some(take),
        };
        bench.workspace.follow_built([(grand, vec![here])].into());

        let ask = |bench: &mut crate::testing::Bench, act| {
            bench.act(vec![act]);
            let sessions = Sessions::default();
            open_asked(
                &mut bench.workspace,
                &sessions,
                &[],
                &[],
                &mut Log::default(),
            );
        };
        ask(&mut bench, crate::browser::Act::BuildPiano(take));
        let sheet = bench.workspace.piano_build.as_ref().expect("a sheet");
        assert_eq!(
            (sheet.name.as_str(), sheet.rebuilds.is_none()),
            ("Wurli take", true)
        );
        ask(&mut bench, crate::browser::Act::RebuildPiano(grand));
        let sheet = bench.workspace.piano_build.take().expect("a sheet");
        assert!(sheet.rebuilds.is_none(), "the open sheet stays");
        ask(&mut bench, crate::browser::Act::RebuildPiano(grand));
        let sheet = bench.workspace.piano_build.as_ref().expect("a sheet");
        assert_eq!(sheet.rebuilds, Some((grand, Vec::new())));
    }

    /// A library built is saved naming the WAVs it was built from, each by its name.
    #[test]
    fn a_built_library_names_the_wavs_it_was_built_from() {
        let settings = wav::Settings::default();
        let files = vec![
            ("a.wav", marked(60, "060-b0-v00", &settings)),
            ("b.wav", marked(64, "064-b0-v00", &settings)),
        ];
        let (mut workspace, ids, dir) = library(files);
        let sheet = Sheet::of(dir, "Ivy", ids.clone(), Vec::new(), stated(&workspace));
        let built = built(&sheet, &workspace).unwrap();
        let id = commit(&sheet, built, 0, &mut workspace, &mut Log::default()).unwrap();
        assert_eq!(
            workspace.built_from_asked(id),
            Some(vec![(ids[0], "a.wav".into()), (ids[1], "b.wav".into())])
        );
    }
}
