//! Folders of WAVs as sets: the WAVs directly in a folder, whether they make it a set, and
//! the overview of each set a tab is open on.
//!
//! A folder is a set when its WAVs state a shape ([`folder::shape_of`]), which Create
//! writes in each. A WAV's settings are [`wav::skim`]med, never its audio read, so a
//! folder is known to be a set at little cost.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Seek, SeekFrom};

use drawbar_format::formats::npno::encode::{parse_stroke_name, LayerTag, Stem};
use drawbar_format::take::folder::{self, SetShape};
use drawbar_format::wav;
use eframe::egui;

use crate::browser::Kind;
use crate::detecting::{Detecting, Polled, Wav};
use crate::document::overview::{Outline, Overview, Pick};
use crate::folders::Folders;
use crate::log::Log;
use crate::ondisk::OnDisk;
use crate::store::LibPath;
use crate::workspace::{LocalEntity, VerifyState, Workspace};

/// The WAVs directly in `dir`, by id, in name order; none from its subfolders.
pub fn wavs_in(dir: &LibPath, workspace: &Workspace) -> Vec<u64> {
    let mut wavs: Vec<(&str, u64)> = (workspace.entities().iter())
        .filter(|entity| entity.path.as_ref().is_some_and(|at| at.parent() == *dir))
        .filter(|entity| Kind::of(entity) == Kind::Wav)
        .map(|entity| (entity.name.as_str(), entity.id))
        .collect();
    wavs.sort();
    wavs.into_iter().map(|(_, id)| id).collect()
}

/// A file read a range at a time, as [`wav::skim`] reads it.
struct Ranged<'a> {
    file: &'a OnDisk,
    pos: u64,
}

impl Read for Ranged<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let end = (self.pos + buf.len() as u64).min(self.file.len);
        if self.pos >= end {
            return Ok(0);
        }
        let bytes = self.file.read(self.pos..end)?;
        buf[..bytes.len()].copy_from_slice(&bytes);
        self.pos += bytes.len() as u64;
        Ok(bytes.len())
    }
}

impl Seek for Ranged<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.file.len;
        let landed = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(delta) => len.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
        };
        self.pos = landed.ok_or_else(|| io::Error::other("a seek before the file's start"))?;
        Ok(self.pos)
    }
}

/// What `entity` says of itself besides its audio: from the bytes held, or a read of its
/// file's chunk headers and small chunks. None while it is not read yet.
fn skim(entity: &LocalEntity) -> Option<Result<wav::Skim, String>> {
    if entity.unread() {
        return None;
    }
    let skimmed = match entity.rests() {
        Some(file) => wav::skim(&mut Ranged { file, pos: 0 }),
        None => wav::skim(&mut io::Cursor::new(&entity.bytes[..])),
    };
    Some(skimmed.map_err(|e| e.to_string()))
}

/// What the WAVs directly in `dir` make it: a set of a shape, or none. None too while
/// one is not read yet, or where two state different shapes.
pub fn set_in(dir: &LibPath, workspace: &Workspace) -> Option<SetShape> {
    let stated = (wavs_in(dir, workspace).into_iter())
        .map(|id| {
            let skimmed = skim(workspace.get(id)?)?;
            Some(skimmed.ok().and_then(|skim| skim.settings.shape))
        })
        .collect::<Option<Vec<_>>>()?;
    folder::shape_of(&stated).ok().flatten()
}

/// How many WAVs [`Projects::refresh`] reads in one frame, so a library full of them
/// does not hold the window up.
const SKIMS_A_FRAME: usize = 16;

/// The folders that are sets, as [`set_in`] finds them, kept from frame to frame so the
/// browser can mark them on every frame: each WAV is skimmed once for each set of bytes
/// it holds.
///
/// drawbar reads no WAV at start that nothing opens, so the sets each library had are
/// remembered between sessions, by library, and stand in for a folder until its WAVs
/// are read.
#[derive(Default)]
pub struct Projects {
    /// What each WAV skimmed so far states, by id, with the stamp of the bytes skimmed.
    stated: BTreeMap<u64, (u64, Option<SetShape>)>,
    /// The folders that are sets, by id.
    folders: BTreeSet<u64>,
    /// Counts changes to `folders`.
    revision: u64,
    /// The library these are of, as [`Projects::refresh`] was last told.
    library: Option<String>,
    /// The sets each library had when last seen, by library, as folder paths.
    known: BTreeMap<String, BTreeSet<String>>,
}

impl Projects {
    /// Where the sets each library had are kept between sessions.
    pub const KEY: &'static str = "drawbar.projects";

    /// The sets the last session left: one line per folder, its library, a tab, then
    /// its path. A line that does not read is left out.
    pub fn restore(storage: &dyn eframe::Storage) -> Projects {
        let mut known: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let text = storage.get_string(Projects::KEY).unwrap_or_default();
        for (library, path) in text.lines().filter_map(|line| line.split_once('\t')) {
            known
                .entry(library.to_string())
                .or_default()
                .insert(path.to_string());
        }
        Projects {
            known,
            ..Projects::default()
        }
    }

    pub fn keep(&self, storage: &mut dyn eframe::Storage) {
        let mut text = String::new();
        for (library, paths) in &self.known {
            for path in paths {
                text.push_str(&format!("{library}\t{path}\n"));
            }
        }
        storage.set_string(Projects::KEY, text);
    }

