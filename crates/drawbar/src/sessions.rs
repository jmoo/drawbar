//! Sessions: the WAVs directly in a folder, whether they make it a session, and the
//! overview of each session a tab is open on.
//!
//! A folder is a session when its WAVs state a shape ([`folder::shape_of`]), which Create
//! writes in each. A WAV's settings are [`wav::skim`]med, never its audio read, so a
//! folder is known to be a session at little cost.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Seek, SeekFrom};

use drawbar_format::formats::npno::encode::LayerTag;
use drawbar_format::take::detect::Floor;
use drawbar_format::take::folder::{self, SetShape};
use drawbar_format::wav;
use eframe::egui;

use crate::browser::Kind;
use crate::detecting::{Detecting, Found, Polled, Wav};
use crate::document::overview::{Outline, Overview, Pick};
use crate::document::wav::Take;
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

/// Why the library could not read `entity`: it stays unread, and is not asked for again.
pub(crate) fn not_read(entity: &LocalEntity) -> Option<String> {
    match entity.verify() {
        VerifyState::NotRead(why) => Some(why),
        _ => None,
    }
}

/// What `entity` says of itself besides its audio: from the bytes held, or a read of its
/// file's chunk headers and small chunks. None while it is not read yet.
pub(crate) fn skim(entity: &LocalEntity) -> Option<Result<wav::Skim, String>> {
    if let Some(why) = not_read(entity) {
        return Some(Err(why));
    }
    if entity.unread() {
        return None;
    }
    let skimmed = match entity.rests() {
        Some(file) => wav::skim(&mut Ranged { file, pos: 0 }),
        None => wav::skim(&mut io::Cursor::new(&entity.bytes[..])),
    };
    Some(skimmed.map_err(|e| e.to_string()))
}

/// What the WAV `entity` marks and states now: [`skim`], the take held of it in place of
/// its own where it holds one. None while it is not read yet.
pub(crate) fn said(
    workspace: &Workspace,
    entity: &LocalEntity,
) -> Option<Result<wav::Skim, String>> {
    let mut skimmed = skim(entity)?;
    if let (Ok(skim), Some((take, _))) = (&mut skimmed, workspace.take(entity.id)) {
        skim.marks = take.marks.clone();
        skim.settings = take.settings.clone();
    }
    Some(skimmed)
}

/// What [`said`] reads `entity` from: the [`LocalEntity::bytes_stamp`] of its bytes, and
/// the stamp of the take held over them.
pub(crate) type Said = (u64, Option<u64>);

pub(crate) fn said_stamp(workspace: &Workspace, entity: &LocalEntity) -> Said {
    let take = workspace.take(entity.id).map(|(_, stamp)| stamp);
    (entity.bytes_stamp, take)
}

/// What a WAV marks and states, and its audio's rate, channel count and length in
/// frames: no audio where it does not read as a WAV.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stated {
    pub take: Take,
    pub audio: Option<(u32, u16, usize)>,
}

impl Stated {
    fn of(skim: Result<wav::Skim, String>) -> Stated {
        match skim {
            Ok(skim) => Stated {
                take: Take::new(skim.marks, skim.settings),
                audio: Some((skim.format.rate, skim.format.channels, skim.frames)),
            },
            Err(_) => Stated::default(),
        }
    }

    /// What the library skimmed of a WAV, none where it is no WAV.
    fn skimmed(skimmed: Option<crate::store::Skimmed>) -> Stated {
        let Some(skimmed) = skimmed else {
            return Stated::default();
        };
        let frames = usize::try_from(skimmed.frames).ok();
        Stated {
            take: skimmed.take,
            audio: frames.map(|frames| (skimmed.rate, skimmed.channels, frames)),
        }
    }
}

/// A folder that is a session: the shape its WAVs state, the WAVs stating it, and
/// those stating none, which are not part of it until the shape is written into them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub dir: LibPath,
    pub shape: SetShape,
    pub wavs: Vec<u64>,
    pub outside: Vec<u64>,
}

/// What the WAVs directly in a folder make it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Made {
    /// No WAV states a shape.
    Plain,
    Session(Session),
    /// Two WAVs state different shapes, each its name and shape.
    Mixed([(String, SetShape); 2]),
}

/// What the WAVs directly in `dir` make it, as each states ([`Sessions::stated`]). None
/// while what one states is not known yet. A WAV that does not read states no shape.
pub fn made_in(dir: &LibPath, workspace: &Workspace, sessions: &Sessions) -> Option<Made> {
    let wavs = wavs_in(dir, workspace);
    let stated = (wavs.iter())
        .map(|id| sessions.stated(workspace, workspace.get(*id)?))
        .collect::<Option<Vec<_>>>()?;
    let name = |at: usize| {
        workspace
            .get(wavs[at])
            .map_or("", |e| e.name.as_str())
            .to_string()
    };
    Some(match folder::shape_of(&stated) {
        Ok(None) => Made::Plain,
        Ok(Some(shape)) => {
            let (members, outside): (Vec<_>, Vec<_>) =
                (wavs.iter().zip(&stated)).partition(|(_, stated)| stated.is_some());
            Made::Session(Session {
                dir: dir.clone(),
                shape,
                wavs: members.into_iter().map(|(id, _)| *id).collect(),
                outside: outside.into_iter().map(|(id, _)| *id).collect(),
            })
        }
        Err(mixed) => Made::Mixed(std::array::from_fn(|i| {
            (name(mixed.wavs[i]), mixed.shapes[i])
        })),
    })
}

/// The session in `dir`, where it is one and what its WAVs state is known.
pub fn session_in(dir: &LibPath, workspace: &Workspace, sessions: &Sessions) -> Option<Session> {
    match made_in(dir, workspace, sessions)? {
        Made::Session(session) => Some(session),
        Made::Plain | Made::Mixed(_) => None,
    }
}

/// Why the folder `dir` is no session, though its WAVs state shapes.
pub fn mixed_said(dir: &LibPath, mixed: &[(String, SetShape); 2]) -> String {
    let [(a, one), (b, other)] = mixed;
    format!(
        "“{}” is not a session: {a} states {}, {b} {}",
        dir.leaf(),
        one.name(),
        other.name()
    )
}

/// How many WAVs [`Sessions::refresh`] reads in one frame, so a library full of them
/// does not hold the window up.
const SKIMS_A_FRAME: usize = 16;

/// The folders that are sessions, as [`made_in`] finds them, kept from frame to frame so
/// the browser can mark them on every frame: each WAV is skimmed once for each set of
/// bytes it holds.
///
/// A WAV nothing has read is skimmed in its file by the library ([`Sessions::unskimmed`]),
/// as the library opens, so its folder is known without reading its audio.
#[derive(Default)]
pub struct Sessions {
    /// What each WAV skimmed so far states, by id, with what it was skimmed from.
    stated: BTreeMap<u64, (Said, Stated)>,
    /// The WAVs asked of the library, each with the bytes stamp it had when asked.
    asked: BTreeMap<u64, u64>,
    /// The WAVs whose file the library could not skim: what they state is known only
    /// once they are read.
    failed: BTreeSet<u64>,
    /// The unread WAVs not asked of the library yet, as the last refresh found them.
    waiting: Vec<u64>,
    /// The folders that are sessions, by id.
    folders: BTreeSet<u64>,
    /// Counts changes to `folders`.
    revision: u64,
}

