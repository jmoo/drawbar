//! A library kept by toshokan's async driver, over whatever storage the backend has: the
//! desktop's folder on its backend thread, or the browser's in a worker. Every change the
//! app asks for is an intent here, and every file it writes is filled from a [`Fill`] as
//! toshokan stages it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::rc::Rc;
use std::sync::Arc;

use toshokan::asynch::{Filling as Filled, Fs, Library, Source as Filler, Staging};
use toshokan::error::{Refusal, Why};
use toshokan::io::{Io, IoError, Kind, Lock, Range, Reply, Root};
use toshokan::log::{FileFact, Settlement};
use toshokan::plan::FactChange;
use toshokan::report::{
    Item, ItemChange, ItemKind, Joined, Mode, Refreshed, Rekey, ScanReport, Start, TrashItem, What,
};
use toshokan::{EntryHash, Env, Error, Expect, Nonce, RelPath, Set, View, WriterId};

use super::keys::{
    self, Came, Recording, AGREED, BUILT_FROM, LINKS, ORIGIN, TAGS, TAG_NAMES, TAKEN_IN,
};
use super::shown::{self, Change};
use super::storage::{self, CHUNK};
use super::unsaved::{self, Base, Of};
use super::{
    Cmd, Event, Failure, Fingerprint, Found, Intent, Kept, KeptKey, Key, Leftover, LibPath, Opened,
    Part, Relink, Source, Stat, Unwritable, Viewed, Waiting,
};
use crate::link::Link;
use crate::rewrite::{self, Pieces};

/// The most entries a listing of the library's folders looks at: a guard against a
/// folder no library is, such as a whole disk.
const MOST_ENTRIES: usize = 1_000_000;

/// What other writers see this one called. The folder may be shared, so it says no
/// more than which app wrote.
pub(super) const LABEL: &str = "drawbar";

/// The most bytes of this session's undo the trash holds.
const TRASH: u64 = 1 << 30;

/// What toshokan is told of the volume and the time, for a library drawbar keeps.
pub fn env(
    clock: Box<dyn toshokan::Clock>,
    random: Box<dyn toshokan::Random>,
    names: Box<dyn toshokan::Names>,
) -> Env {
    Env {
        clock,
        random,
        identify: Rc::new(keys::Contents),
        names,
        label: LABEL.to_string(),
    }
}

/// One clock for toshokan and the unsaved edits.
struct Shared(Rc<RefCell<Box<dyn toshokan::Clock>>>);

impl toshokan::Clock for Shared {
    fn now_ms(&mut self) -> u64 {
        self.0.borrow_mut().now_ms()
    }
}

pub struct Keeper<F> {
    /// The storage and what toshokan is told, until the library opens over them.
    unopened: Option<(F, Env)>,
    library: Option<Library<F>>,
    unsaved: unsaved::Store,
    /// The entries this session logged, whose undo ends with it.
    session: BTreeSet<EntryHash>,
    /// Whether the change of this session's own that waits for the next write to finish
    /// it is one no undo takes back.
    lasting: bool,
    /// The most bytes this writer's trash holds before its oldest go.
    trash: u64,
    /// The view the app was last shown.
    shown: Option<shown::Seen>,
    /// Whether the app was told the library may not be written.
    told_read_only: bool,
    /// The writer the library wrote as, as the app was last told.
    writer: Option<toshokan::WriterId>,
    /// Whether the app was told the trash could not be emptied.
    told_unemptied: bool,
    /// Whether the app was told the entities two drawbars made of one file could not
    /// be joined.
    told_unjoined: bool,
    /// The entities whose file the app was told could be any of several, as the last
    /// scan found them.
    told_ambiguous: BTreeSet<toshokan::EntityId>,
    /// The files of other drawbars' history the app was told could not be read.
    told_unread: BTreeSet<RelPath>,
    /// The lock this window holds while it has the library open.
    window: Option<RelPath>,
    /// The marks of the links this session makes.
    marks: keys::Marks,
}

impl<F: Fs> Keeper<F> {
    /// The library on `fs`, opened by [`Cmd::Open`].
    pub fn new(fs: F, mut env: Env) -> Keeper<F> {
        let clock = Rc::new(RefCell::new(env.clock));
        env.clock = Box::new(Shared(clock.clone()));
        let instance = env.random.next_u128();
        Keeper {
            unopened: Some((fs, env)),
            library: None,
            unsaved: unsaved::Store::new(instance, Box::new(Shared(clock))),
            session: BTreeSet::new(),
            lasting: false,
            trash: TRASH,
            shown: None,
            told_read_only: false,
            writer: None,
            told_unemptied: false,
            told_unjoined: false,
            told_ambiguous: BTreeSet::new(),
            told_unread: BTreeSet::new(),
            window: None,
            marks: keys::Marks::new(instance),
        }
    }

    /// Show the whole view in the next answer, as the app lost what it was last shown.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn forget_shown(&mut self) {
        self.shown = None;
    }

    /// Run a command on the library, and answer it.
    pub async fn run(&mut self, cmd: Cmd, answer: &mut impl FnMut(Event)) {
        if let Ok(fs) = storage_of(&self.library) {
            let _ = self.unsaved.let_go_of_ended(fs).await;
        }
        let changes = matches!(
            cmd,
            Cmd::Intent(_) | Cmd::Undo | Cmd::Redo | Cmd::Settle { .. }
        );
        let finished = match changes {
            true => self.finish_earlier().await,
            false => (None, Ok(())),
        };
        let finished = match finished {
            (finished, Ok(())) => finished,
            (finished, Err(why)) => return self.not_tried(&cmd, finished, &why, answer),
        };
        if changes {
            self.lasting = matches!(&cmd, Cmd::Intent(intent) if intent.lasting());
        }
        match cmd {
            Cmd::Open => {
                let opened = self.open().await;
                answer(Event::Opened(opened));
                self.tell_unread(answer);
            }
            Cmd::Rescan | Cmd::Refresh => {
                let scanned = self.scanned(matches!(cmd, Cmd::Rescan), answer).await;
                self.tell_unread(answer);
                // A history that forked is said with the scan's answer.
                let forked = scanned.as_ref().is_ok_and(|viewed| viewed.retired);
                if self.restarted() && !forked {
                    answer(Event::Restarted);
                }
                answer(Event::Scanned(scanned));
            }
            Cmd::Intent(intent) => {
                let label = intent.label().to_string();
                let committed = self.commit(intent, answer).await;
                self.made(label, finished, committed, false, answer).await;
            }
            Cmd::Undo => {
                let (undone, forgot) = self.undone(false, answer).await;
                self.made("Undo".to_string(), finished, undone, forgot, answer)
                    .await;
            }
            Cmd::Redo => {
                let (redone, forgot) = self.undone(true, answer).await;
                self.made("Redo".to_string(), finished, redone, forgot, answer)
                    .await;
            }
            Cmd::Settle { orphan, how } => {
                let settled = self.settled(orphan, how).await;
                self.made("Settle".to_string(), finished, settled, false, answer)
                    .await;
            }
            Cmd::Draft {
                of,
                base,
                bytes,
                replaces,
            } => {
                let kept = self.draft(&of, base, bytes, replaces).await;
                answer(Event::Drafted {
                    of,
                    kept: kept.map_err(|e| e.to_string()),
                });
            }
            Cmd::Discard(of) => {
                if let Err(e) = self.discard(&Of::Asset(of)).await {
                    answer(Event::Unkept(format!("letting go of an unsaved edit: {e}")));
                }
            }
            Cmd::KeepSlot { slot, base, bytes } => {
                let kept = match storage_of(&self.library) {
                    Ok(fs) => {
                        let of = Of::Slot(slot.clone());
                        self.unsaved.keep(fs, of, Base::Slot(base), bytes).await
                    }
                    Err(e) => Err(e),
                };
                answer(Event::SlotDrafted {
                    slot,
                    kept: kept.map_err(|e| e.to_string()),
                });
            }
            Cmd::DiscardSlot(slot) => {
                if let Err(e) = self.discard(&Of::Slot(slot)).await {
                    answer(Event::Unkept(format!("letting go of a slot's edit: {e}")));
                }
            }
            Cmd::ReadSlot(slot) => {
                let kept = self.read_slot(&slot).await.map_err(|e| e.to_string());
                answer(Event::SlotKept { slot, kept });
            }
            Cmd::Read { .. } | Cmd::Skim(_) => unreachable!("the backend reads files itself"),
            Cmd::Restore(from) => {
                let restored = match &self.unopened {
                    Some((fs, _)) => super::copy::restore(fs, &from).await,
                    None => Err("the library was already open".to_string()),
                };
                answer(Event::Restored(restored));
            }
        }
    }

    /// Finish first this session's own change an earlier write left unfinished, as the
    /// next write would, so the answer can say which entry logged it: none where it
    /// never landed. The result is `Err` with why it still waits, though it may have
    /// logged it.
    async fn finish_earlier(&mut self) -> (Option<EntryHash>, Result<(), String>) {
        let Some(library) = self.library.as_mut() else {
            return (None, Ok(()));
        };
        if library.finishing().is_empty() {
            return (None, Ok(()));
        }
        let before = library.last_logged();
        let settled = library.settle_interrupted().await.map_err(|e| told(&e));
        let finished = library
            .last_logged()
            .filter(|_| library.last_logged() != before);
        if finished.is_some() && std::mem::take(&mut self.lasting) {
            library.forget_undo();
        }
        self.session.extend(finished);
        (finished, settled)
    }

    /// Answer the change `cmd` as one not tried, since this session's own change an
    /// earlier write left unfinished could not be finished first, for `why`.
    fn not_tried(
        &mut self,
        cmd: &Cmd,
        finished: Option<EntryHash>,
        why: &str,
        answer: &mut impl FnMut(Event),
    ) {
        let waiting = match self.waits() {
            true => Waiting::Earlier,
            false => Waiting::Nothing,
        };
        self.tell_restarted(answer);
        self.tell_read_only(answer);
        for mut event in super::refusing::refused(cmd).answers(why, true) {
            if let Event::Committed {
                finished: told,
                waiting: waits,
                ..
            } = &mut event
            {
                (*told, *waits) = (finished, waiting);
            }
            answer(event);
        }
    }

    /// Whether a change of this session's own waits for the next write to finish it.
    fn waits(&self) -> bool {
        let finishing = self.library.as_ref().map(Library::finishing);
        finishing.is_some_and(|paths| !paths.is_empty())
    }

    /// Answer a change, an undo or a redo, after saying once that the library may no
    /// longer be written, and empty the trash as [`Keeper::empty_trash`] says once it
    /// was made.
    async fn made(
        &mut self,
        label: String,
        finished: Option<EntryHash>,
        committed: Result<(Option<Made>, Viewed), String>,
        forgot: bool,
        answer: &mut impl FnMut(Event),
    ) {
        let made = committed.as_ref().ok().and_then(|(made, _)| *made);
        self.session.extend(made.map(|(entry, _)| entry));
        let waiting = match self.waits() {
            true => Waiting::This,
            false => Waiting::Nothing,
        };
        // Ahead of the change's own answer, which is all a sender waits for.
        self.tell_restarted(answer);
        self.tell_read_only(answer);
        answer(Event::Committed {
            label,
            made: made.map(|(entry, _)| entry),
            undoable: made.is_some_and(|(_, undoable)| undoable),
            forgot,
            finished,
            waiting,
            result: committed.map(|(_, viewed)| viewed),
        });
        if made.is_some() {
            if let Some(trimmed) = self.empty_trash().await {
                answer(trimmed);
            }
        }
    }

    /// Say once a session why the trash could not be emptied.
    fn unemptied(&mut self, why: String) -> Option<Event> {
        let told = std::mem::replace(&mut self.told_unemptied, true);
        (!told).then_some(Event::Unemptied(why))
    }

    /// Say once a session why entities two drawbars made of one file could not be
    /// joined.
    fn unjoined(&mut self, why: String) -> Option<Event> {
        let told = std::mem::replace(&mut self.told_unjoined, true);
        (!told).then_some(Event::Unjoined(why))
    }

    /// The files `scan` found could each be the file of an entity whose file is gone,
    /// for those not told since the scan before: where that file was, and the files.
    fn ambiguous(&mut self, scan: &ScanReport, view: &View) -> Vec<(LibPath, Vec<LibPath>)> {
        let told = std::mem::take(&mut self.told_ambiguous);
        self.told_ambiguous = scan.ambiguous.iter().map(|found| found.entity).collect();
        let new = scan.ambiguous.iter();
        let new = new.filter(|found| !told.contains(&found.entity));
        let new = new.filter_map(|found| {
            let was = view.entity(found.entity)?.file()?.path;
            let candidates = found.candidates.iter();
            let candidates = candidates.filter_map(|path| LibPath::parse(path.as_str()));
            Some((LibPath::parse(was.as_str())?, candidates.collect()))
        });
        new.collect()
    }

    /// Say once a session each file of other drawbars' history the last read could not
    /// read.
    fn tell_unread(&mut self, answer: &mut impl FnMut(Event)) {
        let unread = self.library.as_ref().map(Library::unread);
        let new = unread.into_iter().flatten();
        let new = new.filter(|path| self.told_unread.insert(path.clone()));
        let new: Vec<String> = new.map(|path| path.as_str().to_owned()).collect();
        if !new.is_empty() {
            answer(Event::Unread(new));
        }
    }

    /// Say that this session's undo history began again, where the library stopped
    /// writing as the writer it wrote as.
    fn tell_restarted(&mut self, answer: &mut impl FnMut(Event)) {
        if self.restarted() {
            answer(Event::Restarted);
        }
    }

    /// Whether the library stopped writing as the writer it wrote as when last asked.
    fn restarted(&mut self) -> bool {
        let writer = self.library.as_ref().and_then(Library::writer_id);
        let was = std::mem::replace(&mut self.writer, writer);
        was.is_some() && writer != was
    }

    /// Say once that the library may no longer be written, where it may not.
    fn tell_read_only(&mut self, answer: &mut impl FnMut(Event)) {
        let mode = self.library.as_ref().map(Library::mode);
        if let (Some(Mode::ReadOnly(why)), false) = (mode, self.told_read_only) {
            self.told_read_only = true;
            answer(Event::ReadOnly(read_only(why)));
        }
    }

    /// Keep in the trash only what this session's undo reaches, newest first within
    /// [`TRASH`], and say which of this session's changes lost what their undo needed.
    /// toshokan also keeps what an unsettled change may still move.
    async fn empty_trash(&mut self) -> Option<Event> {
        let library = self.library.as_mut()?;
        let writer = library.writer_id()?;
        let held = library.trash().await.ok()?;
        let kept = keeping(&held, writer, |by| self.session.contains(by), self.trash)?;
        let emptied = match library.empty_trash(kept).await {
            Ok(emptied) => emptied,
            Err(e) => return self.unemptied(told(&e)),
        };
        if let Some(record) = emptied.held.first() {
            return self.unemptied(format!(
                "“{record}” in the library folder is no record drawbar reads, and while it \
                 is there, drawbar keeps everything in its trash: move it out"
            ));
        }
        let gone = held
            .iter()
            .filter(|item| emptied.removed.contains(&item.item) && self.session.contains(&item.by));
        let gone: Vec<EntryHash> = gone.map(|item| item.by).collect();
        (!gone.is_empty()).then_some(Event::Trimmed(gone))
    }

    /// Keep `bytes` as the unsaved edit of the file `of` names, made over `base`, then
    /// let go of the edits it `replaces`.
    async fn draft(
        &mut self,
        of: &Key,
        base: toshokan::Identity,
        bytes: Vec<u8>,
        replaces: Vec<Key>,
    ) -> io::Result<()> {
        let fs = storage_of(&self.library)?;
        let unsaved = &mut self.unsaved;
        unsaved
            .keep(fs, Of::Asset(of.clone()), Base::File(base), bytes)
            .await?;
        for replaced in replaces {
            unsaved.discard(fs, &Of::Asset(replaced)).await?;
        }
        Ok(())
    }

    /// Let go of the unsaved edit of `of`.
    async fn discard(&mut self, of: &Of) -> io::Result<()> {
        let fs = storage_of(&self.library)?;
        self.unsaved.discard(fs, of).await
    }

    /// The newest edit kept of `slot`, with the hash of the slot's bytes it was made over.
    async fn read_slot(
        &mut self,
        slot: &super::Slot,
    ) -> io::Result<Option<(blake3::Hash, Vec<u8>)>> {
        let fs = storage_of(&self.library)?;
        let found = self.unsaved.read(fs, Some(&Of::Slot(slot.clone()))).await?;
        let unreadable = found.iter().any(Result::is_err);
        match unsaved::newest(found) {
            Some(unsaved::Unsaved {
                base: Base::Slot(base),
                bytes,
                ..
            }) => Ok(Some((base, bytes))),
            None if !unreadable => Ok(None),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "it is not an edit drawbar kept",
            )),
        }
    }

    /// The unsaved edits of assets an earlier session kept, each with whether its file
    /// still holds what it was made over, as `view` places it and a read of it now finds,
    /// or `Err` where the edit or its file does not read.
    async fn drafts(&mut self, view: &View) -> io::Result<Vec<Result<Kept, String>>> {
        let fs = storage_of(&self.library)?;
        let mut drafts = Vec::new();
        for found in self.unsaved.read(fs, None).await? {
            let kept = match found {
                Ok(unsaved::Unsaved {
                    of: Of::Asset(of),
                    base: Base::File(base),
                    at,
                    bytes,
                }) => match file_holds(fs, view, &of, base).await {
                    Ok(holds) => Ok(Kept {
                        of,
                        at,
                        holds,
                        bytes,
                    }),
                    Err(e) => Err(format!("its file could not be read: {e}")),
                },
                Ok(unsaved::Unsaved {
                    of: Of::Slot(_), ..
                }) => continue,
                Ok(_) => Err("it is not an edit drawbar kept".to_string()),
                Err(name) => Err(name),
            };
            drafts.push(kept);
        }
        Ok(drafts)
    }

    /// Let the library go cleanly, once every command has run: this session's undo
    /// ends now, and the trash lets go of what only it needed.
    pub async fn close(&mut self) {
        self.session.clear();
        let _ = self.empty_trash().await;
        if let Ok(fs) = storage_of(&self.library) {
            let _ = self.unsaved.let_go_of_ended(fs).await;
            if let Some(name) = self.window.take() {
                let _ = fs.perform(toshokan::Io::Unlock { name }).await;
            }
        }
        let Some(library) = self.library.take() else {
            return;
        };
        let _ = library.close().await;
    }

    async fn open(&mut self) -> Result<Opened, String> {
        let (fs, env) = self.unopened.take().ok_or("the library opened before")?;
        self.window = Some(super::copy::hold_window(&fs).await?);
        let (mut library, opened) = Library::open(fs, keys::layout(), &keys::schema(), env)
            .await
            .map_err(|e| told(&e))?;
        let mut trouble = Vec::new();
        let opening_copy = super::copy::opening(library.fs()).await;
        let opening_copy = opening_copy.unwrap_or_else(|e| {
            trouble.push(format!("looking for a copy being opened: {e}"));
            false
        });
        if opened.mode == Mode::Writable && !opening_copy {
            let finishing = |e: Error| format!("finishing a change: {}", told(&e));
            let settled = library.settle_interrupted().await;
            let failed = settled.err().filter(|e| !matches!(e, Error::ReadOnly(_)));
            trouble.extend(failed.map(finishing));
            // Another window of this install left these: they are ours to finish.
            for orphan in opened.orphaned.into_iter().filter(|orphan| orphan.ours) {
                let settled = library.settle(orphan, Settlement::Finished).await;
                trouble.extend(settled.err().map(finishing));
            }
        }
        let viewed = Viewed {
            retired: matches!(
                opened.start,
                Start::Rekeyed {
                    why: Rekey::Forked,
                    ..
                }
            ),
            ..committed_view(&library, &mut self.shown, Vec::new())
        };
        let writable = match library.mode() {
            Mode::Writable if opening_copy => Err(Unwritable::ReadOnly(format!(
                "a copy was being imported into it when drawbar stopped; import it again \
                 with File ▸ {}",
                crate::menu::IMPORT_LIBRARY
            ))),
            Mode::Writable => Ok(()),
            Mode::ReadOnly(why @ Why::Unfinished { .. }) => {
                Err(Unwritable::Unfinished(read_only(why)))
            }
            Mode::ReadOnly(
                why @ (Why::NewerOwnHistory { .. }
                | Why::NewerLayout { .. }
                | Why::FolderNotWritable
                | Why::ClockExhausted
                | Why::NotDurable),
            ) => Err(Unwritable::ReadOnly(read_only(why))),
        };
        self.told_read_only = writable.is_err();
        let view = library.view();
        self.library = Some(library);
        // After settling, which may need what the trash holds.
        if writable.is_ok() {
            if let Some(Event::Unemptied(why)) = self.empty_trash().await {
                trouble.push(format!("emptying the trash: {why}"));
            }
        }
        let drafts = self.drafts(&view).await.unwrap_or_else(|e| {
            trouble.push(format!("reading the unsaved edits kept: {e}"));
            Vec::new()
        });
        Ok(Opened {
            writable,
            opening_copy,
            viewed,
            drafts,
            ignored: opened.ignored.len(),
            trouble,
        })
    }

    /// Read what other writers logged since, and scan every file where `whole`, or else
    /// only the files their entries moved. Where the library may be written, join each
    /// entity that waits to be joined into another ([`shown::Joins`]), as the library
    /// stands once orphans are settled.
    async fn scanned(
        &mut self,
        whole: bool,
        answer: &mut impl FnMut(Event),
    ) -> Result<Viewed, String> {
        let writable = !self.told_read_only;
        let library = self.library.as_mut().ok_or("the library is not open")?;
        let refreshed = match whole {
            true => library.rescan().await,
            false => library.refresh().await,
        };
        let mut refreshed = refreshed.map_err(|e| told(&e))?;
        // Another window of this install left these and closed since: they are ours to
        // finish, as at open. One that will not finish is the user's to settle.
        let (ours, theirs) = std::mem::take(&mut refreshed.orphaned)
            .into_iter()
            .partition::<Vec<_>, _>(|orphan| orphan.ours);
        refreshed.orphaned = theirs;
        // Not while this session's own change waits: settling would finish it unheard.
        let ours = match library.finishing().is_empty() {
            true => ours,
            false => Vec::new(),
        };
        let mut unfinishable = Vec::new();
        for mut orphan in ours {
            match library.settle(orphan.clone(), Settlement::Finished).await {
                Ok(_) => {}
                Err(e @ Error::Refused(Refusal::Gone(_) | Refusal::Changed(_))) => unfinishable
                    .push(Leftover {
                        orphan,
                        unfinishable: Some(told(&e)),
                    }),
                Err(_) => {
                    orphan.ours = false;
                    refreshed.orphaned.push(orphan);
                }
            }
        }
        let (seen, change) = shown::Seen::next(library.view(), self.shown.take());
        let pairs: Vec<Joined> = seen.joins().pairs().collect();
        // Not while this session's own change waits: committing would finish it unheard.
        let joining = writable
            && *library.mode() == Mode::Writable
            && library.finishing().is_empty()
            && !pairs.is_empty();
        let joined = match joining {
            true => Some(join(library, &pairs, &mut refreshed.changes).await),
            false => None,
        };
        let view = library.view();
        let joined = match joined {
            Some(Ok(())) => joined_files(&pairs, &view),
            Some(Err(why)) => {
                answer_some(answer, self.unjoined(why));
                Vec::new()
            }
            None => Vec::new(),
        };
        // A join changes what waits, so the app is shown all of it again.
        let (seen, change) = match view.changed_since(seen.view()).entities.is_empty() {
            true => (seen, change),
            false => shown::Seen::next(view.clone(), None),
        };
        self.shown = Some(seen);
        let ambiguous = self.ambiguous(&refreshed.scan, &view);
        let library = self.library.as_ref().ok_or("the library is not open")?;
        Ok(Viewed {
            ambiguous,
            joined,
            ..viewed(library, change, refreshed, unfinishable)
        })
    }

    /// Undo, or redo where `again`, and the view after it, with the files no entity is
    /// bound to that it moved for the app to follow. One refused is let go of, which
    /// the second value says.
    async fn undone(
        &mut self,
        again: bool,
        answer: &mut impl FnMut(Event),
    ) -> (Result<(Option<Made>, Viewed), String>, bool) {
        let Some(library) = self.library.as_mut() else {
            return (Err("the library is not open".to_string()), false);
        };
        let before = library.view();
        let committed = match again {
            true => library.redo().await,
            false => library.undo().await,
        };
        let mut committed = match committed {
            Ok(committed) => committed,
            // Most refusals cannot pass, and one that could, as over a file a sync tool
            // is replacing, costs its step. A read or write that failed may pass.
            Err(e @ Error::Refused(_)) => {
                let why = match e {
                    Error::Refused(Refusal::ChangedSince { by, .. })
                        if library.writer_id() != Some(by) =>
                    {
                        "another drawbar has changed it since".to_string()
                    }
                    e => told(&e),
                };
                match again {
                    true => library.forget_redo(),
                    false => library.forget_undo(),
                }
                return (Err(why), true);
            }
            Err(e) => return (Err(told(&e)), false),
        };
        let mut changes = std::mem::take(&mut committed.changes);
        if let Err(why) = relink(library, &before, &mut changes).await {
            answer(Event::Unlinked(why));
        }
        let viewed = Viewed {
            followed: Some(followed(&committed)),
            dirs: folders(library.fs()).await,
            left: shown_paths(&committed.left),
            ..committed_view(library, &mut self.shown, changes)
        };
        (
            Ok((Some((committed.intent, committed.undoable)), viewed)),
            false,
        )
    }

    /// Settle another writer's unfinished change, and the view after it.
    async fn settled(
        &mut self,
        orphan: toshokan::report::Orphan,
        how: Settlement,
    ) -> Result<(Option<Made>, Viewed), String> {
        let library = self.library.as_mut().ok_or("the library is not open")?;
        let committed = library.settle(orphan, how).await.map_err(|e| told(&e))?;
        let viewed = Viewed {
            followed: Some(followed(&committed)),
            dirs: folders(library.fs()).await,
            ..committed_view(library, &mut self.shown, committed.changes)
        };
        Ok((Some((committed.intent, committed.undoable)), viewed))
    }

    /// Commit an intent, and say which entry logged it, where it was made. A change to a
    /// file answers how it went first, and is answered here with the view as it stands,
    /// whether it was made or not.
    async fn commit(
        &mut self,
        intent: Intent,
        answer: &mut impl FnMut(Event),
    ) -> Result<(Option<Made>, Viewed), String> {
        let library = self.library.as_mut().ok_or("the library is not open")?;
        let label = intent.label();
        // ⚠️ Where folders do not rename, one moves file by file as the last scan found
        // it: a look at it first takes along what came into it since.
        let mut looked = Vec::new();
        let lasting = intent.lasting();
        let before = library.last_logged();
        let folders = moved_folders(&intent);
        if !folders.is_empty() && !library.fs().capabilities(Root::Folder).rename_dir {
            let paths = folders.iter().filter_map(relative).collect();
            match library.rescan_paths(paths).await {
                Ok(rescanned) => looked = rescanned.changes,
                Err(e) => return Err(not_made(intent, told(&e), answer)),
            }
        }
        // A WAV another drawbar made an entity of since is named by that entity, and one
        // moved outside since the last scan is not named where it was: a rescan of the
        // files named reads the other writers too.
        let named = built_from_keys(&intent);
        let paths: Vec<RelPath> = named
            .iter()
            .filter_map(|key| match key {
                Key::File(path) => relative(path),
                Key::Entity(_) => None,
            })
            .collect();
        if !paths.is_empty() {
            match library.rescan_paths(paths).await {
                Ok(mut rescanned) => looked.append(&mut rescanned.changes),
                Err(e) => return Err(not_made(intent, told(&e), answer)),
            }
        }
        let changes = match intent {
            Intent::Tag { files, name, make } => {
                let mut changes = adopting(library, &files).await?;
                let mut committed = facts(library, label, |built, view| {
                    let built = tag(built, view, &files, &name)?;
                    Ok(match make {
                        true => list_tag(built, view, name),
                        false => built,
                    })
                })
                .await?;
                changes.append(&mut committed.changes);
                Some(toshokan::Committed {
                    changes,
                    ..committed
                })
            }
            Intent::Untag { entities, name } => Some(
                facts(library, label, |built, view| {
                    Ok(untag(built, view, &entities, &name))
                })
                .await?,
            ),
            Intent::MakeTag { name } => {
                let made = facts(library, label, |built, view| {
                    Ok(list_tag(built, view, name))
                });
                Some(made.await?)
            }
            Intent::RenameTag { entities, from, to } => Some(
                facts(library, label, |built, view| {
                    let mut built = untag(built, view, &entities, &from);
                    for entity in entities {
                        built = built.add(entity, TAGS, to.clone());
                    }
                    for list in view.find(TAG_NAMES, &from) {
                        built =
                            built
                                .remove(list, TAG_NAMES, &from)
                                .add(list, TAG_NAMES, to.clone());
                    }
                    Ok(built)
                })
                .await?,
            ),
            Intent::RemoveTag { entities, name } => Some(
                facts(library, label, |built, view| {
                    let mut built = untag(built, view, &entities, &name);
                    for list in view.find(TAG_NAMES, &name) {
                        built = built.remove(list, TAG_NAMES, &name);
                    }
                    Ok(built)
                })
                .await?,
            ),
            Intent::Forget { entity } => {
                let forgot = facts(library, label, |built, _| Ok(built.delete(entity)));
                Some(forgot.await?)
            }
            Intent::Link { files } => {
                let keys: Vec<Key> = files.iter().map(|relink| relink.file.clone()).collect();
                let mut changes = adopting(library, &keys).await?;
                let view = library.view();
                let built = library.intent(label);
                let (built, skipped) = link(built, &view, &files, &mut self.marks);
                // ⚠️ An answer of success shows the app the stored links again, so what
                // links unasked would ask for the same ones after every answer.
                if built.is_none() && !skipped.is_empty() {
                    return Err(skipped.join("; "));
                }
                skipped
                    .into_iter()
                    .for_each(|why| answer(Event::Unlinked(why)));
                match built {
                    Some(built) => {
                        let mut committed = built.commit().await.map_err(|e| told(&e))?;
                        changes.append(&mut committed.changes);
                        Some(toshokan::Committed {
                            changes,
                            ..committed
                        })
                    }
                    None => {
                        looked.append(&mut changes);
                        None
                    }
                }
            }
            Intent::Take { run, changes } => {
                let view = library.view();
                let item = view.items().iter().find(|item| item.run == run);
                let item = item.ok_or("those changes are no longer kept apart")?;
                let takes = taking(&listed(item, &view), &changes).into_iter();
                let built = takes.fold(library.intent(label), |built, (change, onto)| match onto {
                    true => built.change(change),
                    false => built.take(run, change),
                });
                Some(built.commit().await.map_err(|e| told(&e))?)
            }
            Intent::Dismiss { run } => {
                let dismissed = facts(library, label, |built, _| Ok(built.dismiss(run)));
                Some(dismissed.await?)
            }
            Intent::Batch(parts) => gathered(library, label, parts, &mut looked, answer).await?,
            part => gathered(library, label, vec![part], &mut looked, answer).await?,
        };
        // ⚠️ Undoing a rescue's copy trashes the slot's former occupant, whose only other
        // copy is gone, and undoing a take-in trashes sounds whose list is not offered
        // again; the trash empties at close.
        if lasting && library.last_logged() != before {
            library.forget_undo();
        }
        let intent = changes
            .as_ref()
            .map(|committed| (committed.intent, committed.undoable && !lasting));
        let left = changes
            .as_ref()
            .map(|committed| shown_paths(&committed.left));
        looked.extend(changes.into_iter().flat_map(|committed| committed.changes));
        let viewed = Viewed {
            left: left.unwrap_or_default(),
            ..committed_view(library, &mut self.shown, looked)
        };
        Ok((intent, viewed))
    }
}