    /// Bring the sets of `library` up to date with it, skimming a few WAVs not skimmed
    /// yet. Say whether some are still to skim. A folder with a WAV not read yet stays
    /// what it was, or what the library last had it as, so a set does not blink out while
    /// one of its WAVs is read again, nor wait at start for a read nothing asks for.
    pub fn refresh(
        &mut self,
        folders: &Folders,
        workspace: &Workspace,
        library: Option<&str>,
    ) -> bool {
        if self.library.as_deref() != library {
            self.library = library.map(str::to_string);
            self.stated.clear();
            self.folders.clear();
            self.revision += 1;
        }
        let mut by_dir: BTreeMap<LibPath, Vec<Option<Option<SetShape>>>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut skims = 0;
        let mut more = false;
        for entity in workspace.entities() {
            let Some(dir) = entity.path.as_ref().map(LibPath::parent) else {
                continue;
            };
            if Kind::of(entity) != Kind::Wav {
                continue;
            }
            seen.insert(entity.id);
            let held = (self.stated.get(&entity.id))
                .filter(|(at, _)| *at == entity.stamp)
                .map(|(_, shape)| *shape);
            let shape = match held {
                Some(shape) => Some(shape),
                None if entity.unread() => None,
                None if skims < SKIMS_A_FRAME => {
                    skims += 1;
                    let shape = skim(entity).map(|read| read.ok().and_then(|s| s.settings.shape));
                    if let Some(shape) = shape {
                        self.stated.insert(entity.id, (entity.stamp, shape));
                    }
                    shape
                }
                None => {
                    more = true;
                    None
                }
            };
            by_dir.entry(dir).or_default().push(shape);
        }
        self.stated.retain(|id, _| seen.contains(id));
        let mut now = BTreeSet::new();
        let mut known = match &self.library {
            Some(library) => Some(self.known.entry(library.clone()).or_default()),
            None => None,
        };
        for (dir, stated) in by_dir {
            let Some(id) = folders.id_of(&dir) else {
                continue;
            };
            let remembered = known
                .as_ref()
                .is_some_and(|known| known.contains(dir.as_str()));
            let set = match stated.into_iter().collect::<Option<Vec<_>>>() {
                Some(stated) => folder::shape_of(&stated).ok().flatten().is_some(),
                None => self.folders.contains(&id) || remembered,
            };
            if let Some(known) = known.as_mut() {
                match set {
                    true => known.insert(dir.as_str().to_string()),
                    false => known.remove(dir.as_str()),
                };
            }
            if set {
                now.insert(id);
            }
        }
        if now != self.folders {
            self.folders = now;
            self.revision += 1;
        }
        more
    }

    /// Whether the folder `id` is a set.
    pub fn holds(&self, id: u64) -> bool {
        self.folders.contains(&id)
    }

    /// The folders that are sets, by id.
    pub fn folders(&self) -> impl Iterator<Item = u64> + '_ {
        self.folders.iter().copied()
    }

    /// Counts changes to which folders are sets.
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// The WAV a set in `dir` opens on: the first in note and layer order, as the
/// overview shows them. None where `dir` is no set.
pub fn first_in(dir: &LibPath, workspace: &Workspace) -> Option<u64> {
    set_in(dir, workspace)?;
    let wavs = wavs_in(dir, workspace);
    let skims: Vec<(String, Option<wav::Skim>)> = (wavs.iter())
        .filter_map(|id| workspace.get(*id))
        .map(|entity| (entity.name.clone(), skim(entity).and_then(Result::ok)))
        .collect();
    let listed: Vec<folder::Listed> = (skims.iter())
        .map(|(name, skim)| folder::Listed {
            name,
            first: skim.as_ref().and_then(|skim| lowest(&skim.marks)),
        })
        .collect();
    folder::order(&listed).first().map(|at| wavs[*at])
}

/// The lowest note `marks` name a stroke of, with that note's loudest layer.
fn lowest(marks: &wav::Marks) -> Option<(u8, LayerTag)> {
    (marks.regions.iter())
        .filter_map(|region| parse_stroke_name(&region.label, Stem::None))
        .map(|(note, _, layer)| (note, layer))
        .min_by_key(|(note, layer)| (*note, folder::loudness(*layer)))
}

/// The set `id` is a WAV of, by its folder's id, where its folder is a set.
pub fn set_of(id: u64, workspace: &Workspace, folders: &Folders) -> Option<u64> {
    let dir = workspace.get(id)?.path.as_ref()?.parent();
    set_in(&dir, workspace)?;
    folders.id_of(&dir)
}

/// What opening an asset from the library comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// The tab of the project in this folder, by its id, on the asset.
    Set(u64),
    /// A tab of its own.
    Alone,
    /// Not known until the asset is read, which is asked for.
    Reading,
}

/// What opening `id` comes to. A WAV is read first, since it states the project it is
/// part of: one stating a shape opens its folder's tab, hits or none, and one stating
/// none does where its folder's WAVs read so far make a set. One that did not read opens
/// alone, to say why.
pub fn opening(id: u64, workspace: &Workspace, folders: &Folders) -> Opening {
    let Some(entity) = workspace
        .get(id)
        .filter(|entity| Kind::of(entity) == Kind::Wav)
    else {
        return Opening::Alone;
    };
    let Some(dir) = entity.path.as_ref().map(LibPath::parent) else {
        return Opening::Alone;
    };
    if matches!(entity.verify(), VerifyState::NotRead(_)) {
        return Opening::Alone;
    }
    let Some(skimmed) = skim(entity) else {
        workspace.hurry(id);
        return Opening::Reading;
    };
    let states = skimmed.is_ok_and(|skim| skim.settings.shape.is_some());
    let folder = match states {
        true => folders.id_of(&dir),
        false => set_of(id, workspace, folders),
    };
    folder.map_or(Opening::Alone, Opening::Set)
}

/// What the status line says while the WAV `id` is read before it opens.
pub fn opening_said(workspace: &Workspace, id: u64) -> String {
    let name = workspace.get(id).map_or("", |entity| entity.name.as_str());
    format!("Opening “{name}”…")
}

/// The WAVs directly in `dir` still being read: none read yet and none failed.
fn pending_in(dir: &LibPath, workspace: &Workspace) -> Vec<u64> {
    (wavs_in(dir, workspace).into_iter())
        .filter(|id| {
            workspace.get(*id).is_some_and(|entity| {
                entity.unread() && !matches!(entity.verify(), VerifyState::NotRead(_))
            })
        })
        .collect()
}

/// What the status line says while the WAVs of the folder `folder` are read before it
/// opens.
fn folder_said(folders: &Folders, folder: u64) -> String {
    let name = folders.name_of(folder).unwrap_or("");
    format!("Opening “{name}”…")
}

/// Open the folder `folder` as its piano project, where it is one. Where its WAVs are
/// not all read yet, as after a restart, their reads are asked for and it opens once
/// they are, the status line saying so meanwhile.
pub fn open_folder(
    folder: u64,
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    folders: &Folders,
    log: &mut Log,
) {
    let Some(dir) = folders.path_of(folder) else {
        return;
    };
    if let Some(first) = first_in(dir, workspace) {
        tabs.open_set(folder, first);
        return;
    }
    let pending = pending_in(dir, workspace);
    if pending.is_empty() {
        return;
    }
    for id in pending {
        workspace.hurry(id);
    }
    tabs.waiting = None;
    tabs.waiting_folder = Some(folder);
    log.show(folder_said(folders, folder));
}