impl Sessions {
    /// Bring the sessions up to date with the library, skimming a few WAVs read and not
    /// skimmed yet. Say whether some are still to skim. A folder with a WAV not known yet
    /// stays what it was, so a session does not blink out while one of its WAVs is read
    /// again.
    pub fn refresh(&mut self, folders: &Folders, workspace: &Workspace) -> bool {
        let mut by_dir: BTreeMap<LibPath, Vec<Option<Option<SetShape>>>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut skims = 0;
        let mut more = false;
        let was_waiting = !self.waiting.is_empty();
        self.waiting.clear();
        for entity in workspace.entities() {
            let Some(dir) = entity.path.as_ref().map(LibPath::parent) else {
                continue;
            };
            if Kind::of(entity) != Kind::Wav {
                continue;
            }
            seen.insert(entity.id);
            let now = said_stamp(workspace, entity);
            let held = (self.stated.get(&entity.id))
                .filter(|(at, _)| *at == now)
                .map(|(_, stated)| stated.take.settings.shape);
            let shape = match held {
                Some(shape) => Some(shape),
                None if entity.unread() => {
                    if self.asked.get(&entity.id) != Some(&entity.bytes_stamp) {
                        self.waiting.push(entity.id);
                    }
                    None
                }
                None if skims < SKIMS_A_FRAME => {
                    skims += 1;
                    let stated = said(workspace, entity).map(Stated::of);
                    let shape = stated.as_ref().map(|stated| stated.take.settings.shape);
                    if let Some(stated) = stated {
                        self.stated.insert(entity.id, (now, stated));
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
        self.asked.retain(|id, _| seen.contains(id));
        self.failed.retain(|id| seen.contains(id));
        // ⚠️ Nothing else wakes a frame to ask the library for skims queued now.
        more |= !self.waiting.is_empty() && !was_waiting;
        let mut now = BTreeSet::new();
        for (dir, stated) in by_dir {
            let Some(id) = folders.id_of(&dir) else {
                continue;
            };
            let session = match stated.into_iter().collect::<Option<Vec<_>>>() {
                Some(stated) => folder::shape_of(&stated).ok().flatten().is_some(),
                None => self.folders.contains(&id),
            };
            if session {
                now.insert(id);
            }
        }
        if now != self.folders {
            self.folders = now;
            self.revision += 1;
        }
        more
    }

    /// At most `most` unread WAVs the library is to skim, of those `skimmable` says it
    /// can, each with its path; each is asked for once for the bytes it stands for.
    pub fn unskimmed<T>(
        &mut self,
        most: usize,
        workspace: &Workspace,
        skimmable: impl Fn(u64) -> Option<T>,
    ) -> Vec<(u64, T)> {
        let mut taken = Vec::new();
        for id in &self.waiting {
            if taken.len() == most {
                break;
            }
            let (Some(entity), Some(at)) = (workspace.get(*id), skimmable(*id)) else {
                continue;
            };
            self.asked.insert(*id, entity.bytes_stamp);
            taken.push((*id, at));
        }
        self.waiting.retain(|id| !self.asked.contains_key(id));
        taken
    }

    /// Take what the library skimmed of each WAV asked for, or why its file did not
    /// read, which leaves it to be read.
    pub fn skimmed(&mut self, answers: Vec<(u64, Result<Option<crate::store::Skimmed>, String>)>) {
        for (id, skimmed) in answers {
            let Some(stamp) = self.asked.get(&id) else {
                continue;
            };
            match skimmed {
                Ok(skimmed) => {
                    self.stated
                        .insert(id, ((*stamp, None), Stated::skimmed(skimmed)));
                    self.failed.remove(&id);
                }
                Err(_) => {
                    self.failed.insert(id);
                }
            }
        }
    }

    /// The shape `entity` states, from the bytes it holds or the library's skim of its
    /// file: none while neither is known. A WAV that does not read states none.
    pub fn stated(&self, workspace: &Workspace, entity: &LocalEntity) -> Option<Option<SetShape>> {
        Some(self.settings(workspace, entity)?.shape)
    }

    /// What `entity`'s settings say, from the bytes it holds or the library's skim of its
    /// file: none while neither is known. A WAV that does not read says nothing.
    pub fn settings(&self, workspace: &Workspace, entity: &LocalEntity) -> Option<wav::Settings> {
        Some(self.of(workspace, entity)?.take.settings)
    }

    /// What `entity` states, from the bytes it holds or the library's skim of its file:
    /// none while neither is known.
    pub fn of(&self, workspace: &Workspace, entity: &LocalEntity) -> Option<Stated> {
        let now = said_stamp(workspace, entity);
        let held = (self.stated.get(&entity.id))
            .filter(|(at, _)| *at == now)
            .map(|(_, stated)| stated.clone());
        held.or_else(|| Some(Stated::of(said(workspace, entity)?)))
    }

    /// Whether what `id` states is known only once it is read: the library could not
    /// skim its file.
    pub fn needs_read(&self, id: u64) -> bool {
        self.failed.contains(&id)
    }

    /// Whether the folder `id` is a session.
    pub fn holds(&self, id: u64) -> bool {
        self.folders.contains(&id)
    }

    /// The folders that are sessions, by id.
    pub fn folders(&self) -> impl Iterator<Item = u64> + '_ {
        self.folders.iter().copied()
    }

    /// Counts changes to which folders are sessions.
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// The WAV a session in `dir` opens on: the first in note and layer order, as the
/// overview shows them. None where `dir` is no session.
pub fn first_in(dir: &LibPath, workspace: &Workspace, sessions: &Sessions) -> Option<u64> {
    let wavs = session_in(dir, workspace, sessions)?.wavs;
    let firsts: Vec<Option<(u8, LayerTag)>> = (wavs.iter())
        .map(|id| lowest(&sessions.of(workspace, workspace.get(*id)?)?.take.marks))
        .collect();
    folder::order(&firsts).first().map(|at| wavs[*at])
}

/// The lowest note `marks` name a stroke of, with that note's loudest layer.
fn lowest(marks: &wav::Marks) -> Option<(u8, LayerTag)> {
    crate::detecting::strokes(marks)
        .map(|(note, _, layer)| (note, layer))
        .min_by_key(|(note, layer)| (*note, folder::loudness(*layer)))
}

/// What opening an asset from the library comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// The tab of the session in this folder, by its id, on the asset.
    Session(u64),
    /// A tab of its own.
    Alone,
    /// Not known until what its folder's WAVs state is.
    Reading,
}

/// What opening `id` comes to: a member of the session in its folder opens the session's
/// tab, hits or none. A WAV of no session, or not a member of its folder's, or that did
/// not read, opens alone. Until what its folder's WAVs state is known, it waits.
pub fn opening(id: u64, workspace: &Workspace, folders: &Folders, sessions: &Sessions) -> Opening {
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
    let Some(made) = made_in(&dir, workspace, sessions) else {
        read_unknown(&dir, workspace, sessions);
        return Opening::Reading;
    };
    let member = match made {
        Made::Session(session) => session.wavs.contains(&id),
        Made::Plain | Made::Mixed(_) => false,
    };
    let folder = member.then(|| folders.id_of(&dir)).flatten();
    folder.map_or(Opening::Alone, Opening::Session)
}

/// Open `id` as [`opening`] says, or bring its tab forward. Where that is not known yet it
/// opens once it is, the status line saying so meanwhile.
pub fn open(
    id: u64,
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    folders: &Folders,
    sessions: &Sessions,
    log: &mut Log,
) {
    tabs.waiting = None;
    tabs.waiting_folder = None;
    match opening(id, workspace, folders, sessions) {
        Opening::Session(folder) => tabs.open_session(folder, id),
        Opening::Alone => tabs.open(id),
        Opening::Reading => {
            tabs.waiting = Some(id);
            log.show(opening_said(workspace, id));
        }
    }
}

/// Ask for the read of a WAV directly in `dir` whose shape only a read tells, as one
/// whose file the library could not skim: one at a time.
pub(crate) fn read_unknown(dir: &LibPath, workspace: &Workspace, sessions: &Sessions) {
    let unknown = (wavs_in(dir, workspace).into_iter()).find(|id| {
        let entity = workspace.get(*id);
        entity.is_some_and(|entity| {
            sessions.stated(workspace, entity).is_none() && sessions.needs_read(*id)
        })
    });
    if let Some(id) = unknown {
        workspace.hurry(id);
    }
}

/// What the status line says while the WAV `id` is read before it opens.
fn opening_said(workspace: &Workspace, id: u64) -> String {
    let name = workspace.get(id).map_or("", |entity| entity.name.as_str());
    format!("Opening “{name}”…")
}

/// What the status line says while the WAVs of the folder `folder` are read before it
/// opens.
fn folder_said(folders: &Folders, folder: u64) -> String {
    let name = folders.name_of(folder).unwrap_or("");
    format!("Opening “{name}”…")
}

/// Open the folder `folder` as its session, where it is one, or say why it is not
/// one where its WAVs state different shapes. Where what its WAVs state is not known yet,
/// as while the library skims them, it opens once it is, the status line saying so
/// meanwhile.
pub fn open_folder(
    folder: u64,
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    folders: &Folders,
    sessions: &Sessions,
    log: &mut Log,
) {
    let Some(dir) = folders.path_of(folder) else {
        return;
    };
    if open_made(folder, dir, tabs, workspace, sessions, log) {
        return;
    }
    read_unknown(dir, workspace, sessions);
    tabs.waiting = None;
    tabs.waiting_folder = Some(folder);
    log.show(folder_said(folders, folder));
}

/// Open the session folder double-clicked before what its WAVs state was known, once it
/// is. One that turns out no session is let go.
fn open_waiting_folder(
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    folders: &Folders,
    sessions: &Sessions,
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
    if made_in(dir, workspace, sessions).is_none() {
        read_unknown(dir, workspace, sessions);
        ctx.request_repaint();
        return;
    }
    tabs.waiting_folder = None;
    log.unsay(&folder_said(folders, folder));
    open_made(folder, dir, tabs, workspace, sessions, log);
}

/// Open the session in `dir`, the folder `folder`, or say why it is none where its WAVs
/// state different shapes. Say whether what its WAVs state was known, so that was.
fn open_made(
    folder: u64,
    dir: &LibPath,
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    sessions: &Sessions,
    log: &mut Log,
) -> bool {
    match made_in(dir, workspace, sessions) {
        Some(Made::Session(_)) => {
            if let Some(first) = first_in(dir, workspace, sessions) {
                tabs.open_session(folder, first);
            }
        }
        Some(Made::Mixed(mixed)) => log.show(mixed_said(dir, &mixed)),
        Some(Made::Plain) => {}
        None => return false,
    }
    true
}

/// Open the WAV clicked before what its folder's WAVs state was known, once it is: in
/// its session's tab where it is a member. One gone meanwhile is let go. A session folder
/// waits the same way.
pub fn open_waiting(
    tabs: &mut crate::tabs::Tabs,
    workspace: &Workspace,
    folders: &Folders,
    sessions: &Sessions,
    log: &mut Log,
    ctx: &egui::Context,
) {
    open_waiting_folder(tabs, workspace, folders, sessions, log, ctx);
    let Some(id) = tabs.waiting else {
        return;
    };
    let opening = match workspace.get(id) {
        Some(_) => opening(id, workspace, folders, sessions),
        None => Opening::Alone,
    };
    match opening {
        Opening::Reading => ctx.request_repaint(),
        Opening::Session(folder) => tabs.open_session(folder, id),
        Opening::Alone if workspace.get(id).is_some() => tabs.open(id),
        Opening::Alone => {}
    }
    if opening != Opening::Reading {
        tabs.waiting = None;
        log.unsay(&opening_said(workspace, id));
    }
}

/// The overview of one session open in a tab, its outlines read a WAV at a time, and
/// Detect on the whole session.
struct Open {
    /// The overview of every WAV's outline, once each is read.
    overview: Option<Overview>,
    /// The outlines read so far, while some are missing or out of date.
    reading: BTreeMap<u64, Outline>,
    /// Why a WAV did not read.
    /// The WAVs that did not read, each by the stamp of the bytes that did not and why:
    /// left out of the overview until they change or are read again.
    unreadable: BTreeMap<u64, (Said, String)>,
    /// A hit standing this little over the floor is skipped, in dB.
    limit: f64,
    /// Whether the session's held notes decay, as its row's Don't decay long notes says:
    /// what its WAVs state as the tab is first drawn, then held here, never written. It
    /// plays the hit editor's hits and starts the Build sheet.
    decays: Option<bool>,
    /// The WAV Detect again waits for the user to confirm it may replace the hits of.
    asking: Option<u64>,
    /// Takes Detect or Add made, waiting to be written over their WAVs' files, and which
    /// of the two made them, as the history names the write.
    writes: Vec<(u64, Take)>,
    writer: &'static str,
    /// The WAVs Detect sent marks to write into, each by the stamp of the outline drawn
    /// of it then.
    queued: BTreeMap<u64, Said>,
    /// The WAVs Detect's marks landed in, each by the stamp of the outline drawn of it
    /// before and the stamp the write left: while it holds that, its audio is the
    /// outline's.
    retaken: BTreeMap<u64, (Said, Said)>,
    /// The writes of takes sent and not answered yet, by ticket, with their WAVs.
    tickets: BTreeMap<u64, (Vec<u64>, Option<String>)>,
    /// What the last Detect found, to be said once its write lands.
    saying: Option<String>,
    /// The WAVs the last Detect chosen waits for, until each is drawn as it is now.
    waiting: Vec<u64>,
    /// The WAVs a write of takes was refused for since Detect last started, by name, each
    /// with why.
    refused: Vec<String>,
    /// The WAVs of a write of takes whose answer was lost since then, by name.
    unknown: Vec<String>,
    /// The WAVs whose unsaved edits Detect last would not run over.
    unsaved: Vec<u64>,
    /// Detect running over the session, the limit it was given, and what it last said.
    detecting: Option<Run>,
    /// What the last Detect found, or why it found nothing.
    found: Option<Result<String, String>>,
}

impl Default for Open {
    fn default() -> Open {
        Open {
            overview: None,
            reading: BTreeMap::new(),
            unreadable: BTreeMap::new(),
            limit: drawbar_format::take::plan::MIN_SNR_DB,
            decays: None,
            asking: None,
            writes: Vec::new(),
            writer: "Detect",
            queued: BTreeMap::new(),
            retaken: BTreeMap::new(),
            tickets: BTreeMap::new(),
            saying: None,
            waiting: Vec::new(),
            refused: Vec::new(),
            unknown: Vec::new(),
            unsaved: Vec::new(),
            detecting: None,
            found: None,
        }
    }
}

/// A session's takes to write: its folder, what made them, and each take by WAV.
pub type Writes = (u64, &'static str, Vec<(u64, Take)>);

/// The sessions tabs are open on, by folder id.
#[derive(Default)]
pub struct SessionTabs {
    open: BTreeMap<u64, Open>,
}

impl SessionTabs {
    /// Draw the session in `folder`: its row of Detect, Don't decay long notes and Save
    /// all, then its overview, the WAV `picked` drawn as it is and the others faded. Any
    /// WAV whose outline is missing or out of date is read first, one a frame. Say which
    /// WAV a click picked and what in it, or the first where `picked` is gone.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        folder: u64,
        picked: u64,
        hit: Option<crate::document::overview::Hit>,
        workspace: &mut Workspace,
        folders: &Folders,
        sessions: &Sessions,
        acts: &mut Vec<crate::browser::Act>,
    ) -> Option<(u64, Pick)> {
        let open = self.open.entry(folder).or_default();
        let dir = folders.path_of(folder)?.clone();
        ui.add_space(8.0);
        let session = match made_in(&dir, workspace, sessions) {
            Some(Made::Session(session)) => session,
            Some(Made::Mixed(mixed)) => {
                ui.colored_label(crate::app::bad(ui.visuals()), mixed_said(&dir, &mixed));
                return None;
            }
            Some(Made::Plain) => {
                ui.label("Not a session");
                return None;
            }
            None => {
                read_unknown(&dir, workspace, sessions);
                ui.label("Reading…");
                ui.ctx().request_repaint();
                return None;
            }
        };
        let wavs = session.wavs.clone();
        open.seed_decays(&session, workspace, sessions);
        open.follow(ui.ctx(), workspace, sessions);
        open.row(ui, &session, picked, workspace, acts);
        if !session.outside.is_empty() {
            open.outside(ui, &session, workspace, sessions);
        }
        if !open.refresh(&wavs, workspace, sessions) {
            let read = (wavs.iter())
                .filter(|id| open.reading.contains_key(id) || open.unreadable.contains_key(id))
                .count();
            ui.label(format!("Reading {read} of {}", wavs.len()));
            ui.ctx().request_repaint();
            return None;
        }
        for (_, why) in open.unreadable.values() {
            ui.colored_label(crate::app::bad(ui.visuals()), why);
        }
        let overview = open.overview.as_mut()?;
        ui.add_space(4.0);
        let clicked = overview.ui(ui, Some(picked), hit);
        let gone = !wavs.contains(&picked);
        let first = || overview.ids().first().map(|id| (*id, Pick::Place(0)));
        clicked.or_else(|| gone.then(first).flatten())
    }

    /// Whether the held notes of the session in `folder` decay, as its row says: none
    /// until its tab is drawn.
    pub fn decays(&self, folder: u64) -> Option<bool> {
        self.open.get(&folder)?.decays
    }

    /// Whether each session's held notes decay, as its row says, by folder.
    pub fn held_decays(&self) -> impl Iterator<Item = (u64, bool)> + '_ {
        (self.open.iter()).filter_map(|(folder, open)| Some((*folder, open.decays?)))
    }

    /// The WAV after `picked` in the overview of the session in `folder`, or before it
    /// where not `forward`: none past either end.
    pub fn beside(&self, folder: u64, picked: u64, forward: bool) -> Option<u64> {
        let ids = self.open.get(&folder)?.overview.as_ref()?.ids();
        let at = ids.iter().position(|id| *id == picked)?;
        match forward {
            true => ids.get(at + 1).copied(),
            false => at.checked_sub(1).map(|before| ids[before]),
        }
    }

    /// The hits the WAVs of the session in `folder` other than `picked` mark, each with the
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

    /// The releases the WAVs of the session in `folder` other than `picked` mark, each with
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
    /// the session in `folder` marks, by hit and WAV id, as
    /// `document::overview::release_unders` says: none until its overview is read.
    pub fn release_unders(&self, folder: u64) -> Vec<((crate::document::overview::Hit, u64), f64)> {
        match (self.open.get(&folder)).and_then(|open| open.overview.as_ref()) {
            Some(overview) => crate::document::overview::release_unders(overview.outlines()),
            None => Vec::new(),
        }
    }

    /// The takes each session's Detect or Add made since last asked, by folder, to write
    /// over their WAVs' files as one change each, named for what made them.
    pub fn take_writes(&mut self) -> Vec<Writes> {
        (self.open.iter_mut())
            .filter(|(_, open)| !open.writes.is_empty())
            .map(|(folder, open)| (*folder, open.writer, std::mem::take(&mut open.writes)))
            .collect()
    }

    /// Note that the takes of the session in `folder` over `wavs` were sent as the write
    /// `ticket`.
    pub fn sent(&mut self, folder: u64, ticket: u64, wavs: Vec<u64>) {
        if let Some(open) = self.open.get_mut(&folder) {
            let saying = open.saying.take();
            open.tickets.insert(ticket, (wavs, saying));
        }
    }

    /// Take in how a write of takes ended: where it was refused, or its answer lost, its
    /// session's row names the WAVs.
    pub fn written(&mut self, written: &crate::store::Written, workspace: &Workspace) {
        let sent = |open: &&mut Open| open.tickets.contains_key(&written.ticket);
        let Some(open) = self.open.values_mut().find(sent) else {
            return;
        };
        let (wavs, saying) = open.tickets.remove(&written.ticket).unwrap_or_default();
        for id in wavs {
            let (Some(drawn), Some(entity)) = (open.queued.remove(&id), workspace.get(id)) else {
                continue;
            };
            if let crate::store::Outcome::Landed(landed) = &written.outcome {
                if landed.contains(&id) {
                    let left = said_stamp(workspace, entity);
                    open.retaken.insert(id, (drawn, left));
                }
            }
        }
        match &written.outcome {
            crate::store::Outcome::Landed(_) => open.found = saying.map(Ok).or(open.found.take()),
            crate::store::Outcome::Refused(refused) => {
                let named =
                    |refusal: &crate::store::Refusal| format!("{} ({})", refusal.name, refusal.why);
                open.refused.extend(refused.iter().map(named));
            }
            crate::store::Outcome::Unknown(ids) => {
                let names = (ids.iter()).filter_map(|id| Some(workspace.get(*id)?.name.clone()));
                open.unknown.extend(names);
            }
        }
    }

    /// Let go of what each session's row says of its last write, as an Undo or Redo makes
    /// it out of date.
    pub fn forget_writes(&mut self) {
        for open in self.open.values_mut() {
            open.refused.clear();
            open.unknown.clear();
        }
    }

    /// The folders whose Detect runs, or whose Detect or Add has sent writes yet to
    /// land: a build of their WAVs now would read the marks from before it.
    pub fn detecting(&self) -> impl Iterator<Item = u64> + '_ {
        let busy = |open: &Open| open.detecting.is_some() || !open.tickets.is_empty();
        (self.open.iter())
            .filter(move |(_, open)| busy(open))
            .map(|(folder, _)| *folder)
    }

    /// Let go of the overviews of sessions no tab is open on.
    pub fn keep(&mut self, open: impl Iterator<Item = u64>) {
        let open: Vec<u64> = open.collect();
        self.open.retain(|folder, _| open.contains(folder));
    }
}

impl Open {
    /// Start Don't decay long notes from what the WAVs of `session` state, once.
    fn seed_decays(&mut self, session: &Session, workspace: &Workspace, sessions: &Sessions) {
        if self.decays.is_some() {
            return;
        }
        let stated: Vec<wav::Settings> = (session.wavs.iter())
            .filter_map(|id| sessions.settings(workspace, workspace.get(*id)?))
            .collect();
        self.decays = Some(crate::pianobuild::stated_decays(&stated));
    }