/// What another drawbar's history shows as the change that joins entities.
const JOIN: &str = "Join tags of one file";

/// Join each of `joined` into the entity its file is bound to. A join drops the
/// registers of the entity joined away where the one that stays holds a value, so one
/// change first gives the one that stays what both hold under [`AGREED`], and a second
/// joins them. What each changed goes in `changes` as it is made.
async fn join<F: Fs>(
    library: &mut Library<F>,
    joined: &[Joined],
    changes: &mut Vec<toshokan::report::Change>,
) -> Result<(), String> {
    let view = library.view();
    let intos: BTreeSet<toshokan::EntityId> = joined.iter().map(|joined| joined.into).collect();
    let mut gathered = Vec::new();
    for into in intos {
        let goes = joined.iter().filter(|joined| joined.into == into);
        let holders: Vec<_> = std::iter::once(into)
            .chain(goes.map(|joined| joined.entity))
            .collect();
        let held = shown::agreed(&view, &holders);
        gathered.extend(settle(&view, into, &held)?);
    }
    if !gathered.is_empty() {
        let built = library.intent(JOIN);
        let built = gathered.into_iter().fold(built, Built::change);
        let mut stored = built.as_final().commit().await.map_err(|e| told(&e))?;
        changes.append(&mut stored.changes);
    }
    let intent = library.intent(JOIN);
    let built = joined.iter().fold(intent, |built, joined| {
        built.join(joined.entity, joined.into)
    });
    let mut committed = built.commit().await.map_err(|e| told(&e))?;
    changes.append(&mut committed.changes);
    Ok(())
}

/// Where the file of each entity `joined` into another is in `view`, with the entities.
fn joined_files(joined: &[Joined], view: &View) -> Vec<(LibPath, Joined)> {
    let files = joined.iter().filter_map(|joined| {
        let path = view.entity(joined.into)?.file()?.path;
        Some((LibPath::parse(path.as_str())?, *joined))
    });
    files.collect()
}

/// What `committed` moved, for the app to follow without a word: each tree, then each
/// file no entity is bound to that it made, moved or trashed, from and to.
fn followed(committed: &toshokan::report::Committed) -> Vec<(Option<LibPath>, Option<LibPath>)> {
    let path = |path: Option<&RelPath>| path.and_then(|path| LibPath::parse(path.as_str()));
    let trees = committed.trees.iter();
    let trees = trees.map(|(from, to)| (path(Some(from)), path(Some(to))));
    let paths = committed.paths.iter();
    let paths = paths.map(|moved| (path(moved.from.as_ref()), path(moved.to.as_ref())));
    trees.chain(paths).collect()
}

/// The entry that logged a change, and whether the change joined this session's undo.
type Made = (EntryHash, bool);

/// `paths` as the app names library paths.
fn shown_paths(paths: &[RelPath]) -> Vec<LibPath> {
    let shown = paths
        .iter()
        .filter_map(|path| LibPath::parse(path.as_str()));
    shown.collect()
}

/// Answer each change to a file in `intent`, which nothing was tried of, as failed for
/// `why`, and return `why` for the change's own answer.
fn not_made(intent: Intent, why: String, answer: &mut impl FnMut(Event)) -> String {
    let answers = super::refusing::refused(&Cmd::Intent(intent)).answers(&why, true);
    let parts = answers.into_iter();
    parts
        .filter(|event| !matches!(event, Event::Committed { .. }))
        .for_each(answer);
    why
}

/// The folders `intent` moves, its parts' included.
fn moved_folders(intent: &Intent) -> Vec<LibPath> {
    match intent {
        Intent::MoveFolder { from, .. } => vec![from.clone()],
        Intent::Batch(parts) => parts.iter().flat_map(moved_folders).collect(),
        _ => Vec::new(),
    }
}

/// The storage `library` is kept on, once it is open.
fn storage_of<F: Fs>(library: &Option<Library<F>>) -> io::Result<&F> {
    let library = library.as_ref();
    library
        .map(Library::fs)
        .ok_or_else(|| io::Error::other("the library is not open"))
}

/// Whether the file `of` names in `view` holds the file of identity `base`, by its
/// identity read now.
async fn file_holds<F: Fs>(
    fs: &F,
    view: &View,
    of: &Key,
    base: toshokan::Identity,
) -> io::Result<bool> {
    let at = match of {
        Key::Entity(entity) => view
            .entity(*entity)
            .and_then(|entity| entity.file())
            .filter(|file| file.state != toshokan::FileState::Missing)
            .map(|file| file.path),
        Key::File(path) => relative(path),
    };
    let Some(at) = at else {
        return Ok(false);
    };
    let Some(stat) = storage::stat(fs, &at).await? else {
        return Ok(false);
    };
    let read = async |range| storage::read(fs, Root::Folder, &at, range).await;
    Ok(storage::identity(&at, stat.len, read).await? == base)
}

type Built<'l, F> = toshokan::intent::Intent<&'l mut Library<F>>;

/// Commit an intent labeled `label` that `build` makes against the view as it stands,
/// and return what it changed.
async fn facts<'a, F: Fs + 'a>(
    library: &'a mut Library<F>,
    label: &str,
    build: impl FnOnce(Built<'a, F>, &View) -> Result<Built<'a, F>, String>,
) -> Result<toshokan::Committed, String> {
    let view = library.view();
    let built = build(library.intent(label), &view)?;
    built.commit().await.map_err(|e| told(&e))
}

/// Add the tag `name` to the library's list of tags.
fn list_tag<'l, F: Fs + 'l>(built: Built<'l, F>, view: &View, name: String) -> Built<'l, F> {
    on_list(built, view, vec![(TAG_NAMES, name)])
}

/// Add each value to its set on the library's list of tags: the list the view holds, or
/// a new one.
fn on_list<'l, F: Fs + 'l>(
    built: Built<'l, F>,
    view: &View,
    values: Vec<(Set<String>, String)>,
) -> Built<'l, F> {
    match view.with(TAG_NAMES).into_iter().min() {
        Some(list) => values
            .into_iter()
            .fold(built, |built, (key, value)| built.add(list, key, value)),
        None => {
            built
                .create(|list| {
                    for (key, value) in values {
                        list.add(key, value);
                    }
                })
                .0
        }
    }
}

/// What reading what others wrote changed, read first where an intent may adopt a file of
/// `files`.
///
/// ⚠️ A file another drawbar made an entity of since the last refresh would be adopted
/// twice, as two entities the next scan joins. Reading what others wrote first leaves that
/// only to one that adopts it in the moment between.
async fn adopting<F: Fs>(
    library: &mut Library<F>,
    files: &[Key],
) -> Result<Vec<toshokan::report::Change>, String> {
    if !files.iter().any(|key| matches!(key, Key::File(_))) {
        return Ok(Vec::new());
    }
    Ok(library.refresh().await.map_err(|e| told(&e))?.changes)
}

/// The files the [`Intent::BuiltFrom`] parts of `intent` name.
fn built_from_keys(intent: &Intent) -> Vec<Key> {
    match intent {
        Intent::BuiltFrom { library, wavs, .. } => {
            std::iter::once(library).chain(wavs).cloned().collect()
        }
        Intent::Batch(parts) => parts.iter().flat_map(built_from_keys).collect(),
        _ => Vec::new(),
    }
}

/// The entity of the file `key` names: the one bound to its path in `view` where another
/// writer made one since the app looked, or a new one that adopts it.
fn entity_of<'l, F: Fs + 'l>(
    built: Built<'l, F>,
    view: &View,
    key: &Key,
) -> Result<(Built<'l, F>, toshokan::EntityId), String> {
    Ok(made(built, holder(view, key)?))
}

/// What gives the file a [`Key`] names its entity.
enum Holder {
    Entity(toshokan::EntityId),
    Adopt(RelPath, Expect),
}

/// What gives the file `key` names its entity in `view`, as [`entity_of`] finds it.
/// Refused where its entity is gone.
fn holder(view: &View, key: &Key) -> Result<Holder, String> {
    let path = match key {
        Key::Entity(entity) if view.entity(*entity).is_none() => return Err(GONE.to_string()),
        Key::Entity(entity) => return Ok(Holder::Entity(*entity)),
        Key::File(path) => path,
    };
    let at = relative(path).ok_or_else(|| no_path(path))?;
    if let Some(entity) = view.at(&at).map(|entity| entity.id()) {
        return Ok(Holder::Entity(entity));
    }
    let listed = view
        .listed(&at)
        .ok_or_else(|| format!("{path} is not listed"))?;
    let expect = Expect::Listed {
        len: listed.len,
        modified: listed.modified,
    };
    Ok(Holder::Adopt(at, expect))
}

fn made<'l, F: Fs + 'l>(built: Built<'l, F>, holder: Holder) -> (Built<'l, F>, toshokan::EntityId) {
    match holder {
        Holder::Entity(entity) => (built, entity),
        Holder::Adopt(at, expect) => built.create(|e| {
            e.adopt(&at, expect);
        }),
    }
}

/// `built` with the tag `name` off each of `entities`, and off each entity whose join
/// into one of them waits, whose tags show on it and the join would bring back.
fn untag<'l, F: Fs + 'l>(
    mut built: Built<'l, F>,
    view: &View,
    entities: &[toshokan::EntityId],
    name: &str,
) -> Built<'l, F> {
    let joins = shown::Joins::of(view);
    let wears = |held: toshokan::EntityId| {
        let held = view.entity(held).map(|held| held.members(TAGS).values);
        held.is_some_and(|tags| tags.iter().any(|tag| tag == name))
    };
    for entity in entities {
        let name = name.to_owned();
        built = built.remove(*entity, TAGS, &name);
        for held in joins
            .holders(*entity)
            .into_iter()
            .skip(1)
            .filter(|held| wears(*held))
        {
            built = built.remove(held, TAGS, &name);
        }
    }
    built
}

/// Put a tag on each file of `files`, on its entity ([`entity_of`]).
fn tag<'l, F: Fs + 'l>(
    mut built: Built<'l, F>,
    view: &View,
    files: &[Key],
    name: &str,
) -> Result<Built<'l, F>, String> {
    for key in files {
        let (next, entity) = entity_of(built, view, key)?;
        built = next.add(entity, TAGS, name.to_string());
    }
    Ok(built)
}

/// Give each file of `files` its link on each keyboard named, or none there, the last
/// asked of a keyboard: `None` where there is nothing to write, and why for each file
/// whose links cannot be written, which is left out.
fn link<'l, F: Fs + 'l>(
    mut built: Built<'l, F>,
    view: &View,
    files: &[Relink],
    marks: &mut keys::Marks,
) -> (Option<Built<'l, F>>, Vec<String>) {
    let joins = shown::Joins::of(view);
    let mut asked = BTreeMap::new();
    let (mut writes, mut skipped) = (false, Vec::new());
    for relink in files {
        let holder = match holder(view, &relink.file) {
            Ok(holder) => holder,
            Err(why) => {
                skipped.push(why);
                continue;
            }
        };
        let file = match &holder {
            Holder::Entity(entity) => Ok(*entity),
            Holder::Adopt(at, _) => Err(at.clone()),
        };
        let (_, asked) = asked.entry(file).or_insert((holder, BTreeMap::new()));
        asked.extend(relink.on.clone());
    }
    for (holder, asked) in asked.into_values() {
        // A file with no entity has no link to take away.
        if matches!(holder, Holder::Adopt(..)) && asked.values().all(Option::is_none) {
            continue;
        }
        let (next, entity) = made(built, holder);
        built = next;
        match changes(view, &joins, entity, asked, marks) {
            Ok(changes) => {
                writes |= !changes.is_empty();
                built = changes.into_iter().fold(built, Built::change);
            }
            Err(why) => {
                let at = view
                    .entity(joins.shown(entity))
                    .and_then(|held| held.file());
                let at = at.map_or(String::new(), |file| format!("“{}”: ", file.path));
                skipped.push(format!("{at}{why}"));
            }
        }
    }
    (writes.then_some(built), skipped)
}

/// Why a file's links are left as they are: its entity is gone.
const GONE: &str = "it is no longer in the library";

/// Why: its entity waits to be joined with another that holds a member on a keyboard asked,
/// or is the one of the two that goes.
const UNJOINED: &str = "its tags are yet to be brought together";

/// Why: this build cannot read what the member on a keyboard asked holds since a Sync.
const NEWER: &str = "a newer drawbar wrote its link";

/// The changes that leave `entity` with what `asked` of each keyboard, a link or `None`
/// for no member: at most one member there, the one readers show where it [`takes`] the
/// link. Refused for [`UNJOINED`], [`NEWER`] and [`keys::SPENT`].
fn changes(
    view: &View,
    joins: &shown::Joins,
    entity: toshokan::EntityId,
    asked: BTreeMap<crate::link::Keyboard, Option<Link>>,
    marks: &mut keys::Marks,
) -> Result<Vec<FactChange>, String> {
    let members =
        |held: &toshokan::EntityId| keys::members(view.folded().members(*held, LINKS.name()));
    let holders = joins.holders(entity);
    let mut waits = holders[1..].iter().flat_map(members);
    if joins.goes(entity) || waits.any(|(_, member)| asked.contains_key(&member.keyboard)) {
        return Err(UNJOINED.to_string());
    }
    let mut agreed = shown::agreed(view, &holders);
    let (held, key) = (members(&entity), LINKS.name().to_owned());
    let mut changes = Vec::new();
    for (keyboard, link) in asked {
        let on = held
            .iter()
            .filter(|(_, member)| member.keyboard == keyboard);
        let on: Vec<_> = on.collect();
        let stays = match (on.last(), &link) {
            (Some((_, member)), _)
                if member.mark.is_some() && agreed.link(member).held.is_none() =>
            {
                return Err(NEWER.to_string());
            }
            (Some((_, member)), Some(link)) => takes(&mut agreed, member, link)?,
            _ => false,
        };
        let gone = match stays {
            true => &on[..on.len() - 1],
            false => &on[..],
        };
        changes.extend(gone.iter().map(|(raw, _)| FactChange::Remove {
            entity,
            key: key.clone(),
            value: raw.clone(),
        }));
        if let (false, Some(link)) = (stays, link) {
            let member = keys::Member {
                mark: link.held.is_some().then(|| marks.next()),
                keyboard: link.keyboard,
                held: link.held,
            };
            let value = toshokan::Raw::of(&member).map_err(|e| e.to_string())?;
            let key = key.clone();
            changes.push(FactChange::Add { entity, key, value });
        }
    }
    changes.extend(settle(view, entity, &agreed)?);
    Ok(changes)
}

/// Whether `member` stands as `link`: as it does already, or, where it has a mark and is
/// to the link's slot, by an entry `agreed` gains for it.
fn takes(agreed: &mut keys::Agreed, member: &keys::Member, link: &Link) -> Result<bool, String> {
    if agreed.link(member) == *link {
        return Ok(true);
    }
    let slot = |held: &crate::link::Held| (held.class(), held.spot.clone());
    match (&member.mark, &member.held, &link.held) {
        (Some(mark), Some(made), Some(held)) if slot(made) == slot(held) => {
            agreed.agree(mark, held).map(|()| true)
        }
        _ => Ok(false),
    }
}

/// The change that leaves `entity` holding `agreed` under [`AGREED`]: none where it
/// holds that and no other value.
fn settle(
    view: &View,
    entity: toshokan::EntityId,
    agreed: &keys::Agreed,
) -> Result<Option<FactChange>, String> {
    let agreed = agreed.stored();
    let value = toshokan::Raw::of(&agreed).map_err(|e| e.to_string())?;
    let held = view.folded().register(entity, AGREED.name());
    let settled = match &held[..] {
        [] => agreed.is_empty(),
        held => held.iter().all(|write| write.value == value),
    };
    let key = AGREED.name().to_owned();
    Ok((!settled).then_some(FactChange::Set { entity, key, value }))
}

/// Give the links each entity of `before` held to a new entity of its file, where the
/// change since ended the entity and left its file to none: an undo of the tag that made
/// an entity of a file takes nothing a link keeps. What it held under [`AGREED`] goes as
/// it is stored: an undo ends only an entity no other drawbar wrote to, which holds one
/// value there. An entity the change kept is first given back what it took from under
/// [`AGREED`], where it took any: an undo sets a register as it was, over what other
/// drawbars stored since. Each is final, so redo stays as it was, and is tried whether
/// or not the other is made. What was made goes in `changes`.
async fn relink<F: Fs>(
    library: &mut Library<F>,
    before: &View,
    changes: &mut Vec<toshokan::report::Change>,
) -> Result<(), String> {
    let view = library.view();
    let mut taken = Vec::new();
    let kept = before.with(AGREED).into_iter();
    for entity in kept.filter(|entity| view.entity(*entity).is_some()) {
        let [was, is] = [before, &view].map(|view| view.folded().register(entity, AGREED.name()));
        if was != is {
            let held = keys::Agreed::of(was.into_iter().chain(is).map(|write| write.value));
            taken.extend(settle(&view, entity, &held)?);
        }
    }
    let ended = before.with(LINKS).into_iter();
    let ended = ended.filter(|entity| view.entity(*entity).is_none());
    type Left = (RelPath, Expect, Vec<toshokan::Raw>, Option<toshokan::Raw>);
    let left: Vec<Left> = ended
        .filter_map(|entity| {
            let held = before.entity(entity)?;
            let path = held.file()?.path;
            let listed = view.listed(&path).filter(|_| view.is_unbound(&path))?;
            let expect = Expect::Listed {
                len: listed.len,
                modified: listed.modified,
            };
            let links = before.folded().members(entity, LINKS.name());
            let agreed = before.folded().register(entity, AGREED.name()).pop();
            let agreed = agreed.map(|write| write.value);
            Some((path, expect, links, agreed))
        })
        .collect();
    let mut failed = Vec::new();
    if !taken.is_empty() {
        let built = library.intent(RELINK);
        let built = taken.into_iter().fold(built, Built::change);
        let made = built.as_final().commit().await;
        failed.extend(made.map(|made| changes.extend(made.changes)).err());
    }
    let adopts = !left.is_empty();
    let built = library.intent(RELINK);
    let built = left
        .into_iter()
        .fold(built, |built, (path, expect, links, agreed)| {
            let (built, entity) = built.create(|e| {
                e.adopt(&path, expect);
            });
            let links = links.into_iter();
            let built = links.fold(built, |built, link| built.add_stored(entity, LINKS, link));
            let key = AGREED.name().to_owned();
            let agreed = agreed.map(|value| FactChange::Set { entity, key, value });
            agreed.into_iter().fold(built, Built::change)
        });
    if adopts {
        let made = built.as_final().commit().await;
        failed.extend(made.map(|made| changes.extend(made.changes)).err());
    }
    let failed: Vec<String> = failed.iter().map(told).collect();
    failed.is_empty().then_some(()).ok_or(failed.join("; "))
}

/// What the history and other writers call the change that keeps links an undo left.
const RELINK: &str = "Link";

/// Where a write goes, what it expects to find there, and where a new file came from.
#[derive(Clone, Copy)]
struct To<'p> {
    path: &'p LibPath,
    expect: Expect,
    came: Option<Came>,
}

/// What a fill that failed found, kept to say why its write did not land.
type FillFailure = Rc<RefCell<Option<io::Error>>>;

/// `built` with the write of the file `to` names from `fill`: as the file of the
/// entity bound there, as a new entity's file where `to` says where it came from, or
/// as one no entity is bound to, unless `tags` are to go on it or it is `entitled`,
/// which makes it an entity's. With the entity it is the file of, if any.
fn save_part<'l, F: Fs + 'l>(
    built: Built<'l, F>,
    view: &View,
    at: &RelPath,
    to: To<'_>,
    fill: Fill,
    (tags, entitled): (&[String], bool),
) -> (Built<'l, F>, FillFailure, Option<toshokan::EntityId>) {
    let To { expect, came, .. } = to;
    let failed = Rc::new(RefCell::new(None));
    let source = || -> Box<dyn Filler<F> + 'l> {
        Box::new(Filling {
            fill,
            failed: failed.clone(),
        })
    };
    let entity = view
        .at(at)
        .map(|entity| entity.id())
        .or_else(|| missing_at(view, at));
    let (built, entity) = match (entity, came) {
        (Some(entity), _) => {
            let built = built.save_from(entity, at, source(), expect);
            let built = tags
                .iter()
                .fold(built, |built, name| built.add(entity, TAGS, name.clone()));
            (built, Some(entity))
        }
        (None, Some(came)) => {
            let source = source();
            let (built, made) = built.create(|e| {
                e.set(ORIGIN, came).save_from(at, source, expect);
                for name in tags {
                    e.add(TAGS, name.clone());
                }
            });
            (built, Some(made))
        }
        (None, None) if tags.is_empty() && !entitled => {
            (built.save_file_from(at, source(), expect), None)
        }
        (None, None) => {
            let source = source();
            let (built, made) = built.create(|e| {
                e.save_from(at, source, expect);
                for name in tags {
                    e.add(TAGS, name.clone());
                }
            });
            (built, Some(made))
        }
    };
    (built, failed, entity)
}

/// `built` with `library` naming under [`BUILT_FROM`] each of `wavs` once, and nothing
/// else. Members compare by the entity they name now, so of those that name a WAV of
/// `wavs` the first as stored stays, though the WAV was renamed since.
fn built_from<'l, F: Fs + 'l>(
    mut built: Built<'l, F>,
    view: &View,
    joins: &shown::Joins,
    library: toshokan::EntityId,
    wavs: &[Recording],
) -> Built<'l, F> {
    let now = |named: toshokan::EntityId| {
        let resolved = view.resolve(named).map(|to| joins.shown(to));
        resolved.unwrap_or(named)
    };
    let wanted: BTreeSet<_> = wavs.iter().map(|wav| now(wav.to)).collect();
    let mut kept = BTreeSet::new();
    let stored = view
        .folded()
        .members(library, BUILT_FROM.name())
        .into_iter();
    for raw in stored {
        let Ok(member) = raw.decode::<Recording>() else {
            continue;
        };
        let to = now(member.to);
        if !wanted.contains(&to) || !kept.insert(to) {
            built = built.remove_stored(library, BUILT_FROM, raw);
        }
    }
    for wav in wavs {
        if kept.insert(now(wav.to)) {
            built = built.add(library, BUILT_FROM, wav.clone());
        }
    }
    built
}

/// The file `key` names, as a failure to name it says.
fn shown_key(key: &Key) -> String {
    match key {
        Key::File(path) => format!("“{path}”"),
        Key::Entity(entity) => format!("the file of entity {entity}"),
    }
}

/// How one part of a batch is answered once the batch is committed: the event it
/// answers with.
struct Owed {
    /// The part of the batch it is of, in order.
    part: usize,
    failed: Option<FillFailure>,
    answer: Answering,
}

enum Answering {
    Saved {
        id: u64,
        path: LibPath,
        len: u64,
        crc: u32,
        identity: Option<toshokan::Identity>,
    },
    Rewritten {
        id: u64,
        path: LibPath,
    },
    Imported {
        id: u64,
        path: LibPath,
    },
    Moved {
        from: LibPath,
        to: LibPath,
    },
    BuiltFrom {
        id: u64,
    },
    /// Answered only where it did not land: what it was doing.
    Quiet(String),
}

impl Answering {
    /// The event that says the part did not land, because of `failure`.
    fn refused(self, failure: Failure) -> Option<Event> {
        Some(match self {
            Answering::Saved { id, path, .. } => Event::Saved {
                id,
                path,
                result: Err(failure),
            },
            Answering::Rewritten { id, path } => Event::Rewritten {
                id,
                path,
                result: Err(failure),
            },
            Answering::Imported { id, path } => Event::Imported {
                id,
                path,
                result: Err(failure),
            },
            Answering::Moved { from, to } => Event::Moved {
                from,
                to,
                result: Err(failure),
            },
            Answering::BuiltFrom { .. } => return None,
            Answering::Quiet(doing) => Event::Failed(format!("{doing}: {failure}")),
        })
    }

    /// The event that says the part landed, where the commit logged `files` as it left
    /// them; none for one answered only on failure.
    async fn landed<F: Fs>(self, fs: &F, files: &[FileFact]) -> Option<Event> {
        Some(match self {
            Answering::Saved {
                id,
                path,
                len,
                crc,
                identity,
            } => {
                let logged = relative(&path).and_then(|at| files.iter().find(|f| f.path == at));
                // A save logged with other contents, or not logged, is known by no time,
                // so the next look reads the file again.
                let stat = match logged.filter(|file| Some(file.identity) == identity) {
                    Some(file) => Stat {
                        len: file.len,
                        modified: file.modified,
                    },
                    None => Stat {
                        len,
                        modified: None,
                    },
                };
                let result = Ok(Fingerprint {
                    crc: Some(crc),
                    identity,
                    ..Fingerprint::unread(stat)
                });
                Event::Saved { id, path, result }
            }
            Answering::Rewritten { id, path } => {
                let result = landed(fs, &path).await;
                Event::Rewritten { id, path, result }
            }
            Answering::Imported { id, path } => {
                let result = landed(fs, &path).await;
                Event::Imported { id, path, result }
            }
            Answering::Moved { from, to } => Event::Moved {
                from,
                to,
                result: Ok(()),
            },
            Answering::BuiltFrom { id } => Event::BuiltFrom { id, result: Ok(()) },
            Answering::Quiet(_) => return None,
        })
    }
}