/// Open the project folder double-clicked before its WAVs were read, once they are. One
/// that turns out no project, or whose WAVs did not all read, is let go.
fn open_waiting_folder(
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    folders: &Folders,
    log: &mut Log,
    ctx: &egui::Context,
) {
    let Some(folder) = tabs.waiting_folder else {
        return;
    };
    let Some(dir) = folders.path_of(folder) else {
        tabs.waiting_folder = None;
        return;
    };
    if !pending_in(dir, workspace).is_empty() {
        ctx.request_repaint();
        return;
    }
    if let Some(first) = first_in(dir, workspace) {
        tabs.open_set(folder, first);
    }
    tabs.waiting_folder = None;
    log.unsay(&folder_said(folders, folder));
}

/// Open the WAV clicked before it was read, once it is: in its project's tab where it
/// states one. One gone meanwhile is let go. A project folder waits the same way.
pub fn open_waiting(
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    folders: &Folders,
    log: &mut Log,
    ctx: &egui::Context,
) {
    open_waiting_folder(tabs, workspace, folders, log, ctx);
    let Some(id) = tabs.waiting else {
        return;
    };
    let opening = match workspace.get(id) {
        Some(_) => opening(id, workspace, folders),
        None => Opening::Alone,
    };
    match opening {
        Opening::Reading => ctx.request_repaint(),
        Opening::Set(folder) => tabs.open_set(folder, id),
        Opening::Alone if workspace.get(id).is_some() => tabs.open(id),
        Opening::Alone => {}
    }
    if opening != Opening::Reading {
        tabs.waiting = None;
        log.unsay(&opening_said(workspace, id));
    }
}

/// The overview of one set open in a tab, its outlines read a WAV at a time, and
/// Detect on the whole set.
struct Open {
    /// The overview of every WAV's outline, once each is read.
    overview: Option<Overview>,
    /// The outlines read so far, while some are missing or out of date.
    reading: BTreeMap<u64, Outline>,
    /// Why a WAV did not read.
    failed: Option<String>,
    /// The WAVs that did not read, each by the stamp of the bytes that did not: left out
    /// of the overview until they change.
    unreadable: BTreeMap<u64, u64>,
    /// A hit standing this little over the floor is skipped, in dB.
    limit: f64,
    /// Whether Detect waits for the user to confirm it may replace the set's hits.
    asking: bool,
    /// Detect running over the set, the limit it was given, and what it last said.
    detecting: Option<(Detecting, f64, String)>,
    /// What the last Detect found, or why it found nothing.
    found: Option<Result<String, String>>,
}

impl Default for Open {
    fn default() -> Open {
        Open {
            overview: None,
            reading: BTreeMap::new(),
            failed: None,
            unreadable: BTreeMap::new(),
            limit: drawbar_format::take::plan::MIN_SNR_DB,
            asking: false,
            detecting: None,
            found: None,
        }
    }
}

/// The sets tabs are open on, by folder id.
#[derive(Default)]
pub struct Sets {
    open: BTreeMap<u64, Open>,
}

impl Sets {
    /// Draw the set in `folder`: its row of Detect and Build piano library…, then its
    /// overview, the WAV `picked` drawn as it is and the others faded. Any WAV whose
    /// outline is missing or out of date is read first, one a frame. Say which WAV a
    /// click picked and what in it, or the first where `picked` is gone.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        folder: u64,
        picked: u64,
        hit: Option<crate::document::overview::Hit>,
        workspace: &mut Workspace,
        folders: &Folders,
        log: &mut Log,
        acts: &mut Vec<crate::browser::Act>,
    ) -> Option<(u64, Pick)> {
        let open = self.open.entry(folder).or_default();
        let dir = folders.path_of(folder)?.clone();
        let wavs = wavs_in(&dir, workspace);
        ui.add_space(8.0);
        open.row(ui, &dir, &wavs, workspace, log, acts);
        if !open.refresh(&wavs, workspace) {
            let read = (wavs.iter())
                .filter(|id| open.reading.contains_key(id) || open.unreadable.contains_key(id))
                .count();
            ui.label(format!("Reading {read} of {}", wavs.len()));
            ui.ctx().request_repaint();
            return None;
        }
        if let Some(why) = &open.failed {
            ui.colored_label(crate::app::bad(ui.visuals()), why);
        }
        let overview = open.overview.as_mut()?;
        ui.add_space(4.0);
        let clicked = overview.ui(ui, Some(picked), hit);
        let gone = !wavs.contains(&picked);
        let first = || overview.ids().first().map(|id| (*id, Pick::Place(0)));
        clicked.or_else(|| gone.then(first).flatten())
    }

    /// The WAV after `picked` in the overview of the set in `folder`, or before it where
    /// not `forward`: none past either end.
    pub fn beside(&self, folder: u64, picked: u64, forward: bool) -> Option<u64> {
        let ids = self.open.get(&folder)?.overview.as_ref()?.ids();
        let at = ids.iter().position(|id| *id == picked)?;
        match forward {
            true => ids.get(at + 1).copied(),
            false => at.checked_sub(1).map(|before| ids[before]),
        }
    }

    /// The hits the WAVs of the set in `folder` other than `picked` mark, each with the
    /// file name of the WAV that marks it: none until its overview is read.
    pub fn taken(&self, folder: u64, picked: u64) -> Vec<(crate::document::overview::Hit, String)> {
        let Some(overview) = self
            .open
            .get(&folder)
            .and_then(|open| open.overview.as_ref())
        else {
            return Vec::new();
        };
        (overview.outlines().iter())
            .filter(|outline| outline.id != picked)
            .flat_map(|outline| {
                let leaf = outline.leaf().to_string();
                outline
                    .hits()
                    .into_iter()
                    .map(move |hit| (hit, leaf.clone()))
            })
            .collect()
    }

    /// The releases the WAVs of the set in `folder` other than `picked` mark, each with
    /// the WAV marking it, by id: none until its overview is read.
    pub fn releases(&self, folder: u64, picked: u64) -> Vec<(crate::document::overview::Hit, u64)> {
        let Some(overview) = (self.open.get(&folder)).and_then(|open| open.overview.as_ref())
        else {
            return Vec::new();
        };
        (overview.outlines().iter())
            .filter(|outline| outline.id != picked)
            .flat_map(|outline| (outline.releases().into_iter()).map(|hit| (hit, outline.id)))
            .collect()
    }

    /// How many decibels under its root's loudest attack the build plays each release
    /// the set in `folder` marks in a WAV that does not mark its attack, by hit and WAV
    /// id: none until its overview is read.
    pub fn release_unders(&self, folder: u64) -> Vec<((crate::document::overview::Hit, u64), f64)> {
        match (self.open.get(&folder)).and_then(|open| open.overview.as_ref()) {
            Some(overview) => crate::document::overview::release_unders(overview.outlines()),
            None => Vec::new(),
        }
    }

    /// Let go of the overviews of sets no tab is open on.
    pub fn keep(&mut self, open: impl Iterator<Item = u64>) {
        let open: Vec<u64> = open.collect();
        self.open.retain(|folder, _| open.contains(folder));
    }
}