    /// Bring the overview up to date with `wavs` as they are now, and say whether it is
    /// ready to draw. At first the WAVs are read one a frame. Once drawn, the overview
    /// stays on screen, its zoom kept, while each changed WAV is read again: one whose
    /// marks alone this session's Detect wrote is marked again from what `sessions`
    /// knows of it, its audio not read, until the session's levels need it.
    fn refresh(&mut self, wavs: &[u64], workspace: &Workspace, sessions: &Sessions) -> bool {
        let stamp = |id: u64| {
            workspace
                .get(id)
                .map(|entity| said_stamp(workspace, entity))
        };
        self.unreadable
            .retain(|id, (at, _)| stamp(*id) == Some(*at));
        let Some(overview) = &self.overview else {
            return self.first_read(wavs, workspace);
        };
        let levels = overview.outlines().iter().any(Outline::releases_alone);
        let (mut read, mut remark) = (BTreeMap::new(), BTreeMap::new());
        for id in wavs {
            let Some(entity) = workspace.get(*id) else {
                continue;
            };
            let now = said_stamp(workspace, entity);
            let shown = (overview.outlines().iter()).find(|outline| outline.id == *id);
            let current = |o: &Outline| o.stamp == now && (o.leveled() || !levels);
            if shown.is_some_and(current) || self.unreadable.contains_key(id) {
                continue;
            }
            let retaken = shown.filter(|o| self.retaken.get(id) == Some(&(o.stamp, now)));
            if let Some(outline) = retaken {
                match sessions.of(workspace, entity) {
                    Some(stated)
                        if stated.audio.map(|(rate, _, frames)| (rate, frames))
                            == Some(outline.audio()) =>
                    {
                        remark.insert(*id, (stated.take.marks, now));
                        continue;
                    }
                    None if !sessions.needs_read(*id) => continue,
                    _ => {}
                }
            }
            if let Some(outline) = outline_of(entity, workspace, &mut self.unreadable) {
                read.insert(*id, outline.in_place_of(shown));
            }
        }
        let kept = |id: &u64| wavs.contains(id) && !self.unreadable.contains_key(id);
        let gone = (overview.outlines().iter()).any(|outline| !kept(&outline.id));
        if read.is_empty() && remark.is_empty() && !gone {
            return true;
        }
        self.retaken.retain(|id, _| !remark.contains_key(id));
        let Some(overview) = self.overview.take() else {
            return false;
        };
        let view = overview.view.clone();
        let mut outlines: Vec<Outline> = (overview.into_outlines().into_iter())
            .filter(|outline| kept(&outline.id) && !read.contains_key(&outline.id))
            .map(|outline| match remark.remove(&outline.id) {
                Some((marks, stamp)) => outline.remarked(&marks, stamp),
                None => outline,
            })
            .collect();
        outlines.extend(read.into_values());
        let mut overview = Overview::of(outlines);
        overview.view = view;
        self.overview = Some(overview);
        true
    }

    /// Read the outline of the first WAV of `wavs` not read yet, and make the overview
    /// once every one is: say whether it is.
    fn first_read(&mut self, wavs: &[u64], workspace: &Workspace) -> bool {
        let current = |outline: &Outline| {
            let entity = workspace.get(outline.id);
            wavs.contains(&outline.id)
                && entity.is_some_and(|entity| said_stamp(workspace, entity) == outline.stamp)
        };
        self.reading.retain(|_, outline| current(outline));
        let missing = (wavs.iter())
            .find(|id| !self.reading.contains_key(id) && !self.unreadable.contains_key(id));
        if let Some(entity) = missing.and_then(|id| workspace.get(*id)) {
            if let Some(outline) = outline_of(entity, workspace, &mut self.unreadable) {
                self.reading.insert(outline.id, outline);
            }
        }
        let done = (wavs.iter())
            .all(|id| self.reading.contains_key(id) || self.unreadable.contains_key(id));
        if done {
            let outlines = std::mem::take(&mut self.reading).into_values().collect();
            self.overview = Some(Overview::of(outlines));
        }
        done
    }