/// Commit the parts of one gesture as one intent, and answer each as it would be
/// answered alone: each by whether its file or folder landed. A part whose file could
/// not be read before anything was written is answered so, and the rest committed
/// without it. A tag on a file saved in the same batch goes on it as it is made.
async fn batch<F: Fs>(
    library: &mut Library<F>,
    label: &str,
    mut parts: Vec<Intent>,
    answer: &mut impl FnMut(Event),
) -> Option<toshokan::Committed> {
    loop {
        let retakes = parts.iter().any(Intent::retakes);
        let again = (parts.iter().any(Intent::reads) && !retakes).then(|| parts.clone());
        let tried = attempt(library, label, parts).await;
        let unread: BTreeSet<usize> = tried
            .owed
            .iter()
            .filter(|owed| {
                owed.failed
                    .as_ref()
                    .is_some_and(|failed| failed.borrow().is_some())
            })
            .map(|owed| owed.part)
            .collect();
        let retry = again.filter(|_| tried.changes.is_none() && !unread.is_empty());
        let Some(again) = retry else {
            return tried.answer(library.fs(), answer).await;
        };
        for owed in tried
            .owed
            .into_iter()
            .filter(|owed| unread.contains(&owed.part))
        {
            let filled = owed
                .failed
                .and_then(|failed| failed.take())
                .map(fill_failure);
            answer_some(
                answer,
                owed.answer
                    .refused(filled.unwrap_or(Failure::Io("not read".into()))),
            );
        }
        parts = again
            .into_iter()
            .enumerate()
            .filter(|(at, _)| !unread.contains(at))
            .map(|(_, part)| part)
            .collect();
    }
}

/// Commit the parts of one change, as [`take_in`] does where one takes in the list an
/// older drawbar kept, adding to `looked` what reading the library first found.
async fn gathered<F: Fs>(
    library: &mut Library<F>,
    label: &str,
    parts: Vec<Intent>,
    looked: &mut Vec<toshokan::report::Change>,
    answer: &mut impl FnMut(Event),
) -> Result<Option<toshokan::Committed>, String> {
    let hash = parts.iter().find_map(|part| match part {
        Intent::TakeIn { hash, .. } => Some(hash.clone()),
        _ => None,
    });
    match hash {
        Some(hash) => take_in(library, label, parts, hash, looked, answer).await,
        None => Ok(batch(library, label, parts, answer).await),
    }
}

/// The lock, in an install's own state, that a window holds while it takes in the list
/// an older drawbar kept, which is the install's, so that one window takes it in.
fn taking_in() -> RelPath {
    RelPath::new("taking-in.lock").expect("one component")
}

/// Commit the `parts` of the take-in of the list of hash `hash` holding [`taking_in`],
/// after reading what other writers logged since, which goes in `looked`. Where another
/// window holds the lock or left a take-in unfinished, or the library took the list in
/// already, nothing is tried, and [`Event::TakenInElsewhere`] says so.
async fn take_in<F: Fs>(
    library: &mut Library<F>,
    label: &str,
    parts: Vec<Intent>,
    hash: String,
    looked: &mut Vec<toshokan::report::Change>,
    answer: &mut impl FnMut(Event),
) -> Result<Option<toshokan::Committed>, String> {
    let lock = Io::Lock { name: taking_in() };
    match library.fs().perform(lock).await {
        Ok(Reply::Lock(Lock::Acquired)) => {}
        Ok(_) => {
            answer(Event::TakenInElsewhere);
            return Ok(None);
        }
        Err(e) => {
            let why = storage::failed(e);
            return Err(format!(
                "taking this window's hold on bringing in kept sounds: {why}"
            ));
        }
    }
    let committed = match library.refresh().await {
        Err(e) => Err(told(&e)),
        Ok(refreshed) => {
            // A take-in of this install's left open logs its fact once it is finished.
            let unfinished = refreshed
                .orphaned
                .iter()
                .any(|orphan| (orphan.ours || orphan.live) && orphan.label == label);
            looked.extend(refreshed.changes);
            match library.view().find(TAKEN_IN, &hash).is_empty() && !unfinished {
                true => Ok(batch(library, label, parts, answer).await),
                false => {
                    answer(Event::TakenInElsewhere);
                    Ok(None)
                }
            }
        }
    };
    let _ = library.fs().perform(Io::Unlock { name: taking_in() }).await;
    committed
}

/// One try at a batch: what each part is owed, and how the commit went.
struct Tried {
    owed: Vec<Owed>,
    refused: Vec<Event>,
    changes: Option<toshokan::Committed>,
    why: Option<Failure>,
}

impl Tried {
    /// Nothing tried, as a part of takes written all together, already answered in
    /// `refused`, was refused: every other part is answered as refused with it.
    fn none(parts: Vec<Intent>, answered: BTreeSet<usize>, mut refused: Vec<Event>) -> Tried {
        let others = parts
            .into_iter()
            .enumerate()
            .filter(|(at, _)| !answered.contains(at));
        for (_, part) in others {
            if let Intent::Retake { id, path, .. } = part {
                let result = Err(Failure::Io(super::WITH_ANOTHER.to_string()));
                refused.push(Event::Rewritten { id, path, result });
            }
        }
        Tried {
            owed: Vec::new(),
            refused,
            changes: None,
            why: None,
        }
    }

    /// Answer each part, and return what the commit changed.
    async fn answer<F: Fs>(
        self,
        fs: &F,
        answer: &mut impl FnMut(Event),
    ) -> Option<toshokan::Committed> {
        // A part of a change some other part of could not be filled was not written
        // for that.
        let unfilled = (self.owed.iter()).any(|owed| {
            owed.failed
                .as_ref()
                .is_some_and(|failed| failed.borrow().is_some())
        });
        let Tried {
            owed,
            refused,
            changes,
            why,
        } = self;
        // A take its file held already was not written where the write was refused.
        let failed = changes.is_none()
            && (unfilled
                || why.is_some()
                || (refused.iter())
                    .any(|event| matches!(event, Event::Rewritten { result: Err(_), .. })));
        for event in refused {
            match event {
                Event::Rewritten {
                    id,
                    path,
                    result: Ok(_),
                } if failed => answer(Event::Rewritten {
                    id,
                    path,
                    result: Err(Failure::Io(super::WITH_ANOTHER.to_string())),
                }),
                event => answer(event),
            }
        }
        for Owed {
            failed,
            answer: answering,
            ..
        } in owed
        {
            let event = match &changes {
                Some(committed) => answering.landed(fs, &committed.files).await,
                None => {
                    let filled = failed.and_then(|failed| failed.take()).map(fill_failure);
                    let failure = match (filled, unfilled) {
                        (Some(filled), _) => Some(filled),
                        (None, true) => Some(Failure::Io(super::WITH_ANOTHER.to_string())),
                        (None, false) => why.clone(),
                    };
                    answering.refused(failure.unwrap_or(Failure::Io("not made".to_string())))
                }
            };
            answer_some(answer, event);
        }
        changes
    }
}

async fn attempt<F: Fs>(library: &mut Library<F>, label: &str, parts: Vec<Intent>) -> Tried {
    let view = library.view();
    let saved: BTreeSet<LibPath> = parts
        .iter()
        .filter_map(|part| match part {
            Intent::Save { path, .. } | Intent::Import { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect();
    let mut tags: BTreeMap<LibPath, Vec<String>> = BTreeMap::new();
    for part in &parts {
        let Intent::Tag { files, name, .. } = part else {
            continue;
        };
        for key in files {
            if let Key::File(path) = key {
                if saved.contains(path) {
                    tags.entry(path.clone()).or_default().push(name.clone());
                }
            }
        }
    }
    let entitled: BTreeSet<LibPath> = parts
        .iter()
        .flat_map(|part| match part {
            Intent::BuiltFrom { library, wavs, .. } => {
                std::iter::once(library).chain(wavs).collect()
            }
            _ => Vec::new(),
        })
        .filter_map(|key| match key {
            Key::File(path) if saved.contains(path) => Some(path.clone()),
            _ => None,
        })
        .collect();
    let mut refused = Vec::new();
    let mut unchecked = BTreeSet::new();
    for (at, part) in parts.iter().enumerate() {
        if let Err(event) = checked(part, library.fs()).await {
            refused.push(*event);
            unchecked.insert(at);
        }
    }
    let together = parts.iter().any(Intent::retakes);
    let one_refused =
        (refused.iter()).any(|event| matches!(event, Event::Rewritten { result: Err(_), .. }));
    if together && one_refused {
        return Tried::none(parts, unchecked, refused);
    }
    let mut parting = Parting {
        built: Some(library.intent(label)),
        view: &view,
        tags: &tags,
        entitled: &entitled,
        made: BTreeMap::new(),
        unnamed: false,
        part: 0,
        owed: Vec::new(),
    };
    for (at, part) in parts.into_iter().enumerate() {
        if unchecked.contains(&at) {
            continue;
        }
        parting.part = at;
        if let Err(event) = parting.add(part) {
            refused.push(*event);
        }
    }
    let Parting {
        built,
        owed,
        unnamed,
        ..
    } = parting;
    if unnamed {
        return Tried {
            owed,
            refused,
            changes: None,
            why: Some(Failure::Moved),
        };
    }
    let built = built.expect("each part puts the intent back");
    let (changes, why) = match built.commit().await {
        Ok(committed) => (Some(committed), None),
        Err(e) => (None, Some(failure(e, None))),
    };
    Tried {
        owed,
        refused,
        changes,
        why,
    }
}

/// Look, before anything is built, at what `part` copies from the library: a copy of a
/// file no longer what the app knew of it is refused.
async fn checked<F: Fs>(part: &Intent, fs: &F) -> Result<(), Box<Event>> {
    if let Intent::Retake {
        id,
        path,
        take,
        known,
    } = part
    {
        return retake_checked(*id, path, take, known, fs).await;
    }
    let Intent::Import { id, path, from, .. } = part else {
        return Ok(());
    };
    let (Source::Library(source, known) | Source::Edited(source, known, _)) = from else {
        return Ok(());
    };
    if still(fs, source, known).await.unwrap_or(false) {
        return Ok(());
    }
    let answering = Answering::Imported {
        id: *id,
        path: path.clone(),
    };
    let changed = Failure::Io("the file it copies changed on disk".into());
    Err(Box::new(
        answering.refused(changed).expect("a copy answers"),
    ))
}

/// Look, before anything is built, at the WAV a take is written over: one that is no
/// longer the file the app knew is refused, and one that already marks and states what
/// the take does is answered as written, with nothing staged.
async fn retake_checked<F: Fs>(
    id: u64,
    path: &LibPath,
    take: &crate::document::wav::Take,
    known: &Fingerprint,
    fs: &F,
) -> Result<(), Box<Event>> {
    let answered = |result| {
        let path = path.clone();
        Err(Box::new(Event::Rewritten { id, path, result }))
    };
    if !still(fs, path, known).await.unwrap_or(false) {
        return answered(Err(Failure::Moved));
    }
    let Some(at) = relative(path) else {
        return Ok(());
    };
    let read = async |range: std::ops::Range<u64>| {
        let range = Range {
            offset: range.start,
            len: range.end - range.start,
        };
        storage::read(fs, Root::Folder, &at, range).await
    };
    match rewrite::changes(take, known.len, read).await {
        false => answered(landed(fs, path).await),
        true => Ok(()),
    }
}

fn answer_some(answer: &mut impl FnMut(Event), event: Option<Event>) {
    if let Some(event) = event {
        answer(event);
    }
}

/// One intent being built from the parts of a batch.
struct Parting<'l, 'v, F: Fs + 'l> {
    /// Taken while a part is built into it, and put back.
    built: Option<Built<'l, F>>,
    view: &'v View,
    tags: &'v BTreeMap<LibPath, Vec<String>>,
    /// The files saved that a part names as a piano library or a WAV it was built from,
    /// which are made an entity's.
    entitled: &'v BTreeSet<LibPath>,
    /// The entity of each file saved so far, where it has one.
    made: BTreeMap<LibPath, toshokan::EntityId>,
    /// Whether a part could not name every WAV a piano library was built from, which
    /// refuses the whole change.
    unnamed: bool,
    /// The part being built.
    part: usize,
    owed: Vec<Owed>,
}

impl<'l, F: Fs + 'l> Parting<'l, '_, F> {
    /// Build `part` into the intent, or say at once why it cannot be.
    fn add(&mut self, part: Intent) -> Result<(), Box<Event>> {
        let at = |path: &LibPath| relative(path).ok_or_else(|| no_path(path));
        match part {
            Intent::Save {
                id,
                path,
                bytes,
                expect,
                came,
            } => {
                let answering = Answering::Saved {
                    id,
                    len: bytes.len() as u64,
                    crc: drawbar_format::crc::crc32(&bytes),
                    identity: keys::identity_of_bytes(&path, &bytes),
                    path: path.clone(),
                };
                let to = To {
                    path: &path,
                    expect,
                    came,
                };
                self.save(to, Fill::Bytes(bytes), answering)
            }
            Intent::Rewrite {
                id,
                path,
                pieces,
                expect,
            } => {
                let answering = Answering::Rewritten {
                    id,
                    path: path.clone(),
                };
                let to = To {
                    path: &path,
                    expect,
                    came: None,
                };
                self.save(to, Fill::Edited(path.clone(), pieces), answering)
            }
            Intent::Retake {
                id,
                path,
                take,
                known,
            } => {
                let answering = Answering::Rewritten {
                    id,
                    path: path.clone(),
                };
                let to = To {
                    path: &path,
                    expect: known.expect(),
                    came: None,
                };
                self.save(to, Fill::Retaken(path.clone(), take, known), answering)
            }
            Intent::Import {
                id,
                path,
                from,
                expect,
                came,
            } => {
                let answering = Answering::Imported {
                    id,
                    path: path.clone(),
                };
                let fill = match from {
                    Source::Outside(from) => Fill::Outside(from),
                    Source::Part(part) => Fill::Part(part),
                    Source::Edited(source, known, pieces) => {
                        Fill::Library(source, known, Some(pieces))
                    }
                    Source::Library(source, known) => Fill::Library(source, known, None),
                };
                let to = To {
                    path: &path,
                    expect,
                    came,
                };
                self.save(to, fill, answering)
            }
            Intent::Move { moves } => {
                for moving in moves {
                    let answering = Answering::Moved {
                        from: moving.from.clone(),
                        to: moving.to.clone(),
                    };
                    let (from, to) = match (at(&moving.from), at(&moving.to)) {
                        (Ok(from), Ok(to)) => (from, to),
                        (Err(why), _) | (_, Err(why)) => {
                            let refused = answering.refused(Failure::Io(why));
                            return Err(Box::new(refused.expect("a move answers")));
                        }
                    };
                    let built = self.take();
                    self.built = Some(match self.view.at(&from).map(|entity| entity.id()) {
                        Some(entity) => built.rename(entity, &to, moving.expect),
                        None => built.rename_file(&from, &to, moving.expect),
                    });
                    self.owe(None, answering);
                }
                Ok(())
            }
            Intent::MoveFolder { from, to } => {
                let answering = Answering::Moved {
                    from: from.clone(),
                    to: to.clone(),
                };
                let (from, to) = match (at(&from), at(&to)) {
                    (Ok(from), Ok(to)) => (from, to),
                    (Err(why), _) | (_, Err(why)) => {
                        return Err(Box::new(
                            answering.refused(Failure::Io(why)).expect("a move answers"),
                        ));
                    }
                };
                self.built = Some(self.take().move_tree(&from, &to));
                self.owe(None, answering);
                Ok(())
            }
            Intent::Delete { files } => {
                for (path, expect) in files {
                    let doing = Answering::Quiet(format!("deleting {path}"));
                    let at = at(&path).map_err(|why| {
                        Box::new(Event::Failed(format!("deleting {path}: {why}")))
                    })?;
                    let built = self.take();
                    self.built = Some(match self.view.at(&at).map(|entity| entity.id()) {
                        Some(entity) => built.trash(entity, expect).delete(entity),
                        None => built.trash_file(&at, expect),
                    });
                    self.owe(None, doing);
                }
                Ok(())
            }
            Intent::MakeDir { path } => {
                let at = at(&path)
                    .map_err(|why| Box::new(Event::Failed(format!("making {path}: {why}"))))?;
                self.built = Some(self.take().make_dir(&at));
                let doing = Answering::Quiet(format!("making {path}"));
                self.owe(None, doing);
                Ok(())
            }
            Intent::RemoveDir { path } => {
                let at = at(&path)
                    .map_err(|why| Box::new(Event::Failed(format!("removing {path}: {why}"))))?;
                self.built = Some(self.take().remove_dir(&at));
                let doing = Answering::Quiet(format!("removing {path}"));
                self.owe(None, doing);
                Ok(())
            }
            Intent::Tag { files, name, make } => {
                // A file this batch saves wears the tag as it is made.
                let rest: Vec<Key> = files
                    .into_iter()
                    .filter(|key| !matches!(key, Key::File(path) if self.tags.contains_key(path)))
                    .collect();
                let taggable = |key: &Key| match key {
                    Key::Entity(_) => true,
                    Key::File(path) => relative(path).is_some_and(|at| {
                        self.view.at(&at).is_some() || self.view.listed(&at).is_some()
                    }),
                };
                if let Some(Key::File(path)) = rest.iter().find(|key| !taggable(key)) {
                    return Err(Box::new(Event::Failed(format!(
                        "tagging {path}: it is not listed"
                    ))));
                }
                let built = tag(self.take(), self.view, &rest, &name)
                    .expect("every file it tags is listed");
                self.built = Some(match make {
                    true => list_tag(built, self.view, name.clone()),
                    false => built,
                });
                let doing = Answering::Quiet(format!("tagging with “{name}”"));
                self.owe(None, doing);
                Ok(())
            }
            Intent::BuiltFrom { id, library, wavs } => {
                let joins = shown::Joins::of(self.view);
                let found = self.naming(&joins, &library, &wavs);
                let (library, found) = found.map_err(|unnamed| {
                    self.unnamed = true;
                    Box::new(Event::BuiltFrom {
                        id,
                        result: Err(unnamed),
                    })
                })?;
                let mut built = self.take();
                let mut recordings = Vec::new();
                for (wav, name) in found {
                    let (next, to) = made(built, wav);
                    built = next;
                    recordings.push(Recording { to, name });
                }
                let (built, library) = made(built, library);
                let built = built_from(built, self.view, &joins, library, &recordings);
                self.built = Some(built);
                self.owe(None, Answering::BuiltFrom { id });
                Ok(())
            }
            Intent::TakeIn { tags, hash } => {
                let names = tags.into_iter().map(|name| (TAG_NAMES, name));
                let values = names.chain([(TAKEN_IN, hash)]).collect();
                self.built = Some(on_list(self.take(), self.view, values));
                self.owe(None, Answering::Quiet(super::TAKE_IN.to_lowercase()));
                Ok(())
            }
            other => Err(Box::new(Event::Failed(format!(
                "{} cannot be made with other changes",
                other.label()
            )))),
        }
    }

    fn save(&mut self, to: To<'_>, fill: Fill, answering: Answering) -> Result<(), Box<Event>> {
        let Some(at) = relative(to.path) else {
            let failure = Failure::Io(no_path(to.path));
            return Err(Box::new(
                answering.refused(failure).expect("a write answers"),
            ));
        };
        let tags = self.tags.get(to.path).map_or(&[][..], Vec::as_slice);
        let entitled = self.entitled.contains(to.path);
        let built = self.take();
        let (built, failed, entity) = save_part(built, self.view, &at, to, fill, (tags, entitled));
        if let Some(entity) = entity {
            self.made.insert(to.path.clone(), entity);
        }
        self.built = Some(built);
        self.owe(Some(failed), answering);
        Ok(())
    }

    fn take(&mut self) -> Built<'l, F> {
        self.built.take().expect("each part puts the intent back")
    }

    /// What gives the file `key` names its entity: one this batch saved it with, the
    /// entity an entity named shows as now, or [`holder`]'s.
    fn holder(&self, key: &Key, joins: &shown::Joins) -> Result<Holder, String> {
        match key {
            Key::File(path) => match self.made.get(path) {
                Some(entity) => Ok(Holder::Entity(*entity)),
                None => holder(self.view, key),
            },
            Key::Entity(entity) => {
                let now = self.view.resolve(*entity).ok_or(GONE)?;
                Ok(Holder::Entity(joins.shown(now)))
            }
        }
    }

    /// What gives `library` and each of `wavs` its entity, each WAV with its name, or
    /// what cannot be named and why.
    fn naming(
        &self,
        joins: &shown::Joins,
        library: &Key,
        wavs: &[Key],
    ) -> Result<(Holder, Vec<(Holder, String)>), super::Unnamed> {
        let unnamed = |wavs: Vec<Key>, why: Vec<String>| super::Unnamed {
            wavs,
            why: why.join("; "),
        };
        let named = |key: &Key| {
            let held = self.holder(key, joins);
            held.map_err(|why| format!("{}: {why}", shown_key(key)))
        };
        let library = named(library).map_err(|why| unnamed(Vec::new(), vec![why]))?;
        if let Holder::Entity(entity) = library {
            if joins.goes(entity) || joins.holders(entity).len() > 1 {
                return Err(unnamed(Vec::new(), vec![UNJOINED.to_string()]));
            }
        }
        let (mut found, mut missed, mut why) = (Vec::new(), Vec::new(), Vec::new());
        for key in BTreeSet::from_iter(wavs) {
            match named(key) {
                Ok(wav) => {
                    let name = self.name_of(&wav);
                    found.push((wav, name));
                }
                Err(not) => {
                    missed.push(key.clone());
                    why.push(not);
                }
            }
        }
        match missed.is_empty() {
            true => Ok((library, found)),
            false => Err(unnamed(missed, why)),
        }
    }

    /// The name of the file `holder` gives an entity, as it is now.
    fn name_of(&self, holder: &Holder) -> String {
        let path = match holder {
            Holder::Adopt(at, _) => Some(at.clone()),
            Holder::Entity(entity) => {
                let saved = self.made.iter().find(|(_, made)| *made == entity);
                let saved = saved.and_then(|(path, _)| relative(path));
                let file = || Some(self.view.entity(*entity)?.file()?.path);
                saved.or_else(file)
            }
        };
        let name = path.as_ref().and_then(RelPath::name);
        name.unwrap_or_default().to_string()
    }

    fn owe(&mut self, failed: Option<FillFailure>, answer: Answering) {
        let part = self.part;
        self.owed.push(Owed {
            part,
            failed,
            answer,
        });
    }
}

/// Whether the library file at `path` still holds what `known` says: its stat has not
/// moved, or its identity is the one known.
async fn still<F: Fs>(fs: &F, path: &LibPath, known: &Fingerprint) -> io::Result<bool> {
    let at = relative(path).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let stat = storage::stat(fs, &at).await?;
    holds(&at, known, stat, async |range| {
        storage::read(fs, Root::Folder, &at, range).await
    })
    .await
}

/// Whether the library file at `at`, found as `stat`, holds what `known` says: `stat`
/// is the one known, or the identity `read` finds is.
async fn holds(
    at: &RelPath,
    known: &Fingerprint,
    stat: Option<Stat>,
    read: impl AsyncFnMut(Range) -> io::Result<Vec<u8>>,
) -> io::Result<bool> {
    let Some(stat) = stat else {
        return Ok(false);
    };
    if stat == known.stat() {
        return Ok(true);
    }
    let Some(identity) = known.identity else {
        return Ok(false);
    };
    Ok(storage::identity(at, stat.len, read).await? == identity)
}

/// Why a change is refused that is too large for the library to log as one.
const TOO_LARGE: &str = "it is too large a change to make at once; change fewer files at a time";

/// What failed to fill a file, or why toshokan refused the change, as the app tells it.
fn failure(e: Error, filled: Option<io::Error>) -> Failure {
    if let Some(e) = filled {
        return fill_failure(e);
    }
    match e {
        Error::Refused(Refusal::Changed(_) | Refusal::Directory(_)) => Failure::Moved,
        e => Failure::Io(told(&e)),
    }
}

/// Why a fill that failed did not land.
fn fill_failure(e: io::Error) -> Failure {
    match rewrite::is_changed(&e) {
        true => Failure::Moved,
        false => Failure::Io(storage::said(&e)),
    }
}

/// The entity whose file is missing from `path`: one whose file a save writes back.
fn missing_at(view: &View, path: &RelPath) -> Option<toshokan::EntityId> {
    let mut entities = view.entities().into_iter();
    let missing = entities.find(|entity| {
        entity
            .file()
            .is_some_and(|file| file.path == *path && file.state == toshokan::FileState::Missing)
    });
    missing.map(|entity| entity.id())
}

/// The file just written at `path`, as a listing finds it, with nothing read: the
/// backend, which reads files, looks at what it holds.
async fn landed<F: Fs>(fs: &F, path: &LibPath) -> Result<Found, Failure> {
    Ok(Found::unread(path.clone(), stat_at(fs, path).await?))
}

async fn stat_at<F: Fs>(fs: &F, path: &LibPath) -> Result<Stat, Failure> {
    let gone = || Failure::Io("the file was gone as soon as it was written".into());
    let at = relative(path).ok_or_else(|| Failure::Io(no_path(path)))?;
    let stat = storage::stat(fs, &at).await.map_err(|_| gone())?;
    stat.ok_or_else(gone)
}

/// What a file toshokan stages is filled from.
enum Fill {
    Bytes(Vec<u8>),
    /// A file outside the library, never held whole.
    Outside(super::Outside),
    /// Some bytes of a file outside the library, which must have their CRC.
    Part(Part),
    /// The library's own file at this path, as the app knew it, read by range and never
    /// held whole: as it is, or as an edit's pieces make it. It fails where the file
    /// changed while it was read.
    Library(LibPath, Fingerprint, Option<Arc<Pieces>>),
    /// The file an edit makes of a piano or sample instrument resting in the library at
    /// this path, which it replaces, read by range and never held whole.
    Edited(LibPath, Arc<Pieces>),
    /// The file a take makes of the WAV at this path, which it replaces, read by range
    /// and never held whole. It fails where the file is not the one known.
    Retaken(LibPath, crate::document::wav::Take, Fingerprint),
}

/// A [`Fill`] as toshokan takes it. What failed is kept in `failed`, since toshokan
/// carries only its text.
struct Filling {
    fill: Fill,
    failed: FillFailure,
}

impl<F: Fs> Filler<F> for Filling {
    fn fill<'s>(self: Box<Self>, staging: Staging<'s, F>) -> Filled<'s>
    where
        Self: 's,
    {
        Box::pin(async move {
            let Filling { fill, failed } = *self;
            fill.into(&staging).await.map_err(|e| {
                let why = IoError::Other(e.to_string());
                *failed.borrow_mut() = Some(e);
                why
            })
        })
    }
}

impl Fill {
    async fn into<F: Fs>(self, staging: &Staging<'_, F>) -> io::Result<()> {
        let put = async |at: u64, bytes: Vec<u8>| {
            staging
                .write(at, bytes)
                .await
                .map_err(|e| io::Error::other(e.to_string()))
        };
        match self {
            Fill::Bytes(bytes) => put(0, bytes).await,
            Fill::Outside(from) => {
                let mut source = super::outside_source(&from)?;
                let len = drawbar_usb::FileSource::len(&source);
                copy(&mut source, 0..len, put).await.map(drop)
            }
            Fill::Part(part) => {
                let mut source = super::outside_source(&part.from)?;
                let crc = copy(&mut source, part.bytes.clone(), put).await?;
                match crc == part.crc32 {
                    true => Ok(()),
                    false => Err(part.mismatch()),
                }
            }
            Fill::Library(from, known, pieces) => {
                let from = relative(&from).ok_or_else(|| io::Error::other(no_path(&from)))?;
                let read =
                    async |range: Range| staging.read(&from, range).await.map_err(storage::failed);
                match pieces {
                    Some(pieces) => rewrite::stream(&pieces, by_range(read), put).await?,
                    None => whole(known.len, read, put).await?,
                }
                let stat = staging.stat(&from).await.map_err(storage::failed)?;
                match holds(&from, &known, storage::file(stat), read).await? {
                    true => Ok(()),
                    false => Err(rewrite::changed(
                        "the file it copies changed on disk".into(),
                    )),
                }
            }
            Fill::Edited(from, pieces) => {
                let from = relative(&from).ok_or_else(|| io::Error::other(no_path(&from)))?;
                let read =
                    async |range: Range| staging.read(&from, range).await.map_err(storage::failed);
                rewrite::stream(&pieces, by_range(read), put).await
            }
            Fill::Retaken(from, take, known) => {
                let from = relative(&from).ok_or_else(|| io::Error::other(no_path(&from)))?;
                let read =
                    async |range: Range| staging.read(&from, range).await.map_err(storage::failed);
                let still = async || {
                    let stat = staging.stat(&from).await.map_err(storage::failed)?;
                    match holds(&from, &known, storage::file(stat), read).await? {
                        true => Ok(()),
                        false => Err(rewrite::changed("it changed on disk".into())),
                    }
                };
                still().await?;
                rewrite::retake(&take, known.len, by_range(read), put).await?;
                still().await
            }
        }
    }
}

/// `read` taking a range of offsets.
fn by_range(
    mut read: impl AsyncFnMut(Range) -> io::Result<Vec<u8>>,
) -> impl AsyncFnMut(std::ops::Range<u64>) -> io::Result<Vec<u8>> {
    async move |range: std::ops::Range<u64>| {
        let range = Range {
            offset: range.start,
            len: range.end - range.start,
        };
        read(range).await
    }
}