impl Open {
    /// Bring the overview up to date with `wavs` as they are now, and say whether it is
    /// ready to draw. A WAV whose bytes changed, as an edit or Detect changes them, is
    /// read again at once and the overview made again with its zoom kept, so it never
    /// leaves the screen; at first, the WAVs are read one a frame.
    fn refresh(&mut self, wavs: &[u64], workspace: &Workspace) -> bool {
        let stamp = |id: u64| workspace.get(id).map(|entity| entity.stamp);
        let current = |outline: &Outline| {
            wavs.contains(&outline.id) && stamp(outline.id) == Some(outline.stamp)
        };
        self.unreadable.retain(|id, at| stamp(*id) == Some(*at));
        let fresh = |overview: &Overview, unreadable: &BTreeMap<u64, u64>| {
            overview.outlines().iter().all(current)
                && (wavs.iter()).all(|id| {
                    unreadable.contains_key(id)
                        || overview.outlines().iter().any(|outline| outline.id == *id)
                })
        };
        let view = match self.overview.take() {
            Some(overview) if fresh(&overview, &self.unreadable) => {
                self.overview = Some(overview);
                return true;
            }
            Some(overview) => {
                let view = overview.view.clone();
                self.reading = (overview.into_outlines().into_iter())
                    .map(|outline| (outline.id, outline))
                    .collect();
                Some(view)
            }
            None => None,
        };
        self.reading.retain(|_, outline| current(outline));
        let missing: Vec<u64> = (wavs.iter().copied())
            .filter(|id| !self.reading.contains_key(id) && !self.unreadable.contains_key(id))
            .collect();
        // Made again over an overview on screen, every changed WAV is read now; at first,
        // one a frame, so the frame keeps its pace and says how far it is.
        let now = match view {
            Some(_) => missing.len(),
            None => missing.len().min(1),
        };
        for id in &missing[..now] {
            let Some(entity) = workspace.get(*id) else {
                continue;
            };
            match Outline::read(entity) {
                Some(Ok(outline)) => {
                    self.reading.insert(outline.id, outline);
                }
                Some(Err(why)) => {
                    self.failed = Some(format!("{} did not read: {why}", entity.name));
                    self.unreadable.insert(entity.id, entity.stamp);
                }
                // ⚠️ Nothing reads a WAV in the background: what shows it asks.
                None => workspace.hurry(entity.id),
            }
        }
        let done = (wavs.iter())
            .all(|id| self.reading.contains_key(id) || self.unreadable.contains_key(id));
        if !done {
            return false;
        }
        let outlines = std::mem::take(&mut self.reading).into_values().collect();
        let mut overview = Overview::of(outlines);
        if let Some(view) = view {
            overview.view = view;
        }
        self.overview = Some(overview);
        true
    }