    /// The session's row: "Skip hits [54 dB] or less over noise", Detect, Don't decay long
    /// notes and Save all; and under it what the last Detect found.
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        session: &Session,
        picked: u64,
        workspace: &mut Workspace,
        acts: &mut Vec<crate::browser::Act>,
    ) {
        let wavs = &session.wavs[..];
        let unsaved: Vec<u64> = (wavs.iter().copied())
            .filter(|id| workspace.get(*id).is_some_and(|entity| entity.is_unsaved()))
            .collect();
        let quiet = crate::app::caption(ui.visuals());
        ui.horizontal(|ui| {
            _ = crate::document::skip_hits(ui, &mut self.limit);
            // Set how quiet a hit may be, then Detect.
            ui.add_space(8.0);
            let label = match &self.detecting {
                Some(run) if run.again.is_none() && !run.said.is_empty() => {
                    format!("{}…", run.said)
                }
                Some(run) if run.again.is_none() => "Detecting…".to_string(),
                _ => "Detect".to_string(),
            };
            // ⚠️ Detect again reads every WAV to place one, so a count would overstate it.
            let again_label = match &self.detecting {
                Some(run) if run.again.is_some() => "Detecting…",
                _ => "Detect again",
            };
            let outlines = self.overview.as_ref().map_or(&[][..], Overview::outlines);
            let ready = self.detecting.is_none() && !outlines.is_empty();
            let unmarked = outlines.iter().any(|outline| !outline.marks_a_hit());
            let again =
                (outlines.iter()).any(|outline| outline.id == picked && outline.marks_a_hit());
            let detect = ui
                .add_enabled(ready && unmarked, egui::Button::new(label))
                .on_hover_text("finds hits in WAVs that have none");
            if detect.clicked() {
                self.detect(session, workspace);
            }
            let redo = ui
                .add_enabled(ready && again, egui::Button::new(again_label))
                .on_hover_text("replaces the hits in this WAV only");
            if redo.clicked() && self.may_write(&[picked], workspace) {
                self.asking = Some(picked);
            }
            if self.detecting.is_some() && ui.button("Cancel").clicked() {
                self.detecting = None;
            }
            if let Some(decays) = self.decays.as_mut() {
                ui.add_space(24.0);
                let mut held = !*decays;
                ui.checkbox(&mut held, crate::pianobuild::NO_DECAY)
                    .on_hover_text(crate::pianobuild::NO_DECAY_HINT);
                *decays = !held;
            }
            ui.add_space(24.0);
            let why = "saves every WAV of the session with an unsaved edit";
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
        let outlines = self.overview.as_ref().map_or(&[][..], Overview::outlines);
        for clash in clashes(outlines) {
            ui.colored_label(crate::app::bad(ui.visuals()), clash_said(&clash));
        }
        for (said, names) in [
            ("Not written", &self.refused),
            ("May not be written", &self.unknown),
        ] {
            if !names.is_empty() {
                let said = format!("{said}: {}", names.join(", "));
                let ink = crate::app::bad(ui.visuals());
                ui.label(egui::RichText::new(said).small().color(ink));
            }
        }
        if let Some(said) = self.save_first(session, workspace) {
            let ink = crate::app::bad(ui.visuals());
            ui.label(egui::RichText::new(said).small().color(ink));
        }
        let waiting = self.waits_for(workspace);
        if !waiting.is_empty() {
            let said = format!("Detect waits for: {}", waiting.join(", "));
            ui.label(
                egui::RichText::new(said)
                    .small()
                    .color(crate::app::bad(ui.visuals())),
            );
        }
        if let Some(found) = &self.found {
            let (said, ink) = match found {
                Ok(said) => (said, ui.visuals().weak_text_color()),
                Err(why) => (why, crate::app::bad(ui.visuals())),
            };
            ui.label(egui::RichText::new(said).small().color(ink));
        }
        self.confirm(ui.ctx(), session, workspace);
    }

    /// The row under the session's own: "3 WAVs aren't in the session", and Add, which
    /// writes the session's shape into those WAVs' files.
    fn outside(
        &mut self,
        ui: &mut egui::Ui,
        session: &Session,
        workspace: &Workspace,
        sessions: &Sessions,
    ) {
        ui.horizontal(|ui| {
            let said = match session.outside.len() {
                1 => "1 WAV isn't in the session".to_string(),
                n => format!("{n} WAVs aren't in the session"),
            };
            ui.label(egui::RichText::new(said).color(crate::app::caption(ui.visuals())));
            if ui.button("Add").clicked() {
                self.add(session, workspace, sessions);
            }
        });
    }

    /// Write the session's shape into the WAVs outside it, what the row said of the last
    /// write let go.
    fn add(&mut self, session: &Session, workspace: &Workspace, sessions: &Sessions) {
        self.refused.clear();
        self.unknown.clear();
        match adopt(session, workspace, sessions) {
            Ok(takes) => {
                self.writer = "Add";
                self.writes.extend(takes);
            }
            Err(why) => self.found = Some(Err(why)),
        }
    }

    /// Whether the WAV `id` is drawn from what it holds now.
    fn drawn(&self, id: u64, workspace: &Workspace) -> bool {
        let Some(entity) = workspace.get(id) else {
            return false;
        };
        let now = said_stamp(workspace, entity);
        let outlines = self.overview.as_ref().map_or(&[][..], Overview::outlines);
        (outlines.iter()).any(|outline| outline.id == id && outline.stamp == now)
    }

    /// The WAVs Detect waits for, by name: dropped as each is drawn from what it holds.
    fn waits_for(&mut self, workspace: &Workspace) -> Vec<String> {
        let waiting = std::mem::take(&mut self.waiting);
        self.waiting = waiting
            .into_iter()
            .filter(|id| !self.drawn(*id, workspace))
            .collect();
        (self.waiting.iter())
            .filter_map(|id| Some(workspace.get(*id)?.name.clone()))
            .collect()
    }

    /// Ask the library again for each of the session's WAVs it could not read, and let go
    /// of what the overview said of every WAV of it not read.
    fn retry(&mut self, session: &Session, workspace: &mut Workspace) {
        for id in &session.wavs {
            let Some(entity) = workspace.get(*id) else {
                continue;
            };
            if entity.unread() {
                self.unreadable.remove(id);
            }
            if not_read(entity).is_some() {
                workspace.retry(*id);
            }
        }
    }

    /// Detect on the WAVs that have no hits, as its button asks.
    fn detect(&mut self, session: &Session, workspace: &mut Workspace) {
        let without_hits: Vec<u64> = (self.overview.iter().flat_map(Overview::outlines))
            .filter(|outline| !outline.marks_a_hit())
            .map(|outline| outline.id)
            .collect();
        if self.may_write(&without_hits, workspace) {
            self.start(session, workspace, None);
        }
    }

    /// Whether Detect may write into `wavs`: none holds an unsaved edit, which the write
    /// would be refused for. Those that do are kept for the row to name. It is asked of
    /// the WAVs Detect marks before it runs, and of every WAV its takes change after.
    fn may_write(&mut self, wavs: &[u64], workspace: &Workspace) -> bool {
        self.unsaved = (wavs.iter().copied())
            .filter(|id| workspace.get(*id).is_some_and(|entity| entity.is_unsaved()))
            .collect();
        if self.unsaved.is_empty() {
            return true;
        }
        self.refused.clear();
        self.unknown.clear();
        self.found = None;
        false
    }

    /// "Save or revert “Ivy_C3.wav” first", while a WAV of `session` Detect would not run
    /// over still holds an unsaved edit.
    fn save_first(&mut self, session: &Session, workspace: &Workspace) -> Option<String> {
        let unsaved = |id: &u64| workspace.get(*id).is_some_and(|entity| entity.is_unsaved());
        self.unsaved
            .retain(|id| session.wavs.contains(id) && unsaved(id));
        let names: Vec<&str> = (self.unsaved.iter())
            .filter_map(|id| Some(workspace.get(*id)?.name.as_str()))
            .collect();
        (!names.is_empty()).then(|| {
            format!(
                "Save or revert {} first",
                crate::strings::quoted_some(&names, 3)
            )
        })
    }

    /// Start Detect on the session's WAVs marking no hit, or on `again` alone, whatever
    /// it marks: every other WAV stands as it is.
    fn start(&mut self, session: &Session, workspace: &mut Workspace, again: Option<u64>) {
        let undrawn: Vec<u64> = (session.wavs.iter().copied())
            .filter(|id| !self.drawn(*id, workspace))
            .collect();
        self.found = None;
        if !undrawn.is_empty() {
            self.retry(session, workspace);
            self.waiting = undrawn;
            return;
        }
        self.queued.clear();
        self.retaken.clear();
        self.refused.clear();
        self.unknown.clear();
        let shape = session.shape;
        let outlines = self.overview.as_ref().map_or(&[][..], Overview::outlines);
        let drawn = |id: &u64| outlines.iter().find(|outline| outline.id == *id);
        let wavs: Vec<Wav> = (session.wavs.iter())
            .filter_map(|id| Some((workspace.get(*id)?, drawn(id)?)))
            .map(|(entity, outline)| Wav {
                id: entity.id,
                name: entity.name.clone(),
                stamp: entity.bytes_stamp,
                size: entity.size(),
                marked: match again {
                    Some(again) => entity.id != again,
                    None => outline.marks_a_hit(),
                },
                held: outline.hits(),
                released: outline.releases(),
            })
            .collect();
        self.detecting = Some(Run {
            detecting: Detecting::start(wavs, shape.into(), self.limit),
            limit: self.limit,
            said: String::new(),
            again,
            found: None,
        });
        self.found = None;
    }

    /// While Detect again waits for the user to confirm it may replace a WAV's hits, ask,
    /// and start it on Confirm.
    fn confirm(&mut self, ctx: &egui::Context, session: &Session, workspace: &mut Workspace) {
        let Some(again) = self.asking else {
            return;
        };
        let mut answer = None;
        egui::Modal::new(egui::Id::new("session_detect_confirm"))
            .frame(crate::sheet::frame(&ctx.style().visuals))
            .show(ctx, |ui| {
                ui.set_width(crate::sheet::width(ui.ctx(), 440.0));
                ui.add_space(crate::sheet::GAP * 4.0);
                crate::sheet::section(ui, |ui| {
                    let said = egui::RichText::new(AGAIN_REPLACES).strong();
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
            self.asking = None;
            if go {
                self.start(session, workspace, Some(again));
            }
        }
    }

    /// Hand Detect its next batch, and once it answers queue a take for each WAV it
    /// changes, to be written over its file.
    ///
    /// ⚠️ A WAV changed while Detect ran lets the answer go: it was found in bytes no
    /// longer there.
    fn follow(&mut self, ctx: &egui::Context, workspace: &Workspace, sessions: &Sessions) {
        let Some(run) = &mut self.detecting else {
            return;
        };
        if run.found.is_none() {
            let read = |wav: &Wav| read_held(workspace, wav);
            match run.detecting.poll(ctx, read) {
                Polled::Running(now) => {
                    run.said = now;
                    return;
                }
                Polled::Done(Ok(found)) => run.found = Some(found),
                Polled::Done(Err(why)) => {
                    self.detecting = None;
                    self.found = Some(Err(why));
                    return;
                }
            }
        }
        let Some(found) = &run.found else {
            return;
        };
        let (wavs, again) = (run.detecting.wavs(), run.again);
        let written = match detected_takes(wavs, found, again, workspace, sessions) {
            Ok(None) => {
                run.said = "Reading".to_string();
                ctx.request_repaint();
                return;
            }
            Ok(Some(takes)) => {
                let said = crate::document::wav::detected_said(&found.set.found, run.limit);
                let ids: Vec<u64> = takes.iter().map(|(id, _)| *id).collect();
                if !self.may_write(&ids, workspace) {
                    self.detecting = None;
                    return;
                }
                let outlines = self.overview.as_ref().map_or(&[][..], Overview::outlines);
                for id in ids {
                    if let Some(outline) = outlines.iter().find(|outline| outline.id == id) {
                        self.queued.insert(id, outline.stamp);
                    }
                }
                match takes.is_empty() {
                    true => Some(Ok(said)),
                    false => {
                        self.saying = Some(said);
                        self.writer = "Detect";
                        self.writes.extend(takes);
                        None
                    }
                }
            }
            Err(why) => Some(Err(why)),
        };
        self.detecting = None;
        self.found = written;
        ctx.request_repaint();
    }
}

/// The outline of `entity`, once it is read, whose read is asked for meanwhile; none
/// where it does not read, which is kept in `unreadable` with why.
fn outline_of(
    entity: &LocalEntity,
    workspace: &Workspace,
    unreadable: &mut BTreeMap<u64, (Said, String)>,
) -> Option<Outline> {
    match Outline::read(workspace, entity) {
        Some(Ok(outline)) => Some(outline),
        Some(Err(why)) => {
            let said = format!("{} did not read: {why}", entity.name);
            unreadable.insert(entity.id, (said_stamp(workspace, entity), said));
            None
        }
        // ⚠️ Nothing reads a WAV in the background: what shows it asks.
        None => {
            workspace.hurry(entity.id);
            None
        }
    }
}

/// What Detect again asks before it replaces a WAV's hits.
const AGAIN_REPLACES: &str = "Detect again will replace the hits in this WAV";

/// Detect running over a session, and what it found while that waits to be written.
struct Run {
    detecting: Detecting,
    /// The Skip hits limit it was given.
    limit: f64,
    /// What it last said.
    said: String,
    /// The one WAV Detect again runs on.
    again: Option<u64>,
    found: Option<Found>,
}

/// The bytes of `wav` while they are still the ones Detect started on, or none while they
/// are not read, whose read is asked for.
pub(crate) fn read_held(workspace: &Workspace, wav: &Wav) -> Result<Option<Vec<u8>>, String> {
    let held = workspace
        .get(wav.id)
        .ok_or("it is no longer in the library")?;
    if held.bytes_stamp != wav.stamp {
        return Err("it changed while Detect ran: run it again".to_string());
    }
    if let Some(why) = not_read(held) {
        return Err(why);
    }
    if held.unread() {
        workspace.hurry(wav.id);
        return Ok(None);
    }
    (held.whole())
        .map(|bytes| Some(bytes.into_owned()))
        .map_err(|e| e.to_string())
}

/// The take to write over each of `wavs` whose marks Detect `found` changes: new marks
/// where it marked the WAV, layers renamed where it names a marked WAV's again, and no
/// marks where Detect again on `again` found no hit, each over what `sessions` knows the
/// WAV states. None while that is not known of one, whose skim or read is asked for.
pub(crate) fn detected_takes(
    wavs: &[Wav],
    found: &Found,
    again: Option<u64>,
    workspace: &Workspace,
    sessions: &Sessions,
) -> Result<Option<Vec<(u64, Take)>>, String> {
    let writes = (wavs.iter().zip(&found.set.marks).zip(&found.relabels)).filter(
        |((wav, marks), relabels)| marks.is_some() || !relabels.is_empty() || Some(wav.id) == again,
    );
    let mut takes = Vec::new();
    let mut waits = false;
    for ((each, value), relabels) in writes {
        let entity = workspace.get(each.id).ok_or("a WAV left the library")?;
        // ⚠️ Its last read was checked, but a sync may change it before Detect answers.
        if entity.bytes_stamp != each.stamp {
            return Err(format!(
                "{} changed while Detect ran: run it again",
                each.name
            ));
        }
        let Some(stated) = sessions.of(workspace, entity) else {
            if sessions.needs_read(each.id) && !waits {
                workspace.hurry(each.id);
            }
            waits = true;
            continue;
        };
        if stated.audio.is_none() {
            return Err(format!("{} does not read as a WAV", each.name));
        }
        let marks = match value {
            Some(value) => crate::document::wav::detected_marks(value)?,
            None if relabels.is_empty() => wav::Marks::default(),
            None => {
                let mut marks = stated.take.marks.clone();
                crate::detecting::relabel_all(&mut marks, relabels);
                marks
            }
        };
        if marks != stated.take.marks {
            takes.push((each.id, Take::new(marks, stated.take.settings)));
        }
    }
    Ok((!waits).then_some(takes))
}

/// The session's shape, its members' category and, of one note per WAV, the one-note
/// floor written into each WAV outside it, as Create writes them, as a take to write over
/// its file: it is then part of the session. Refused, as New refuses them, where the WAVs
/// would not share one rate and channel count.
fn adopt(
    session: &Session,
    workspace: &Workspace,
    sessions: &Sessions,
) -> Result<Vec<(u64, Take)>, String> {
    let mut every = Vec::new();
    for id in session.wavs.iter().chain(&session.outside) {
        let entity = workspace.get(*id).ok_or("a WAV left the library")?;
        let Some(stated) = sessions.of(workspace, entity) else {
            if sessions.needs_read(*id) {
                workspace.hurry(*id);
            }
            return Err("Reading those WAVs: choose Add again".to_string());
        };
        every.push((entity, stated));
    }
    let named: Vec<(&str, u32, u16)> = (every.iter())
        .filter_map(|(entity, stated)| {
            let (rate, channels, _) = stated.audio?;
            Some((entity.name.as_str(), rate, channels))
        })
        .collect();
    if let Some(why) = crate::newpiano::first_differing(&named) {
        return Err(why);
    }
    let kind = (every.iter()).find_map(|(_, stated)| stated.take.settings.kind.clone());
    let floor = (session.shape == SetShape::PerNote).then_some(Floor::OneNote);
    let outside = every
        .into_iter()
        .filter(|(entity, _)| session.outside.contains(&entity.id));
    outside
        .map(|(entity, stated)| {
            if stated.audio.is_none() {
                return Err(format!("{} does not read as a WAV", entity.name));
            }
            let own = stated.take.settings;
            let settings = wav::Settings {
                shape: Some(session.shape),
                kind: kind.clone().or(own.kind.clone()),
                floor: floor.or(own.floor),
                ..own
            };
            Ok((entity.id, Take::new(stated.take.marks, settings)))
        })
        .collect()
}

/// The hits two or more of `outlines` mark the attack of, each with those WAVs' names.
fn clashes(outlines: &[Outline]) -> Vec<(crate::document::overview::Hit, Vec<String>)> {
    let mut by_hit: BTreeMap<crate::document::overview::Hit, Vec<String>> = BTreeMap::new();
    for outline in outlines {
        for hit in outline.hits() {
            by_hit
                .entry(hit)
                .or_default()
                .push(outline.leaf().to_string());
        }
    }
    by_hit
        .into_iter()
        .filter(|(_, wavs)| wavs.len() > 1)
        .collect()
}

/// "C4 v00 is in a.wav and b.wav".
fn clash_said((hit, wavs): &(crate::document::overview::Hit, Vec<String>)) -> String {
    let (last, rest) = wavs
        .split_last()
        .map_or(("", &[][..]), |(last, rest)| (last.as_str(), rest));
    format!(
        "{} is in {} and {last}",
        crate::document::overview::hit_name(*hit),
        rest.join(", ")
    )
}

/// The members of the session in `folder` holding an unsaved edit.
pub fn unsaved_in(
    folder: u64,
    workspace: &Workspace,
    folders: &Folders,
    sessions: &Sessions,
) -> Vec<u64> {
    let Some(session) =
        (folders.path_of(folder)).and_then(|dir| session_in(dir, workspace, sessions))
    else {
        return Vec::new();
    };
    (session.wavs.into_iter())
        .filter(|id| workspace.get(*id).is_some_and(|entity| entity.is_unsaved()))
        .collect()
}

/// What becomes of a session's unsaved edits as its tab closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    SaveAll,
    DiscardAll,
    Cancel,
}

/// Ask what becomes of the unsaved edits of `count` WAVs of the session `name` as its tab
/// closes: none yet while the question waits.
pub fn ask_close(ctx: &egui::Context, name: &str, count: usize) -> Option<Closing> {
    let (mut answer, mut discard) = (None, false);
    egui::Modal::new(egui::Id::new("session_close"))
        .frame(crate::sheet::frame(&ctx.style().visuals))
        .show(ctx, |ui| {
            ui.set_width(crate::sheet::width(ui.ctx(), 440.0));
            ui.add_space(crate::sheet::GAP * 4.0);
            crate::sheet::section(ui, |ui| {
                let wavs = match count {
                    1 => "1 WAV".to_string(),
                    n => format!("{n} WAVs"),
                };
                let said = format!("“{name}” has unsaved edits to {wavs}.");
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

    /// Marks of one region, the first 1000 frames, labeled `label`.
    fn marking(label: &str) -> wav::Marks {
        wav::Marks {
            regions: vec![wav::Region {
                start: 0,
                frames: 1000,
                label: label.into(),
            }],
            loops: Vec::new(),
        }
    }

    /// `workspace` with each of `wavs`, by id and name, listed in `Ivy/` and not read.
    fn unread_in(workspace: &mut Workspace, wavs: &[(u64, &str)]) {
        let dir = LibPath::parse("Ivy").unwrap();
        let saved = (wavs.iter())
            .map(|(id, name)| crate::workspace::Saved {
                id: *id,
                name: (*name).into(),
                path: Some(dir.join(name)),
                origin: Origin::Fresh,
                content: crate::workspace::Content::unread(1),
                unsaved: None,
            })
            .collect();
        workspace.restore(saved, None, &mut Log::default());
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

    /// A WAV stating a session's shape opens the session's tab, though it marks no hit:
    /// one left unmarked is as much the session's as one marked.
    #[test]
    fn a_wav_stating_a_shape_opens_its_sessions_tab_hits_or_none() {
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
        assert_eq!(
            opening(ids[1], &workspace, &folders, &Sessions::default()),
            Opening::Session(ivy)
        );
    }

    /// A WAV of a folder that is no session opens on its own.
    #[test]
    fn a_wav_of_no_session_opens_alone() {
        let (mut workspace, ids, _) = library(&[("Ivy_C3.wav", 48)]);
        let (folders, _) = ivy(&mut workspace);
        assert_eq!(
            opening(ids[0], &workspace, &folders, &Sessions::default()),
            Opening::Alone
        );
    }

    /// A WAV not read yet, as each is after a restart, waits for what its folder's WAVs
    /// state, which the library skims without reading their audio, and the status line
    /// says so meanwhile; it opens as a member once that is known.
    #[test]
    fn a_wav_not_read_yet_waits_for_its_folder_to_be_skimmed() {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut log = Log::default();
        unread_in(&mut workspace, &[(1, "Ivy_C3.wav")]);
        let (folders, ivy) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        assert_eq!(
            opening(1, &workspace, &folders, &sessions),
            Opening::Reading
        );
        assert!(!workspace.wanted(1), "its audio is not read");

        let mut tabs = crate::tabs::Tabs::default();
        tabs.waiting = Some(1);
        log.show(opening_said(&workspace, 1));
        let ctx = egui::Context::default();
        open_waiting(&mut tabs, &workspace, &folders, &sessions, &mut log, &ctx);
        assert_eq!(tabs.waiting, Some(1), "still waiting");
        assert_eq!(log.status().1, "Opening “Ivy_C3.wav”…");

        sessions.refresh(&folders, &workspace);
        sessions.unskimmed(1, &workspace, Some);
        sessions.skimmed(vec![(1, Ok(per_note()))]);
        open_waiting(&mut tabs, &workspace, &folders, &sessions, &mut log, &ctx);
        assert_eq!(tabs.waiting, None);
        let open = crate::tabs::Spot::Session {
            folder: ivy,
            picked: 1,
        };
        assert_eq!(tabs.showing(), open);
    }

    /// A session folder double-clicked before what its WAVs state is known, as after a
    /// restart, opens as its session once it is.
    #[test]
    fn a_session_folder_not_known_yet_opens_once_it_is() {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut log = Log::default();
        unread_in(&mut workspace, &[(1, "Ivy_C3.wav")]);
        let (folders, ivy) = ivy(&mut workspace);
        let mut tabs = crate::tabs::Tabs::default();
        open_folder(
            ivy,
            &mut tabs,
            &workspace,
            &folders,
            &Sessions::default(),
            &mut log,
        );
        assert_eq!(tabs.waiting_folder, Some(ivy));
        assert_eq!(log.status().1, "Opening “Ivy”…");
        let ctx = egui::Context::default();
        open_waiting(
            &mut tabs,
            &workspace,
            &folders,
            &Sessions::default(),
            &mut log,
            &ctx,
        );
        assert_eq!(tabs.waiting_folder, Some(ivy), "still waiting");

        let settings = wav::Settings {
            shape: Some(SetShape::PerNote),
            ..wav::Settings::default()
        };
        let plain = wav::with_marks(&take(&[(48, -6.0)]), &wav::Marks::default()).unwrap();
        let stated = wav::with_settings(&plain, &settings).unwrap();
        workspace.replace_bytes(1, stated, crate::workspace::Cause::User, &mut log);
        open_waiting(
            &mut tabs,
            &workspace,
            &folders,
            &Sessions::default(),
            &mut log,
            &ctx,
        );
        assert_eq!(tabs.waiting_folder, None);
        assert_eq!(
            tabs.showing(),
            crate::tabs::Spot::Session {
                folder: ivy,
                picked: 1
            },
            "the session's tab opens"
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
        assert!(
            !open.refresh(&wavs, &workspace, &Sessions::default()),
            "one read so far"
        );
        assert!(
            open.refresh(&wavs, &workspace, &Sessions::default()),
            "both read"
        );
        open.overview.as_mut().unwrap().view.depth = 3;

        let edited = take(&[(48, -12.0)]);
        workspace.replace_bytes(
            ids[0],
            edited,
            crate::workspace::Cause::User,
            &mut Log::default(),
        );
        assert!(
            open.refresh(&wavs, &workspace, &Sessions::default()),
            "drawn in the same frame"
        );
        let overview = open.overview.as_ref().unwrap();
        assert_eq!(overview.view.depth, 3, "the view is kept");
        let stamp = said_stamp(&workspace, workspace.get(ids[0]).unwrap());
        assert!(overview
            .outlines()
            .iter()
            .any(|o| o.id == ids[0] && o.stamp == stamp));
    }

    /// A WAV whose only hit is deleted stays where that hit put it, however often it is
    /// read again, and moves once it marks another note.
    #[test]
    fn a_wav_whose_only_hit_is_deleted_stays_in_its_place() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        let mut marked = |id: u64, marks: wav::Marks, gain: &[(u8, f64)]| {
            let bytes = wav::with_marks(&take(gain), &marks).unwrap();
            let cause = crate::workspace::Cause::User;
            workspace.replace_bytes(id, bytes, cause, &mut Log::default());
            while !open.refresh(&wavs, &workspace, &Sessions::default()) {}
            open.overview.as_ref().unwrap().ids()
        };
        let (loud, soft) = ([(48, -6.0)], [(48, -12.0)]);
        marked(ids[0], marking("048-b0-l00"), &loud);
        let shown = marked(ids[1], marking("050-b0-l00"), &[(50, -6.0)]);
        assert_eq!(shown, [ids[0], ids[1]]);
        let none = wav::Marks::default;
        assert_eq!(marked(ids[0], none(), &loud), [ids[0], ids[1]], "deleted");
        assert_eq!(
            marked(ids[0], none(), &soft),
            [ids[0], ids[1]],
            "read again"
        );
        let moved = marked(ids[0], marking("052-b0-l00"), &soft);
        assert_eq!(moved, [ids[1], ids[0]]);
    }

    /// A WAV relisted unread, as a write leaves it, is read again while the overview
    /// stays on screen with its view.
    #[test]
    fn a_wav_read_again_keeps_the_overview_and_its_view() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace, &Sessions::default()) {}
        open.overview.as_mut().unwrap().view.depth = 3;
        let bytes = workspace.get(ids[0]).unwrap().bytes.to_vec();
        workspace.relist(ids[0], bytes.len() as u64);

        assert!(
            open.refresh(&wavs, &workspace, &Sessions::default()),
            "still drawn"
        );
        assert!(workspace.wanted(ids[0]), "read again");
        assert_eq!(open.overview.as_ref().unwrap().view.depth, 3);
        workspace.took(ids[0], Some(bytes), None);
        assert!(open.refresh(&wavs, &workspace, &Sessions::default()));
        let overview = open.overview.as_ref().unwrap();
        assert_eq!(overview.view.depth, 3, "the view is kept");
        let stamp = said_stamp(&workspace, workspace.get(ids[0]).unwrap());
        assert!(overview
            .outlines()
            .iter()
            .any(|o| o.id == ids[0] && o.stamp == stamp));
    }

    /// A session's Don't decay long notes starts from what its WAVs state, decaying where
    /// they disagree, as the Build sheet does. Changed on the row, it starts the Build
    /// sheet over the session, and no WAV is written.
    #[test]
    fn a_sessions_decay_starts_from_its_wavs_and_is_held_unwritten() {
        let stating = |decays: [Option<bool>; 2]| {
            let mut workspace = Workspace::new(crate::testing::context());
            let dir = LibPath::parse("Ivy").unwrap();
            let wavs = [
                ("Ivy_C3.wav", 48, "048-b0-v00"),
                ("Ivy_D3.wav", 50, "050-b0-v00"),
            ];
            for ((name, note, label), decays) in wavs.into_iter().zip(decays) {
                let marked = wav::with_marks(&take(&[(note, -6.0)]), &marking(label)).unwrap();
                let settings = wav::Settings {
                    shape: Some(SetShape::PerNote),
                    decays,
                    ..wav::Settings::default()
                };
                let bytes = wav::with_settings(&marked, &settings).unwrap();
                let id = workspace.ingest(name.into(), Origin::Fresh, bytes, &mut Log::default());
                workspace.place(id, dir.join(name));
            }
            let (_, folder) = ivy(&mut workspace);
            let sessions = Sessions::default();
            let session = session_in(&dir, &workspace, &sessions).unwrap();
            let mut tabs = SessionTabs::default();
            let open = tabs.open.entry(folder).or_default();
            open.seed_decays(&session, &workspace, &sessions);
            (workspace, sessions, session, tabs, folder)
        };
        for (decays, seeded) in [
            ([Some(false), Some(false)], false),
            ([Some(false), None], false),
            ([Some(false), Some(true)], true),
            ([None, None], true),
        ] {
            let (_, _, _, tabs, folder) = stating(decays);
            assert_eq!(tabs.decays(folder), Some(seeded), "{decays:?}");
        }

        let (workspace, sessions, session, mut tabs, folder) = stating([Some(false); 2]);
        let before: Vec<Vec<u8>> = (session.wavs.iter())
            .map(|id| workspace.get(*id).unwrap().bytes.to_vec())
            .collect();
        tabs.open.get_mut(&folder).unwrap().decays = Some(true);
        let held: Vec<(LibPath, bool)> = (tabs.held_decays())
            .map(|(_, on)| (session.dir.clone(), on))
            .collect();
        let over =
            |held| crate::pianobuild::Sheet::over(session.wavs[0], &workspace, &sessions, held);
        assert!(!over(&[]).unwrap().decays, "as the WAVs state");
        assert!(over(&held).unwrap().decays, "as the row holds");
        for (id, before) in session.wavs.iter().zip(before) {
            let entity = workspace.get(*id).unwrap();
            assert!(!entity.is_unsaved(), "{} holds no edit", entity.name);
            assert_eq!(
                entity.bytes.to_vec(),
                before,
                "{} is not written",
                entity.name
            );
        }
    }

    /// A session of two WAVs drawn at folder 7 of `session_tabs`, zoomed in, its first
    /// WAV's take sent as Detect sends it, as write 1, and the file then relisted as a
    /// write leaves it. Its WAVs by id and in its folder, and its first WAV's rate and
    /// length.
    fn sent_and_relisted(
        session_tabs: &mut SessionTabs,
        workspace: &mut Workspace,
    ) -> (Vec<u64>, Vec<u64>, (u32, usize)) {
        let (mut made, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        std::mem::swap(workspace, &mut made);
        let wavs = wavs_in(&dir, workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, workspace, &Sessions::default()) {}
        open.overview.as_mut().unwrap().view.depth = 3;
        let drawn = shown(&open, ids[0]);
        open.queued.insert(ids[0], drawn.0);
        session_tabs.open.insert(7, open);
        session_tabs.sent(7, 1, vec![ids[0]]);
        let len = workspace.get(ids[0]).unwrap().size();
        workspace.relist(ids[0], len);
        (ids, wavs, drawn.1)
    }

    /// The stamp, rate and length, and hits of the outline of `id` drawn in `open`.
    fn shown(open: &Open, id: u64) -> (Said, (u32, usize), Vec<crate::document::overview::Hit>) {
        let outlines = open.overview.as_ref().unwrap().outlines();
        let outline = outlines.iter().find(|o| o.id == id).unwrap();
        (outline.stamp, outline.audio(), outline.hits())
    }

    /// What the library skims of a WAV of `rate` and `frames` marking C3 at layer 20.
    fn skimmed_c3(rate: u32, frames: usize) -> Option<crate::store::Skimmed> {
        let marks = marking("048-b0-v20");
        Some(crate::store::Skimmed {
            take: Take::new(marks, wav::Settings::default()),
            rate,
            channels: 1,
            frames: frames as u64,
        })
    }

    /// A WAV whose marks Detect wrote is marked again from what the library skimmed of
    /// it, its audio not read again.
    #[test]
    fn a_wav_detect_wrote_is_marked_again_without_reading_its_audio() {
        let (mut session_tabs, mut workspace) = (
            SessionTabs::default(),
            Workspace::new(crate::testing::context()),
        );
        let (ids, wavs, (rate, frames)) = sent_and_relisted(&mut session_tabs, &mut workspace);
        let landed = crate::store::Written {
            ticket: 1,
            outcome: crate::store::Outcome::Landed(vec![ids[0]]),
        };
        session_tabs.written(&landed, &workspace);
        let (folders, _) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        sessions.refresh(&folders, &workspace);
        let open = session_tabs.open.get_mut(&7).unwrap();
        assert!(
            open.refresh(&wavs, &workspace, &sessions),
            "drawn while skimmed"
        );
        assert!(!workspace.wanted(ids[0]), "waits for the skim");

        let path = |id: u64| (id == ids[0]).then_some(());
        assert_eq!(sessions.unskimmed(10, &workspace, path), [(ids[0], ())]);
        sessions.skimmed(vec![(ids[0], Ok(skimmed_c3(rate, frames)))]);
        assert!(open.refresh(&wavs, &workspace, &sessions));
        assert!(!workspace.wanted(ids[0]), "its audio is not read");
        assert_eq!(shown(open, ids[0]).2, [(48, LayerTag::Value(20))]);
        assert_eq!(open.overview.as_ref().unwrap().view.depth, 3);
    }

    /// A WAV in which Detect finds no hit stays where its last hit put it.
    #[test]
    fn a_wav_detect_found_no_hit_in_stays_in_its_place() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        for (id, note, label) in [(ids[0], 48, "048-b0-l00"), (ids[1], 50, "050-b0-l00")] {
            let bytes = wav::with_marks(&take(&[(note, -6.0)]), &marking(label)).unwrap();
            let cause = crate::workspace::Cause::User;
            workspace.replace_bytes(id, bytes, cause, &mut Log::default());
        }
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace, &Sessions::default()) {}
        assert_eq!(open.overview.as_ref().unwrap().ids(), [ids[0], ids[1]]);
        let (drawn, (rate, frames), _) = shown(&open, ids[0]);
        open.queued.insert(ids[0], drawn);
        let mut session_tabs = SessionTabs::default();
        session_tabs.open.insert(7, open);
        session_tabs.sent(7, 1, vec![ids[0]]);
        let len = workspace.get(ids[0]).unwrap().size();
        workspace.relist(ids[0], len);
        let landed = crate::store::Written {
            ticket: 1,
            outcome: crate::store::Outcome::Landed(vec![ids[0]]),
        };
        session_tabs.written(&landed, &workspace);
        let (folders, _) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        sessions.refresh(&folders, &workspace);
        let path = |id: u64| (id == ids[0]).then_some(());
        assert_eq!(sessions.unskimmed(10, &workspace, path), [(ids[0], ())]);
        let found = crate::store::Skimmed {
            take: Take::new(wav::Marks::default(), wav::Settings::default()),
            rate,
            channels: 1,
            frames: frames as u64,
        };
        sessions.skimmed(vec![(ids[0], Ok(Some(found)))]);
        let open = session_tabs.open.get_mut(&7).unwrap();
        assert!(open.refresh(&wavs, &workspace, &sessions));
        assert!(!workspace.wanted(ids[0]), "marked again, not read");
        assert_eq!(shown(open, ids[0]).2, []);
        assert_eq!(open.overview.as_ref().unwrap().ids(), [ids[0], ids[1]]);
    }

    /// A WAV whose write was refused, or that changed again after its write landed, is
    /// read again whole, though its rate and length are the same.
    #[test]
    fn a_wav_changed_but_by_a_landed_write_is_read_again() {
        let (mut session_tabs, mut workspace) = (
            SessionTabs::default(),
            Workspace::new(crate::testing::context()),
        );
        let (ids, wavs, _) = sent_and_relisted(&mut session_tabs, &mut workspace);
        let refusal = crate::store::Refusal {
            id: ids[0],
            name: "Ivy_C3.wav".into(),
            why: crate::store::Why::Saving,
        };
        let refused = crate::store::Written {
            ticket: 1,
            outcome: crate::store::Outcome::Refused(vec![refusal]),
        };
        session_tabs.written(&refused, &workspace);
        let open = session_tabs.open.get_mut(&7).unwrap();
        assert!(open.retaken.is_empty() && open.queued.is_empty());
        assert!(open.refresh(&wavs, &workspace, &Sessions::default()));
        assert!(workspace.wanted(ids[0]), "read again");

        let (mut session_tabs, mut workspace) = (
            SessionTabs::default(),
            Workspace::new(crate::testing::context()),
        );
        let (ids, wavs, _) = sent_and_relisted(&mut session_tabs, &mut workspace);
        let landed = crate::store::Written {
            ticket: 1,
            outcome: crate::store::Outcome::Landed(vec![ids[0]]),
        };
        session_tabs.written(&landed, &workspace);
        let len = workspace.get(ids[0]).unwrap().size();
        workspace.relist(ids[0], len);
        let open = session_tabs.open.get_mut(&7).unwrap();
        assert!(open.refresh(&wavs, &workspace, &Sessions::default()));
        assert!(workspace.wanted(ids[0]), "read again");
    }

    /// A folder is busy from Detect's write until it lands, as a build waits for it.
    #[test]
    fn a_folder_is_detecting_until_its_write_lands() {
        let (workspace, ids, _, _, open) = drawn_session();
        let mut tabs = SessionTabs::default();
        tabs.open.insert(7, open);
        assert_eq!(tabs.detecting().count(), 0);
        tabs.sent(7, 1, vec![ids[0]]);
        assert_eq!(tabs.detecting().collect::<Vec<_>>(), [7]);
        let landed = crate::store::Outcome::Landed(vec![ids[0]]);
        let written = crate::store::Written {
            ticket: 1,
            outcome: landed,
        };
        tabs.written(&written, &workspace);
        assert_eq!(tabs.detecting().count(), 0);
    }

    /// Detect does not run on a WAV whose unsaved edit would refuse what it finds, and
    /// names it until it is saved.
    #[test]
    fn detect_asks_for_an_unsaved_wav_to_be_saved_before_it_runs() {
        let (mut workspace, ids, session, sessions, mut open) = drawn_session();
        for id in &ids {
            workspace.mark_saved(*id);
        }
        let bytes = workspace.get(ids[0]).unwrap().whole().unwrap().into_owned();
        let marked = wav::with_marks(&bytes, &marking("048-b0-v00")).unwrap();
        let mut log = Log::default();
        workspace.replace_bytes(ids[0], marked, crate::workspace::Cause::User, &mut log);
        assert!(workspace.get(ids[0]).unwrap().is_unsaved());

        open.detect(&session, &mut workspace);
        assert!(open.detecting.is_none(), "Detect did not start");
        assert_eq!(
            open.save_first(&session, &workspace).as_deref(),
            Some("Save or revert “Ivy_C3.wav” first")
        );

        let left = Session {
            wavs: vec![ids[1]],
            ..session.clone()
        };
        assert_eq!(
            open.save_first(&left, &workspace),
            None,
            "left: the line goes"
        );
        open.detect(&session, &mut workspace);
        workspace.mark_saved(ids[0]);
        assert_eq!(
            open.save_first(&session, &workspace),
            None,
            "saved: the line goes"
        );
        let wavs = wavs_in(&LibPath::parse("Ivy").unwrap(), &workspace);
        assert!((0..10).any(|_| open.refresh(&wavs, &workspace, &sessions)));
        open.detect(&session, &mut workspace);
        assert!(open.detecting.is_some(), "Detect starts");
    }

    /// Detect writes nothing where a WAV it would change holds an unsaved edit, though
    /// that WAV was marked already and Detect only names its layer again.
    #[test]
    fn detect_writes_nothing_where_a_marked_wav_it_renames_is_unsaved() {
        let (mut workspace, ids, session, sessions, mut open) = drawn_session();
        let bytes = workspace.get(ids[0]).unwrap().whole().unwrap().into_owned();
        let marked = wav::with_marks(&bytes, &marking("048-b0-v00")).unwrap();
        let mut log = Log::default();
        workspace.replace_bytes(ids[0], marked, crate::workspace::Cause::User, &mut log);
        assert!(workspace.get(ids[0]).unwrap().is_unsaved());
        let wav = |id: u64, held: Vec<(u8, LayerTag)>| Wav {
            id,
            name: workspace.get(id).unwrap().name.clone(),
            stamp: workspace.get(id).unwrap().bytes_stamp,
            size: workspace.get(id).unwrap().size(),
            marked: !held.is_empty(),
            released: Vec::new(),
            held,
        };
        let wavs = vec![
            wav(ids[0], vec![(48, LayerTag::Value(0))]),
            wav(ids[1], Vec::new()),
        ];
        let found = Found {
            set: crate::newpiano::SetDetected {
                marks: vec![None, None],
                found: crate::work::Detected {
                    value: String::new(),
                    kept: 0,
                    too_quiet: 0,
                    notes: 0,
                },
            },
            relabels: vec![
                vec![(48, LayerTag::Value(0), LayerTag::Value(40))],
                Vec::new(),
            ],
        };
        open.unknown = vec!["Ivy_D3.wav".into()];
        open.detecting = Some(Run {
            detecting: Detecting::start(wavs, crate::newpiano::Shape::PerNote, 54.0),
            limit: 54.0,
            said: String::new(),
            again: None,
            found: Some(found),
        });
        open.follow(&egui::Context::default(), &workspace, &sessions);
        assert!(
            open.detecting.is_none() && open.writes.is_empty(),
            "nothing written"
        );
        assert!(open.unknown.is_empty(), "the last write's line goes");
        assert_eq!(
            open.save_first(&session, &workspace).as_deref(),
            Some("Save or revert “Ivy_C3.wav” first")
        );
    }

    /// What Detect found is said only once its write lands: a refused write says only
    /// what refused it. That line goes on any Undo or Redo.
    #[test]
    fn detect_says_what_it_found_only_once_written() {
        let (workspace, ids, _, _, mut open) = drawn_session();
        open.saying = Some("1 hit of 1 note".into());
        let mut session_tabs = SessionTabs::default();
        session_tabs.open.insert(7, open);
        session_tabs.sent(7, 1, vec![ids[0]]);
        assert_eq!(session_tabs.open[&7].found, None, "not yet");
        let refusal = crate::store::Refusal {
            id: ids[0],
            name: "Ivy_C3.wav".into(),
            why: crate::store::Why::Unsaved,
        };
        let refused = crate::store::Outcome::Refused(vec![refusal]);
        let written = |ticket, outcome| crate::store::Written { ticket, outcome };
        session_tabs.written(&written(1, refused), &workspace);
        assert_eq!(
            session_tabs.open[&7].found, None,
            "refused: nothing found is said"
        );
        assert_eq!(
            session_tabs.open[&7].refused,
            ["Ivy_C3.wav (it has unsaved edits)"]
        );

        session_tabs.forget_writes();
        assert!(session_tabs.open[&7].refused.is_empty(), "let go on Undo");
        let open = session_tabs.open.get_mut(&7).unwrap();
        open.saying = Some("1 hit of 1 note".into());
        session_tabs.sent(7, 2, vec![ids[0]]);
        let landed = crate::store::Outcome::Landed(vec![ids[0]]);
        session_tabs.written(&written(2, landed), &workspace);
        assert_eq!(
            session_tabs.open[&7].found,
            Some(Ok("1 hit of 1 note".into()))
        );
    }

    /// A write of a session's takes refused, or whose answer was lost, names its WAVs
    /// under the session's row, until Detect starts again.
    #[test]
    fn a_write_not_landed_is_named_until_detect_starts_again() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48)]);
        state(&mut workspace, ids[0], Some(SetShape::PerNote));
        let mut session_tabs = SessionTabs::default();
        session_tabs.open.insert(7, Open::default());
        session_tabs.sent(7, 3, vec![ids[0]]);
        let refusal = crate::store::Refusal {
            id: ids[0],
            name: "Ivy_C3.wav".into(),
            why: crate::store::Why::Unsaved,
        };
        session_tabs.written(
            &crate::store::Written {
                ticket: 3,
                outcome: crate::store::Outcome::Refused(vec![refusal]),
            },
            &workspace,
        );
        assert_eq!(
            session_tabs.open[&7].refused,
            ["Ivy_C3.wav (it has unsaved edits)"]
        );
        session_tabs.sent(7, 4, vec![ids[0]]);
        session_tabs.written(
            &crate::store::Written {
                ticket: 4,
                outcome: crate::store::Outcome::Unknown(vec![ids[0]]),
            },
            &workspace,
        );
        assert_eq!(session_tabs.open[&7].unknown, ["Ivy_C3.wav"]);
        assert!(
            session_tabs.open[&7].tickets.is_empty(),
            "each answered once"
        );

        let session = session_in(&dir, &workspace, &Sessions::default()).unwrap();
        let open = session_tabs.open.get_mut(&7).unwrap();
        while !open.refresh(&session.wavs, &workspace, &Sessions::default()) {}
        open.start(&session, &mut workspace, None);
        assert!(open.refused.is_empty() && open.unknown.is_empty());
    }

    /// `workspace` with an unread WAV of id 100 in `dir`, which the library could not
    /// read for `why`.
    fn failed_in(workspace: &mut Workspace, why: &str) {
        unread_in(workspace, &[(100, "Ivy_E3.wav")]);
        workspace.unreadable(100, why.to_string(), &mut Log::default());
    }

    /// A WAV the library could not read is left out of the overview and named, without
    /// holding the overview from the screen, and Detect stops on it with the reason.
    #[test]
    fn a_wav_that_failed_to_read_is_left_out_and_stops_detect() {
        let (mut workspace, _, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        failed_in(&mut workspace, "it is too big");
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        let drawn = (0..10).any(|_| open.refresh(&wavs, &workspace, &Sessions::default()));
        assert!(drawn, "drawn without it");
        assert_eq!(open.overview.as_ref().unwrap().outlines().len(), 2);
        let said: Vec<&str> = open
            .unreadable
            .values()
            .map(|(_, why)| why.as_str())
            .collect();
        assert_eq!(said, ["Ivy_E3.wav did not read: it is too big"]);

        let wav = Wav {
            id: 100,
            name: "Ivy_E3.wav".into(),
            stamp: workspace.get(100).unwrap().bytes_stamp,
            size: workspace.get(100).unwrap().size(),
            marked: false,
            held: Vec::new(),
            released: Vec::new(),
        };
        assert_eq!(read_held(&workspace, &wav).unwrap_err(), "it is too big");
    }

    /// A session of two read WAVs in `Ivy/` stating one note per WAV, and the
    /// library's skims of them, its overview drawn: the workspace, its WAVs, the
    /// session, what `sessions` knows, and the open tab.
    fn drawn_session() -> (Workspace, Vec<u64>, Session, Sessions, Open) {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        for id in &ids {
            state(&mut workspace, *id, Some(SetShape::PerNote));
        }
        let (folders, _) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        sessions.refresh(&folders, &workspace);
        let session = session_in(&dir, &workspace, &sessions).unwrap();
        let mut open = Open::default();
        let wavs = wavs_in(&dir, &workspace);
        assert!((0..10).any(|_| open.refresh(&wavs, &workspace, &sessions)));
        (workspace, ids, session, sessions, open)
    }

    /// Detect runs only once every WAV of the session is drawn as it is now: a member
    /// not read yet, or whose read failed, is named and asked for again, and nothing is
    /// planned.
    #[test]
    fn detect_waits_for_every_member_to_be_read() {
        let (mut workspace, ids, _, mut sessions, mut open) = drawn_session();
        failed_in(&mut workspace, "it is too big");
        let (folders, _) = ivy(&mut workspace);
        sessions.refresh(&folders, &workspace);
        let path = |id: u64| (id == 100).then_some(());
        assert_eq!(sessions.unskimmed(10, &workspace, path).len(), 1);
        sessions.skimmed(vec![(100, Ok(per_note()))]);
        let dir = LibPath::parse("Ivy").unwrap();
        let session = session_in(&dir, &workspace, &sessions).unwrap();
        assert_eq!(session.wavs.len(), 3);
        let wavs = wavs_in(&dir, &workspace);
        assert!(open.refresh(&wavs, &workspace, &sessions));

        open.start(&session, &mut workspace, None);
        assert!(open.detecting.is_none(), "nothing planned");
        assert_eq!(open.waits_for(&workspace), ["Ivy_E3.wav"]);
        assert!(
            open.unreadable.is_empty() && workspace.wanted(100),
            "asked again"
        );

        workspace.took(100, Some(take(&[(52, -6.0)])), None);
        assert!(open.refresh(&wavs, &workspace, &sessions));
        assert_eq!(open.overview.as_ref().unwrap().outlines().len(), 3);
        open.start(&session, &mut workspace, None);
        let run = open.detecting.as_ref().expect("planned");
        let planned: Vec<u64> = run.detecting.wavs().iter().map(|wav| wav.id).collect();
        assert_eq!(planned, [ids[0], ids[1], 100]);
    }

    /// A Detect that waits keeps what the last write left, and stops waiting once its
    /// WAVs are drawn.
    #[test]
    fn a_detect_that_waits_keeps_the_last_write_and_stops_waiting_once_read() {
        let (mut workspace, ids, session, sessions, mut open) = drawn_session();
        let drawn = shown(&open, ids[1]).0;
        open.queued.insert(ids[1], drawn);
        open.retaken.insert(ids[1], (drawn, drawn));
        open.refused = vec!["Ivy_D3.wav".into()];
        open.unknown = vec!["Ivy_D3.wav".into()];
        let len = workspace.get(ids[0]).unwrap().size();
        workspace.relist(ids[0], len);
        open.start(&session, &mut workspace, None);
        assert!(open.detecting.is_none());
        assert_eq!(open.queued.len() + open.retaken.len(), 2, "kept");
        assert_eq!((open.refused.len(), open.unknown.len()), (1, 1), "kept");
        assert_eq!(open.waits_for(&workspace), ["Ivy_C3.wav"]);

        workspace.took(ids[0], Some(take(&[(48, -6.0)])), None);
        assert!(open.refresh(&session.wavs, &workspace, &sessions));
        assert!(open.waits_for(&workspace).is_empty(), "no longer said");
    }

    /// An outline drawn of bytes since replaced holds Detect until the WAV is read again.
    #[test]
    fn detect_waits_for_a_wav_whose_bytes_were_replaced() {
        let (mut workspace, ids, session, sessions, mut open) = drawn_session();
        let len = workspace.get(ids[0]).unwrap().size();
        workspace.relist(ids[0], len);
        open.start(&session, &mut workspace, None);
        assert!(open.detecting.is_none());
        assert_eq!(open.waits_for(&workspace), ["Ivy_C3.wav"]);

        workspace.took(ids[0], Some(take(&[(48, -6.0)])), None);
        assert!(open.refresh(&session.wavs, &workspace, &sessions));
        open.start(&session, &mut workspace, None);
        assert!(open.detecting.is_some());
    }

    /// A WAV whose bytes do not read as a WAV is not read again when it is let go of for
    /// room: only a change of its bytes, or Detect or Build, asks again.
    #[test]
    fn a_wav_that_does_not_parse_is_not_read_again_after_eviction() {
        let (mut workspace, _, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let broken = b"RIFF\x04\0\0\0WAVE".to_vec();
        let saved = crate::workspace::Saved {
            id: 100,
            name: "Ivy_E3.wav".into(),
            path: Some(dir.join("Ivy_E3.wav")),
            origin: Origin::Fresh,
            content: crate::workspace::Content::whole(broken),
            unsaved: None,
        };
        workspace.restore(vec![saved], None, &mut Log::default());
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        assert!((0..10).any(|_| open.refresh(&wavs, &workspace, &Sessions::default())));
        assert!(open.unreadable.contains_key(&100));
        workspace.evict(100).expect("a clean WAV nothing needs");
        assert!(open.refresh(&wavs, &workspace, &Sessions::default()));
        assert!(open.unreadable.contains_key(&100), "still said");
        assert!(!workspace.wanted(100), "not read again");
    }

    /// Build takes in a member whose read failed, asking for it again, to read it or
    /// refuse with the reason.
    #[test]
    fn build_takes_in_a_member_whose_read_failed() {
        let (mut workspace, _, _, mut sessions, _) = drawn_session();
        failed_in(&mut workspace, "it is too big");
        let (folders, _) = ivy(&mut workspace);
        sessions.refresh(&folders, &workspace);
        let path = |id: u64| (id == 100).then_some(());
        assert_eq!(sessions.unskimmed(10, &workspace, path).len(), 1);
        let marked = per_note().map(|skimmed| crate::store::Skimmed {
            take: Take::new(marking("052-b0-v00"), skimmed.take.settings),
            ..skimmed
        });
        sessions.skimmed(vec![(100, Ok(marked))]);
        crate::pianobuild::Sheet::over(100, &workspace, &sessions, &[])
            .unwrap()
            .open_in(&mut workspace);
        assert!(workspace.wanted(100), "asked again");
        let sheet = workspace.piano_build.as_ref().unwrap();
        assert!(sheet.wavs.contains(&100), "{:?}", sheet.wavs);
    }

    /// Detect names a marked WAV's layers again, and Add states the session's shape in a
    /// WAV, from what the library skimmed of them: neither waits for their audio.
    #[test]
    fn detect_and_add_take_unread_wavs_from_their_skims() {
        let mut workspace = Workspace::new(crate::testing::context());
        let dir = LibPath::parse("Ivy").unwrap();
        unread_in(&mut workspace, &[(1, "Ivy_C3.wav"), (2, "Ivy_D3.wav")]);
        let (folders, _) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        sessions.refresh(&folders, &workspace);
        assert_eq!(sessions.unskimmed(10, &workspace, Some).len(), 2);
        let marks = marking("048-b0-v00");
        let member = crate::store::Skimmed {
            take: Take::new(marks, per_note().unwrap().take.settings),
            ..per_note().unwrap()
        };
        let plain = crate::store::Skimmed {
            take: Take::default(),
            ..per_note().unwrap()
        };
        sessions.skimmed(vec![(1, Ok(Some(member))), (2, Ok(Some(plain)))]);

        let wav = Wav {
            id: 1,
            name: "Ivy_C3.wav".into(),
            stamp: workspace.get(1).unwrap().bytes_stamp,
            size: workspace.get(1).unwrap().size(),
            marked: true,
            held: vec![(48, LayerTag::Value(0))],
            released: Vec::new(),
        };
        let found = Found {
            set: crate::newpiano::SetDetected {
                marks: vec![None],
                found: crate::work::Detected {
                    value: String::new(),
                    kept: 0,
                    too_quiet: 0,
                    notes: 0,
                },
            },
            relabels: vec![vec![(48, LayerTag::Value(0), LayerTag::Value(20))]],
        };
        let takes = detected_takes(&[wav], &found, None, &workspace, &sessions).unwrap();
        let takes = takes.expect("no read waited for");
        assert_eq!(takes[0].1.marks.regions[0].label, "048-b0-v20");
        assert_eq!(takes[0].1.settings.shape, Some(SetShape::PerNote));

        let session = session_in(&dir, &workspace, &sessions).unwrap();
        assert_eq!((&session.wavs, &session.outside), (&vec![1], &vec![2]));
        let takes = adopt(&session, &workspace, &sessions).unwrap();
        assert_eq!(takes[0].0, 2);
        assert_eq!(takes[0].1.settings.shape, Some(SetShape::PerNote));
        assert!(
            !workspace.wanted(1) && !workspace.wanted(2),
            "no audio read"
        );
    }

    /// An unread session opens on the WAV of its lowest note, as the library skimmed its
    /// marks, not on the first by name.
    #[test]
    fn an_unread_session_opens_on_its_lowest_note() {
        let mut workspace = Workspace::new(crate::testing::context());
        let dir = LibPath::parse("Ivy").unwrap();
        unread_in(&mut workspace, &[(1, "a_high.wav"), (2, "z_low.wav")]);
        let (folders, _) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        sessions.refresh(&folders, &workspace);
        assert_eq!(sessions.unskimmed(10, &workspace, Some).len(), 2);
        let skimmed = |label: &str| {
            let marks = marking(label);
            let settings = per_note().unwrap().take.settings;
            Some(crate::store::Skimmed {
                take: Take::new(marks, settings),
                ..per_note().unwrap()
            })
        };
        let answers = vec![
            (1, Ok(skimmed("072-b0-v00"))),
            (2, Ok(skimmed("048-b0-v00"))),
        ];
        sessions.skimmed(answers);
        assert_eq!(first_in(&dir, &workspace, &sessions), Some(2));
    }

    /// A WAV that does not read is left out, and says why, without holding the overview
    /// from the screen.
    #[test]
    fn a_wav_that_does_not_read_is_left_out_and_named() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace, &Sessions::default()) {}
        let broken = b"RIFF\x04\0\0\0WAVE".to_vec();
        workspace.replace_bytes(
            ids[1],
            broken,
            crate::workspace::Cause::User,
            &mut Log::default(),
        );
        let wavs = wavs_in(&dir, &workspace);
        assert!(
            open.refresh(&wavs, &workspace, &Sessions::default()),
            "drawn without it"
        );
        assert_eq!(open.overview.as_ref().unwrap().outlines().len(), 1);
        assert!((open.unreadable.values()).any(|(_, why)| why.starts_with("Ivy_D3.wav")));
        assert!(
            open.refresh(&wavs, &workspace, &Sessions::default()),
            "and stays drawn"
        );
    }

    /// Two WAVs marking one note and layer clash, and the clash names both.
    #[test]
    fn two_wavs_marking_one_hit_clash_by_name() {
        let (mut workspace, ids, dir) = library(&[("a.wav", 48), ("b.wav", 48), ("c.wav", 50)]);
        let mut log = Log::default();
        for (id, label) in [
            (ids[0], "048-b0-v00"),
            (ids[1], "048-b0-v00"),
            (ids[2], "050-b0-v00"),
        ] {
            let marks = marking(label);
            let bytes = workspace.get(id).unwrap().whole().unwrap().into_owned();
            let marked = wav::with_marks(&bytes, &marks).unwrap();
            workspace.replace_bytes(id, marked, crate::workspace::Cause::User, &mut log);
        }
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace, &Sessions::default()) {}
        let found = clashes(open.overview.as_ref().unwrap().outlines());
        let said: Vec<String> = found.iter().map(clash_said).collect();
        assert_eq!(said, ["C3 v00 is in a.wav and b.wav"]);
    }

    /// The hits a session's other WAVs mark are named with their WAV; the picked WAV's
    /// own are not among them.
    #[test]
    fn a_sessions_other_wavs_name_the_hits_they_mark() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let (_, folder) = ivy(&mut workspace);
        let mut log = Log::default();
        for (id, label) in [(ids[0], "048-b0-v00"), (ids[1], "050-b0-v22")] {
            let marks = marking(label);
            let bytes = workspace.get(id).unwrap().whole().unwrap().into_owned();
            let marked = wav::with_marks(&bytes, &marks).unwrap();
            workspace.replace_bytes(id, marked, crate::workspace::Cause::User, &mut log);
        }
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace, &Sessions::default()) {}
        let mut session_tabs = SessionTabs::default();
        session_tabs.open.insert(folder, open);
        let taken = session_tabs.taken(folder, ids[0]);
        assert_eq!(
            taken,
            vec![((50, LayerTag::Value(22)), "Ivy_D3.wav".to_string())]
        );
        assert!(
            SessionTabs::default().taken(folder, ids[0]).is_empty(),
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
            let marks = marking(label);
            let bytes = workspace.get(id).unwrap().whole().unwrap().into_owned();
            let marked = wav::with_marks(&bytes, &marks).unwrap();
            workspace.replace_bytes(id, marked, crate::workspace::Cause::User, &mut log);
        }
        let wavs = wavs_in(&dir, &workspace);
        let mut open = Open::default();
        while !open.refresh(&wavs, &workspace, &Sessions::default()) {}
        let mut session_tabs = SessionTabs::default();
        session_tabs.open.insert(folder, open);
        assert!(
            session_tabs.taken(folder, ids[0]).is_empty(),
            "the release takes nothing"
        );
        assert_eq!(
            session_tabs.taken(folder, ids[1]),
            vec![((48, LayerTag::Value(0)), "Ivy_C3.wav".to_string())],
            "the attack's WAV holds the hit"
        );
        let hit = (48, LayerTag::Value(0));
        assert_eq!(session_tabs.releases(folder, ids[0]), vec![(hit, ids[1])]);
        assert!(
            session_tabs.releases(folder, ids[1]).is_empty(),
            "the attack lends none"
        );
        let unders = session_tabs.release_unders(folder);
        assert_eq!(unders.len(), 1, "{unders:?}");
        assert_eq!(unders[0].0, (hit, ids[1]));
        assert!(
            (unders[0].1 - drawbar_format::formats::npno::encode::RELEASE_UNDER_ATTACK).abs()
                < 1e-9,
            "the session's only such release sits at the average: {unders:?}"
        );
        let lent = crate::document::wav::borrow(&workspace, ids[1], hit).unwrap();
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