/// Copy the first `len` bytes `read` finds through `put` a chunk at a time. A source
/// shorter than `len` fails the copy.
async fn whole(
    len: u64,
    mut read: impl AsyncFnMut(Range) -> io::Result<Vec<u8>>,
    mut put: impl AsyncFnMut(u64, Vec<u8>) -> io::Result<()>,
) -> io::Result<()> {
    let mut at = 0;
    while at < len {
        let chunk = CHUNK.min(len - at);
        let bytes = read(Range {
            offset: at,
            len: chunk,
        })
        .await?;
        if bytes.len() as u64 != chunk {
            return Err(rewrite::changed(
                "the file it copies changed on disk".into(),
            ));
        }
        put(at, bytes).await?;
        at += chunk;
    }
    Ok(())
}

/// Copy `range` of `from` through `put` a chunk at a time, from offset 0, and return
/// its CRC-32. A source shorter than the range fails the copy.
async fn copy(
    from: &mut impl drawbar_usb::FileSource,
    range: std::ops::Range<u64>,
    mut put: impl AsyncFnMut(u64, Vec<u8>) -> io::Result<()>,
) -> io::Result<u32> {
    let mut crc = drawbar_format::crc::Crc32Stream::new();
    let mut at = range.start;
    while at < range.end {
        let len = CHUNK.min(range.end - at);
        let mut chunk = vec![0; len as usize];
        from.read_at(at, &mut chunk).await?;
        crc.update(&chunk);
        put(at - range.start, chunk).await?;
        at += len;
    }
    Ok(crc.value())
}

fn committed_view<F: Fs>(
    library: &Library<F>,
    shown: &mut Option<shown::Seen>,
    changes: Vec<toshokan::report::Change>,
) -> Viewed {
    Viewed {
        shown: show(shown, library.view()),
        dirs: None,
        changes,
        moves: Vec::new(),
        followed: None,
        unlisted: None,
        unfinished: None,
        kept: kept(library),
        retired: false,
        left: Vec::new(),
        finishing: shown_paths(&library.finishing()),
        ambiguous: Vec::new(),
        joined: Vec::new(),
    }
}

/// One change Kept apart lists, and whether taking it makes it on the library's own
/// record of a file rather than taking it from the run.
struct Listed {
    change: ItemChange,
    onto: bool,
}

/// The changes of `item` as Kept apart lists them, each one taking it can make. A
/// change to an entity the library does not show is listed where the item makes the
/// entity, or as one to the entity the library binds the entity's file to, which a kept
/// item names. Moved there, it is listed only while it would change that entity, and
/// making or placing the item's entity is not listed. A change to an entity nothing can
/// make is not listed. A gap, which waits for the history it follows, lists its changes
/// as they are, and so does a forgotten basis, which only a take of its run settles. A
/// change under [`AGREED`] is listed as one that cannot be taken: taken, it would replace
/// what every link of the file has agreed on since. A gap, which cannot be dismissed,
/// does not list it. Where only a take settles it, it is listed as the change to what
/// its entity holds there already.
fn listed(item: &Item, view: &View) -> Vec<Listed> {
    let kept = view.items().iter().flat_map(|item| &item.changes);
    let files = kept.filter_map(|change| match &change.change {
        Some(FactChange::File { entity, file }) => Some((*entity, &file.path)),
        _ => None,
    });
    let held = files.filter(|(made, _)| view.entity(*made).is_none());
    let held = held.filter_map(|(made, path)| Some((made, view.at(path)?.id())));
    let onto: BTreeMap<toshokan::EntityId, toshokan::EntityId> = held.collect();
    let made: BTreeSet<toshokan::EntityId> = item
        .changes
        .iter()
        .filter(|change| change.what == What::Created)
        .map(|change| change.entity)
        .collect();
    let listed = item.changes.iter().filter_map(|change| {
        let own = || Listed {
            change: change.clone(),
            onto: false,
        };
        if item.kind == ItemKind::Gap || change.forgotten || view.entity(change.entity).is_some() {
            return Some(own());
        }
        let Some(to) = onto.get(&change.entity) else {
            return made.contains(&change.entity).then(own);
        };
        let moved = field_onto(change.change.as_ref()?, *to)?;
        if changes_nothing(&moved, view) {
            return None;
        }
        let change = ItemChange {
            entity: *to,
            what: change.what.clone(),
            change: Some(moved),
            forgotten: false,
        };
        Some(Listed { change, onto: true })
    });
    let agreed = What::Field(AGREED.name().to_owned());
    let untaken = listed.map(|mut listed| {
        let change = &mut listed.change;
        if change.what == agreed {
            let held = shown::agreed(view, &[change.entity]).stored();
            let value = toshokan::Raw::of(&held).ok().filter(|_| change.forgotten);
            let (entity, key) = (change.entity, AGREED.name().to_owned());
            change.change = value.map(|value| FactChange::Set { entity, key, value });
        }
        listed
    });
    let waits = item.kind == ItemKind::Gap;
    let settled = untaken.filter(|Listed { change, .. }| {
        !(waits && change.what == agreed && change.change.is_none())
    });
    settled.collect()
}

/// `change` made to the same field of `to`; `None` where it makes, ends or places an
/// entity rather than changing a field.
fn field_onto(change: &FactChange, to: toshokan::EntityId) -> Option<FactChange> {
    Some(match change.clone() {
        FactChange::Set { key, value, .. } => FactChange::Set {
            entity: to,
            key,
            value,
        },
        FactChange::Clear { key, .. } => FactChange::Clear { entity: to, key },
        FactChange::Add { key, value, .. } => FactChange::Add {
            entity: to,
            key,
            value,
        },
        FactChange::Remove { key, value, .. } => FactChange::Remove {
            entity: to,
            key,
            value,
        },
        FactChange::Delete { .. } | FactChange::Revive { .. } | FactChange::File { .. } => {
            return None
        }
    })
}

/// What of `writer`'s trash to keep, where emptying it would remove anything: the items
/// `reached` says this session's undo needs, newest first within `room` bytes. The items
/// of another writer of this install stay as they are, since only a writer empties its
/// own trash.
fn keeping(
    held: &[TrashItem],
    writer: WriterId,
    reached: impl Fn(&EntryHash) -> bool,
    room: u64,
) -> Option<BTreeSet<Nonce>> {
    let held: Vec<&TrashItem> = held.iter().filter(|item| item.writer == writer).collect();
    let mut room = room;
    let kept: BTreeSet<Nonce> = held
        .iter()
        .rev()
        .filter(|item| reached(&item.by))
        .take_while(|item| {
            let fits = item.len <= room;
            room = room.saturating_sub(item.len);
            fits
        })
        .map(|item| item.item)
        .collect();
    (!held.iter().all(|item| kept.contains(&item.item))).then_some(kept)
}

/// Whether making `change` would leave the field it changes as `view` shows it.
fn changes_nothing(change: &FactChange, view: &View) -> bool {
    let folded = view.folded();
    match change {
        FactChange::Add { entity, key, value } => folded.members(*entity, key).contains(value),
        FactChange::Remove { entity, key, value } => !folded.members(*entity, key).contains(value),
        FactChange::Set { entity, key, value } => {
            let writes = folded.register(*entity, key);
            !writes.is_empty() && writes.iter().all(|write| write.value == *value)
        }
        FactChange::Clear { entity, key } => folded.register(*entity, key).is_empty(),
        FactChange::Delete { .. } | FactChange::Revive { .. } | FactChange::File { .. } => false,
    }
}

/// The changes of `listed` that `named` names and can be taken, or all that can where it
/// names none, each once, and whether each is made on the library's own record. A tag
/// taken brings its entry in the library's list of tags where the run added it there
/// too, and a change taken to an entity the run made brings its making and its file.
fn taking(listed: &[Listed], named: &[KeptKey]) -> Vec<(FactChange, bool)> {
    let picked: Vec<&Listed> = listed
        .iter()
        .filter(|listed| {
            let change = &listed.change;
            let does = change.change.as_ref().map(super::KeptDo::of);
            let named =
                named.is_empty() || named.contains(&(change.entity, change.what.clone(), does));
            named && change.change.is_some()
        })
        .collect();
    let gained = |tag: &toshokan::Raw| {
        picked.iter().any(|taken| {
            matches!(&taken.change.change, Some(FactChange::Add { key, value, .. })
                if key == TAGS.name() && value == tag)
        })
    };
    let tag_list = listed.iter().filter(|listed| {
        matches!(&listed.change.change, Some(FactChange::Add { key, value, .. })
            if key == TAG_NAMES.name() && gained(value))
    });
    let taken: Vec<&Listed> = picked.iter().copied().chain(tag_list).collect();
    let made = |entity| {
        let mut changes = listed.iter().map(|listed| &listed.change);
        changes.any(|change| change.entity == entity && change.what == What::Created)
    };
    let (made, taken) = (&made, &taken);
    let along = |what: What| {
        listed.iter().filter(move |listed| {
            let change = &listed.change;
            change.what == what
                && made(change.entity)
                && taken
                    .iter()
                    .any(|taken| taken.change.entity == change.entity)
        })
    };
    let all = along(What::Created)
        .chain(along(What::File))
        .chain(taken.iter().copied());
    let mut takes: Vec<(FactChange, bool)> = Vec::new();
    for listed in all {
        let Some(change) = &listed.change.change else {
            continue;
        };
        if !takes.iter().any(|(taken, _)| taken == change) {
            takes.push((change.clone(), listed.onto));
        }
    }
    takes
}

/// Why the library did not do what was asked, in the user's words: a file by its path
/// in the library, never an id, a record of drawbar's own, or a name of toshokan's.
fn told(e: &Error) -> String {
    match e {
        Error::Io { root, path, error } => format!("{}: {error}", place(*root, path)),
        Error::InvalidPath { path, reason } => {
            format!("“{path}” cannot be a name in the library: {reason}")
        }
        // Why is said once, when the library opens or turns read-only.
        Error::ReadOnly(_) => "the library is read-only".to_string(),
        Error::Refused(refusal) => refused(refusal),
        Error::Rekey { .. } => "this drawbar's history of the library went on elsewhere too, \
                                so it starts one of its own; try again"
            .to_string(),
        Error::InvalidId { .. } => "drawbar found a record of its own it cannot read".to_string(),
        Error::DuplicateKey { .. } | Error::InvalidKey { .. } => FAULT.to_string(),
    }
}

/// What a refusal only a fault in drawbar itself can cause says.
const FAULT: &str = "drawbar has a fault that stops it making the change; please report it";

/// What `path` in `root` is, in the user's words.
fn place(root: Root, path: &RelPath) -> String {
    match root {
        Root::Folder if !keys::layout().owns(path) => format!("“{path}”"),
        Root::Folder => "drawbar's records in the library folder".to_string(),
        Root::Local => "drawbar's own data on this computer".to_string(),
    }
}

/// Why nothing may be written, in the user's words, and how to put it right where
/// they can.
fn read_only(why: &Why) -> String {
    match why {
        Why::NewerOwnHistory { .. } => {
            "a newer drawbar changed it from this computer; update drawbar to change it".to_string()
        }
        Why::NewerLayout { .. } => {
            "a newer drawbar keeps it in a newer way; update drawbar to change it".to_string()
        }
        Why::FolderNotWritable => "the library folder cannot be written".to_string(),
        Why::ClockExhausted => {
            "this computer's clock reads a time drawbar cannot record".to_string()
        }
        Why::NotDurable => "the library folder cannot make sure a change is kept; move the \
                            library to a folder on a local disk to change it"
            .to_string(),
        Why::Unfinished { label, path, error } => unfinished(label, path, error),
    }
}

/// Why drawbar could not finish the change `label` at `path`, and what to do.
fn unfinished(label: &str, path: &RelPath, error: &IoError) -> String {
    let unfinished = format!("drawbar could not finish “{label}”");
    let again = format!("then open it again from File ▸ {}", crate::menu::RECENT);
    match error {
        IoError::AlreadyExists
        | IoError::IsDirectory
        | IoError::NotDirectory
        | IoError::NotEmpty => {
            format!("something is in the way at {path}, so {unfinished}: move it, {again}")
        }
        IoError::NoSpace => format!("the disk is full, so {unfinished}: make room, {again}"),
        IoError::Denied => format!("{path} may not be written, so {unfinished}: allow it, {again}"),
        error => format!("{unfinished} at {path} ({error}): {again}"),
    }
}

/// Why a change was refused before anything was written, in the user's words.
fn refused(refusal: &Refusal) -> String {
    use toshokan::{Invalid, Unbindable};
    match refusal {
        Refusal::Changed(mismatch) => format!("“{}” is not as drawbar last saw it", mismatch.path),
        Refusal::Directory(path) => format!("“{path}” is a folder"),
        Refusal::ChangedSince { .. } => "it has changed since".to_string(),
        Refusal::Nothing => "there is nothing to do".to_string(),
        Refusal::Emptied => "drawbar no longer keeps what undoing it needs".to_string(),
        Refusal::Unsupported(capability) => {
            use toshokan::io::Capability;
            match capability {
                Capability::RenameDir => "the library folder cannot rename a folder",
                Capability::RenameFile => "the library folder cannot rename a file",
                Capability::Append => "the library folder cannot add to a file",
                Capability::Fsync => "the library folder cannot make sure a change is kept",
            }
            .to_string()
        }
        Refusal::Gone(path) => format!("what was to go at “{path}” is gone"),
        Refusal::SnapshotTooLong => {
            "the library's history is too long to fold into one record".to_string()
        }
        Refusal::Invalid(Invalid::Unbindable { path, why, .. }) => {
            let why = match why {
                Unbindable::Absent => "no file is there",
                Unbindable::Changed => "the file there holds something else now",
                Unbindable::Unscanned => "drawbar has not looked at it yet",
                Unbindable::Bound(_) => "it is another asset's file",
            };
            format!("the file at {path} cannot be taken: {why}")
        }
        Refusal::Invalid(Invalid::NoEntity(_)) => GONE.to_string(),
        Refusal::Invalid(Invalid::NoFile(_)) => "it has no file".to_string(),
        Refusal::Invalid(Invalid::Bound(path)) => format!("“{path}” is another asset's file"),
        Refusal::Invalid(Invalid::ReservedPath(path)) => format!("“{path}” is drawbar's own"),
        Refusal::Invalid(Invalid::NotEmpty(path)) => format!("“{path}” holds files"),
        Refusal::Invalid(Invalid::TooLong) => TOO_LARGE.to_string(),
        Refusal::Invalid(Invalid::Empty) => "it changes nothing".to_string(),
        Refusal::Invalid(Invalid::Overlapping(path)) => {
            format!("two parts of the change are at “{path}”")
        }
        Refusal::Invalid(
            Invalid::UndeclaredKey(_) | Invalid::Unencodable { .. } | Invalid::JoinedIntoItself(_),
        ) => FAULT.to_string(),
    }
}

/// What the library keeps apart, as its view shows it.
fn kept<F: Fs>(library: &Library<F>) -> Vec<super::KeptApart> {
    let view = library.view();
    let items = view.items().iter().map(|item| Item {
        changes: listed(item, &view)
            .into_iter()
            .map(|listed| listed.change)
            .collect(),
        ..item.clone()
    });
    let dismissible = |item: &Item| item.kind == ItemKind::Run && item.entries > 0;
    let items = items.filter(|item| dismissible(item) || !item.changes.is_empty());
    items.map(|item| super::KeptApart::of(&item)).collect()
}

/// What the answer to a scan shows, with every folder where it scanned every file.
fn viewed<F: Fs>(
    library: &Library<F>,
    shown: Change,
    refreshed: Refreshed,
    unfinishable: Vec<Leftover>,
) -> Viewed {
    let moves = refreshed.scan.moved.iter().filter_map(|moved| {
        let from = LibPath::parse(moved.from.as_str())?;
        Some((from, LibPath::parse(moved.to.as_str())?))
    });
    let unlisted = refreshed.unlisted.iter();
    let unlisted = unlisted.filter_map(|dir| LibPath::parse(dir.as_str()));
    let theirs = refreshed.orphaned.into_iter().filter(|orphan| !orphan.ours);
    let theirs = theirs.map(|orphan| Leftover {
        orphan,
        unfinishable: None,
    });
    let dirs = refreshed.dirs.map(|dirs| {
        let shown = dirs.iter().filter_map(|dir| LibPath::parse(dir.as_str()));
        shown.collect::<Vec<_>>()
    });
    Viewed {
        shown,
        unlisted: dirs.is_some().then(|| unlisted.collect()),
        dirs,
        moves: moves.collect(),
        changes: refreshed.changes,
        followed: None,
        unfinished: Some(theirs.chain(unfinishable).collect()),
        kept: kept(library),
        retired: refreshed.retired.is_some(),
        left: Vec::new(),
        finishing: shown_paths(&library.finishing()),
        ambiguous: Vec::new(),
        joined: Vec::new(),
    }
}

/// What `view` changed of what the app was last `shown`: everything where it was shown
/// nothing yet.
fn show(shown: &mut Option<shown::Seen>, view: View) -> Change {
    let (seen, change) = shown::Seen::next(view, shown.take());
    *shown = Some(seen);
    change
}

fn relative(path: &LibPath) -> Option<RelPath> {
    RelPath::new(path.as_str()).ok()
}

fn no_path(path: &LibPath) -> String {
    format!("{path} is no library path")
}