    /// The set's row: "Skip hits [54 dB] or less over noise", then Detect, and Build piano
    /// library…, as a take's row has them, over the set's WAVs `wavs` in `dir`; and
    /// under it what the last Detect found.
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        dir: &LibPath,
        wavs: &[u64],
        workspace: &mut Workspace,
        log: &mut Log,
        acts: &mut Vec<crate::browser::Act>,
    ) {
        self.follow(ui.ctx(), workspace, log);
        let unsaved: Vec<u64> = (wavs.iter().copied())
            .filter(|id| workspace.get(*id).is_some_and(|entity| entity.is_unsaved()))
            .collect();
        let marked = (self.overview.as_ref())
            .is_some_and(|overview| overview.outlines().iter().any(Outline::marks_a_hit));
        let quiet = crate::app::caption(ui.visuals());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Skip hits").color(quiet))
                .on_hover_text(crate::document::SKIP_HINT);
            ui.add(
                egui::DragValue::new(&mut self.limit)
                    .range(0.0..=90.0)
                    .speed(0.5)
                    .fixed_decimals(0)
                    .suffix(" dB"),
            )
            .on_hover_text(crate::document::SKIP_HINT);
            ui.label(egui::RichText::new("or less over noise").color(quiet))
                .on_hover_text(crate::document::SKIP_HINT);
            // Set how quiet a hit may be, then Detect.
            ui.add_space(8.0);
            let label = match &self.detecting {
                Some((_, _, said)) if !said.is_empty() => format!("{said}…"),
                Some(_) => "Detecting…".to_string(),
                None => "Detect".to_string(),
            };
            let ready = self.detecting.is_none() && self.overview.is_some();
            let detect = ui
                .add_enabled(ready, egui::Button::new(label))
                .on_hover_text("finds every WAV's notes, layers, cuts and loops, as one set");
            if detect.clicked() {
                match marked {
                    true => self.asking = true,
                    false => self.start(dir, wavs, workspace),
                }
            }
            ui.add_space(24.0);
            // Every WAV of the project at once, so the take editor auditions and Build
            // builds the project one way.
            let outlines = self.overview.as_ref().map(Overview::outlines);
            let held = outlines
                .unwrap_or_default()
                .iter()
                .filter(|o| !o.decays)
                .count();
            let total = outlines.map_or(0, <[Outline]>::len);
            let mut all_held = total > 0 && held == total;
            let decay = ui
                .add_enabled(
                    total > 0,
                    egui::Checkbox::new(&mut all_held, crate::newproject::NO_DECAY)
                        .indeterminate(held > 0 && held < total),
                )
                .on_hover_text(crate::newproject::NO_DECAY_HINT);
            if decay.changed() {
                if let Err(why) = decaying(wavs, !all_held, workspace, log) {
                    self.found = Some(Err(why));
                }
            }
            ui.add_space(24.0);
            let why = match marked {
                true => "opens New ▸ Piano library with the set's WAVs in it, as they are now",
                false => "Detect first, or mark the WAVs' hits by hand",
            };
            let build = ui
                .add_enabled(marked, egui::Button::new(crate::document::BUILD_PIANO))
                .on_hover_text(why)
                .on_disabled_hover_text(why);
            if build.clicked() {
                build_from(wavs, workspace, log);
            }
            ui.add_space(8.0);
            let why = "saves every WAV of the set with an unsaved edit, Detect's marks included";
            let save = ui
                .add_enabled(!unsaved.is_empty(), egui::Button::new("Save all"))
                .on_hover_text(why);
            if save.clicked() {
                acts.extend(unsaved.iter().copied().map(crate::browser::Act::SaveDoc));
            }
            if !unsaved.is_empty() {
                let said = format!("{} unsaved", unsaved.len());
                ui.label(egui::RichText::new(said).color(quiet));
            }
        });
        if let Some(found) = &self.found {
            let (said, ink) = match found {
                Ok(said) => (said, ui.visuals().weak_text_color()),
                Err(why) => (why, crate::app::bad(ui.visuals())),
            };
            ui.label(egui::RichText::new(said).small().color(ink));
        }
        self.confirm(ui.ctx(), dir, wavs, workspace);
    }

    fn start(&mut self, dir: &LibPath, wavs: &[u64], workspace: &Workspace) {
        let Some(shape) = set_in(dir, workspace) else {
            self.found = Some(Err("the folder is no longer a set".to_string()));
            return;
        };
        let wavs: Vec<Wav> = (wavs.iter())
            .filter_map(|id| workspace.get(*id))
            .map(|entity| Wav {
                id: entity.id,
                name: entity.name.clone(),
                stamp: entity.stamp,
            })
            .collect();
        let detecting = Detecting::start(wavs, shape.into(), self.limit);
        self.detecting = Some((detecting, self.limit, String::new()));
        self.found = None;
    }

    /// While Detect waits for the user to confirm it may replace the set's hits, ask,
    /// and start it on Confirm.
    fn confirm(&mut self, ctx: &egui::Context, dir: &LibPath, wavs: &[u64], workspace: &Workspace) {
        if !self.asking {
            return;
        }
        let mut answer = None;
        egui::Modal::new(egui::Id::new("set_detect_confirm"))
            .frame(crate::sheet::frame(&ctx.style().visuals))
            .show(ctx, |ui| {
                ui.set_width(crate::sheet::width(ui.ctx(), 440.0));
                ui.add_space(crate::sheet::GAP * 4.0);
                crate::sheet::section(ui, |ui| {
                    let said = egui::RichText::new(crate::document::wav::DETECT_REPLACES).strong();
                    ui.add(egui::Label::new(said).wrap());
                });
                crate::sheet::foot(
                    ui,
                    |_| {},
                    |ui| {
                        if crate::sheet::primary(ui, None, "Confirm").clicked() {
                            answer = Some(true);
                        }
                        if crate::sheet::secondary(ui, None, "Cancel").clicked() {
                            answer = Some(false);
                        }
                    },
                );
            });
        if let Some(go) = answer {
            self.asking = false;
            if go {
                self.start(dir, wavs, workspace);
            }
        }
    }

    /// Hand Detect its next batch, and once it answers write each WAV's new marks into
    /// it as an unsaved edit.
    ///
    /// ⚠️ A WAV changed while Detect ran lets the answer go: it was found in bytes no
    /// longer there.
    fn follow(&mut self, ctx: &egui::Context, workspace: &mut Workspace, log: &mut Log) {
        let Some((detecting, limit, said)) = &mut self.detecting else {
            return;
        };
        let read = |wav: &Wav| match workspace.get(wav.id) {
            Some(held) => (held.whole())
                .map(|bytes| bytes.into_owned())
                .map_err(|e| e.to_string()),
            None => Err("it is no longer in the library".to_string()),
        };
        let found = match detecting.poll(ctx, read) {
            Polled::Running(now) => {
                *said = now;
                return;
            }
            Polled::Done(found) => found,
        };
        let (limit, wavs) = (*limit, detecting.wavs().to_vec());
        self.detecting = None;
        let written = found.and_then(|found| {
            if found.found.kept > 0 {
                remark(&wavs, &found.marks, workspace, log)?;
            }
            Ok(crate::document::wav::detected_said(&found.found, limit))
        });
        self.found = Some(written);
        ctx.request_repaint();
    }
}

/// Write `marks`, Detect's for each of `wavs`, into each WAV whose marks they change,
/// as an unsaved edit; a WAV Detect left unmarked loses its marks.
fn remark(
    wavs: &[Wav],
    marks: &[Option<String>],
    workspace: &mut Workspace,
    log: &mut Log,
) -> Result<(), String> {
    let mut changed = Vec::new();
    for (each, value) in wavs.iter().zip(marks) {
        let held = workspace.get(each.id).ok_or("a WAV left the library")?;
        if held.stamp != each.stamp {
            return Err("a WAV changed while Detect ran: run it again".to_string());
        }
        let bytes = (held.whole()).map_err(|e| format!("{} did not read: {e}", held.name))?;
        let marks = match value {
            Some(value) => crate::document::wav::detected_marks(value)?,
            None => wav::Marks::default(),
        };
        if wav::read_marks(&bytes).ok().as_ref() == Some(&marks) {
            continue;
        }
        let out = wav::with_marks(&bytes, &marks).map_err(|e| format!("{}: {e}", held.name))?;
        changed.push((each.id, out));
    }
    for (id, bytes) in changed {
        workspace.replace_bytes(id, bytes, crate::workspace::Cause::User, log);
    }
    Ok(())
}

/// Write into each of `wavs` whether its held notes decay, as an unsaved edit; a WAV
/// that already says so is left as it is.
fn decaying(
    wavs: &[u64],
    decays: bool,
    workspace: &mut Workspace,
    log: &mut Log,
) -> Result<(), String> {
    let mut changed = Vec::new();
    for id in wavs {
        let Some(held) = workspace.get(*id) else {
            continue;
        };
        let bytes = (held.whole()).map_err(|e| format!("{} did not read: {e}", held.name))?;
        let mut settings = wav::read_settings(&bytes).map_err(|e| format!("{}: {e}", held.name))?;
        if (settings.decays != Some(false)) == decays {
            continue;
        }
        settings.decays = Some(decays);
        let out =
            wav::with_settings(&bytes, &settings).map_err(|e| format!("{}: {e}", held.name))?;
        changed.push((*id, out));
    }
    for (id, bytes) in changed {
        workspace.replace_bytes(id, bytes, crate::workspace::Cause::User, log);
    }
    Ok(())
}

/// Open New ▸ Piano library with every one of `wavs` that marks a stroke, as it is now,
/// unsaved edits and all; one marking none is left out, and the log says so.
fn build_from(wavs: &[u64], workspace: &mut Workspace, log: &mut Log) {
    let mut files = Vec::new();
    for id in wavs {
        let Some(held) = workspace.get(*id) else {
            continue;
        };
        let bytes = match held.whole() {
            Ok(bytes) => bytes.into_owned(),
            Err(e) => {
                log.error(format!("{} did not read: {e}", held.name));
                return;
            }
        };
        let marks = wav::read_marks(&bytes).unwrap_or_default();
        match crate::document::wav::marks_a_stroke(&marks) {
            true => files.push((held.name.clone(), bytes)),
            false => log.warn(format!(
                "{}: marks no notes, so it is left out of the build",
                held.name
            )),
        }
    }
    workspace.draft_from(crate::newproject::Making::Piano, files);
}