    /// A WAV stating no shape in a session's folder is not part of the session: it opens
    /// alone, and the take Add makes of it states the shape, which makes it a member.
    #[test]
    fn a_wav_stating_no_shape_is_outside_the_session_until_added() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        state(&mut workspace, ids[0], Some(SetShape::PerNote));
        let (folders, ivy) = ivy(&mut workspace);
        let session = session_in(&dir, &workspace, &Sessions::default()).unwrap();
        assert_eq!(
            (&session.wavs, &session.outside),
            (&vec![ids[0]], &vec![ids[1]])
        );
        let unsaved = unsaved_in(ivy, &workspace, &folders, &Sessions::default());
        assert_eq!(
            unsaved,
            [ids[0]],
            "only members are the session's to save or discard"
        );
        assert_eq!(
            opening(ids[1], &workspace, &folders, &Sessions::default()),
            Opening::Alone
        );

        let session = session_in(&dir, &workspace, &Sessions::default()).unwrap();
        let takes = adopt(&session, &workspace, &Sessions::default()).unwrap();
        assert_eq!(takes.len(), 1);
        assert_eq!(takes[0].1.settings.shape, Some(SetShape::PerNote));
        workspace.hold_take(ids[1], takes[0].1.clone(), crate::workspace::Cause::User);
        let session = session_in(&dir, &workspace, &Sessions::default()).unwrap();
        assert_eq!(session.wavs, ids);
        assert!(session.outside.is_empty());
    }

    /// A WAV stating a shape this version does not know is no session's, and an edit of it
    /// keeps the shape it states. Only Add replaces it.
    #[test]
    fn a_wav_of_an_unknown_shape_is_outside_the_session_and_keeps_it_until_added() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let later = |workspace: &mut Workspace, id: u64| {
            let plain = workspace.get(id).unwrap().whole().unwrap().into_owned();
            let settings = wav::Settings {
                others: vec!["shape=per-pedal".into()],
                ..wav::Settings::default()
            };
            let stated = wav::with_settings(&plain, &settings).unwrap();
            let cause = crate::workspace::Cause::User;
            workspace.replace_bytes(id, stated, cause, &mut Log::default());
        };
        later(&mut workspace, ids[0]);
        later(&mut workspace, ids[1]);
        assert_eq!(
            made_in(&dir, &workspace, &Sessions::default()),
            Some(Made::Plain)
        );

        state(&mut workspace, ids[0], Some(SetShape::PerNote));
        let session = session_in(&dir, &workspace, &Sessions::default()).unwrap();
        assert_eq!(
            (&session.wavs[..], &session.outside[..]),
            (&ids[..1], &ids[1..])
        );

        let bytes = workspace.get(ids[1]).unwrap().whole().unwrap().into_owned();
        let stated = |take: &Take| {
            let saved = take.lay(&bytes).unwrap();
            wav::read_settings(&saved).unwrap().lines()
        };
        let clean = [(crate::document::wav::CLEAN.to_string(), "off".to_string())];
        let own = Take::of(&bytes).unwrap();
        let edited = crate::document::wav::retake(&own, 0, &clean).unwrap();
        assert_eq!(stated(&edited), "clean=off\nshape=per-pedal\n");

        let takes = adopt(&session, &workspace, &Sessions::default()).unwrap();
        assert_eq!(stated(&takes[0].1), "floor=one-note\nshape=per-note\n");
    }

    /// Add refuses a WAV whose rate differs from a member's that nothing has read, as the
    /// library skimmed it.
    #[test]
    fn add_refuses_a_rate_an_unread_member_does_not_share() {
        let (mut workspace, ids, dir) = library(&[("Ivy_D3.wav", 50)]);
        unread_in(&mut workspace, &[(100, "Ivy_C3.wav")]);
        let (folders, _) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        sessions.refresh(&folders, &workspace);
        let path = |_: u64| Some(());
        assert_eq!(sessions.unskimmed(10, &workspace, path), [(100, ())]);
        let member = crate::store::Skimmed {
            rate: 48_000,
            ..per_note().unwrap()
        };
        sessions.skimmed(vec![(100, Ok(Some(member)))]);
        let session = session_in(&dir, &workspace, &sessions).unwrap();
        assert_eq!((&session.wavs, &session.outside), (&vec![100], &ids));

        let refused = adopt(&session, &workspace, &sessions).unwrap_err();
        assert!(refused.contains("48000 Hz"), "{refused}");
    }

    /// Add lets go of what the row said of the last write, as Detect does.
    #[test]
    fn add_clears_the_word_on_the_last_write() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        state(&mut workspace, ids[0], Some(SetShape::PerNote));
        let session = session_in(&dir, &workspace, &Sessions::default()).unwrap();
        let mut open = Open {
            refused: vec!["Ivy_D3.wav".into()],
            unknown: vec!["Ivy_C3.wav".into()],
            ..Open::default()
        };
        open.add(&session, &workspace, &Sessions::default());
        assert!(open.refused.is_empty() && open.unknown.is_empty());
        assert_eq!(open.writes.len(), 1);
    }

    /// WAVs of one folder stating different shapes make it no session, and opening the
    /// folder says which two.
    #[test]
    fn a_folder_of_mixed_shapes_is_no_session_and_says_why() {
        let (mut workspace, ids, dir) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        state(&mut workspace, ids[0], Some(SetShape::PerNote));
        state(&mut workspace, ids[1], Some(SetShape::PerLayer));
        let (folders, ivy) = ivy(&mut workspace);
        assert_eq!(session_in(&dir, &workspace, &Sessions::default()), None);
        let alone = opening(ids[0], &workspace, &folders, &Sessions::default());
        assert_eq!(alone, Opening::Alone, "a WAV of no session opens alone");
        let mut tabs = crate::tabs::Tabs::default();
        let mut log = Log::default();
        open_folder(
            ivy,
            &mut tabs,
            &workspace,
            &folders,
            &Sessions::default(),
            &mut log,
        );
        assert_eq!(tabs.showing(), crate::tabs::Spot::Library, "no tab opens");
        assert_eq!(
            log.status().1,
            "“Ivy” is not a session: Ivy_C3.wav states per-note, Ivy_D3.wav per-layer"
        );
    }

    /// A folder is a session once a WAV in it states a shape, and stops being one once
    /// none does. Under Sessions the table lists it, with its WAVs counted.
    #[test]
    fn a_folder_whose_wavs_state_a_shape_is_a_session() {
        use crate::browser::Item;
        use crate::filter::Filter;
        let (mut workspace, ids, _) = library(&[("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)]);
        let (folders, ivy) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        assert!(!sessions.refresh(&folders, &workspace), "all skimmed");
        assert!(!sessions.holds(ivy), "no WAV states a shape");

        state(&mut workspace, ids[1], Some(SetShape::PerNote));
        sessions.refresh(&folders, &workspace);
        assert!(sessions.holds(ivy));
        let asked = Filter {
            kind: Some(Kind::Session),
            ..Filter::default()
        };
        let rows = crate::library::session_rows(&asked, &sessions, &folders, &workspace);
        let listed: Vec<(Item, &str, String)> = (rows.iter())
            .map(|row| (row.item, row.name.as_str(), row.needs.text()))
            .collect();
        assert_eq!(listed, [(Item::Folder(ivy), "Ivy", "2 WAVs".to_string())]);
        let all = Filter::default();
        let rows = crate::library::session_rows(&all, &sessions, &folders, &workspace);
        assert!(rows.is_empty(), "only under Sessions");

        let revision = sessions.revision();
        sessions.refresh(&folders, &workspace);
        assert_eq!(sessions.revision(), revision, "nothing changed");
        state(&mut workspace, ids[1], None);
        sessions.refresh(&folders, &workspace);
        assert!(!sessions.holds(ivy));
        assert_ne!(sessions.revision(), revision);
    }

    /// A WAV let go of for room and read again is the one Detect started on; one whose
    /// file a sync peer changed meanwhile, its hand marks with it, is not, and Detect
    /// writes nothing over it.
    #[test]
    fn detect_writes_nothing_over_a_wav_changed_on_disk_while_let_go() {
        let mut workspace = Workspace::new(crate::testing::context());
        let bytes = take(&[(48, -6.0)]);
        let saved = crate::workspace::Saved {
            id: 1,
            name: "Ivy_C3.wav".into(),
            path: Some(LibPath::parse("Ivy/Ivy_C3.wav").unwrap()),
            origin: Origin::Fresh,
            content: crate::workspace::Content::whole(bytes.clone()),
            unsaved: None,
        };
        workspace.restore(vec![saved], None, &mut Log::default());
        let entity = workspace.get(1).unwrap();
        let wav = Wav {
            id: 1,
            name: entity.name.clone(),
            stamp: entity.bytes_stamp,
            size: entity.size(),
            marked: false,
            held: Vec::new(),
            released: Vec::new(),
        };
        workspace.evict(1).expect("a clean WAV nothing needs");
        workspace.took(1, Some(bytes.clone()), None);
        assert!(read_held(&workspace, &wav).unwrap().is_some(), "read again");

        workspace.evict(1).expect("let go again");
        workspace.stale(1);
        let marks = marking("048-b0-v00");
        let peer = wav::with_marks(&bytes, &marks).unwrap();
        workspace.took(1, Some(peer), None);
        let refused = read_held(&workspace, &wav).unwrap_err();
        assert_eq!(refused, "it changed while Detect ran: run it again");
    }

    /// What the library skims of a WAV stating one note per WAV.
    fn per_note() -> Option<crate::store::Skimmed> {
        let settings = wav::Settings {
            shape: Some(SetShape::PerNote),
            ..wav::Settings::default()
        };
        Some(crate::store::Skimmed {
            take: Take::new(wav::Marks::default(), settings),
            rate: 44_100,
            channels: 1,
            frames: 44_100,
        })
    }

    /// A WAV nothing has read is asked of the library once for the bytes it holds, and
    /// the shape the library skims in its file makes its folder a session.
    #[test]
    fn an_unread_wav_is_skimmed_by_the_library() {
        let mut workspace = Workspace::new(crate::testing::context());
        unread_in(&mut workspace, &[(1, "Ivy_C3.wav")]);
        let (folders, ivy) = ivy(&mut workspace);
        let mut sessions = Sessions::default();
        assert!(
            sessions.refresh(&folders, &workspace),
            "a frame to ask for it"
        );
        let none = |_: u64| -> Option<()> { None };
        assert!(
            sessions.unskimmed(10, &workspace, none).is_empty(),
            "no file to skim"
        );
        let path = |_: u64| Some("Ivy/Ivy_C3.wav");
        assert_eq!(
            sessions.unskimmed(10, &workspace, path),
            [(1, "Ivy/Ivy_C3.wav")]
        );
        sessions.refresh(&folders, &workspace);
        assert!(
            sessions.unskimmed(10, &workspace, path).is_empty(),
            "asked once"
        );

        sessions.skimmed(vec![(1, Err("gone".to_string()))]);
        sessions.refresh(&folders, &workspace);
        assert!(
            !sessions.holds(ivy),
            "a file that did not read is not taken to state none"
        );
        assert!(sessions.needs_read(1));

        sessions.skimmed(vec![(1, Ok(per_note()))]);
        sessions.refresh(&folders, &workspace);
        assert!(sessions.holds(ivy));
        assert!(!workspace.wanted(1), "its audio is not read");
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
        let mut sessions = Sessions::default();
        assert!(sessions.refresh(&folders, &workspace), "more to skim");
        assert!(!sessions.holds(ivy), "not until every WAV is skimmed");
        assert!(!sessions.refresh(&folders, &workspace));
        assert!(sessions.holds(ivy));
    }
}