/// Every folder below the root drawbar lists, in path order: none whose name starts with
/// a dot, none reached through a link, and none past [`MOST_ENTRIES`] entries. `None`
/// where a folder could not be listed.
async fn folders<F: Fs>(fs: &F) -> Option<Vec<LibPath>> {
    let mut found = Vec::new();
    let mut waiting = VecDeque::from([RelPath::ROOT]);
    let mut looked = 0;
    while let Some(dir) = waiting.pop_front() {
        let entries = storage::list(fs, Root::Folder, &dir).await.ok()?;
        for (name, meta) in entries {
            looked += 1;
            if looked > MOST_ENTRIES {
                break;
            }
            if meta.kind != Kind::Directory || name.starts_with('.') {
                continue;
            }
            let Ok(at) = dir.join(&name) else {
                continue;
            };
            if let Some(path) = LibPath::parse(at.as_str()) {
                found.push(path);
                waiting.push_back(at);
            }
        }
    }
    found.sort();
    Some(found)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::sync::atomic::Ordering;

    use toshokan::env::SystemClock;

    use super::super::counted::{Counted, Signs};
    use super::super::native::{self, Blocking};
    use super::super::Moving;
    use super::*;
    use crate::ondisk::OnDisk;
    use crate::rewrite::Rewrite;
    use crate::testing::Temp;

    type Keeper = super::Keeper<Counted<Blocking>>;

    /// A keeper of the library in `root`, open, telling the time by `clock`.
    fn keeper_at(root: &Temp, clock: Box<dyn toshokan::Clock>) -> Keeper {
        let mut keeper = native::keeper(&root.0, &root.local(), Arc::default(), clock);
        let opened = keeper.run_one(Cmd::Open);
        assert!(matches!(opened[..], [Event::Opened(Ok(_))]), "{opened:?}");
        let listed = keeper.run_one(Cmd::Rescan);
        assert!(matches!(listed[..], [Event::Scanned(Ok(_))]), "{listed:?}");
        keeper
    }

    fn keeper(root: &Temp) -> Keeper {
        keeper_at(root, Box::new(SystemClock))
    }

    impl Keeper {
        /// Run one command, and every answer it gives.
        fn run_one(&mut self, cmd: Cmd) -> Vec<Event> {
            let mut answers = Vec::new();
            drawbar_usb::block_on(self.run(cmd, &mut |event| answers.push(event)));
            answers
        }

        fn trash_now(&mut self) -> Vec<toshokan::report::TrashItem> {
            let trash = self.library.as_mut().unwrap().trash();
            drawbar_usb::block_on(trash).unwrap()
        }

        /// The stat the library listed for the file at `path`.
        fn stat(&self, path: &str) -> Stat {
            let Expect::Listed { len, modified } = self.listed(path) else {
                unreachable!("a listing says how long a file is")
            };
            Stat { len, modified }
        }

        /// What the library knows the file at `path` by, as the app last read it.
        fn listed(&self, path: &str) -> Expect {
            let view = self.library.as_ref().unwrap().view();
            let listed = view.listed(&RelPath::new(path).unwrap()).expect(path);
            Expect::Listed {
                len: listed.len,
                modified: listed.modified,
            }
        }
    }

    fn path(text: &str) -> LibPath {
        LibPath::parse(text).unwrap()
    }

    /// A batch that stops partway answers a deletion it never made as failed, so the app
    /// lists again the file it did not delete.
    #[cfg(unix)]
    #[test]
    fn a_deletion_a_batch_stopped_before_is_answered_as_failed() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = Temp::new();
        fs::write(root.at("a.ne5p"), b"a").unwrap();
        fs::create_dir(root.at("Locked")).unwrap();
        fs::write(root.at("Locked/b.ne5p"), b"b").unwrap();
        let mut keeper = keeper(&root);
        keeper.run_one(Cmd::Rescan);
        let (a, b) = (keeper.listed("a.ne5p"), keeper.listed("Locked/b.ne5p"));
        let mode = |mode| fs::Permissions::from_mode(mode);
        fs::set_permissions(root.at("Locked"), mode(0o555)).unwrap();
        let answers = keeper.run_one(Cmd::Intent(Intent::Batch(vec![
            Intent::Save {
                id: 1,
                path: path("a.ne5p"),
                bytes: b"saved".to_vec(),
                expect: a,
                came: None,
            },
            Intent::Delete {
                files: vec![(path("Locked/b.ne5p"), b)],
            },
        ])));
        fs::set_permissions(root.at("Locked"), mode(0o755)).unwrap();
        let failed = |event: &Event| matches!(event, Event::Failed(why) if why.starts_with("deleting Locked/b.ne5p"));
        assert!(answers.iter().any(failed), "{answers:?}");
        assert!(root.at("Locked/b.ne5p").exists());
    }

    #[test]
    fn a_change_too_large_to_log_as_one_is_refused_whole_and_says_why() {
        const FILES: usize = 13_000;
        let root = Temp::new();
        let dir = format!("{}/{}", "a".repeat(200), "b".repeat(200));
        fs::create_dir_all(root.at(&dir)).unwrap();
        let name = |n: usize| format!("{dir}/{n:05}{}.ne5p", "c".repeat(190));
        for n in 0..FILES {
            fs::write(root.at(&name(n)), b"x").unwrap();
        }
        let mut keeper = keeper(&root);
        let files = (0..FILES).map(|n| (path(&name(n)), keeper.listed(&name(n))));
        let answers = keeper.run_one(Cmd::Intent(Intent::Delete {
            files: files.collect(),
        }));
        let refused =
            |event: &Event| matches!(event, Event::Failed(why) if why.ends_with(TOO_LARGE));
        assert_eq!(answers.iter().filter(|event| refused(event)).count(), FILES);
        assert!((0..FILES).all(|n| root.at(&name(n)).exists()));
        assert_eq!(keeper.trash_now(), []);
    }

    /// A newer build's member, with a field this one does not read, and another member a
    /// writer left beside it, both on one keyboard: a link there to another slot replaces
    /// both as they are stored, and leaves another keyboard's alone.
    #[test]
    fn a_link_write_replaces_every_member_stored_for_its_keyboard_and_no_other() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root).marking();
        let newer = newer_build(&marked(&electro("A1", 1, 1), "a"));
        let beside = marked(&electro("A1", 2, 2), "b");
        let other = marked(&electro("B2", 4, 4), "c");
        let grand = keeper.linked("Grand.ne5p", vec![newer, beside, other.clone()], None);
        let moved = electro("A1", 3, 3);
        keeper.relink(vec![Relink {
            file: Key::Entity(grand),
            on: vec![on(&moved)],
        }]);
        let mut kept = vec![marked(&moved, &mark(0)), other];
        kept.sort();
        assert_eq!(keeper.links_of(grand).0, kept);
    }

    /// A link to the slot its marked member is to leaves the member as it is stored, a
    /// newer build's field and all, and goes under [`AGREED`], each time counted one
    /// higher. A link to another slot is a new member. An entry stays whether a member
    /// has its mark or not.
    #[test]
    fn a_link_to_the_slot_its_member_is_to_is_stored_as_agreed_and_the_member_stays() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root).marking();
        let made = electro("A1", 6, 1);
        let member = newer_build(&marked(&made, "a"));
        let orphan = since("z", 3, &electro("B2", 2, 5));
        let agreed = Some(list(std::slice::from_ref(&orphan)));
        let grand = keeper.linked("Grand.ne5p", vec![member.clone()], agreed);
        let now = synced(&made, 2);
        let agreed = |entry| toshokan::Field::Value(vec![entry, orphan.clone()]);
        let stored = (vec![member.clone()], agreed(since("a", 1, &now)));
        assert_eq!(keeper.sync(grand, &now), stored);
        let back = (vec![member], agreed(since("a", 2, &made)));
        assert_eq!(keeper.sync(grand, &made), back);
        let moved = electro("A1", 3, 2);
        let stored = (vec![marked(&moved, &mark(0))], back.1);
        assert_eq!(keeper.sync(grand, &moved), stored);
    }

    /// A link of the Electro 5 `serial` to program slot `slot`, made at the checksum
    /// `crc`.
    fn electro(serial: &str, slot: u32, crc: u32) -> Link {
        use crate::link::{Held, Keyboard, Print};

        let at = drawbar_usb::Location { bank: 0, slot };
        Link {
            keyboard: Keyboard {
                model: "Nord Electro 5".into(),
                serial: Some(serial.into()),
            },
            held: Held::new(
                drawbar_usb::ObjectClass::Program,
                at,
                "",
                Print { crc, len: 121 },
            ),
        }
    }

    /// `link` once its file and slot agreed on the checksum `crc`.
    fn synced(link: &Link, crc: u32) -> Link {
        let print = crate::link::Print { crc, len: 121 };
        Link {
            held: link.held.as_ref().map(|held| held.agreed(print, "")),
            ..link.clone()
        }
    }

    /// The member made as `link` with no mark, as it is stored.
    fn raw(link: &Link) -> toshokan::Raw {
        toshokan::Raw::of(link).unwrap()
    }

    /// The member made as `link` with the mark `mark`, as it is stored.
    fn marked(link: &Link, mark: &str) -> toshokan::Raw {
        let link = serde_json::to_string(link).unwrap();
        let (fields, _) = link.rsplit_once('}').unwrap();
        toshokan::Raw::new(&format!(r#"{fields},"mark":"{mark}"}}"#)).unwrap()
    }

    /// `member` as a newer build stores it, with a field this one does not read.
    fn newer_build(member: &toshokan::Raw) -> toshokan::Raw {
        toshokan::Raw::new(&format!(r#"{{"seen":7,{}"#, &member.as_str()[1..])).unwrap()
    }

    /// The entry numbered `n` by which the member marked `of` holds what `link` does, as
    /// it is stored.
    fn since(of: &str, n: u32, link: &Link) -> toshokan::Raw {
        let held = serde_json::to_string(&link.held).unwrap();
        toshokan::Raw::new(&format!(r#"{{"of":"{of}","n":{n},"held":{held}}}"#)).unwrap()
    }

    /// `entries` as the value [`AGREED`] holds.
    fn list(entries: &[toshokan::Raw]) -> toshokan::Raw {
        toshokan::Raw::of(&entries).unwrap()
    }

    /// The mark a keeper [`Keeper::marking`] gives the link it makes after `given`
    /// others.
    fn mark(given: u32) -> String {
        format!("{:032x}-{given}", 7)
    }

    impl Keeper {
        /// This keeper, giving the marks [`mark`] says.
        fn marking(mut self) -> Keeper {
            self.marks = keys::Marks::new(7);
            self
        }
    }

    impl Keeper {
        /// Make an entity of the file at `path` that holds `members` under [`LINKS`] and
        /// `agreed` under [`AGREED`], each as given, in a change no undo takes back.
        fn linked(
            &mut self,
            path: &str,
            members: Vec<toshokan::Raw>,
            agreed: Option<toshokan::Raw>,
        ) -> toshokan::EntityId {
            let expect = self.listed(path);
            let at = RelPath::new(path).unwrap();
            let library = self.library.as_mut().unwrap();
            let (made, entity) = library.intent("Link").create(|e| {
                e.adopt(&at, expect);
            });
            let made = members
                .into_iter()
                .fold(made, |made, member| made.add_stored(entity, LINKS, member));
            let key = AGREED.name().to_owned();
            let agreed = agreed.map(|value| FactChange::Set { entity, key, value });
            let made = agreed.into_iter().fold(made, Built::change);
            drawbar_usb::block_on(made.as_final().commit()).unwrap();
            entity
        }
    }

    #[test]
    fn each_file_whose_link_cannot_be_written_is_said_and_the_others_are_written() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root).marking();
        let link = electro("A1", 1, 1);
        let ask = |names: &[&str]| {
            let files = names.iter().map(|name| Relink {
                file: Key::File(path(name)),
                on: vec![on(&link)],
            });
            files.collect::<Vec<_>>()
        };
        let unlisted = ["Gone.ne5p is not listed", "Lost.ne5p is not listed"];
        let answers = keeper.relink(ask(&["Gone.ne5p", "Grand.ne5p", "Lost.ne5p"]));
        let made = |event: &Event| matches!(event, Event::Committed { result: Ok(_), .. });
        assert!(answers.iter().any(made), "{answers:?}");
        assert_eq!(unlinked(answers), unlisted);
        let grand = keeper.bound("Grand.ne5p");
        assert_eq!(keeper.links_of(grand).0, [marked(&link, &mark(0))]);

        let answers = keeper.relink(ask(&["Gone.ne5p", "Grand.ne5p", "Lost.ne5p"]));
        let failed = |event: &Event| matches!(event, Event::Committed { result: Err(_), .. });
        assert!(
            matches!(&answers[..], [event] if failed(event)),
            "with nothing to write, the change fails: {answers:?}"
        );
        assert_eq!(unlinked(answers), [unlisted.join("; ")]);
    }

    impl Keeper {
        fn relink(&mut self, files: Vec<Relink>) -> Vec<Event> {
            self.run_one(Cmd::Intent(Intent::Link { files }))
        }

        /// What `entity` holds under [`LINKS`], as it is stored, and under [`AGREED`].
        fn links_of(
            &self,
            entity: toshokan::EntityId,
        ) -> (Vec<toshokan::Raw>, toshokan::Field<Vec<toshokan::Raw>>) {
            let view = self.library.as_ref().unwrap().view();
            let members = view.folded().members(entity, LINKS.name());
            let agreed = view.entity(entity).map(|e| e.get(AGREED));
            (members, agreed.unwrap_or(toshokan::Field::Unset))
        }
    }

    /// Why links could not be written, as `answers` say it: of each file left out of a
    /// change, or of a change that failed.
    fn unlinked(answers: Vec<Event>) -> Vec<String> {
        let said = answers.into_iter().filter_map(|event| match event {
            Event::Unlinked(why) => Some(why),
            Event::Committed { result, .. } => result.err(),
            _ => None,
        });
        said.collect()
    }

    fn on(link: &Link) -> (crate::link::Keyboard, Option<Link>) {
        (link.keyboard.clone(), Some(link.clone()))
    }

    impl Keeper {
        /// The links the app is shown for `entity`.
        fn shown_links(&self, entity: toshokan::EntityId) -> Vec<Link> {
            let view = self.library.as_ref().unwrap().view();
            let shown = super::super::shown::Shown::of(&view);
            shown.links.get(&entity).cloned().unwrap_or_default()
        }

        /// Ask for `link` on its keyboard for the file of `entity`, and what the file's
        /// links are stored as after.
        fn sync(
            &mut self,
            entity: toshokan::EntityId,
            link: &Link,
        ) -> (Vec<toshokan::Raw>, toshokan::Field<Vec<toshokan::Raw>>) {
            self.relink(vec![Relink {
                file: Key::Entity(entity),
                on: vec![on(link)],
            }]);
            self.links_of(entity)
        }
    }

    /// A second keeper of the library in `root`, with its own state in `local`, open.
    fn elsewhere(root: &Temp, local: &Temp) -> Keeper {
        let mut there = native::keeper(&root.0, &local.0, Arc::default(), Box::new(SystemClock));
        there.run_one(Cmd::Open);
        there.run_one(Cmd::Rescan);
        there
    }

    /// Two drawbars each store a file's links without the other's write, which leaves
    /// two values under [`AGREED`]. The next write of its links, by either, leaves one:
    /// the entries both read by.
    #[test]
    fn the_next_link_write_after_values_were_left_apart_stores_what_both_read() {
        for by_here in [true, false] {
            let (root, other) = (Temp::new(), Temp::new());
            fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
            let mut here = keeper(&root);
            let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
            let members = vec![marked(&a1, "a"), marked(&b2, "b")];
            let grand = here.linked("Grand.ne5p", members, None);
            let mut there = elsewhere(&root, &other);
            let (a1_now, b2_now) = (synced(&a1, 2), synced(&b2, 2));
            here.sync(grand, &a1_now);
            there.sync(grand, &b2_now);
            let read = |keeper: &mut Keeper| {
                keeper.run_one(Cmd::Refresh);
                (keeper.shown_links(grand), keeper.links_of(grand).1)
            };
            let (shown, stored) = read(&mut here);
            assert_eq!(shown, [a1_now.clone(), b2_now.clone()]);
            assert!(
                matches!(stored, toshokan::Field::Conflict { .. }),
                "{stored:?}"
            );
            assert_eq!(read(&mut there).0, shown);

            let c3 = electro("C3", 3, 1);
            match by_here {
                true => here.sync(grand, &c3),
                false => there.sync(grand, &c3),
            };
            let stored = vec![since("a", 1, &a1_now), since("b", 1, &b2_now)];
            let stored = toshokan::Field::Value(stored);
            let shown = vec![a1_now, b2_now, c3];
            assert_eq!(read(&mut here), (shown.clone(), stored.clone()));
            assert_eq!(read(&mut there), (shown, stored), "{by_here}");
        }
    }

    /// A write of the file's links keeps for each mark the entry that counts highest, and
    /// no more as a link of the file is synced on. A member this build cannot read stays
    /// as it is stored.
    #[test]
    fn a_link_write_keeps_one_entry_for_each_mark_and_a_member_it_cannot_read() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root).marking();
        let unread = toshokan::Raw::new(r#"{"keyboard":"as a newer drawbar names one"}"#).unwrap();
        let theirs = electro("A1", 6, 1);
        let earlier = since("z", 1, &synced(&theirs, 2));
        let last = since("z", 2, &synced(&theirs, 3));
        let agreed = list(&[earlier, last.clone()]);
        let grand = keeper.linked("Grand.ne5p", vec![unread.clone()], Some(agreed));
        let b2 = electro("B2", 9, 1);
        let mut members = vec![unread, marked(&b2, &mark(0))];
        members.sort();
        let agreed = toshokan::Field::Value(vec![last.clone()]);
        assert_eq!(keeper.sync(grand, &b2), (members.clone(), agreed));
        let mut now = b2;
        for (n, crc) in [(1, 2), (2, 3), (3, 4)] {
            now = synced(&now, crc);
            let agreed = vec![since(&mark(0), n, &now), last.clone()];
            let stored = (members.clone(), toshokan::Field::Value(agreed));
            assert_eq!(keeper.sync(grand, &now), stored, "sync {n}");
        }
    }

    /// By its path and by its entity.
    #[test]
    fn a_change_that_names_one_file_twice_stores_the_links_of_both() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root);
        let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
        let members = vec![marked(&a1, "a"), marked(&b2, "b")];
        let grand = keeper.linked("Grand.ne5p", members, None);
        let (a1_now, b2_now) = (synced(&a1, 2), synced(&b2, 2));
        keeper.relink(vec![
            Relink {
                file: Key::File(path("Grand.ne5p")),
                on: vec![on(&a1_now)],
            },
            Relink {
                file: Key::Entity(grand),
                on: vec![on(&b2_now)],
            },
        ]);
        let since = vec![since("a", 1, &a1_now), since("b", 1, &b2_now)];
        assert_eq!(keeper.links_of(grand).1, toshokan::Field::Value(since));
    }

    /// Neither file has an entity. One is asked for a link on each of two keyboards, in two
    /// parts, and gets one entity with both. The other is asked for a link and then for
    /// none on that keyboard, and gets no entity.
    #[test]
    fn a_change_that_names_a_file_with_no_entity_twice_makes_one_entity_of_it_or_none() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        fs::write(root.at("Tine.ne5p"), b"tine").unwrap();
        let mut keeper = keeper(&root).marking();
        let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
        let part = |name: &str, on| Relink {
            file: Key::File(path(name)),
            on: vec![on],
        };
        let answers = keeper.relink(vec![
            part("Grand.ne5p", on(&a1)),
            part("Grand.ne5p", on(&b2)),
            part("Tine.ne5p", on(&a1)),
            part("Tine.ne5p", (a1.keyboard.clone(), None)),
        ]);
        assert_eq!(unlinked(answers), [] as [String; 0]);
        let mut members = vec![marked(&a1, &mark(0)), marked(&b2, &mark(1))];
        members.sort();
        assert_eq!(keeper.links_of(keeper.bound("Grand.ne5p")).0, members);
        let view = keeper.library.as_ref().unwrap().view();
        assert!(view.at(&RelPath::new("Tine.ne5p").unwrap()).is_none());
    }

    /// A link then no link, no link then a link, and a link to another slot then one to
    /// the member's own.
    #[test]
    fn a_change_that_names_one_file_and_keyboard_twice_leaves_what_it_said_last() {
        let a1 = electro("A1", 6, 1);
        let now = synced(&a1, 2);
        let twice = |first: Option<&Link>, last: Option<&Link>| {
            let root = Temp::new();
            fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
            let mut keeper = keeper(&root);
            let grand = keeper.linked("Grand.ne5p", vec![marked(&a1, "a")], None);
            let on = |link: Option<&Link>| vec![(a1.keyboard.clone(), link.cloned())];
            keeper.relink(vec![
                Relink {
                    file: Key::File(path("Grand.ne5p")),
                    on: on(first),
                },
                Relink {
                    file: Key::Entity(grand),
                    on: on(last),
                },
            ]);
            keeper.links_of(grand)
        };
        let agreed = toshokan::Field::Value(vec![since("a", 1, &now)]);
        let member = vec![marked(&a1, "a")];
        assert_eq!(twice(Some(&now), None), (vec![], toshokan::Field::Unset));
        assert_eq!(twice(None, Some(&now)), (member.clone(), agreed.clone()));
        let moved = electro("A1", 2, 1);
        assert_eq!(twice(Some(&moved), Some(&now)), (member, agreed));
    }

    /// The file holds a member this build cannot read. One drawbar unlinks it on a
    /// keyboard while the other, not seeing that, syncs it there. Once each has read the
    /// other, it is linked again to the same slot at the same base.
    #[test]
    fn a_link_made_again_beside_a_member_this_build_cannot_read_reads_as_it_is_made() {
        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut here = keeper(&root);
        let unread = toshokan::Raw::new(r#"{"keyboard":"as a newer drawbar names one"}"#).unwrap();
        let grand = here.linked("Grand.ne5p", vec![unread], None);
        let a1 = electro("A1", 6, 7);
        here.sync(grand, &a1);
        let mut there = elsewhere(&root, &other);
        here.relink(vec![Relink {
            file: Key::Entity(grand),
            on: vec![(a1.keyboard.clone(), None)],
        }]);
        there.sync(grand, &synced(&a1, 1));
        here.run_one(Cmd::Refresh);
        there.run_one(Cmd::Refresh);
        for keeper in [&here, &there] {
            assert_eq!(keeper.shown_links(grand), [], "unlinked");
        }
        here.sync(grand, &a1);
        there.run_one(Cmd::Refresh);
        for keeper in [&here, &there] {
            assert_eq!(keeper.shown_links(grand), std::slice::from_ref(&a1));
        }
    }

    /// The workspace asks for a file's link again whenever it changes, a change back
    /// included, so the link asked for is often the one that stands: none for a file
    /// with no entity, which is given none, a link as it was made, and as an entry has
    /// it.
    #[test]
    fn a_link_asked_for_as_it_stands_logs_nothing_and_says_nothing() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root);
        let made = electro("A1", 6, 7);
        let ask = |link: &Link| {
            vec![Relink {
                file: Key::File(path("Grand.ne5p")),
                on: vec![on(link)],
            }]
        };
        let logged = keeper.library.as_ref().unwrap().last_logged();
        keeper.relink(vec![Relink {
            file: Key::File(path("Grand.ne5p")),
            on: vec![(made.keyboard.clone(), None)],
        }]);
        assert_eq!(keeper.library.as_ref().unwrap().last_logged(), logged);
        for link in [&made, &synced(&made, 1)] {
            keeper.relink(ask(link));
            let logged = keeper.library.as_ref().unwrap().last_logged();
            let answers = keeper.relink(ask(link));
            let made = |event: &Event| matches!(event, Event::Committed { result: Ok(_), .. });
            assert!(
                matches!(&answers[..], [event] if made(event)),
                "{answers:?}"
            );
            assert_eq!(keeper.library.as_ref().unwrap().last_logged(), logged);
        }
    }

    /// Two drawbars left a keep-off and a link on one keyboard, and the link shows.
    #[test]
    fn a_keep_off_asked_for_beside_a_link_leaves_the_keep_off_as_the_only_member() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root);
        let a1 = electro("A1", 6, 1);
        let off = Link {
            held: None,
            ..a1.clone()
        };
        let agreed = list(&[since("a", 1, &synced(&a1, 2))]);
        let members = vec![raw(&off), marked(&a1, "a")];
        let grand = keeper.linked("Grand.ne5p", members, Some(agreed));
        assert_eq!(keeper.shown_links(grand), [synced(&a1, 2)]);
        assert_eq!(keeper.sync(grand, &off).0, [raw(&off)]);
        assert_eq!(keeper.shown_links(grand), [off]);
    }

    /// Two drawbars each left a member to one slot on one keyboard. Readers show the
    /// greater as stored, so that one takes the Sync and the other goes.
    #[test]
    fn of_two_members_left_on_one_keyboard_a_sync_keeps_the_greater() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root);
        let a1 = electro("A1", 6, 1);
        let members = vec![marked(&a1, "a"), marked(&a1, "b")];
        let agreed = list(&[since("a", 3, &synced(&a1, 2))]);
        let grand = keeper.linked("Grand.ne5p", members, Some(agreed));
        assert_eq!(keeper.shown_links(grand), std::slice::from_ref(&a1));
        let now = synced(&a1, 5);
        assert_eq!(keeper.sync(grand, &now).0, [marked(&a1, "b")]);
        assert_eq!(keeper.shown_links(grand), [now]);
    }

    /// The put-back: a member's entry has it at another version, and it is asked for as
    /// it was made.
    #[test]
    fn a_link_asked_for_as_its_member_was_made_is_stored_where_an_entry_says_otherwise() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root);
        let made = electro("A1", 6, 7);
        let agreed = list(&[since("a", 1, &synced(&made, 1))]);
        let grand = keeper.linked("Grand.ne5p", vec![marked(&made, "a")], Some(agreed));
        let stored = toshokan::Field::Value(vec![since("a", 2, &made)]);
        assert_eq!(
            keeper.sync(grand, &made),
            (vec![marked(&made, "a")], stored)
        );
        assert_eq!(keeper.shown_links(grand), [made]);
    }

    /// An entry that counts as high as any can names the member of each of two files, as
    /// only a damaged library or another program leaves: a Sync of each is refused and
    /// said for each file by name, and their links stay as they are stored. Another file
    /// in the same change is written; once it has nothing to write, the change fails.
    #[test]
    fn a_file_whose_link_can_count_no_higher_takes_no_sync_and_says_why() {
        let root = Temp::new();
        for name in ["Grand.ne5p", "Tine.ne5p", "Reed.ne5p"] {
            fs::write(root.at(name), name).unwrap();
        }
        let mut keeper = keeper(&root).marking();
        let a1 = electro("A1", 6, 1);
        let last = since("a", u32::MAX, &synced(&a1, 2));
        let spent = |keeper: &mut Keeper, name: &str| {
            let agreed = list(std::slice::from_ref(&last));
            keeper.linked(name, vec![marked(&a1, "a")], Some(agreed))
        };
        let (grand, tine) = (
            spent(&mut keeper, "Grand.ne5p"),
            spent(&mut keeper, "Tine.ne5p"),
        );
        let sync = |file: Key, link: Link| Relink {
            file,
            on: vec![on(&link)],
        };
        let now = synced(&synced(&a1, 2), 3);
        let mut ask = || {
            let answers = keeper.relink(vec![
                sync(Key::Entity(grand), now.clone()),
                sync(Key::Entity(tine), now.clone()),
                sync(Key::File(path("Reed.ne5p")), electro("A1", 7, 1)),
            ]);
            unlinked(answers)
        };
        let said = ask();
        for name in ["Grand.ne5p", "Tine.ne5p"] {
            let names = |why: &&String| why.contains(name) && why.ends_with(keys::SPENT);
            assert_eq!(said.iter().filter(names).count(), 1, "{name}: {said:?}");
        }
        assert_eq!(said.len(), 2, "{said:?}");
        assert_eq!(ask(), [said.join("; ")], "the change fails");
        let stored = (vec![marked(&a1, "a")], toshokan::Field::Value(vec![last]));
        assert_eq!(keeper.links_of(grand), stored);
        let made = marked(&electro("A1", 7, 1), &mark(0));
        assert_eq!(keeper.links_of(keeper.bound("Reed.ne5p")).0, [made]);
        keeper.relink(vec![Relink {
            file: Key::Entity(grand),
            on: vec![(a1.keyboard.clone(), None)],
        }]);
        assert_eq!(keeper.links_of(grand).0, [], "an unlink is no Sync");
    }

    impl Keeper {
        /// Store `value` under [`AGREED`] on `entity` as it is, in a change no undo takes
        /// back.
        fn agrees(&mut self, entity: toshokan::EntityId, value: toshokan::Raw) {
            let key = AGREED.name().to_owned();
            let library = self.library.as_mut().unwrap();
            let stored = library.intent("Link");
            let stored = stored.change(FactChange::Set { entity, key, value });
            drawbar_usb::block_on(stored.as_final().commit()).unwrap();
        }
    }

    /// A newer drawbar stores a value under [`AGREED`] that is no list, beside the list
    /// another stored unseen. The list still reads, and the next Sync counts above it and
    /// leaves one value. Alone, such a value holds no entry and the next write replaces
    /// it.
    #[test]
    fn a_value_that_is_no_list_hides_no_list_stored_beside_it() {
        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut here = keeper(&root);
        let a1 = electro("A1", 6, 1);
        let grand = here.linked("Grand.ne5p", vec![marked(&a1, "a")], None);
        let mut there = elsewhere(&root, &other);
        let twice = synced(&synced(&a1, 2), 3);
        here.sync(grand, &synced(&a1, 2));
        here.sync(grand, &twice);
        let no_list = toshokan::Raw::new(r#"{"as":"a newer drawbar stores it"}"#).unwrap();
        there.agrees(grand, no_list.clone());
        here.run_one(Cmd::Refresh);
        assert_eq!(here.shown_links(grand), std::slice::from_ref(&twice));
        let last = synced(&twice, 4);
        let stored = toshokan::Field::Value(vec![since("a", 3, &last)]);
        assert_eq!(here.sync(grand, &last).1, stored);

        here.agrees(grand, no_list);
        assert_eq!(here.shown_links(grand), std::slice::from_ref(&a1), "alone");
        let again = synced(&a1, 5);
        let stored = toshokan::Field::Value(vec![since("a", 1, &again)]);
        assert_eq!(here.sync(grand, &again).1, stored);
    }

    /// Another drawbar forgot one of the two files a change links: that file is left out
    /// and said, and the other is linked. A file with no entity that the change unlinks
    /// is given none.
    #[test]
    fn a_file_another_drawbar_forgot_is_left_out_of_a_link_change_and_said() {
        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        fs::write(root.at("Tine.ne5p"), b"tine").unwrap();
        fs::write(root.at("Reed.ne5p"), b"reed").unwrap();
        let mut here = keeper(&root).marking();
        let grand = here.linked("Grand.ne5p", vec![], None);
        let tine = here.linked("Tine.ne5p", vec![], None);
        let mut there = elsewhere(&root, &other);
        there.run_one(Cmd::Intent(Intent::Forget { entity: grand }));
        here.run_one(Cmd::Refresh);
        let link = electro("A1", 2, 1);
        let answers = here.relink(vec![
            Relink {
                file: Key::Entity(grand),
                on: vec![on(&electro("A1", 1, 1))],
            },
            Relink {
                file: Key::Entity(tine),
                on: vec![on(&link)],
            },
            Relink {
                file: Key::File(path("Reed.ne5p")),
                on: vec![(link.keyboard.clone(), None)],
            },
        ]);
        assert_eq!(unlinked(answers), [GONE]);
        assert_eq!(here.links_of(tine).0, [marked(&link, &mark(0))]);
        let view = here.library.as_ref().unwrap().view();
        assert!(view.at(&RelPath::new("Reed.ne5p").unwrap()).is_none());
    }

    /// The entry that stands for a file's member holds what this build cannot read, as
    /// a newer drawbar's Sync leaves it. The file shows as kept off that
    /// keyboard, so nothing links it there unasked, and an unlink, a Sync, a link to
    /// another slot and a keep-off each fail, saying why, and leave what is stored. A
    /// Sync on another keyboard is written and keeps the entry.
    #[test]
    fn a_link_a_newer_drawbar_wrote_takes_no_write_from_this_one() {
        let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
        let newer = r#"{"of":"a","n":4,"held":"as a newer drawbar holds one"}"#;
        let newer = toshokan::Raw::new(newer).unwrap();
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root);
        let members = vec![marked(&a1, "a"), marked(&b2, "b")];
        let agreed = Some(list(std::slice::from_ref(&newer)));
        let grand = keeper.linked("Grand.ne5p", members, agreed);
        let off = Link {
            held: None,
            ..a1.clone()
        };
        assert_eq!(keeper.shown_links(grand), [off.clone(), b2.clone()]);
        let stored = keeper.links_of(grand);
        let mut said = Vec::new();
        for ask in [
            None,
            Some(synced(&a1, 2)),
            Some(electro("A1", 3, 1)),
            Some(off),
        ] {
            let answers = keeper.relink(vec![Relink {
                file: Key::Entity(grand),
                on: vec![(a1.keyboard.clone(), ask)],
            }]);
            said.extend(unlinked(answers));
            assert_eq!(keeper.links_of(grand), stored);
        }
        assert_eq!(said.len(), 4, "{said:?}");
        assert!(said.iter().all(|why| why.ends_with(NEWER)), "{said:?}");
        let now = synced(&b2, 2);
        let agreed = toshokan::Field::Value(vec![newer, since("b", 1, &now)]);
        assert_eq!(keeper.sync(grand, &now), (stored.0, agreed));
    }

    /// One drawbar deletes a linked file while another, not having read that, syncs the
    /// link on. The first reads the Sync, then undoes its delete: the Sync stands.
    #[test]
    fn an_undo_of_a_files_deletion_keeps_a_sync_made_meanwhile() {
        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut here = keeper(&root);
        let a1 = electro("A1", 6, 1);
        let once = synced(&a1, 2);
        let agreed = list(&[since("a", 1, &once)]);
        let grand = here.linked("Grand.ne5p", vec![marked(&a1, "a")], Some(agreed));
        let mut there = elsewhere(&root, &other);
        let files = vec![(path("Grand.ne5p"), here.listed("Grand.ne5p"))];
        here.run_one(Cmd::Intent(Intent::Delete { files }));
        let twice = synced(&once, 3);
        there.sync(grand, &twice);
        here.run_one(Cmd::Refresh);
        here.run_one(Cmd::Undo);
        there.run_one(Cmd::Refresh);
        for keeper in [&here, &there] {
            assert_eq!(keeper.shown_links(grand), std::slice::from_ref(&twice));
        }
    }

    /// A file holds under [`AGREED`] a value a newer drawbar stored that is no list. An
    /// undo and a redo of a tag on another file leave it as it is stored.
    #[test]
    fn an_undo_writes_under_agreed_only_where_it_changed_what_is_stored() {
        let root = Temp::new();
        for name in ["Grand.ne5p", "Reed.ne5p"] {
            fs::write(root.at(name), b"grand").unwrap();
        }
        let mut keeper = keeper(&root);
        let newer = toshokan::Raw::new(r#"{"as":"a newer drawbar stores it"}"#).unwrap();
        let members = vec![marked(&electro("A1", 6, 1), "a")];
        let grand = keeper.linked("Grand.ne5p", members, Some(newer.clone()));
        keeper.run_one(Cmd::Intent(Intent::Tag {
            files: vec![Key::File(path("Reed.ne5p"))],
            name: "Sunday".into(),
            make: true,
        }));
        for cmd in [Cmd::Undo, Cmd::Redo] {
            keeper.run_one(cmd);
            let view = keeper.library.as_ref().unwrap().view();
            let stored = view.folded().register(grand, AGREED.name()).into_iter();
            let stored: Vec<_> = stored.map(|write| write.value).collect();
            assert_eq!(stored, std::slice::from_ref(&newer));
        }
    }

    /// A keeper of the library in `root` whose next undo takes back one step that tagged
    /// Reed.ne5p, which no entity was bound to, and deleted Grand.ne5p. Reed.ne5p was
    /// linked since, and another drawbar that had not read the step synced Grand.ne5p on.
    /// With it, what its storage refuses, the entity of Grand.ne5p, and the links of
    /// Reed.ne5p and Grand.ne5p as the undo should leave them.
    fn undoes_for_two(
        root: &Temp,
        other: &Temp,
    ) -> (Keeper, Arc<Signs>, toshokan::EntityId, [Link; 2]) {
        for name in ["Grand.ne5p", "Reed.ne5p"] {
            fs::write(root.at(name), b"grand").unwrap();
        }
        let signs = Arc::<Signs>::default();
        let clock = Box::new(SystemClock);
        let mut here = native::keeper(&root.0, &root.local(), signs.clone(), clock).marking();
        here.run_one(Cmd::Open);
        here.run_one(Cmd::Rescan);
        let a1 = electro("A1", 6, 1);
        let once = synced(&a1, 2);
        let agreed = list(&[since("a", 1, &once)]);
        let grand = here.linked("Grand.ne5p", vec![marked(&a1, "a")], Some(agreed));
        let mut there = elsewhere(root, other);
        let reed = Key::File(path("Reed.ne5p"));
        let tag = Intent::Tag {
            files: vec![reed.clone()],
            name: "Sunday".into(),
            make: true,
        };
        let files = vec![(path("Grand.ne5p"), here.listed("Grand.ne5p"))];
        let delete = Intent::Delete { files };
        here.run_one(Cmd::Intent(Intent::Batch(vec![tag, delete])));
        let linked = electro("A1", 7, 1);
        here.relink(vec![Relink {
            file: reed,
            on: vec![on(&linked)],
        }]);
        let twice = synced(&once, 3);
        there.sync(grand, &twice);
        here.run_one(Cmd::Refresh);
        (here, signs, grand, [linked, twice])
    }

    /// Reed.ne5p changes outside drawbar, so the undo cannot give its links to a new
    /// entity. The Sync of Grand.ne5p stands.
    #[test]
    fn an_undo_keeps_a_sync_made_meanwhile_where_it_cannot_keep_another_files_links() {
        let (root, other) = (Temp::new(), Temp::new());
        let (mut here, _, grand, [_, twice]) = undoes_for_two(&root, &other);
        fs::write(root.at("Reed.ne5p"), b"changed outside drawbar").unwrap();
        let answers = here.run_one(Cmd::Undo);
        assert_eq!(unlinked(answers).len(), 1, "of Reed.ne5p");
        assert_eq!(here.shown_links(grand), [twice]);
    }

    /// The change that keeps the Sync of Grand.ne5p fails as its storage does. The links
    /// of Reed.ne5p still go to a new entity of it.
    #[test]
    fn an_undo_keeps_a_files_links_where_it_cannot_keep_a_sync_of_another() {
        use std::sync::atomic::AtomicUsize;

        fn second_append(io: &toshokan::Io) -> bool {
            static SEEN: AtomicUsize = AtomicUsize::new(0);
            matches!(io, toshokan::Io::Append { .. }) && SEEN.fetch_add(1, Ordering::Relaxed) == 1
        }

        let (root, other) = (Temp::new(), Temp::new());
        let (mut here, signs, grand, [linked, twice]) = undoes_for_two(&root, &other);
        *signs.refuse.lock().unwrap() = Some(second_append);
        let answers = here.run_one(Cmd::Undo);
        assert_eq!(unlinked(answers).len(), 1, "of Grand.ne5p");
        assert_ne!(here.shown_links(grand), [twice], "the change that failed");
        let view = here.library.as_ref().unwrap().view();
        let reed = view.at(&RelPath::new("Reed.ne5p").unwrap());
        let reed = reed.map(|reed| here.shown_links(reed.id()));
        assert_eq!(reed, Some(vec![linked]));
    }

    /// A member holds what this build cannot read, as a newer drawbar's link leaves it.
    /// It is not shown, and a link made on its keyboard leaves it as it is stored.
    #[test]
    fn a_member_this_build_cannot_read_is_not_shown_and_stays_as_stored() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root).marking();
        let a1 = electro("A1", 6, 1);
        let newer = marked(&a1, "a")
            .as_str()
            .replace(r#""class":4"#, r#""class":"new""#);
        let newer = toshokan::Raw::new(&newer).unwrap();
        let grand = keeper.linked("Grand.ne5p", vec![newer.clone()], None);
        assert_eq!(keeper.shown_links(grand), []);
        let mut stored = vec![newer, marked(&a1, &mark(0))];
        stored.sort();
        assert_eq!(keeper.sync(grand, &a1).0, stored);
        assert_eq!(keeper.shown_links(grand), [a1]);
    }

    /// What an entity of a file holds under [`LINKS`] and under [`AGREED`], each as
    /// stored.
    type Held = (Vec<toshokan::Raw>, Option<toshokan::Raw>);

    /// Two keepers of the library in `root` that each made an entity of Grand.ne5p
    /// before either saw the other's, holding `ours` and `theirs`.
    fn made_apart(root: &Temp, other: &Temp, ours: Held, theirs: Held) -> [Keeper; 2] {
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let (mut here, mut there) = (keeper(root), elsewhere(root, other));
        here.linked("Grand.ne5p", ours.0, ours.1);
        there.linked("Grand.ne5p", theirs.0, theirs.1);
        [here, there]
    }

    impl Keeper {
        /// The entity the file at `path` is bound to.
        fn bound(&self, path: &str) -> toshokan::EntityId {
            let view = self.library.as_ref().unwrap().view();
            view.at(&RelPath::new(path).unwrap()).unwrap().id()
        }

        /// How many joins wait.
        fn joins_waiting(&self) -> usize {
            let view = self.library.as_ref().unwrap().view();
            shown::Joins::of(&view).pairs().count()
        }
    }

    /// Each of two drawbars made an entity of one file unseen. Each holds an entry this
    /// build cannot read and one no member has the mark of.
    #[test]
    fn a_join_keeps_the_entries_of_both_entities() {
        let (root, other) = (Temp::new(), Temp::new());
        let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
        let now = synced(&a1, 2);
        let unknown = |n: u32| {
            toshokan::Raw::new(&format!(r#"{{"from":"a newer drawbar","n":{n}}}"#)).unwrap()
        };
        let ours = [since("a", 1, &now), since("y", 4, &a1), unknown(1)];
        let theirs = [since("z", 4, &b2), unknown(2)];
        let mut agreed = [&ours[..], &theirs[..]].concat();
        agreed.sort();
        let ours = (vec![marked(&a1, "a")], Some(list(&ours)));
        let theirs = (vec![marked(&b2, "b")], Some(list(&theirs)));
        let [mut here, _there] = made_apart(&root, &other, ours, theirs);
        here.run_one(Cmd::Refresh);
        assert_eq!(here.joins_waiting(), 0, "joined");
        let grand = here.bound("Grand.ne5p");
        let mut members = vec![marked(&a1, "a"), marked(&b2, "b")];
        members.sort();
        let stored = (members, toshokan::Field::Value(agreed));
        assert_eq!(here.links_of(grand), stored);
        assert_eq!(here.shown_links(grand), [now, b2]);
    }

    /// A keeper of the library in `root` for which the join of the two entities of
    /// Grand.ne5p waits, as its storage failed it: the one it made holds `ours` under
    /// [`LINKS`], and the one another keeper made unseen holds `theirs`.
    fn join_waits(root: &Temp, other: &Temp, [ours, theirs]: [toshokan::Raw; 2]) -> Keeper {
        fn an_append(io: &toshokan::Io) -> bool {
            matches!(io, toshokan::Io::Append { .. })
        }

        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let signs = Arc::<Signs>::default();
        let clock = Box::new(SystemClock);
        let mut here = native::keeper(&root.0, &root.local(), signs.clone(), clock);
        here.run_one(Cmd::Open);
        here.run_one(Cmd::Rescan);
        let mut there = elsewhere(root, other);
        here.linked("Grand.ne5p", vec![ours], None);
        there.linked("Grand.ne5p", vec![theirs], None);
        *signs.refuse.lock().unwrap() = Some(an_append);
        here.run_one(Cmd::Refresh);
        assert_eq!(here.joins_waiting(), 1, "the join waits");
        here
    }

    /// The two entities whose join waits each hold the same member, as an undo and a redo
    /// of the tag that made the first leave them. A Sync of it fails, asked of the entity
    /// that stays and of the one that goes.
    #[test]
    fn a_sync_of_a_member_both_entities_of_a_waiting_join_hold_fails() {
        let (root, other) = (Temp::new(), Temp::new());
        let a1 = electro("A1", 6, 1);
        let mut here = join_waits(&root, &other, [marked(&a1, "a"), marked(&a1, "a")]);
        let view = here.library.as_ref().unwrap().view();
        let joined = view.joined()[0];
        for entity in [joined.into, joined.entity] {
            let stored = here.links_of(entity);
            let said = unlinked(here.relink(vec![Relink {
                file: Key::Entity(entity),
                on: vec![on(&synced(&a1, 2))],
            }]));
            assert_eq!(said, [format!("“Grand.ne5p”: {UNJOINED}")]);
            assert_eq!(here.links_of(entity), stored);
        }
    }

    /// A join failed as its storage did, so the file is two entities' and each holds a
    /// link the app shows. On the keyboard whose member is on the entity that waits, an
    /// unlink, a Sync and a link to another slot each fail, saying why, and leave what is
    /// stored and shown. On the other keyboard a Sync counts above an entry the entity
    /// that waits holds for its member, and an unlink is made.
    #[test]
    fn a_link_write_on_a_keyboard_whose_member_waits_for_a_join_is_refused() {
        let (root, other) = (Temp::new(), Temp::new());
        let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
        let mut here = join_waits(&root, &other, [marked(&a1, "a"), marked(&b2, "b")]);
        let grand = here.bound("Grand.ne5p");
        let shown = [a1.clone(), b2.clone()];
        assert_eq!(here.shown_links(grand), shown);

        let stored = here.links_of(grand);
        let (stays, waits, mark) = match stored.0 == [marked(&a1, "a")] {
            true => (a1, b2, "a"),
            false => (b2, a1, "b"),
        };
        let moved = Link {
            held: electro("", 3, 1).held,
            ..waits.clone()
        };
        let mut said = Vec::new();
        for ask in [None, Some(synced(&waits, 2)), Some(moved)] {
            let answers = here.relink(vec![Relink {
                file: Key::Entity(grand),
                on: vec![(waits.keyboard.clone(), ask)],
            }]);
            said.extend(unlinked(answers));
            assert_eq!(here.links_of(grand), stored);
            assert_eq!(here.shown_links(grand), shown);
        }
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said.iter().all(|why| why.ends_with(UNJOINED)), "{said:?}");
        let view = here.library.as_ref().unwrap().view();
        let waiting = view.joined()[0].entity;
        here.agrees(waiting, list(&[since(mark, 5, &synced(&stays, 2))]));
        let now = synced(&synced(&stays, 2), 3);
        let agreed = toshokan::Field::Value(vec![since(mark, 6, &now)]);
        assert_eq!(here.sync(grand, &now).1, agreed);
        here.relink(vec![Relink {
            file: Key::Entity(grand),
            on: vec![(stays.keyboard.clone(), None)],
        }]);
        assert_eq!(here.joins_waiting(), 1, "the join still waits");
        assert_eq!(here.shown_links(grand), [waits]);
    }

    /// Each of two drawbars made an entity of one file unseen, and a third joined them.
    /// Before either reads the join, one syncs the link on its own entity and the other
    /// syncs or unlinks the link on its own. A sync to the entity the join deleted shows
    /// it again with no file, and the next scan joins it again: both syncs are kept. An
    /// unlink there holds nothing to show it again, and the join copied the member it
    /// took off, so it is lost. Every drawbar reads the file's links alike.
    #[test]
    fn a_link_write_to_an_entity_joined_away_unseen_is_joined_again_or_lost_alike() {
        for unlinks in [false, true] {
            let (root, other, third) = (Temp::new(), Temp::new(), Temp::new());
            let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
            let ours = (vec![marked(&a1, "a")], None);
            let theirs = (vec![marked(&b2, "b")], None);
            let [mut here, mut there] = made_apart(&root, &other, ours, theirs);
            let mut joiner = elsewhere(&root, &third);
            joiner.run_one(Cmd::Refresh);
            assert_eq!(joiner.joins_waiting(), 0, "joined");
            let now_a1 = synced(&a1, 2);
            here.sync(here.bound("Grand.ne5p"), &now_a1);
            let theirs = (!unlinks).then(|| synced(&b2, 2));
            there.relink(vec![Relink {
                file: Key::Entity(there.bound("Grand.ne5p")),
                on: vec![(b2.keyboard.clone(), theirs.clone())],
            }]);
            let wrote = [
                (&here, vec![now_a1.clone()]),
                (&there, Vec::from_iter(theirs.clone())),
            ];
            for (keeper, own) in wrote {
                assert_eq!(keeper.shown_links(keeper.bound("Grand.ne5p")), own);
            }
            let kept = match theirs {
                Some(theirs) => vec![vec![now_a1, theirs]],
                None => vec![vec![now_a1.clone()], vec![now_a1, b2]],
            };
            let mut shown = BTreeSet::new();
            for keeper in [&mut here, &mut there, &mut joiner] {
                keeper.run_one(Cmd::Refresh);
                let links = keeper.shown_links(keeper.bound("Grand.ne5p"));
                assert!(kept.contains(&links), "{unlinks}: {links:?}");
                shown.insert(links);
            }
            assert_eq!(shown.len(), 1, "alike: {shown:?}");
        }
    }

    impl Keeper {
        /// Save the piano library at `at`, new or over the file there, built from the
        /// WAVs at `wavs`, in one change as a build saves it.
        fn build(&mut self, at: &str, wavs: &[&str]) {
            let view = self.library.as_ref().unwrap().view();
            let expect = match view.listed(&RelPath::new(at).unwrap()) {
                Some(_) => self.listed(at),
                None => Expect::Absent,
            };
            let save = Intent::Save {
                id: 1,
                path: path(at),
                bytes: wavs.join("\n").into_bytes(),
                expect,
                came: Some(Came::New),
            };
            let built = Intent::BuiltFrom {
                id: 1,
                library: Key::File(path(at)),
                wavs: wavs.iter().map(|wav| Key::File(path(wav))).collect(),
            };
            let answers = self.run_one(Cmd::Intent(Intent::Batch(vec![save, built])));
            let made = |event: &Event| matches!(event, Event::Committed { result: Ok(_), .. });
            assert!(answers.iter().any(made), "{at}: {answers:?}");
        }

        /// What the app is shown the piano library at `at` was built from: each WAV's
        /// name when it was built, and the path of its file now, if it has one.
        fn built_from(&self, at: &str) -> Vec<(String, Option<String>)> {
            let view = self.library.as_ref().unwrap().view();
            let shown = super::super::shown::Shown::of(&view);
            let file = |to: toshokan::EntityId| {
                let file = view.entity(to)?.file()?;
                (file.state != toshokan::FileState::Missing).then(|| file.path.to_string())
            };
            let sources = shown.built_from.get(&self.bound(at)).into_iter().flatten();
            let sources = sources.map(|source| (source.name.clone(), source.to.and_then(file)));
            sources.collect()
        }
    }

    /// `(name, path)` of a WAV built from, as [`Keeper::built_from`] gives it.
    fn wav(name: &str, at: Option<&str>) -> (String, Option<String>) {
        (name.to_string(), at.map(str::to_string))
    }

    /// Distinct bytes for the WAV `name`, as a scan tells files apart by their contents.
    fn wav_bytes(name: &str) -> Vec<u8> {
        format!("RIFF {name} ").repeat(64).into_bytes()
    }

    #[test]
    fn a_piano_library_names_the_wavs_it_was_built_from_through_renames_in_and_outside() {
        let root = Temp::new();
        for name in ["Take-C3.wav", "Take-C4.wav"] {
            fs::write(root.at(name), wav_bytes(name)).unwrap();
        }
        let mut keeper = keeper(&root);
        keeper.build("Grand.npno", &["Take-C3.wav", "Take-C4.wav"]);
        assert_eq!(
            keeper.built_from("Grand.npno"),
            [
                wav("Take-C3.wav", Some("Take-C3.wav")),
                wav("Take-C4.wav", Some("Take-C4.wav")),
            ]
        );

        let expect = keeper.listed("Take-C3.wav");
        keeper.run_one(Cmd::Intent(Intent::Move {
            moves: vec![Moving {
                from: path("Take-C3.wav"),
                to: path("Low.wav"),
                expect,
            }],
        }));
        fs::rename(root.at("Take-C4.wav"), root.at("High.wav")).unwrap();
        keeper.run_one(Cmd::Rescan);
        assert_eq!(
            keeper.built_from("Grand.npno"),
            [
                wav("Take-C3.wav", Some("Low.wav")),
                wav("Take-C4.wav", Some("High.wav")),
            ]
        );
    }

    #[test]
    fn building_again_keeps_one_member_for_a_renamed_wav_and_drops_one_no_longer_used() {
        let root = Temp::new();
        for name in ["A.wav", "B.wav"] {
            fs::write(root.at(name), wav_bytes(name)).unwrap();
        }
        let mut keeper = keeper(&root);
        keeper.build("Grand.npno", &["A.wav", "B.wav"]);
        let expect = keeper.listed("A.wav");
        keeper.run_one(Cmd::Intent(Intent::Move {
            moves: vec![Moving {
                from: path("A.wav"),
                to: path("C.wav"),
                expect,
            }],
        }));
        keeper.build("Grand.npno", &["C.wav"]);
        let view = keeper.library.as_ref().unwrap().view();
        let grand = keeper.bound("Grand.npno");
        let members = view.folded().members(grand, BUILT_FROM.name());
        assert_eq!(members.len(), 1, "{members:?}");
        assert_eq!(
            keeper.built_from("Grand.npno"),
            [wav("A.wav", Some("C.wav"))]
        );
    }

    #[test]
    fn a_deleted_wav_is_shown_missing_by_its_name_until_undo_brings_it_back() {
        let root = Temp::new();
        fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
        let mut keeper = keeper(&root);
        keeper.build("Grand.npno", &["Take.wav"]);
        let files = vec![(path("Take.wav"), keeper.listed("Take.wav"))];
        keeper.run_one(Cmd::Intent(Intent::Delete { files }));
        assert_eq!(keeper.built_from("Grand.npno"), [wav("Take.wav", None)]);
        keeper.run_one(Cmd::Undo);
        assert_eq!(
            keeper.built_from("Grand.npno"),
            [wav("Take.wav", Some("Take.wav"))]
        );
    }

    /// Two drawbars each build a piano library from Take.wav before either reads the
    /// other's, so each makes an entity of it. Once each has read both and one has
    /// joined the two, each library names the one entity bound to Take.wav.
    #[test]
    fn libraries_two_drawbars_built_from_one_wav_unseen_name_its_one_entity_on_both() {
        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
        let (mut here, mut there) = (keeper(&root), elsewhere(&root, &other));
        here.build("Here.npno", &["Take.wav"]);
        before_it_arrives(&root, &here, || there.build("There.npno", &["Take.wav"]));
        assert_ne!(
            here.bound("Take.wav"),
            there.bound("Take.wav"),
            "made apart"
        );
        for keeper in [&mut here, &mut there] {
            keeper.run_one(Cmd::Refresh);
        }
        here.run_one(Cmd::Refresh);
        for keeper in [&here, &there] {
            assert_eq!(keeper.joins_waiting(), 0, "joined");
            let view = keeper.library.as_ref().unwrap().view();
            let take = keeper.bound("Take.wav");
            for library in ["Here.npno", "There.npno"] {
                let related = view.relations(BUILT_FROM).related;
                let from = keeper.bound(library);
                let named = related.iter().filter(|related| related.from == from);
                let named: Vec<_> = named.map(|related| related.to).collect();
                assert_eq!(named, [Some(take)], "{library}");
                assert_eq!(
                    keeper.built_from(library),
                    [wav("Take.wav", Some("Take.wav"))]
                );
            }
        }
    }

    /// Two drawbars each build from Take.wav unseen, and a third joins their entities of
    /// it. The drawbar whose entity was joined away tags it before it reads the join,
    /// which shows that entity again with no file. The next scan joins it again: the tag
    /// is on Take.wav, and both libraries name Take.wav's file.
    #[test]
    fn an_entity_a_write_shows_again_after_its_join_is_joined_again() {
        let (root, other, third) = (Temp::new(), Temp::new(), Temp::new());
        fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
        let (mut here, mut there) = (keeper(&root), elsewhere(&root, &other));
        here.build("Here.npno", &["Take.wav"]);
        before_it_arrives(&root, &here, || there.build("There.npno", &["Take.wav"]));
        let mut joiner = elsewhere(&root, &third);
        joiner.run_one(Cmd::Refresh);
        assert_eq!(joiner.joins_waiting(), 0, "joined");
        let [ours, theirs] = [&here, &there].map(|keeper| keeper.bound("Take.wav"));
        let (stays, goes) = (ours.min(theirs), ours.max(theirs));
        let tagger = if goes == ours { &mut here } else { &mut there };
        tagger.run_one(Cmd::Intent(Intent::Tag {
            files: vec![Key::Entity(goes)],
            name: "Keep".into(),
            make: false,
        }));
        for keeper in [&mut here, &mut there, &mut joiner] {
            keeper.run_one(Cmd::Refresh);
        }
        for keeper in [&mut here, &mut there, &mut joiner] {
            keeper.run_one(Cmd::Refresh);
            let view = keeper.library.as_ref().unwrap().view();
            assert!(view.entity(goes).is_none(), "joined again");
            assert_eq!(view.resolve(goes), Some(stays));
            let tags = view.entity(stays).unwrap().members(TAGS).values;
            assert_eq!(tags, ["Keep"]);
            for library in ["Here.npno", "There.npno"] {
                assert_eq!(
                    keeper.built_from(library),
                    [wav("Take.wav", Some("Take.wav"))]
                );
            }
        }
    }

    /// A build naming a WAV that is not in the library is refused whole: the library is
    /// not saved, and the answer says which WAV could not be named.
    #[test]
    fn a_build_naming_a_wav_not_in_the_library_is_refused_and_says_which() {
        let root = Temp::new();
        fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
        let mut keeper = keeper(&root);
        let save = Intent::Save {
            id: 1,
            path: path("Grand.npno"),
            bytes: b"grand".to_vec(),
            expect: Expect::Absent,
            came: Some(Came::New),
        };
        let built = Intent::BuiltFrom {
            id: 1,
            library: Key::File(path("Grand.npno")),
            wavs: vec![Key::File(path("Take.wav")), Key::File(path("Gone.wav"))],
        };
        let answers = keeper.run_one(Cmd::Intent(Intent::Batch(vec![save, built])));
        let said: Vec<&super::super::Unnamed> = answers
            .iter()
            .filter_map(|event| match event {
                Event::BuiltFrom { id: 1, result } => result.as_ref().err(),
                _ => None,
            })
            .collect();
        let gone = [Key::File(path("Gone.wav"))];
        assert!(
            matches!(&said[..], [unnamed] if unnamed.wavs == gone && unnamed.why.contains("“Gone.wav”")),
            "{answers:?}"
        );
        let refused = |event: &Event| {
            matches!(
                event,
                Event::Saved {
                    result: Err(Failure::Moved),
                    ..
                }
            )
        };
        assert!(answers.iter().any(refused), "{answers:?}");
        assert!(!root.at("Grand.npno").exists(), "not saved");
    }

    #[test]
    fn a_library_saved_with_the_wav_it_was_built_from_names_it() {
        let root = Temp::new();
        let mut keeper = keeper(&root);
        let save = |at: &str, bytes: Vec<u8>, came| Intent::Save {
            id: 1,
            path: path(at),
            bytes,
            expect: Expect::Absent,
            came,
        };
        let built = Intent::BuiltFrom {
            id: 1,
            library: Key::File(path("Grand.npno")),
            wavs: vec![Key::File(path("Take.wav"))],
        };
        let parts = vec![
            save("Take.wav", wav_bytes("Take.wav"), None),
            save("Grand.npno", b"grand".to_vec(), Some(Came::New)),
            built,
        ];
        let answers = keeper.run_one(Cmd::Intent(Intent::Batch(parts)));
        let made = |event: &Event| matches!(event, Event::Committed { result: Ok(_), .. });
        assert!(answers.iter().any(made), "{answers:?}");
        assert_eq!(
            keeper.built_from("Grand.npno"),
            [wav("Take.wav", Some("Take.wav"))]
        );
    }

    /// Another drawbar made an entity of Take.wav since this one last read the library:
    /// a build here names that entity and makes none of its own.
    #[test]
    fn a_build_names_the_entity_another_drawbar_made_of_its_wav_since() {
        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
        let (mut here, mut there) = (keeper(&root), elsewhere(&root, &other));
        there.run_one(Cmd::Intent(Intent::Tag {
            files: vec![Key::File(path("Take.wav"))],
            name: "Keep".into(),
            make: false,
        }));
        here.build("Grand.npno", &["Take.wav"]);
        assert_eq!(here.joins_waiting(), 0);
        assert_eq!(here.bound("Take.wav"), there.bound("Take.wav"));
    }

    impl Keeper {
        /// Make, in a change no undo takes back and without reading the library first,
        /// an entity of Grand.npno and one of Take.wav, the first naming the second
        /// under [`BUILT_FROM`].
        fn named_apart(&mut self) {
            let view = self.library.as_ref().unwrap().view();
            let expect = |at: &str| {
                let listed = view.listed(&RelPath::new(at).unwrap()).unwrap();
                Expect::Listed {
                    len: listed.len,
                    modified: listed.modified,
                }
            };
            let (grand, take) = (expect("Grand.npno"), expect("Take.wav"));
            let library = self.library.as_mut().unwrap();
            let (made, wav) = library.intent("Build").create(|e| {
                e.adopt(&RelPath::new("Take.wav").unwrap(), take);
            });
            let (made, piano) = made.create(|e| {
                e.adopt(&RelPath::new("Grand.npno").unwrap(), grand);
            });
            let recording = Recording {
                to: wav,
                name: "Take.wav".into(),
            };
            let made = made.add(piano, BUILT_FROM, recording);
            drawbar_usb::block_on(made.as_final().commit()).unwrap();
        }
    }

    /// Two drawbars each name Take.wav from Grand.npno before either reads the other's,
    /// each by an entity of its own. Once the entities are joined, the library lists the
    /// WAV once, and building it again leaves one member.
    #[test]
    fn a_wav_named_through_two_entities_is_listed_once_and_built_again_into_one_member() {
        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Grand.npno"), b"grand").unwrap();
        fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
        let (mut here, mut there) = (keeper(&root), elsewhere(&root, &other));
        here.named_apart();
        there.named_apart();
        here.run_one(Cmd::Refresh);
        assert_eq!(here.joins_waiting(), 0, "joined");
        let members = |keeper: &Keeper| {
            let view = keeper.library.as_ref().unwrap().view();
            let grand = keeper.bound("Grand.npno");
            view.folded().members(grand, BUILT_FROM.name()).len()
        };
        assert_eq!(members(&here), 2);
        let once = [wav("Take.wav", Some("Take.wav"))];
        assert_eq!(here.built_from("Grand.npno"), once);
        here.build("Grand.npno", &["Take.wav"]);
        assert_eq!(members(&here), 1);
        assert_eq!(here.built_from("Grand.npno"), once);
    }

    impl Keeper {
        /// `built` with the entity of the file at `path` as this keeper last read the
        /// library, made where it has none.
        fn entity_at<'l>(
            built: Built<'l, Counted<Blocking>>,
            view: &View,
            path: &str,
        ) -> (Built<'l, Counted<Blocking>>, toshokan::EntityId) {
            let at = RelPath::new(path).unwrap();
            if let Some(entity) = view.at(&at) {
                return (built, entity.id());
            }
            let listed = view.listed(&at).unwrap();
            let expect = Expect::Listed {
                len: listed.len,
                modified: listed.modified,
            };
            built.create(|e| {
                e.adopt(&at, expect);
            })
        }

        /// Put `tag` on the file at `path`, without reading the library first.
        fn tag_unseen(&mut self, path: &str, tag: &str) {
            let library = self.library.as_mut().unwrap();
            let view = library.view();
            let (built, entity) = Keeper::entity_at(library.intent("Tag"), &view, path);
            let built = built.add(entity, TAGS, tag.to_string());
            drawbar_usb::block_on(built.commit()).unwrap();
        }

        /// Have Grand.npno name Take.wav as built from, without reading the library
        /// first.
        fn build_unseen(&mut self) {
            let library = self.library.as_mut().unwrap();
            let view = library.view();
            let (built, wav) = Keeper::entity_at(library.intent("Build"), &view, "Take.wav");
            let (built, piano) = Keeper::entity_at(built, &view, "Grand.npno");
            let recording = Recording {
                to: wav,
                name: "Take.wav".into(),
            };
            let built = built.add(piano, BUILT_FROM, recording);
            drawbar_usb::block_on(built.commit()).unwrap();
        }
    }

    /// Take into `shown` what each of `answers` changed of what the app is shown.
    fn shows(shown: &mut super::super::shown::Shown, answers: Vec<Event>) {
        for answer in answers {
            let viewed = match answer {
                Event::Opened(Ok(opened)) => opened.viewed,
                Event::Scanned(Ok(viewed)) => viewed,
                Event::Committed {
                    result: Ok(viewed), ..
                } => viewed,
                _ => continue,
            };
            shown.apply(viewed.shown);
        }
    }

    /// Three drawbars tag Take.wav and Grand.npno, build Grand.npno from Take.wav, each
    /// through the entities it last read, and read the library at random, joining as a
    /// scan finds. Once each has read the library twice more, nothing waits, every tag and
    /// Built from written is on the entity that holds its file, naming Take.wav's, and
    /// what each sent the app adds up to the whole library.
    #[test]
    fn what_three_drawbars_write_through_entities_joined_unseen_ends_on_each_files_entity() {
        for seed in 0..12u64 {
            let root = Temp::new();
            fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
            fs::write(root.at("Grand.npno"), b"grand").unwrap();
            let locals = [Temp::new(), Temp::new(), Temp::new()];
            let mut shown = vec![super::super::shown::Shown::default(); 3];
            let mut keepers: Vec<Keeper> = locals
                .iter()
                .zip(&mut shown)
                .map(|(local, shown)| {
                    let clock = Box::new(SystemClock);
                    let mut keeper = native::keeper(&root.0, &local.0, Arc::default(), clock);
                    for cmd in [Cmd::Open, Cmd::Rescan] {
                        shows(shown, keeper.run_one(cmd));
                    }
                    keeper
                })
                .collect();
            let mut random = seed.wrapping_mul(6364136223846793005) | 1;
            let mut next = |below: u64| {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                random % below
            };
            let mut wrote: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
            let mut built = false;
            for step in 0..24 {
                let at = next(3) as usize;
                let keeper = &mut keepers[at];
                match next(4) {
                    0 => shows(&mut shown[at], keeper.run_one(Cmd::Refresh)),
                    3 => {
                        keeper.build_unseen();
                        built = true;
                    }
                    file => {
                        let path = ["Take.wav", "Grand.npno"][file as usize - 1];
                        let tag = format!("{step}");
                        keeper.tag_unseen(path, &tag);
                        wrote.entry(path).or_default().insert(tag);
                    }
                }
            }
            for _ in 0..2 {
                for (keeper, shown) in keepers.iter_mut().zip(&mut shown) {
                    shows(shown, keeper.run_one(Cmd::Refresh));
                }
            }
            for (keeper, shown) in keepers.iter().zip(&shown) {
                assert_eq!(keeper.joins_waiting(), 0, "{seed}: waits");
                let view = keeper.library.as_ref().unwrap().view();
                let whole = super::super::shown::Shown::of(&view);
                assert_eq!(*shown, whole, "{seed}: what the app was sent");
                for (path, tags) in &wrote {
                    let held = view.entity(keeper.bound(path)).unwrap();
                    let worn: BTreeSet<String> = held.members(TAGS).values.into_iter().collect();
                    assert!(worn.is_superset(tags), "{seed}: {path} {worn:?} {tags:?}");
                }
                let related = view.relations(BUILT_FROM).related;
                assert_eq!(!related.is_empty(), built, "{seed}");
                for related in related {
                    assert_eq!(related.from, keeper.bound("Grand.npno"), "{seed}");
                    assert_eq!(related.to, Some(keeper.bound("Take.wav")), "{seed}");
                }
            }
        }
    }

    /// Two drawbars each tag Grand.ne5p Live through an entity of its own, and their join
    /// waits, as storage failed it. An untag of the file takes the tag off both, so the
    /// join does not bring it back.
    #[test]
    fn an_untag_while_a_join_waits_takes_the_tag_off_both_entities() {
        fn an_append(io: &toshokan::Io) -> bool {
            matches!(io, toshokan::Io::Append { .. })
        }

        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let signs = Arc::<Signs>::default();
        let clock = Box::new(SystemClock);
        let mut here = native::keeper(&root.0, &root.local(), signs.clone(), clock);
        here.run_one(Cmd::Open);
        here.run_one(Cmd::Rescan);
        let mut there = elsewhere(&root, &other);
        here.tag_unseen("Grand.ne5p", "Live");
        there.tag_unseen("Grand.ne5p", "Live");
        *signs.refuse.lock().unwrap() = Some(an_append);
        here.run_one(Cmd::Refresh);
        assert_eq!(here.joins_waiting(), 1, "the join waits");
        *signs.refuse.lock().unwrap() = None;
        let grand = here.bound("Grand.ne5p");
        here.run_one(Cmd::Intent(Intent::Untag {
            entities: vec![grand],
            name: "Live".into(),
        }));
        here.run_one(Cmd::Refresh);
        assert_eq!(here.joins_waiting(), 0, "joined");
        let view = here.library.as_ref().unwrap().view();
        let worn = view.entity(here.bound("Grand.ne5p")).unwrap().members(TAGS);
        assert_eq!(worn.values, Vec::<String>::new());
    }

    /// This drawbar's build made the entity of Take.wav, another drawbar's library names
    /// it, and this one undoes its build, before or after it reads the other's. Each
    /// shows that library's WAV as missing, by its name.
    #[test]
    fn a_wav_whose_entity_an_undo_ended_shows_missing_by_its_name() {
        for read_first in [false, true] {
            let (root, other) = (Temp::new(), Temp::new());
            fs::write(root.at("Take.wav"), wav_bytes("Take.wav")).unwrap();
            let (mut here, mut there) = (keeper(&root), elsewhere(&root, &other));
            here.build("Here.npno", &["Take.wav"]);
            there.run_one(Cmd::Refresh);
            there.build("There.npno", &["Take.wav"]);
            if read_first {
                here.run_one(Cmd::Refresh);
            }
            here.run_one(Cmd::Undo);
            assert!(!root.at("Here.npno").exists(), "{read_first}: undone");
            for keeper in [&mut here, &mut there] {
                keeper.run_one(Cmd::Refresh);
                let missing = [wav("Take.wav", None)];
                assert_eq!(keeper.built_from("There.npno"), missing, "{read_first}");
            }
        }
    }

    /// The first of a join's two changes gives the entity that stays the entries of the
    /// other; the second, the join, fails as its storage does.
    #[test]
    fn a_join_whose_second_change_fails_reports_the_first_and_is_made_by_the_next_scan() {
        use std::sync::atomic::AtomicUsize;
        use toshokan::report::{By, What};

        fn second_append(io: &toshokan::Io) -> bool {
            static SEEN: AtomicUsize = AtomicUsize::new(0);
            matches!(io, toshokan::Io::Append { .. }) && SEEN.fetch_add(1, Ordering::Relaxed) == 1
        }

        let (root, other) = (Temp::new(), Temp::new());
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let signs = Arc::<Signs>::default();
        let clock = Box::new(SystemClock);
        let mut here = native::keeper(&root.0, &root.local(), signs.clone(), clock);
        here.run_one(Cmd::Open);
        here.run_one(Cmd::Rescan);
        let mut there = elsewhere(&root, &other);
        let (a1, b2) = (electro("A1", 6, 1), electro("B2", 9, 1));
        let entries = [
            since("a", 1, &synced(&a1, 2)),
            since("b", 1, &synced(&b2, 2)),
        ];
        let ours = Some(list(&entries[..1]));
        here.linked("Grand.ne5p", vec![marked(&a1, "a")], ours);
        let theirs = Some(list(&entries[1..]));
        there.linked("Grand.ne5p", vec![marked(&b2, "b")], theirs);

        *signs.refuse.lock().unwrap() = Some(second_append);
        let answers = here.run_one(Cmd::Refresh);
        let unjoined = |event: &Event| matches!(event, Event::Unjoined(_));
        assert!(answers.iter().any(unjoined), "{answers:?}");
        assert_eq!(here.joins_waiting(), 1, "not joined");
        let grand = here.bound("Grand.ne5p");
        let agreed = toshokan::Field::Value(entries.to_vec());
        assert_eq!(here.links_of(grand).1, agreed, "the first change");
        let gave = |change: &toshokan::report::Change| {
            let field = What::Field(AGREED.name().to_owned());
            (change.entity, &change.what, &change.by) == (grand, &field, &By::This)
        };
        let reported = |event: &Event| matches!(event, Event::Scanned(Ok(viewed)) if viewed.changes.iter().any(gave));
        assert!(answers.iter().any(reported), "{answers:?}");

        here.run_one(Cmd::Refresh);
        assert_eq!(here.joins_waiting(), 0, "joined");
        let mut members = vec![marked(&a1, "a"), marked(&b2, "b")];
        members.sort();
        assert_eq!(here.links_of(here.bound("Grand.ne5p")), (members, agreed));
    }

    /// Run `apart` while what `keeper` logged is out of the library in `root`, as before
    /// a sync of the folder brings it.
    fn before_it_arrives<T>(root: &Temp, keeper: &Keeper, apart: impl FnOnce() -> T) -> T {
        let library = keeper.library.as_ref().unwrap();
        let writer = library.writer_id().expect("it has written").to_string();
        let log = root.at(".drawbar/library/writers.2").join(writer);
        let held = Temp::new();
        fs::rename(&log, held.at("writer")).unwrap();
        let done = apart();
        fs::rename(held.at("writer"), &log).unwrap();
        done
    }

    /// One drawbar links a file on two keyboards and another syncs the first twice. A
    /// third reads the syncs before the link arrives and stores the file's links for
    /// another keyboard; once the link arrives it syncs the first keyboard on. A fourth,
    /// which read all but the third's writes, syncs the second keyboard.
    #[test]
    fn a_sync_stands_over_the_ones_before_it_though_they_arrived_before_their_link() {
        let root = Temp::new();
        let locals = [Temp::new(), Temp::new(), Temp::new()];
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut made = keeper(&root);
        let grand = made.linked("Grand.ne5p", vec![], None);
        let mut linked = elsewhere(&root, &locals[0]).marking();
        let (a1, c3) = (electro("A1", 6, 1), electro("C3", 3, 1));
        linked.relink(vec![Relink {
            file: Key::Entity(grand),
            on: vec![on(&a1), on(&c3)],
        }]);
        made.run_one(Cmd::Refresh);
        let twice = synced(&synced(&a1, 2), 3);
        made.sync(grand, &synced(&a1, 2));
        made.sync(grand, &twice);
        let mut away = elsewhere(&root, &locals[1]);
        assert_eq!(away.shown_links(grand), [twice.clone(), c3.clone()]);

        let mut early = before_it_arrives(&root, &linked, || {
            let mut early = elsewhere(&root, &locals[2]);
            assert_eq!(early.shown_links(grand), [], "the link has not arrived");
            let read = toshokan::Field::Value(vec![since(&mark(0), 2, &twice)]);
            assert_eq!(early.links_of(grand).1, read, "its syncs have");
            early.sync(grand, &electro("B2", 9, 1));
            early
        });
        early.run_one(Cmd::Refresh);
        let last = synced(&twice, 4);
        early.sync(grand, &last);
        away.sync(grand, &synced(&c3, 2));

        for keeper in [&mut made, &mut linked, &mut away, &mut early] {
            keeper.run_one(Cmd::Refresh);
            let shown = keeper.shown_links(grand);
            let on_a1 = shown.iter().find(|link| link.keyboard == a1.keyboard);
            assert_eq!(on_a1, Some(&last), "the last sync");
        }
    }

    /// Two drawbars each link a file to one slot before either sees the other's link,
    /// and the first syncs it. A third, which read both links and not the sync, syncs
    /// that keyboard and so keeps one member. The first then reads the second's link,
    /// not the third's write, and syncs again.
    #[test]
    fn a_file_two_drawbars_linked_to_one_slot_unseen_stays_linked_whoever_settles_it() {
        let root = Temp::new();
        let locals = [Temp::new(), Temp::new()];
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut first = keeper(&root).marking();
        let grand = first.linked("Grand.ne5p", vec![], None);
        let mut second = elsewhere(&root, &locals[0]);
        second.marks = keys::Marks::new(9);
        let a1 = electro("A1", 6, 1);
        first.sync(grand, &a1);
        second.sync(grand, &a1);
        let mut third = elsewhere(&root, &locals[1]);
        assert_eq!(third.links_of(grand).0.len(), 2, "a member of each");
        first.sync(grand, &synced(&a1, 2));
        third.sync(grand, &synced(&a1, 3));
        before_it_arrives(&root, &third, || first.run_one(Cmd::Refresh));
        first.sync(grand, &synced(&synced(&a1, 2), 4));

        let synced_on = [synced(&a1, 3), synced(&synced(&a1, 2), 4)];
        let mut shown = BTreeSet::new();
        for keeper in [&mut first, &mut second, &mut third] {
            keeper.run_one(Cmd::Refresh);
            let links = keeper.shown_links(grand);
            assert!(
                matches!(&links[..], [link] if synced_on.contains(link)),
                "linked, as one of the two syncs left it: {links:?}"
            );
            shown.insert(links);
        }
        assert_eq!(shown.len(), 1, "alike: {shown:?}");
    }

    /// A save to the path of a tagged file deleted outside drawbar writes that entity's
    /// file, in sync, rather than a file of its own the entity then finds changed.
    #[test]
    fn a_save_where_a_tagged_file_went_missing_is_its_entitys_file() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&root);
        keeper.run_one(Cmd::Intent(Intent::Tag {
            files: vec![Key::File(path("Grand.ne5p"))],
            name: "Sunday".into(),
            make: false,
        }));
        fs::remove_file(root.at("Grand.ne5p")).unwrap();
        keeper.run_one(Cmd::Rescan);
        let view = keeper.library.as_ref().unwrap().view();
        let entity = view.entities()[0].id();
        assert_eq!(
            view.entity(entity).unwrap().file().unwrap().state,
            toshokan::FileState::Missing
        );
        keeper.run_one(Cmd::Intent(Intent::Save {
            id: 1,
            path: path("Grand.ne5p"),
            bytes: b"grand, saved again".to_vec(),
            expect: Expect::Absent,
            came: None,
        }));
        let view = keeper.library.as_ref().unwrap().view();
        let file = view.entity(entity).unwrap().file().unwrap();
        assert_eq!(file.state, toshokan::FileState::InSync);
    }

    /// The keeper of the library in `root`, not opened yet.
    fn unopened(root: &Temp) -> Keeper {
        native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        )
    }

    /// A copy of the library in `from`, as File ▸ Export library saves it,
    /// in a folder of its own.
    fn saved(from: &Temp) -> (Temp, std::path::PathBuf) {
        let saved = Temp::new();
        fs::write(saved.at("copy.zip"), super::super::copy::saved(&from.0)).unwrap();
        let at = saved.at("copy.zip");
        (saved, at)
    }

    #[test]
    fn a_copy_opened_into_an_empty_library_brings_its_files_and_their_tags() {
        let from = Temp::new();
        fs::create_dir(from.at("Set")).unwrap();
        fs::write(from.at("Set/Grand.ne5p"), b"grand").unwrap();
        let mut keeper = keeper(&from);
        keeper.run_one(Cmd::Intent(Intent::Tag {
            files: vec![Key::File(path("Set/Grand.ne5p"))],
            name: "Live".into(),
            make: false,
        }));
        drawbar_usb::block_on(keeper.close());
        let (_saved, copy) = saved(&from);

        let to = Temp::new();
        let mut keeper = unopened(&to);
        let restored = keeper.run_one(Cmd::Restore(copy));
        assert!(
            matches!(restored[..], [Event::Restored(Ok(1))]),
            "{restored:?}"
        );
        let opened = keeper.run_one(Cmd::Open);
        assert!(matches!(opened[..], [Event::Opened(Ok(_))]), "{opened:?}");
        keeper.run_one(Cmd::Rescan);
        assert_eq!(to.read("Set/Grand.ne5p"), b"grand");
        let view = keeper.library.as_ref().unwrap().view();
        let entity = view.entities()[0].id();
        let worn = view.entity(entity).unwrap().members(TAGS).values;
        assert_eq!(worn.into_iter().collect::<Vec<_>>(), ["Live"]);
    }

    #[test]
    fn a_copy_is_not_opened_into_a_library_that_holds_files() {
        let from = Temp::new();
        fs::write(from.at("a.ne5p"), b"a").unwrap();
        let (_saved, copy) = saved(&from);
        let to = Temp::new();
        fs::write(to.at("b.ne5p"), b"b").unwrap();
        let answers = unopened(&to).run_one(Cmd::Restore(copy));
        let [Event::Restored(Err(why))] = &answers[..] else {
            panic!("{answers:?}")
        };
        assert!(why.contains("already holds files"), "{why}");
        assert_eq!(to.names(""), ["b.ne5p"]);
    }

    #[test]
    fn a_damaged_copy_takes_back_what_it_wrote() {
        let from = Temp::new();
        fs::write(from.at("a.ne5p"), b"first").unwrap();
        fs::write(from.at("b.ne5p"), b"second").unwrap();
        let (saved, copy) = saved(&from);
        let mut bytes = fs::read(&copy).unwrap();
        let at = bytes.windows(6).position(|run| run == b"second").unwrap();
        bytes[at] ^= 1;
        fs::write(&copy, bytes).unwrap();
        let to = Temp::new();
        let answers = unopened(&to).run_one(Cmd::Restore(copy));
        let [Event::Restored(Err(why))] = &answers[..] else {
            panic!("{answers:?}")
        };
        assert!(why.contains("damaged"), "{why}");
        assert!(to.names("").is_empty(), "{:?}", to.names(""));
        drop(saved);
    }

    /// A copy is not opened into a library another window holds open, even one that has
    /// written nothing, and what that window saves meanwhile stays.
    #[test]
    fn a_copy_is_not_opened_into_a_library_another_window_has_open() {
        let from = Temp::new();
        fs::write(from.at("a.ne5p"), b"a").unwrap();
        let (_saved, copy) = saved(&from);
        let to = Temp::new();
        let mut other = keeper(&to);
        let answers = unopened(&to).run_one(Cmd::Restore(copy.clone()));
        let [Event::Restored(Err(why))] = &answers[..] else {
            panic!("{answers:?}")
        };
        assert!(why.contains("another tab or window"), "{why}");
        other.run_one(Cmd::Intent(Intent::Save {
            id: 1,
            path: path("theirs.ne5p"),
            bytes: b"theirs".to_vec(),
            expect: Expect::Absent,
            came: None,
        }));
        assert_eq!(to.read("theirs.ne5p"), b"theirs");
        drawbar_usb::block_on(other.close());
        drop(other);
        let answers = unopened(&to).run_one(Cmd::Restore(copy));
        let [Event::Restored(Err(why))] = &answers[..] else {
            panic!("{answers:?}")
        };
        assert!(why.contains("already holds files"), "once it closes: {why}");
        assert_eq!(to.read("theirs.ne5p"), b"theirs");
    }

    /// Storage that, as the copy opened through it writes its first file, opens `other`'s
    /// copy into the same library from another window, and keeps how that went.
    struct Racing {
        fs: Counted<Blocking>,
        other: std::cell::RefCell<Option<(Counted<Blocking>, std::path::PathBuf)>>,
        raced: std::cell::RefCell<Option<Result<usize, String>>>,
    }

    impl Fs for Racing {
        fn capabilities(&self, root: Root) -> toshokan::io::Capabilities {
            self.fs.capabilities(root)
        }

        async fn perform(&self, io: toshokan::Io) -> toshokan::io::IoResult {
            let entry = matches!(&io, toshokan::Io::Create { path, .. }
                if path.as_str() != super::super::copy::OPENING);
            let other = entry.then(|| self.other.borrow_mut().take()).flatten();
            if let Some((other, copy)) = other {
                let raced = super::super::copy::restore(&other, &copy).await;
                *self.raced.borrow_mut() = Some(raced);
            }
            self.fs.perform(io).await
        }
    }

    #[test]
    fn a_copy_is_not_opened_while_another_window_opens_one() {
        let from = Temp::new();
        fs::write(from.at("a.ne5p"), b"a").unwrap();
        let (_saved, copy) = saved(&from);
        let other = Temp::new();
        fs::write(other.at("b.ne5p"), b"b").unwrap();
        let (_other_saved, other_copy) = saved(&other);
        let to = Temp::new();
        let (fs, _) = unopened(&to).unopened.take().unwrap();
        let (second, _) = unopened(&to).unopened.take().unwrap();
        let racing = Racing {
            fs,
            other: std::cell::RefCell::new(Some((second, other_copy))),
            raced: std::cell::RefCell::default(),
        };
        let restored = drawbar_usb::block_on(super::super::copy::restore(&racing, &copy));
        assert_eq!(restored, Ok(1));
        let raced = racing.raced.take().expect("the second copy was tried");
        let why = raced.expect_err("the second copy is refused");
        assert!(why.contains("another tab or window"), "{why}");
        assert!(!to.at("b.ne5p").exists(), "the second copy wrote nothing");
    }

    /// A save of `name`, as an asset new to the library.
    fn new_file(name: &str) -> Cmd {
        Cmd::Intent(Intent::Save {
            id: 1,
            path: path(name),
            bytes: name.as_bytes().to_vec(),
            expect: Expect::Absent,
            came: None,
        })
    }

    /// Every window holds a lock of its own: one past them all is refused before it
    /// writes anything, and opens once another closes. The windows holding one write
    /// side by side.
    #[test]
    fn a_window_past_every_lock_held_does_not_open_the_library() {
        let root = Temp::new();
        let mut windows: Vec<Keeper> = (0..16).map(|_| keeper(&root)).collect();
        for (at, window) in windows.iter_mut().take(2).enumerate() {
            let answers = window.run_one(new_file(&format!("{at}.ne5p")));
            assert!(
                answers
                    .iter()
                    .any(|event| matches!(event, Event::Saved { result: Ok(_), .. })),
                "{answers:?}"
            );
        }
        let names = root.names("");
        let mut last = native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        );
        let answers = last.run_one(Cmd::Open);
        let [Event::Opened(Err(why))] = &answers[..] else {
            panic!("{answers:?}")
        };
        assert!(why.contains("16 tabs or windows"), "{why}");
        assert_eq!(root.names(""), names, "nothing written");

        let mut closed = windows.pop().unwrap();
        drawbar_usb::block_on(closed.close());
        let mut next = keeper(&root);
        let answers = next.run_one(new_file("next.ne5p"));
        assert!(
            answers
                .iter()
                .any(|event| matches!(event, Event::Saved { result: Ok(_), .. })),
            "{answers:?}"
        );
    }

    /// One window of an install takes in the list an older drawbar kept: another tries
    /// nothing while the first holds the take-in lock, nor once the library holds the list,
    /// though it has not read the library since.
    #[test]
    fn a_take_in_another_window_makes_or_made_is_not_tried() {
        let root = Temp::new();
        let take_in = || {
            Cmd::Intent(Intent::Batch(vec![
                Intent::TakeIn {
                    tags: Vec::new(),
                    hash: "list".to_string(),
                },
                Intent::MakeDir { path: path("Gig") },
            ]))
        };
        let elsewhere = |answers: &[Event]| {
            let committed = answers.iter().any(|event| {
                matches!(
                    event,
                    Event::Committed {
                        made: None,
                        result: Ok(_),
                        ..
                    }
                )
            });
            matches!(answers.first(), Some(Event::TakenInElsewhere)) && committed
        };
        let mut first = keeper(&root);
        let mut second = keeper(&root);
        fn fs(keeper: &Keeper) -> &Counted<Blocking> {
            keeper.library.as_ref().unwrap().fs()
        }
        let held = drawbar_usb::block_on(fs(&first).perform(Io::Lock { name: taking_in() }));
        assert_eq!(held, Ok(Reply::Lock(Lock::Acquired)));
        let answers = second.run_one(take_in());
        assert!(elsewhere(&answers), "while the lock is held: {answers:?}");
        assert!(!root.names("").contains(&"Gig".to_string()), "nothing made");

        drawbar_usb::block_on(fs(&first).perform(Io::Unlock { name: taking_in() })).unwrap();
        first.run_one(take_in());
        assert!(root.names("").contains(&"Gig".to_string()), "taken in");
        let answers = second.run_one(take_in());
        assert!(elsewhere(&answers), "once taken in: {answers:?}");
    }

    /// Storage whose locks fail.
    struct Unlockable(Counted<Blocking>);

    impl Fs for Unlockable {
        fn capabilities(&self, root: Root) -> toshokan::io::Capabilities {
            self.0.capabilities(root)
        }

        async fn perform(&self, io: toshokan::Io) -> toshokan::io::IoResult {
            match io {
                toshokan::Io::Lock { .. } => Err(IoError::Other("no locks here".into())),
                io => self.0.perform(io).await,
            }
        }
    }

    /// Storage whose syncs in the library folder fail once `failing` is set.
    struct Unsynced(Counted<Blocking>, Rc<std::cell::Cell<bool>>);

    impl Fs for Unsynced {
        fn capabilities(&self, root: Root) -> toshokan::io::Capabilities {
            self.0.capabilities(root)
        }

        async fn perform(&self, io: toshokan::Io) -> toshokan::io::IoResult {
            match io {
                toshokan::Io::Sync {
                    root: Root::Folder, ..
                } if self.1.get() => Err(IoError::Other("no syncs here".into())),
                io => self.0.perform(io).await,
            }
        }
    }

    /// Storage that renames no folder whole, and whose listings of the folders of the
    /// library folder that `fails` picks fail once `failing` is set.
    struct Unlisted {
        fs: Counted<Blocking>,
        failing: Rc<std::cell::Cell<bool>>,
        fails: fn(&RelPath) -> bool,
    }

    impl Fs for Unlisted {
        fn capabilities(&self, root: Root) -> toshokan::io::Capabilities {
            toshokan::io::Capabilities {
                rename_dir: false,
                ..self.fs.capabilities(root)
            }
        }

        async fn perform(&self, io: toshokan::Io) -> toshokan::io::IoResult {
            match io {
                toshokan::Io::List {
                    root: Root::Folder,
                    ref dir,
                }
                | toshokan::Io::ListStat {
                    root: Root::Folder,
                    ref dir,
                } if self.failing.get() && (self.fails)(dir) => {
                    Err(IoError::Other("no listings here".into()))
                }
                io => self.fs.perform(io).await,
            }
        }
    }

    /// Where folders move file by file, a folder move whose look at the folder fails
    /// still answers the move, so the app does not wait on it.
    #[test]
    fn a_folder_move_whose_look_first_fails_is_answered_as_failed() {
        let root = Temp::new();
        fs::create_dir(root.at("Bulk")).unwrap();
        fs::write(root.at("Bulk/a.ne5p"), b"a").unwrap();
        let mut native = native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        );
        let (fs, env) = native.unopened.take().unwrap();
        let failing = Rc::new(std::cell::Cell::new(false));
        let unlisted = Unlisted {
            fs,
            failing: Rc::clone(&failing),
            fails: |_| true,
        };
        let mut keeper = super::Keeper::new(unlisted, env);
        let mut answers = Vec::new();
        let mut run = |keeper: &mut super::Keeper<Unlisted>, cmd| {
            drawbar_usb::block_on(keeper.run(cmd, &mut |event| answers.push(event)));
        };
        run(&mut keeper, Cmd::Open);
        run(&mut keeper, Cmd::Rescan);
        failing.set(true);
        run(
            &mut keeper,
            Cmd::Intent(Intent::MoveFolder {
                from: path("Bulk"),
                to: path("Bulk2"),
            }),
        );
        let moved = answers.iter().filter(|event| {
            matches!(event, Event::Moved { from, result: Err(_), .. } if *from == path("Bulk"))
        });
        assert_eq!(moved.count(), 1, "{answers:?}");
        let committed = answers
            .iter()
            .filter(|event| matches!(event, Event::Committed { result: Err(_), .. }));
        assert_eq!(
            committed.count(),
            1,
            "one answer for the change: {answers:?}"
        );
        assert!(root.at("Bulk/a.ne5p").exists(), "nothing moved");
    }

    /// An undo whose look at the folders fails says nothing of them, rather than leave
    /// out the folders it could not list.
    #[test]
    fn an_undo_whose_folders_cannot_be_listed_leaves_them_unsaid() {
        let root = Temp::new();
        fs::create_dir(root.at("Set")).unwrap();
        fs::write(root.at("Set/a.ne5p"), b"a").unwrap();
        let mut native = native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        );
        let (fs, env) = native.unopened.take().unwrap();
        let failing = Rc::new(std::cell::Cell::new(false));
        let unlisted = Unlisted {
            fs,
            failing: Rc::clone(&failing),
            fails: |dir| !dir.as_str().starts_with(super::super::keys::DIR),
        };
        let mut keeper = super::Keeper::new(unlisted, env);
        let mut answers = Vec::new();
        let mut run = |keeper: &mut super::Keeper<Unlisted>, cmd| {
            drawbar_usb::block_on(keeper.run(cmd, &mut |event| answers.push(event)));
        };
        run(&mut keeper, Cmd::Open);
        run(&mut keeper, Cmd::Rescan);
        run(
            &mut keeper,
            Cmd::Intent(Intent::MakeTag {
                name: "Live".into(),
            }),
        );
        failing.set(true);
        run(&mut keeper, Cmd::Undo);
        let Some(Event::Committed { label, result, .. }) = answers.last() else {
            panic!("{answers:?}")
        };
        assert_eq!(label, "Undo");
        let viewed = result.as_ref().expect("the undo lands");
        assert_eq!(viewed.dirs, None, "no folders said");
    }

    /// Where the library folder never makes a change durable, the library turns
    /// read-only once a second history of drawbar's fails, and says to move it.
    #[test]
    fn a_folder_that_keeps_no_change_turns_read_only_and_says_to_move_the_library() {
        let root = Temp::new();
        fs::write(root.at("Grand.ne5p"), b"grand").unwrap();
        let mut native = native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        );
        let (fs, env) = native.unopened.take().unwrap();
        let flushes = fs.capabilities(Root::Folder).fsync;
        let failing = Rc::new(std::cell::Cell::new(false));
        let mut keeper = super::Keeper::new(Unsynced(fs, Rc::clone(&failing)), env);
        let mut answers = Vec::new();
        let mut run = |keeper: &mut super::Keeper<Unsynced>, cmd| {
            drawbar_usb::block_on(keeper.run(cmd, &mut |event| answers.push(event)));
        };
        let tag = |name: &str| {
            Cmd::Intent(Intent::Tag {
                files: vec![Key::File(path("Grand.ne5p"))],
                name: name.into(),
                make: true,
            })
        };
        run(&mut keeper, Cmd::Open);
        run(&mut keeper, Cmd::Rescan);
        run(&mut keeper, tag("Sunday"));
        failing.set(true);
        for n in 0..4 {
            run(&mut keeper, tag(&format!("Monday {n}")));
        }
        let told: Vec<&String> = answers
            .iter()
            .filter_map(|event| match event {
                Event::ReadOnly(why) => Some(why),
                _ => None,
            })
            .collect();
        match flushes {
            true => {
                assert_eq!(told.len(), 1, "{answers:?}");
                assert!(told[0].contains("move the library to a folder on a local disk"));
            }
            // A folder that flushes nothing, as a browser's, has no flush to fail.
            false => assert!(told.is_empty(), "{answers:?}"),
        }
    }

    #[test]
    fn a_window_whose_lock_fails_does_not_open_the_library() {
        let root = Temp::new();
        let mut native = native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        );
        let (fs, env) = native.unopened.take().unwrap();
        let mut keeper = super::Keeper::new(Unlockable(fs), env);
        let mut answers = Vec::new();
        drawbar_usb::block_on(keeper.run(Cmd::Open, &mut |event| answers.push(event)));
        let [Event::Opened(Err(why))] = &answers[..] else {
            panic!("{answers:?}")
        };
        assert!(why.contains("no locks here"), "{why}");
        assert!(root.names("").is_empty(), "nothing written");
    }

    #[test]
    fn a_copy_is_not_opened_into_a_library_already_open() {
        let from = Temp::new();
        let (_saved, copy) = saved(&from);
        let to = Temp::new();
        let answers = keeper(&to).run_one(Cmd::Restore(copy));
        assert!(
            matches!(&answers[..], [Event::Restored(Err(_))]),
            "{answers:?}"
        );
    }

    /// A library whose files are all gone holds only its history, which a copy replaces.
    #[test]
    fn a_copy_opens_over_the_history_of_a_library_whose_files_are_gone() {
        let from = Temp::new();
        fs::write(from.at("a.ne5p"), b"first").unwrap();
        let (_saved, copy) = saved(&from);
        let to = Temp::new();
        let old = to.at(".drawbar/library/writers.2/old");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("segment.txt"), b"history").unwrap();
        let answers = unopened(&to).run_one(Cmd::Restore(copy));
        assert!(
            matches!(answers[..], [Event::Restored(Ok(1))]),
            "{answers:?}"
        );
        assert_eq!(to.read("a.ne5p"), b"first");
        assert!(!old.exists(), "the old history is replaced");
    }

    /// Storage that removes no file named `kept.txt`.
    struct Unremovable(Counted<Blocking>);

    impl Fs for Unremovable {
        fn capabilities(&self, root: Root) -> toshokan::io::Capabilities {
            self.0.capabilities(root)
        }

        async fn perform(&self, io: toshokan::Io) -> toshokan::io::IoResult {
            match io {
                toshokan::Io::Remove { path, .. } if path.name() == Some("kept.txt") => {
                    Err(IoError::Denied)
                }
                io => self.0.perform(io).await,
            }
        }
    }

    /// A copy whose opening cannot take away the history it replaces leaves the library
    /// read-only until it is opened again, not writable over half that history.
    #[test]
    fn a_copy_that_cannot_clear_the_old_history_leaves_the_library_read_only() {
        let from = Temp::new();
        fs::write(from.at("a.ne5p"), b"first").unwrap();
        let (_saved, copy) = saved(&from);
        let to = Temp::new();
        let old = to.at(".drawbar/library/writers.2/old");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("gone.txt"), b"history").unwrap();
        fs::write(old.join("kept.txt"), b"history").unwrap();
        let (fs, _) = unopened(&to).unopened.take().unwrap();
        let restored = drawbar_usb::block_on(super::super::copy::restore(&Unremovable(fs), &copy));
        assert!(restored.is_err(), "{restored:?}");
        assert!(
            to.at(super::super::copy::OPENING).exists(),
            "the mark stands"
        );
    }

    #[test]
    fn a_copy_stopped_partway_leaves_the_library_read_only_until_it_is_opened_again() {
        let from = Temp::new();
        fs::write(from.at("a.ne5p"), b"first").unwrap();
        let (_saved, copy) = saved(&from);
        let to = Temp::new();
        fs::create_dir_all(to.at(".drawbar")).unwrap();
        fs::write(to.at(super::super::copy::OPENING), b"").unwrap();
        fs::write(to.at("half.ne5p"), b"ha").unwrap();
        let opened = unopened(&to).run_one(Cmd::Open);
        let [Event::Opened(Ok(opened))] = &opened[..] else {
            panic!("{opened:?}")
        };
        assert!(opened.opening_copy);
        assert!(
            matches!(&opened.writable, Err(Unwritable::ReadOnly(why)) if why.contains(crate::menu::IMPORT_LIBRARY)),
            "{:?}",
            opened.writable
        );
        let answers = unopened(&to).run_one(Cmd::Restore(copy));
        assert!(
            matches!(answers[..], [Event::Restored(Ok(1))]),
            "{answers:?}"
        );
        assert_eq!(to.names(""), ["a.ne5p"], "the first opening's file is gone");
    }

    /// A scan leaves out every name that starts with a dot, as drawbar never lists one:
    /// nothing under such a folder is read for its identity.
    #[test]
    fn a_scan_leaves_out_names_that_start_with_a_dot() {
        let root = Temp::new();
        fs::create_dir(root.at(".git")).unwrap();
        fs::write(root.at(".git/hidden.ne5p"), b"hidden").unwrap();
        fs::write(root.at(".DS_Store"), b"hidden").unwrap();
        fs::write(root.at("shown.ne5p"), b"shown").unwrap();
        let keeper = keeper(&root);
        let view = keeper.library.as_ref().unwrap().view();
        let listed = |path: &str| view.listed(&RelPath::new(path).unwrap()).is_some();
        assert!(listed("shown.ne5p"));
        assert!(!listed(".git/hidden.ne5p"));
        assert!(!listed(".DS_Store"));
    }

    /// The trash keeps what a session's undo needs up to its size, and empties the
    /// oldest past it, naming the change whose undo needed them. The next open, once it
    /// settled, empties what a session stopped short left, and closing empties what the
    /// session's undo needed.
    #[test]
    fn the_trash_keeps_what_this_sessions_undo_needs_within_its_size_and_no_longer() {
        let root = Temp::new();
        fs::write(root.at("c3.ne5p"), b"first").unwrap();
        let save = |keeper: &mut Keeper, bytes: &[u8]| {
            let expect = keeper.listed("c3.ne5p");
            let answers = keeper.run_one(Cmd::Intent(Intent::Save {
                id: 1,
                path: path("c3.ne5p"),
                bytes: bytes.to_vec(),
                expect,
                came: None,
            }));
            let made = answers.iter().find_map(|event| match event {
                Event::Committed { made, .. } => *made,
                _ => None,
            });
            (made.expect("the save was made"), answers)
        };
        let trash = Keeper::trash_now;
        let mut first = keeper(&root);
        first.trash = 8;
        let (saved, answers) = save(&mut first, b"second");
        assert!(!answers
            .iter()
            .any(|event| matches!(event, Event::Trimmed(_))));
        let (_, answers) = save(&mut first, b"third");
        assert!(
            answers
                .iter()
                .any(|event| matches!(event, Event::Trimmed(entries) if *entries == [saved])),
            "{answers:?}"
        );
        assert_eq!(trash(&mut first).len(), 1, "what the last save replaced");
        drop(first);

        let mut second = keeper(&root);
        assert_eq!(trash(&mut second), [], "a session stopped short left it");
        save(&mut second, b"fourth");
        assert_eq!(trash(&mut second).len(), 1, "the session's undo needs it");
        drawbar_usb::block_on(second.close());
        let mut third = keeper(&root);
        assert_eq!(trash(&mut third), [], "the closed session's undo needed it");
    }

    #[test]
    fn the_trash_of_an_earlier_writer_is_neither_emptied_nor_counted() {
        let item = |writer, n, len| TrashItem {
            writer: WriterId::from_u128(writer),
            item: Nonce::from_u128(n),
            len,
            from: RelPath::new("c3.ne5p").unwrap(),
            at: toshokan::Hlc {
                wall_ms: n as u64,
                counter: 0,
            },
            by: EntryHash::from_u128(n),
        };
        let reached = |_: &EntryHash| true;
        let (earlier, own) = (0xe, 0xa);
        let held = [item(own, 1, 4), item(earlier, 2, 4)];
        assert_eq!(keeping(&held, WriterId::from_u128(own), reached, 4), None);

        let held = [item(own, 1, 4), item(own, 2, 4), item(earlier, 3, 4)];
        let kept = keeping(&held, WriterId::from_u128(own), reached, 4);
        assert_eq!(
            kept,
            Some(BTreeSet::from([Nonce::from_u128(2)])),
            "the newest"
        );
    }

    /// A file another program leaves among drawbar's records keeps nothing in the trash,
    /// and a record that does not read keeps everything, saying what to move.
    #[test]
    fn only_a_record_that_does_not_read_stops_the_trash_emptying() {
        let root = Temp::new();
        fs::write(root.at("c3.ne5p"), b"first").unwrap();
        let mut keeper = keeper(&root);
        keeper.trash = 0;
        let save = |keeper: &mut Keeper, bytes: &[u8]| {
            let expect = keeper.listed("c3.ne5p");
            keeper.run_one(Cmd::Intent(Intent::Save {
                id: 1,
                path: path("c3.ne5p"),
                bytes: bytes.to_vec(),
                expect,
                came: None,
            }))
        };
        save(&mut keeper, b"second");
        let writers = root.at(".drawbar/library/writers.2");
        let writer = fs::read_dir(&writers).unwrap().next().unwrap().unwrap();
        let pending = writer.path().join("pending");
        fs::create_dir_all(&pending).unwrap();
        fs::write(pending.join(".DS_Store"), b"Bud1").unwrap();
        save(&mut keeper, b"third");
        assert_eq!(keeper.trash_now(), [], "the stray file holds nothing");

        fs::write(pending.join(format!("{:032x}.json", 7)), b"{\"torn").unwrap();
        let answers = save(&mut keeper, b"fourth");
        let why = answers.iter().find_map(|event| match event {
            Event::Unemptied(why) => Some(why.clone()),
            _ => None,
        });
        assert!(
            why.as_deref().is_some_and(|why| why.contains("pending")),
            "{answers:?}"
        );
        assert_eq!(keeper.trash_now().len(), 1, "the trash keeps what it holds");
    }

    #[test]
    fn an_answer_after_one_the_app_lost_shows_the_whole_view() {
        let root = Temp::new();
        fs::write(root.at("a.ne5p"), b"a").unwrap();
        let mut keeper = keeper(&root);
        let shown = |answers: Vec<Event>| match &answers[..] {
            [Event::Scanned(Ok(viewed))] => viewed.shown.clone(),
            _ => panic!("{answers:?}"),
        };
        let since = shown(keeper.run_one(Cmd::Rescan));
        assert!(!matches!(since, Change::Whole(_)), "{since:?}");
        keeper.forget_shown();
        let whole = shown(keeper.run_one(Cmd::Rescan));
        assert!(matches!(whole, Change::Whole(_)), "{whole:?}");
    }

    #[test]
    fn the_scan_that_first_lists_many_files_shows_the_whole_view() {
        let root = Temp::new();
        for i in 0..1100 {
            fs::write(root.at(&format!("{i:04}.ne5p")), b"program").unwrap();
        }
        let clock = Box::new(SystemClock);
        let mut keeper = native::keeper(&root.0, &root.local(), Arc::default(), clock);
        keeper.run_one(Cmd::Open);
        let listed = keeper.run_one(Cmd::Rescan);
        let [Event::Scanned(Ok(viewed))] = &listed[..] else {
            panic!("{listed:?}")
        };
        assert!(matches!(viewed.shown, Change::Whole(_)));
        fs::write(root.at("new.ne5p"), b"program").unwrap();
        let listed = keeper.run_one(Cmd::Rescan);
        let [Event::Scanned(Ok(viewed))] = &listed[..] else {
            panic!("{listed:?}")
        };
        assert!(!matches!(viewed.shown, Change::Whole(_)), "one more file");
        let tagged = keeper.run_one(Cmd::Intent(Intent::Tag {
            files: vec![Key::File(path("new.ne5p"))],
            name: "Live".into(),
            make: true,
        }));
        assert!(
            matches!(tagged[..], [Event::Committed { result: Ok(_), .. }]),
            "{tagged:?}"
        );
        fs::create_dir(root.at("More")).unwrap();
        for i in 0..2300 {
            fs::write(root.at(&format!("More/{i:04}.pdf")), b"%PDF").unwrap();
        }
        let listed = keeper.run_one(Cmd::Rescan);
        let [Event::Scanned(Ok(viewed))] = &listed[..] else {
            panic!("{listed:?}")
        };
        let Change::Whole(whole) = &viewed.shown else {
            panic!("most of it changed")
        };
        let shown = (whole.files.len(), whole.others().len());
        assert_eq!(shown, (1101, 2300), "every file, those before included");
    }

    #[test]
    fn the_scan_after_opening_counts_the_files_it_finds() {
        let root = Temp::new();
        fs::create_dir(root.at("Live")).unwrap();
        for name in ["a.ne5p", "Live/b.ne5p", "Live/c.wav", ".DS_Store"] {
            fs::write(root.at(name), name).unwrap();
        }
        let signs = Arc::new(Signs::default());
        let clock = Box::new(SystemClock);
        let mut keeper = native::keeper(&root.0, &root.local(), signs.clone(), clock);
        keeper.run_one(Cmd::Open);
        keeper.run_one(Cmd::Rescan);
        assert_eq!(signs.listed.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn a_rename_that_changes_only_case_goes_through() {
        let root = Temp::new();
        fs::write(root.at("c3.ne5p"), b"lower").unwrap();
        let mut keeper = keeper(&root);
        let expect = keeper.listed("c3.ne5p");
        let moved = keeper.run_one(Cmd::Intent(Intent::Move {
            moves: vec![Moving {
                from: path("c3.ne5p"),
                to: path("C3.ne5p"),
                expect,
            }],
        }));
        assert!(
            matches!(moved[0], Event::Moved { result: Ok(()), .. }),
            "{moved:?}"
        );
        assert_eq!(root.names(""), [".drawbar", "C3.ne5p"]);
        assert_eq!(root.read("C3.ne5p"), b"lower");
    }

    /// Only a disk that tells case apart can hold both names, so elsewhere this checks
    /// nothing.
    #[test]
    fn a_rename_onto_another_file_one_case_apart_is_refused() {
        let root = Temp::new();
        fs::write(root.at("c3.ne5p"), b"lower").unwrap();
        fs::write(root.at("C3.ne5p"), b"upper").unwrap();
        if root.names("").len() < 2 {
            return;
        }
        let mut keeper = keeper(&root);
        let expect = keeper.listed("c3.ne5p");
        let moved = keeper.run_one(Cmd::Intent(Intent::Move {
            moves: vec![Moving {
                from: path("c3.ne5p"),
                to: path("C3.ne5p"),
                expect,
            }],
        }));
        assert!(
            matches!(moved[0], Event::Moved { result: Err(_), .. }),
            "{moved:?}"
        );
        assert_eq!(root.read("c3.ne5p"), b"lower");
        assert_eq!(root.read("C3.ne5p"), b"upper");
    }

    #[test]
    fn a_file_changed_since_it_was_read_is_left_as_it_is() {
        let root = Temp::new();
        fs::write(root.at("c3.ne5p"), b"contents").unwrap();
        let mut keeper = keeper(&root);
        let read = Expect::Holds(keys::identity_of_bytes(&path("c3.ne5p"), b"contents").unwrap());
        fs::write(root.at("c3.ne5p"), b"changed!").unwrap();
        let saved = keeper.run_one(Cmd::Intent(Intent::Save {
            id: 1,
            path: path("c3.ne5p"),
            bytes: b"mine".to_vec(),
            expect: read,
            came: None,
        }));
        assert!(
            matches!(
                saved[0],
                Event::Saved {
                    result: Err(Failure::Moved),
                    ..
                }
            ),
            "{saved:?}"
        );
        let deleted = keeper.run_one(Cmd::Intent(Intent::Delete {
            files: vec![(path("c3.ne5p"), read)],
        }));
        assert!(matches!(deleted[0], Event::Failed(_)), "{deleted:?}");
        assert_eq!(root.read("c3.ne5p"), b"changed!");
    }

    #[test]
    fn a_landed_save_takes_its_time_from_the_commit_only_where_it_logged_what_was_written() {
        let at = path("c3.ne5p");
        let (mine, theirs) = (keys::identity_of_bytes(&at, b"abc"), b"xyz");
        let logged = |bytes: &[u8]| FileFact {
            path: relative(&at).unwrap(),
            identity: keys::identity_of_bytes(&at, bytes).unwrap(),
            len: 3,
            modified: Some(9),
        };
        let cases = [
            ("logged as written", vec![logged(b"abc")], Some(9)),
            ("logged with other contents", vec![logged(theirs)], None),
            ("not logged", vec![], None),
        ];
        for (case, files, modified) in cases {
            let answering = Answering::Saved {
                id: 1,
                path: at.clone(),
                len: 3,
                crc: 7,
                identity: mine,
            };
            let landed = drawbar_usb::block_on(answering.landed(&toshokan::MemDisk::new(), &files));
            let Some(Event::Saved {
                result: Ok(print), ..
            }) = landed
            else {
                panic!("{case}: {landed:?}")
            };
            let found = (print.len, print.modified, print.crc, print.identity);
            assert_eq!(found, (3, modified, Some(7), mine), "{case}");
        }
    }

    /// Otherwise the next look reads each saved file again.
    #[test]
    fn ordinary_saves_are_answered_with_the_length_and_time_a_listing_finds() {
        let root = Temp::new();
        fs::write(root.at("old.ne5p"), b"old").unwrap();
        let mut keeper = keeper(&root);
        let save = |id, at: &str, bytes: &[u8], expect| Intent::Save {
            id,
            path: path(at),
            bytes: bytes.to_vec(),
            expect,
            came: None,
        };
        let decomposed = "Cafe\u{301}.ne5p";
        let old = keeper.listed("old.ne5p");
        let answers = keeper.run_one(Cmd::Intent(Intent::Batch(vec![
            save(1, "new.ne5p", b"new", Expect::Absent),
            save(2, "old.ne5p", b"over", old),
            save(3, decomposed, b"cafe", Expect::Absent),
            save(4, "Sub/deep.wav", b"wave", Expect::Absent),
        ])));
        keeper.run_one(Cmd::Rescan);

        let saved = answers.iter().filter_map(|event| match event {
            Event::Saved {
                path,
                result: Ok(print),
                ..
            } => Some((path.as_str(), print.stat())),
            _ => None,
        });
        let saved: Vec<(&str, Stat)> = saved.collect();
        let listed: Vec<(&str, Stat)> = ["new.ne5p", "old.ne5p", decomposed, "Sub/deep.wav"]
            .into_iter()
            .map(|at| (at, keeper.stat(at)))
            .collect();
        assert_eq!(saved, listed, "{answers:?}");
        assert!(listed.iter().all(|(_, stat)| stat.modified.is_some()));
    }

    /// Storage that runs `meddle` once, right after the first read of `at` in the folder
    /// once armed, as another program changing that file mid-copy would.
    struct Meddled {
        inner: Counted<Blocking>,
        at: RelPath,
        meddle: RefCell<Option<Box<dyn FnOnce()>>>,
    }

    impl Fs for Meddled {
        fn capabilities(&self, root: toshokan::io::Root) -> toshokan::io::Capabilities {
            self.inner.capabilities(root)
        }

        async fn perform(&self, io: toshokan::Io) -> toshokan::io::IoResult {
            let reads = matches!(&io, toshokan::Io::Read { root: Root::Folder, path, .. } if *path == self.at);
            let done = self.inner.perform(io).await;
            let meddle = reads.then(|| self.meddle.take()).flatten();
            if let Some(meddle) = meddle {
                meddle();
            }
            done
        }
    }

    #[test]
    fn a_copy_of_a_file_rewritten_while_it_is_read_is_refused() {
        let root = Temp::new();
        let len = 2 * CHUNK as usize + 1;
        fs::write(root.at("Long.nsmp"), vec![b'a'; len]).unwrap();
        let mut counted = native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        );
        let (inner, env) = counted.unopened.take().unwrap();
        let fs = Meddled {
            inner,
            at: RelPath::new("Long.nsmp").unwrap(),
            meddle: RefCell::new(None),
        };
        let mut keeper = super::Keeper::new(fs, env);
        let run = |keeper: &mut super::Keeper<Meddled>, cmd| {
            let mut answers = Vec::new();
            drawbar_usb::block_on(keeper.run(cmd, &mut |event| answers.push(event)));
            answers
        };
        run(&mut keeper, Cmd::Open);
        run(&mut keeper, Cmd::Rescan);
        let listed = keeper.library.as_ref().unwrap().view();
        let listed = listed.listed(&RelPath::new("Long.nsmp").unwrap()).unwrap();
        let stat = Stat {
            len: listed.len,
            modified: listed.modified,
        };
        let rewrite = root.at("Long.nsmp");
        *storage_of(&keeper.library).unwrap().meddle.borrow_mut() = Some(Box::new(move || {
            fs::write(rewrite, vec![b'b'; len + 1]).unwrap();
        }));
        let answers = run(
            &mut keeper,
            Cmd::Intent(Intent::Import {
                id: 1,
                path: path("Copy.nsmp"),
                from: Source::Library(path("Long.nsmp"), Fingerprint::unread(stat)),
                expect: Expect::Absent,
                came: None,
            }),
        );
        assert!(
            matches!(
                answers[..],
                [
                    Event::Imported {
                        result: Err(Failure::Moved),
                        ..
                    },
                    ..
                ]
            ),
            "{answers:?}"
        );
        assert!(!root.at("Copy.nsmp").exists(), "nothing lands");
    }

    /// Storage that adds up the bytes the folder's reads return.
    struct Reads {
        inner: Counted<Blocking>,
        bytes: std::cell::Cell<u64>,
    }

    impl Fs for Reads {
        fn capabilities(&self, root: toshokan::io::Root) -> toshokan::io::Capabilities {
            self.inner.capabilities(root)
        }

        async fn perform(&self, io: toshokan::Io) -> toshokan::io::IoResult {
            let folder = io.root() == Root::Folder;
            let done = self.inner.perform(io).await;
            let read: u64 = match &done {
                Ok(Reply::Bytes(bytes)) if folder => bytes.len() as u64,
                Ok(Reply::ReadMany(each)) if folder => {
                    each.iter().flatten().map(|bytes| bytes.len() as u64).sum()
                }
                _ => 0,
            };
            self.bytes.set(self.bytes.get() + read);
            done
        }
    }

    #[test]
    fn a_save_over_a_nord_file_does_not_read_it_whole_to_log_its_identity() {
        let root = Temp::new();
        let len = 8 << 20;
        fs::write(root.at("Big.ne5p"), vec![b'a'; len]).unwrap();
        let mut unopened = native::keeper(
            &root.0,
            &root.local(),
            Arc::default(),
            Box::new(SystemClock),
        );
        let (inner, env) = unopened.unopened.take().unwrap();
        let fs = Reads {
            inner,
            bytes: std::cell::Cell::new(0),
        };
        let mut keeper = super::Keeper::new(fs, env);
        let mut run = |cmd| {
            let mut answers = Vec::new();
            drawbar_usb::block_on(keeper.run(cmd, &mut |event| answers.push(event)));
            answers
        };
        run(Cmd::Open);
        run(Cmd::Rescan);
        let listed = keeper.library.as_ref().unwrap().view();
        let listed = listed.listed(&RelPath::new("Big.ne5p").unwrap()).unwrap();
        let expect = Expect::Listed {
            len: listed.len,
            modified: listed.modified,
        };
        storage_of(&keeper.library).unwrap().bytes.set(0);
        let mut answers = Vec::new();
        let save = Cmd::Intent(Intent::Save {
            id: 1,
            path: path("Big.ne5p"),
            bytes: b"saved".to_vec(),
            expect,
            came: None,
        });
        drawbar_usb::block_on(keeper.run(save, &mut |event| answers.push(event)));
        assert!(
            answers
                .iter()
                .any(|event| matches!(event, Event::Committed { made: Some(_), .. })),
            "{answers:?}"
        );
        let storage = storage_of(&keeper.library).unwrap();
        // A folder that renames nothing copies the file to the trash, which reads it once.
        let moving = match storage.capabilities(Root::Folder).rename_file {
            true => 0,
            false => len as u64,
        };
        let read = storage.bytes.get().saturating_sub(moving);
        assert!(
            read < len as u64 / 16,
            "a save over {len} bytes read {read} bytes of the folder past moving it"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_through_a_linked_folder_is_refused() {
        let (root, outside) = (Temp::new(), Temp::new());
        fs::write(outside.at("x.ne5p"), b"outside").unwrap();
        std::os::unix::fs::symlink(&outside.0, root.at("Linked")).unwrap();
        fs::write(root.at("a.ne5p"), b"inside").unwrap();
        let mut keeper = keeper(&root);
        let a = keeper.listed("a.ne5p");
        let x = Expect::Holds(keys::identity_of_bytes(&path("Linked/x.ne5p"), b"outside").unwrap());
        let intents = [
            Intent::Save {
                id: 1,
                path: path("Linked/new.ne5p"),
                bytes: b"saved".to_vec(),
                expect: Expect::Absent,
                came: None,
            },
            Intent::Save {
                id: 2,
                path: path("Linked/x.ne5p"),
                bytes: b"saved".to_vec(),
                expect: x,
                came: None,
            },
            Intent::Import {
                id: 3,
                path: path("Linked/copy.ne5p"),
                from: Source::Library(path("a.ne5p"), Fingerprint::unread(keeper.stat("a.ne5p"))),
                expect: Expect::Absent,
                came: None,
            },
            Intent::Move {
                moves: vec![Moving {
                    from: path("a.ne5p"),
                    to: path("Linked/a.ne5p"),
                    expect: a,
                }],
            },
            Intent::Delete {
                files: vec![(path("Linked/x.ne5p"), x)],
            },
        ];
        for intent in intents {
            let label = format!("{intent:?}");
            let answers = keeper.run_one(Cmd::Intent(intent));
            let refused = match &answers[0] {
                Event::Saved { result, .. } => result.is_err(),
                Event::Imported { result, .. } => result.is_err(),
                Event::Moved { result, .. } => result.is_err(),
                Event::Failed(_) => true,
                _ => false,
            };
            assert!(refused, "{label}: {answers:?}");
            let read_only = answers.iter().any(|e| matches!(e, Event::ReadOnly(_)));
            assert!(
                !read_only,
                "{label}: the library stays writable: {answers:?}"
            );
        }
        assert_eq!(outside.names(""), ["x.ne5p"]);
        assert_eq!(outside.read("x.ne5p"), b"outside");
        assert_eq!(root.read("a.ne5p"), b"inside");
    }

    /// A piano library the size a vendor ships, in 64 strokes.
    fn large_piano() -> Vec<u8> {
        use drawbar_format::formats::npno::synthetic::{take, Build};
        use drawbar_format::formats::npno::Bank;

        Build {
            version: 0x464,
            channels: 1,
            takes: (21..85)
                .map(|root| take(root, Bank::Attack, 0, 3_000))
                .collect(),
            map: (21..85).map(|key| (key, key)).collect(),
        }
        .bytes()
        .expect("the builder lays out a library")
    }

    fn resting(root: &Temp, name: &str) -> Arc<OnDisk> {
        let file = File::open(root.at(name)).unwrap();
        Arc::new(OnDisk::open(file, None).unwrap().unwrap())
    }

    /// A plan over a piano library of a vendor's size is saved through its file: each
    /// kept stroke is read and written by its range, and nothing near the library's size
    /// is ever allocated.
    #[test]
    fn a_large_piano_plan_is_saved_with_no_buffer_near_its_size() {
        let root = Temp::new();
        let bytes = large_piano();
        let len = bytes.len();
        assert!(len > 190_000_000, "{len} bytes is a vendor's size");
        fs::write(root.at("Grand.npno"), &bytes).unwrap();
        drop(bytes);
        let mut keeper = keeper(&root);
        let from = resting(&root, "Grand.npno");
        let crate::ondisk::Index::Piano(index) = &from.index else {
            panic!("a piano library")
        };
        let mut library = index.library().clone();
        library.set_name("Trimmed").unwrap();
        library.retain_strokes(|stroke| stroke.root % 2 == 0);
        let pieces = Arc::new(Rewrite::Piano(library).pieces(&from).unwrap());
        let expect = keeper.listed("Grand.npno");

        let (answers, largest) = crate::testing::largest_allocation(|| {
            keeper.run_one(Cmd::Intent(Intent::Rewrite {
                id: 1,
                path: path("Grand.npno"),
                pieces,
                expect,
            }))
        });
        // One stroke's audio is the most held at once.
        assert!(
            (1 << 20..8 << 20).contains(&largest),
            "{largest} bytes held at once"
        );
        assert!(
            matches!(answers[0], Event::Rewritten { result: Ok(_), .. }),
            "{answers:?}"
        );
        let saved = resting(&root, "Grand.npno");
        let crate::ondisk::Index::Piano(index) = &saved.index else {
            panic!("a piano library")
        };
        assert_eq!(index.library().strokes().len(), 32);
        assert_eq!(index.library().name().0, "Trimmed");
        let info = drawbar_format::cbin::inspect(&mut File::open(root.at("Grand.npno")).unwrap());
        assert!(info.unwrap().checksum_ok);
        assert_eq!(
            root.names(""),
            [".drawbar", "Grand.npno"],
            "no copy is left"
        );
    }

    /// A piano library of a vendor's size is copied byte for byte, and copied with an
    /// edit written through it, with nothing near its size held at once.
    #[test]
    fn a_large_piano_is_copied_with_no_buffer_near_its_size() {
        let root = Temp::new();
        let bytes = large_piano();
        fs::write(root.at("Grand.npno"), &bytes).unwrap();
        let mut keeper = keeper(&root);
        let from = resting(&root, "Grand.npno");
        let crate::ondisk::Index::Piano(index) = &from.index else {
            panic!("a piano library")
        };
        let mut library = index.library().clone();
        library.set_name("Edited").unwrap();
        let stat = keeper.stat("Grand.npno");
        let import = |name: &str, from: Source| Intent::Import {
            id: 1,
            path: path(name),
            from,
            expect: Expect::Absent,
            came: None,
        };
        let copied = import(
            "Copy.npno",
            Source::Library(path("Grand.npno"), Fingerprint::unread(stat)),
        );
        let pieces = Rewrite::Piano(library).pieces(&from).unwrap();
        let edited = import(
            "Edited.npno",
            Source::Edited(
                path("Grand.npno"),
                Fingerprint::unread(stat),
                Arc::new(pieces),
            ),
        );

        for (name, intent) in [("Copy.npno", copied), ("Edited.npno", edited)] {
            let (answers, largest) =
                crate::testing::largest_allocation(|| keeper.run_one(Cmd::Intent(intent)));
            assert!(largest < 8 << 20, "{name}: {largest} bytes held at once");
            assert!(
                matches!(answers[0], Event::Imported { result: Ok(_), .. }),
                "{name}: {answers:?}"
            );
        }
        assert!(root.read("Copy.npno") == bytes);
        let info = drawbar_format::cbin::inspect(&mut File::open(root.at("Edited.npno")).unwrap());
        assert!(info.unwrap().checksum_ok);
    }
}