/// The WAVs of the set in `folder` holding an unsaved edit.
pub fn unsaved_in(folder: u64, workspace: &Workspace, folders: &Folders) -> Vec<u64> {
    let Some(dir) = folders.path_of(folder) else {
        return Vec::new();
    };
    (wavs_in(dir, workspace).into_iter())
        .filter(|id| workspace.get(*id).is_some_and(|entity| entity.is_unsaved()))
        .collect()
}

/// What becomes of a set's unsaved edits as its tab closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    SaveAll,
    DiscardAll,
    Cancel,
}

/// Ask what becomes of the unsaved edits of `count` WAVs of the set `name` as its tab
/// closes: none yet while the question waits.
pub fn ask_close(ctx: &egui::Context, name: &str, count: usize) -> Option<Closing> {
    let (mut answer, mut discard) = (None, false);
    egui::Modal::new(egui::Id::new("set_close"))
        .frame(crate::sheet::frame(&ctx.style().visuals))
        .show(ctx, |ui| {
            ui.set_width(crate::sheet::width(ui.ctx(), 440.0));
            ui.add_space(crate::sheet::GAP * 4.0);
            crate::sheet::section(ui, |ui| {
                let wavs = match count {
                    1 => "1 WAV".to_string(),
                    n => format!("{n} WAVs"),
                };
                let said =
                    format!("“{name}” has unsaved edits to {wavs}, Detect's marks included.");
                ui.add(egui::Label::new(egui::RichText::new(said).strong()).wrap());
            });
            crate::sheet::foot(
                ui,
                |ui| {
                    if crate::sheet::secondary(ui, None, "Discard all").clicked() {
                        discard = true;
                    }
                },
                |ui| {
                    // Right to left: Save all at the far right, Cancel beside it.
                    if crate::sheet::primary(ui, None, "Save all").clicked() {
                        answer = Some(Closing::SaveAll);
                    }
                    if crate::sheet::secondary(ui, None, "Cancel").clicked() {
                        answer = Some(Closing::Cancel);
                    }
                },
            );
        });
    match discard {
        true => Some(Closing::DiscardAll),
        false => answer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newpiano::tests::take;
    use crate::workspace::Origin;

    /// A library holding `wavs` in `Ivy/`, each marked as the take of one note it is.
    fn library(wavs: &[(&str, u8)]) -> (Workspace, Vec<u64>, LibPath) {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut log = Log::default();
        let dir = LibPath::parse("Ivy").unwrap();
        let ids = (wavs.iter())
            .map(|(name, note)| {
                let id = workspace.ingest(
                    name.to_string(),
                    Origin::Fresh,
                    take(&[(*note, -6.0)]),
                    &mut log,
                );
                workspace.place(id, dir.join(name));
                id
            })
            .collect();
        (workspace, ids, dir)
    }

    /// The `Ivy/` folder of `workspace`, made, and its id.
    fn ivy(workspace: &mut Workspace) -> (Folders, u64) {
        let mut folders = Folders::default();
        folders
            .named_or_made(&LibPath::root(), "Ivy", workspace)
            .unwrap();
        let id = folders.id_of(&LibPath::parse("Ivy").unwrap()).unwrap();
        (folders, id)
    }

    /// A WAV stating a project's shape opens the project's tab, though it marks no hit:
    /// one left unmarked is as much the project's as one marked.
    #[test]
    fn a_wav_stating_a_shape_opens_its_projects_tab_hits_or_none() {
        let (mut workspace, ids, _) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let plain = wav::with_marks(&take(&[(50, -6.0)]), &wav::Marks::default()).unwrap();
        let settings = wav::Settings {
            shape: Some(SetShape::PerNote),
            ..wav::Settings::default()
        };
        let stated = wav::with_settings(&plain, &settings).unwrap();
        let mut log = Log::default();
        workspace.replace_bytes(ids[1], stated, crate::workspace::Cause::User, &mut log);
        let (folders, ivy) = ivy(&mut workspace);
        assert_eq!(opening(ids[1], &workspace, &folders), Opening::Set(ivy));
    }

    /// A WAV of a folder that is no project opens on its own.
    #[test]
    fn a_wav_of_no_project_opens_alone() {
        let (mut workspace, ids, _) = library(&[("Ivy_C3.wav", 48)]);
        let (folders, _) = ivy(&mut workspace);
        assert_eq!(opening(ids[0], &workspace, &folders), Opening::Alone);
    }

    /// A WAV not read yet, as each is after a restart, waits for its read, which is
    /// asked for, and the status line says so meanwhile.
    #[test]
    fn a_wav_not_read_yet_waits_for_its_read() {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut log = Log::default();
        let saved = crate::workspace::Saved {
            id: 1,
            name: "Ivy_C3.wav".into(),
            path: Some(LibPath::parse("Ivy/Ivy_C3.wav").unwrap()),
            origin: crate::workspace::Origin::Fresh,
            content: crate::workspace::Content::unread(1),
            unsaved: None,
        };
        workspace.restore(vec![saved], None, &mut log);
        let (folders, _) = ivy(&mut workspace);
        assert!(!workspace.wanted(1));
        assert_eq!(opening(1, &workspace, &folders), Opening::Reading);
        assert!(workspace.wanted(1), "its read is asked for");

        let mut tabs = crate::tabs::Tabs::default();
        tabs.waiting = Some(1);
        log.show(opening_said(&workspace, 1));
        let ctx = egui::Context::default();
        open_waiting(&mut tabs, &workspace, &folders, &mut log, &ctx);
        assert_eq!(tabs.waiting, Some(1), "still waiting");
        assert_eq!(log.status().1, "Opening “Ivy_C3.wav”…");
    }

    /// A project folder double-clicked before its WAVs are read, as after a restart,
    /// asks for their reads and opens as its project once they are.
    #[test]
    fn a_project_folder_not_read_yet_opens_once_its_wavs_are() {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut log = Log::default();
        let saved = crate::workspace::Saved {
            id: 1,
            name: "Ivy_C3.wav".into(),
            path: Some(LibPath::parse("Ivy/Ivy_C3.wav").unwrap()),
            origin: crate::workspace::Origin::Fresh,
            content: crate::workspace::Content::unread(1),
            unsaved: None,
        };
        workspace.restore(vec![saved], None, &mut log);
        let (folders, ivy) = ivy(&mut workspace);
        let mut tabs = crate::tabs::Tabs::default();
        open_folder(ivy, &mut tabs, &workspace, &folders, &mut log);
        assert_eq!(tabs.waiting_folder, Some(ivy));
        assert!(workspace.wanted(1), "its WAVs' reads are asked for");
        assert_eq!(log.status().1, "Opening “Ivy”…");
        let ctx = egui::Context::default();
        open_waiting(&mut tabs, &workspace, &folders, &mut log, &ctx);
        assert_eq!(tabs.waiting_folder, Some(ivy), "still waiting");

        let settings = wav::Settings {
            shape: Some(SetShape::PerNote),
            ..wav::Settings::default()
        };
        let plain = wav::with_marks(&take(&[(48, -6.0)]), &wav::Marks::default()).unwrap();
        let stated = wav::with_settings(&plain, &settings).unwrap();
        workspace.replace_bytes(1, stated, crate::workspace::Cause::User, &mut log);
        open_waiting(&mut tabs, &workspace, &folders, &mut log, &ctx);
        assert_eq!(tabs.waiting_folder, None);
        assert_eq!(
            tabs.showing(),
            crate::tabs::Spot::Set {
                folder: ivy,
                picked: 1
            },
            "the project's tab opens"
        );
    }

    /// At first the WAVs are read one a frame; after an edit, the changed WAV is read in
    /// the same frame and the overview keeps its view, so it never leaves the screen.
    #[test]
    fn an_edited_wav_is_read_again_at_once_and_the_view_kept() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let wavs = wavs_in(&dir, &workspace);
        assert_eq!(wavs.len(), 2);
        let mut open = Open::default();
        assert!(!open.refresh(&wavs, &workspace), "one read so far");
        assert!(open.refresh(&wavs, &workspace), "both read");
        open.overview.as_mut().unwrap().view.depth = 3;

        let edited = take(&[(48, -12.0)]);
        workspace.replace_bytes(
            ids[0],
            edited,
            crate::workspace::Cause::User,
            &mut Log::default(),
        );
        assert!(open.refresh(&wavs, &workspace), "drawn in the same frame");
        let overview = open.overview.as_ref().unwrap();
        assert_eq!(overview.view.depth, 3, "the view is kept");
        let stamp = workspace.get(ids[0]).unwrap().stamp;
        assert!(overview
            .outlines()
            .iter()
            .any(|o| o.id == ids[0] && o.stamp == stamp));
    }

    /// A WAV that does not read is left out, and says why, without holding the overview
    /// from the screen.
    #[test]
    fn a_wav_that_does_not_read_is_left_out_and_named() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace) {}
        let broken = b"RIFF\x04\0\0\0WAVE".to_vec();
        workspace.replace_bytes(
            ids[1],
            broken,
            crate::workspace::Cause::User,
            &mut Log::default(),
        );
        let wavs = wavs_in(&dir, &workspace);
        assert!(open.refresh(&wavs, &workspace), "drawn without it");
        assert_eq!(open.overview.as_ref().unwrap().outlines().len(), 1);
        assert!(open
            .failed
            .as_deref()
            .is_some_and(|why| why.starts_with("Ivy_D3.wav")));
        assert!(open.refresh(&wavs, &workspace), "and stays drawn");
    }

    /// "Don't decay long notes" on a project writes the choice into every WAV of it, as
    /// an unsaved edit the overview reads back, and a WAV already saying so is left be.
    #[test]
    fn dont_decay_is_written_into_every_wav_of_the_project() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let wavs = wavs_in(&dir, &workspace);
        let mut log = Log::default();
        decaying(&wavs, false, &mut workspace, &mut log).unwrap();
        for id in &ids {
            let held = workspace.get(*id).unwrap();
            let settings = wav::read_settings(&held.whole().unwrap()).unwrap();
            assert_eq!(settings.decays, Some(false));
            assert!(held.is_unsaved());
        }
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace) {}
        let outlines = open.overview.as_ref().unwrap().outlines();
        assert!(outlines.iter().all(|outline| !outline.decays));

        let stamp = workspace.get(ids[0]).unwrap().stamp;
        decaying(&wavs, false, &mut workspace, &mut log).unwrap();
        assert_eq!(workspace.get(ids[0]).unwrap().stamp, stamp, "left be");
        decaying(&wavs, true, &mut workspace, &mut log).unwrap();
        let held = workspace.get(ids[1]).unwrap();
        let settings = wav::read_settings(&held.whole().unwrap()).unwrap();
        assert_eq!(settings.decays, Some(true));
    }

    /// The hits a project's other WAVs mark are named with their WAV; the picked WAV's
    /// own are not among them.
    #[test]
    fn a_projects_other_wavs_name_the_hits_they_mark() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let (_, folder) = ivy(&mut workspace);
        let mut log = Log::default();
        for (id, label) in [(ids[0], "048-b0-v00"), (ids[1], "050-b0-v22")] {
            let marks = wav::Marks {
                regions: vec![wav::Region {
                    start: 0,
                    frames: 1000,
                    label: label.to_string(),
                }],
                loops: Vec::new(),
            };
            let bytes = workspace.get(id).unwrap().whole().unwrap().into_owned();
            let marked = wav::with_marks(&bytes, &marks).unwrap();
            workspace.replace_bytes(id, marked, crate::workspace::Cause::User, &mut log);
        }
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace) {}
        let mut sets = Sets::default();
        sets.open.insert(folder, open);
        let taken = sets.taken(folder, ids[0]);
        assert_eq!(
            taken,
            vec![((50, LayerTag::Value(22)), "Ivy_D3.wav".to_string())]
        );
        assert!(
            Sets::default().taken(folder, ids[0]).is_empty(),
            "none before read"
        );
    }

    /// A release marked in a WAV of its own, as a sample library ships it, is not the
    /// hit its attack's WAV marks: only the attack's WAV names the hit as taken.
    #[test]
    fn a_release_in_another_wav_does_not_take_its_attacks_hit() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_C3_rel.wav", 48)]);
        let (_, folder) = ivy(&mut workspace);
        let mut log = Log::default();
        for (id, label) in [(ids[0], "048-b0-v00"), (ids[1], "048-b2-v00")] {
            let marks = wav::Marks {
                regions: vec![wav::Region {
                    start: 0,
                    frames: 1000,
                    label: label.to_string(),
                }],
                loops: Vec::new(),
            };
            let bytes = workspace.get(id).unwrap().whole().unwrap().into_owned();
            let marked = wav::with_marks(&bytes, &marks).unwrap();
            workspace.replace_bytes(id, marked, crate::workspace::Cause::User, &mut log);
        }
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace) {}
        let mut sets = Sets::default();
        sets.open.insert(folder, open);
        assert!(
            sets.taken(folder, ids[0]).is_empty(),
            "the release takes nothing"
        );
        assert_eq!(
            sets.taken(folder, ids[1]),
            vec![((48, LayerTag::Value(0)), "Ivy_C3.wav".to_string())],
            "the attack's WAV holds the hit"
        );
        let hit = (48, LayerTag::Value(0));
        assert_eq!(sets.releases(folder, ids[0]), vec![(hit, ids[1])]);
        assert!(
            sets.releases(folder, ids[1]).is_empty(),
            "the attack lends none"
        );
        let unders = sets.release_unders(folder);
        assert_eq!(unders.len(), 1, "{unders:?}");
        assert_eq!(unders[0].0, (hit, ids[1]));
        assert!(
            (unders[0].1 - drawbar_format::formats::npno::encode::RELEASE_UNDER_ATTACK).abs()
                < 1e-9,
            "the set's only such release sits at the average: {unders:?}"
        );
        let lent = crate::document::wav::borrow(workspace.get(ids[1]).unwrap(), hit).unwrap();
        assert_eq!(
            lent.from,
            (ids[1], workspace.get(ids[1]).unwrap().stamp, hit)
        );
        let channels = usize::from(lent.audio.channels);
        assert_eq!(
            lent.audio.samples.len(),
            1000 * channels,
            "cut to its region"
        );
    }

    /// `id` in `workspace` stating `shape`, or none, as an unsaved edit.
    fn state(workspace: &mut Workspace, id: u64, shape: Option<SetShape>) {
        let bytes = workspace.get(id).unwrap().whole().unwrap().into_owned();
        let settings = wav::Settings {
            shape,
            ..wav::Settings::default()
        };
        let stated = wav::with_settings(&bytes, &settings).unwrap();
        let cause = crate::workspace::Cause::User;
        workspace.replace_bytes(id, stated, cause, &mut Log::default());
    }

    /// A folder is a project once a WAV in it states a shape, and stops being one once
    /// none does. Under Piano projects the table lists it, with its WAVs counted.
    #[test]
    fn a_folder_whose_wavs_state_a_shape_is_a_piano_project() {
        use crate::browser::Item;
        use crate::filter::Filter;
        let (mut workspace, ids, _) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let (folders, ivy) = ivy(&mut workspace);
        let mut projects = Projects::default();
        assert!(!projects.refresh(&folders, &workspace, None), "all skimmed");
        assert!(!projects.holds(ivy), "no WAV states a shape");

        state(&mut workspace, ids[1], Some(SetShape::PerNote));
        projects.refresh(&folders, &workspace, None);
        assert!(projects.holds(ivy));
        let asked = Filter {
            kind: Some(Kind::PianoProject),
            ..Filter::default()
        };
        let rows = crate::library::project_rows(&asked, &projects, &folders, &workspace);
        let listed: Vec<(Item, &str, String)> = (rows.iter())
            .map(|row| (row.item, row.name.as_str(), row.needs.text()))
            .collect();
        assert_eq!(listed, [(Item::Folder(ivy), "Ivy", "2 WAVs".to_string())]);
        let all = Filter::default();
        let rows = crate::library::project_rows(&all, &projects, &folders, &workspace);
        assert!(rows.is_empty(), "only under Piano projects");

        let revision = projects.revision();
        projects.refresh(&folders, &workspace, None);
        assert_eq!(projects.revision(), revision, "nothing changed");
        state(&mut workspace, ids[1], None);
        projects.refresh(&folders, &workspace, None);
        assert!(!projects.holds(ivy));
        assert_ne!(projects.revision(), revision);
    }

    /// A folder the last session found a project is one at start, before anything
    /// reads its WAVs, in its own library only; once they read as no project, it is
    /// forgotten.
    #[test]
    fn a_project_is_remembered_until_its_wavs_say_otherwise() {
        let mut workspace = Workspace::new(crate::testing::context());
        let saved = crate::workspace::Saved {
            id: 1,
            name: "Ivy_C3.wav".into(),
            path: Some(LibPath::parse("Ivy/Ivy_C3.wav").unwrap()),
            origin: Origin::Fresh,
            content: crate::workspace::Content::unread(1),
            unsaved: None,
        };
        workspace.restore(vec![saved], None, &mut Log::default());
        let (folders, ivy) = ivy(&mut workspace);
        let mut storage = crate::testing::Fake::default();
        eframe::Storage::set_string(
            &mut storage,
            Projects::KEY,
            "lib	Ivy
"
            .into(),
        );

        let mut projects = Projects::restore(&storage);
        projects.refresh(&folders, &workspace, Some("other"));
        assert!(!projects.holds(ivy), "another library's");
        projects.refresh(&folders, &workspace, Some("lib"));
        assert!(projects.holds(ivy), "before its WAV is read");
        projects.keep(&mut storage);
        let mut again = Projects::restore(&storage);
        again.refresh(&folders, &workspace, Some("lib"));
        assert!(again.holds(ivy), "and after another restart");

        let (mut workspace, _, _) = library(&[("Ivy_C3.wav", 48)]);
        let (folders, ivy) = super::tests::ivy(&mut workspace);
        again.refresh(&folders, &workspace, Some("lib"));
        assert!(!again.holds(ivy), "its WAV reads as no project");
        again.keep(&mut storage);
        let kept = eframe::Storage::get_string(&storage, Projects::KEY);
        assert_eq!(kept.as_deref(), Some(""));
    }

    /// A library of many WAVs is skimmed a few a frame, and says so until it is done.
    #[test]
    fn many_wavs_are_skimmed_a_few_a_frame() {
        let names: Vec<(String, u8)> = (0..=SKIMS_A_FRAME as u8)
            .map(|at| (format!("Ivy_{at}.wav"), 40 + at))
            .collect();
        let named: Vec<(&str, u8)> = names.iter().map(|(n, at)| (n.as_str(), *at)).collect();
        let (mut workspace, ids, _) = library(&named);
        for id in &ids {
            state(&mut workspace, *id, Some(SetShape::PerNote));
        }
        let (folders, ivy) = ivy(&mut workspace);
        let mut projects = Projects::default();
        assert!(projects.refresh(&folders, &workspace, None), "more to skim");
        assert!(!projects.holds(ivy), "not until every WAV is skimmed");
        assert!(!projects.refresh(&folders, &workspace, None));
        assert!(projects.holds(ivy));
    }
}
