//! What the browser asks for, and [`apply`], which runs it against the workspace, the
//! device and the tabs.

use drawbar_format::accept::Family;
use drawbar_format::formats::npno::encode::Kind as PianoKind;
use drawbar_usb::{Location, ObjectClass};

use super::drag::{Item, Kind};
use super::Browser;
use crate::builds::Builds;
use crate::device::{
    fit, namesake, read_only, write_warning, Device, DeviceCmd, DeviceState, Expect, Fetched, Fit,
    Outgoing, Payload, Purpose,
};
use crate::filter::Narrow;
use crate::folders::{Clash, Occupant};
use crate::log::Log;
use crate::newproject::Making;
use crate::queue::{enqueue, retarget, Occupancy, Queue};
use crate::shell::{Dock, Shell};
use crate::store::{names, outside_len, CopyOf, LibPath, Outside, Part};
use crate::strings::place;
use crate::tabs::{Spot, Tabs};
use crate::workspace::{Cause, Fresh, LocalEntity, Origin, Unbundled, VerifyState, Workspace};

/// What [`Act::LoadOnInstrument`] is called wherever it is offered.
pub const LOAD_ON_INSTRUMENT: &str = "Load on instrument";

/// What [`Act::Sync`] is called wherever a file offers it.
pub const SYNC: &str = "Sync…";

/// What the browser asks the rest of the app to do.
#[derive(PartialEq, Eq, Debug)]
pub enum Act {
    Connect,
    Disconnect,
    OpenFiles,
    /// Fetch the demo sounds; see [`crate::demo`].
    FetchDemos,
    /// File the demo sounds a fetch brought back.
    Demos(Vec<(String, Vec<u8>)>),
    New(Fresh),
    /// Pick the WAVs a new project or instrument is built from. It is built once the
    /// dialog has each file's root key; see [`crate::newproject`].
    NewFromWavs(Making),
    NewPianoLibrary,
    ReadAgain(ObjectClass),
    Open(Item),
    /// A view of a slot becomes an asset on this computer.
    Keep(u64),
    /// Take a file from outside the library into its top level, under its own name.
    Import {
        name: String,
        bytes: Vec<u8>,
    },
    /// [`Act::Import`] of a file read after `import` began, which counts it.
    Opened {
        name: String,
        bytes: Vec<u8>,
        import: Option<u64>,
    },
    /// Copy a file from outside the library into the folder `dir`, as `name`.
    Take {
        from: Outside,
        dir: LibPath,
        name: String,
    },
    /// Unpack a bundle whose directory has been read into a new folder.
    Unpack(Unbundled),
    /// Copy a file from outside the library over the file of the asset `id`, which keeps
    /// its id, folder and tags.
    TakeOver {
        id: u64,
        from: Outside,
    },
    /// Put bytes over an existing asset, which keeps its id, folder and tags. `gone` is an
    /// asset the overwrite came from, one renamed or moved onto the name, removed once the
    /// bytes are saved.
    Overwrite {
        id: u64,
        bytes: Vec<u8>,
        gone: Option<u64>,
    },
    /// Copy the file the asset `from` rests in, with any edit held of it, over the file
    /// of the asset `id`, which keeps its id, folder and tags, and remove `from` once
    /// the copy has landed: the overwrite of an asset renamed or moved onto a name, where
    /// it rests in its file.
    CopyOver {
        id: u64,
        from: u64,
    },
    /// Move an asset into a folder, or the top level for `None`, under `name`.
    MoveAs {
        id: u64,
        folder: Option<u64>,
        name: String,
    },
    /// Keep an unsaved edit as a new asset beside its file, and take the file as it is on
    /// disk.
    KeepBoth(u64),
    /// Put bytes over an asset as an unsaved edit: an edit an earlier run kept.
    Restore {
        id: u64,
        bytes: Vec<u8>,
    },
    /// Build the Sample Editor project `id`, as it is now, into the instrument it
    /// describes, filed beside it; see [`crate::builds`].
    Build(u64),
    /// Open the Build piano library sheet on the WAV `id`; see [`crate::pianobuild`].
    BuildPiano(u64),
    /// Open the sheet that builds the piano library `id` again from the WAVs it was built
    /// from, once the library is read for the name and format it states.
    RebuildPiano(u64),
    /// Let go of an asset whose file is gone, with the tags the library kept for it.
    Forget(u64),
    NewFolder,
    NewFolderIn(u64),
    RemoveFolder(u64),
    /// [`Act::RemoveFolder`], confirmed though the folder holds hidden files, which move
    /// up with the rest.
    RemoveFolderAndHidden(u64),
    /// Turn on Show hidden files, and open the folder to show those in it.
    ShowHidden(u64),
    /// Move a hidden file to the library's trash.
    DeleteHidden(LibPath),
    /// Put a tag on every one of these assets. A view is kept first.
    Tag {
        ids: Vec<u64>,
        tag: u64,
    },
    /// Take a tag off every one of these assets.
    Untag {
        ids: Vec<u64>,
        tag: u64,
    },
    /// A new tag on these assets, with its rename editor open and in view.
    NewTag(Vec<u64>),
    RenameTag {
        id: u64,
        name: String,
    },
    RemoveTag(u64),
    /// Put an asset in a folder, or out of the one it is in.
    File {
        id: u64,
        folder: Option<u64>,
    },
    /// Queue each of these assets for the slot `bound_for` gives it. The log says which
    /// were not queued, and why.
    SendChecked(Vec<u64>),
    Copy {
        class: ObjectClass,
        at: Location,
    },
    /// Copy these slots of one class to this computer, in one session.
    CopyAll {
        class: ObjectClass,
        slots: Vec<Location>,
    },
    /// File an object the instrument read into a file, copying it into the library.
    Arrive(Fetched),
    /// Write these assets, and what they need, as one bundle, once these slots have been
    /// copied to this computer and the assets `reading` names have been read.
    ExportBundle {
        ids: Vec<u64>,
        slots: Vec<(ObjectClass, Location)>,
        reading: Vec<u64>,
        /// Whether what the assets need and this computer lacks has already been copied
        /// from the instrument, so it is not asked again.
        gathered: bool,
    },
    LoadOnInstrument {
        class: ObjectClass,
        at: Location,
    },
    /// Queue a local asset for a slot, asking first where the write both carries a
    /// warning and replaces an occupant.
    Send {
        id: u64,
        class: ObjectClass,
        at: Location,
    },
    /// Queue a local asset for a slot it names, or else the first free one, and open the
    /// Sync sheet, whose chip picks another.
    SendTo(u64),
    /// Link a local asset to the slot `at` of `class` on the attached keyboard, as it holds
    /// the asset's saved body.
    Link {
        id: u64,
        class: ObjectClass,
        at: Location,
    },
    /// Unlink a local asset from the attached keyboard, and keep it off.
    Unlink(u64),
    /// Send something already waiting to another slot instead.
    Retarget {
        id: u64,
        class: ObjectClass,
        at: Location,
    },
    /// Stop waiting to send this one. Nothing is deleted.
    Unqueue(u64),
    /// Read the attached keyboard and show the Sync sheet, with this file's row picked.
    Sync(Option<u64>),
    /// The sheet's Sync, pressed: each row goes the way the sheet shows.
    SyncAll,
    /// A Send already confirmed, so it does not ask again.
    Replace {
        id: u64,
        class: ObjectClass,
        at: Location,
    },
    Rearrange {
        class: ObjectClass,
        from: Location,
        to: Location,
    },
    /// Rename an asset's file, or a view and the slot it shows.
    RenameLocal {
        id: u64,
        name: String,
    },
    RenameFolder {
        id: u64,
        name: String,
    },
    RenameSlot {
        class: ObjectClass,
        at: Location,
        name: String,
    },
    DuplicateLocal(u64),
    DuplicateSlot {
        class: ObjectClass,
        from: Location,
        to: Location,
    },
    DeleteSlot {
        class: ObjectClass,
        at: Location,
    },
    Remove(u64),
    /// Hand the open document's bytes to the user as a file.
    Export(u64),
    /// ⌘S on the open document; `save_doc` says what saving means for each kind.
    SaveDoc(u64),
    /// The write back to a slot that [`Act::SaveDoc`] on a view asked about, confirmed.
    WriteBack(u64),
    /// Revert to the bytes it was last saved as.
    Revert(u64),
    /// Bring one of the center's tabs forward.
    ShowTab(Spot),
    /// Show the keyboard tab, switched to one class.
    ShowClass(ObjectClass),
    /// Turn one of the library's filters on or off.
    Narrow(Narrow),
    /// Show the browser with this row's branches open, for a rename that types in it.
    Reveal(Item),
    /// Close the tab the center is showing.
    CloseTab,
    ToggleDock(Dock),
    /// Show or hide the activity popover.
    ToggleLog,
    /// Open the activity popover on the problems alone.
    ShowProblems,
    /// Copy the whole activity log to the clipboard.
    CopyLog,
    /// Pick a folder to open as the library.
    PickLibrary,
    /// Open this library in place of the one open now. The app runs it, not [`apply`],
    /// once every piano plan over the open library's assets is laid out.
    OpenLibrary(crate::store::Root),
    /// [`Act::OpenLibrary`], confirmed though the library open now loses what it cannot
    /// keep.
    OpenLibraryDiscarding(crate::store::Root),
    /// Let go of the library open now and open it again, as for one that opened
    /// read-only.
    ReopenLibrary,
    /// [`Act::ReopenLibrary`], confirmed though the library loses what it cannot keep.
    ReopenLibraryDiscarding,
    /// Do this with a slot's former occupant an interrupted write left. The app runs
    /// it, not [`apply`], since it reaches the library's files.
    Rescue(crate::store::Rescue, Rescuing),
    /// Settle a change another drawbar left unfinished.
    Settle(toshokan::report::Orphan, toshokan::log::Settlement),
    /// Show the changes the library keeps apart.
    ShowKept,
    /// Take each of `changes` the library keeps apart in `run`, or every one it can where
    /// none is named, as one change.
    TakeKept {
        run: Box<toshokan::log::Run>,
        changes: Vec<crate::store::KeptKey>,
    },
    /// Never show or merge the changes the library keeps apart in `run` again.
    DismissKept(Box<toshokan::log::Run>),
    /// Nothing happened, and this is why.
    Refused(String),
}

/// What to do with a slot's former occupant an interrupted write left on this computer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rescuing {
    /// Show its folder in the system's file manager, and ask again.
    Show,
    /// Ask before it is deleted.
    Confirm,
    Discard,
}

impl Act {
    /// The assets whose bytes the act carries out of the app: saved into their files,
    /// exported, queued, or written to the instrument. Sync carries `sync`, the files
    /// its plan writes.
    pub fn carries(&self, sync: &[u64]) -> Vec<u64> {
        match self {
            Act::SaveDoc(id)
            | Act::WriteBack(id)
            | Act::Export(id)
            | Act::Send { id, .. }
            | Act::SendTo(id)
            | Act::Retarget { id, .. }
            | Act::Replace { id, .. } => vec![*id],
            Act::SendChecked(ids) => ids.clone(),
            Act::ExportBundle { ids, .. } => ids.clone(),
            Act::SyncAll => sync.to_vec(),
            _ => Vec::new(),
        }
    }

    /// The assets on this computer whose contents the act works from. It waits until
    /// each has been read, and decodes it first where that is still to be done.
    pub fn reads(&self) -> Vec<u64> {
        match self {
            Act::Open(item) => item.local().into_iter().collect(),
            Act::Overwrite { id, .. }
            | Act::MoveAs { id, .. }
            | Act::File { id, .. }
            | Act::Restore { id, .. } => vec![*id],
            Act::Keep(id)
            | Act::KeepBoth(id)
            | Act::Build(id)
            | Act::RebuildPiano(id)
            | Act::Send { id, .. }
            | Act::SendTo(id)
            | Act::Retarget { id, .. }
            | Act::Replace { id, .. }
            | Act::DuplicateLocal(id)
            | Act::Export(id)
            | Act::SaveDoc(id)
            | Act::WriteBack(id)
            | Act::Revert(id) => vec![*id],
            Act::SendChecked(ids) => ids.clone(),
            Act::ExportBundle { ids, reading, .. } => [ids.as_slice(), reading].concat(),
            Act::Connect
            | Act::Disconnect
            | Act::OpenFiles
            | Act::FetchDemos
            | Act::Demos(_)
            | Act::New(_)
            | Act::NewFromWavs(_)
            | Act::NewPianoLibrary
            | Act::BuildPiano(_)
            | Act::ReadAgain(_)
            | Act::Import { .. }
            | Act::Opened { .. }
            | Act::Take { .. }
            | Act::Unpack(_)
            | Act::TakeOver { .. }
            | Act::CopyOver { .. }
            | Act::Forget(_)
            | Act::NewFolder
            | Act::NewFolderIn(_)
            | Act::RemoveFolder(_)
            | Act::RemoveFolderAndHidden(_)
            | Act::ShowHidden(_)
            | Act::DeleteHidden(_)
            | Act::Tag { .. }
            | Act::Untag { .. }
            | Act::NewTag(_)
            | Act::RenameTag { .. }
            | Act::RemoveTag(_)
            | Act::Copy { .. }
            | Act::CopyAll { .. }
            | Act::Arrive(_)
            | Act::LoadOnInstrument { .. }
            | Act::Link { .. }
            | Act::Unlink(_)
            | Act::Unqueue(_)
            | Act::SyncAll
            | Act::Sync(_)
            | Act::Rearrange { .. }
            | Act::RenameLocal { .. }
            | Act::RenameFolder { .. }
            | Act::RenameSlot { .. }
            | Act::DuplicateSlot { .. }
            | Act::DeleteSlot { .. }
            | Act::Remove(_)
            | Act::ShowTab(_)
            | Act::ShowClass(_)
            | Act::Narrow(_)
            | Act::Reveal(_)
            | Act::CloseTab
            | Act::ToggleDock(_)
            | Act::ToggleLog
            | Act::ShowProblems
            | Act::CopyLog
            | Act::PickLibrary
            | Act::OpenLibrary(_)
            | Act::OpenLibraryDiscarding(_)
            | Act::ReopenLibrary
            | Act::ReopenLibraryDiscarding
            | Act::Rescue(..)
            | Act::Settle(..)
            | Act::ShowKept
            | Act::TakeKept { .. }
            | Act::DismissKept(_)
            | Act::Refused(_) => Vec::new(),
        }
    }
}

/// The bulk actions on the checked set, in the order the Selection card offers them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bulk {
    Queue,
    Copy,
    Export,
    /// Write the checked set, and what it needs, as one bundle.
    Bundle,
    Delete,
}

impl Bulk {
    pub const ALL: [Bulk; 5] = [
        Bulk::Queue,
        Bulk::Copy,
        Bulk::Export,
        Bulk::Bundle,
        Bulk::Delete,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Bulk::Queue => "Add to Sync",
            Bulk::Copy => "Copy to this computer",
            Bulk::Export => "Export…",
            Bulk::Bundle => "Export as bundle…",
            Bulk::Delete => "Delete…",
        }
    }

    /// Why the control is disabled, shown on hover.
    pub fn nothing(self) -> &'static str {
        match self {
            Bulk::Queue | Bulk::Export => "Nothing selected is on this computer",
            Bulk::Copy => "Nothing selected is on the instrument",
            Bulk::Bundle => "Nothing selected",
            Bulk::Delete => "Nothing selected",
        }
    }
}

/// How much of a checked set the attached instrument would take, and why it refuses the
/// rest.
///
/// ⚠️ Only what is on this computer is counted. A slot is already on the instrument, and
/// nothing here would write it back.
pub struct Fits {
    pub takes: usize,
    pub of: usize,
    /// The first refusal's reason, which the hover over a disabled control shows.
    pub why: Option<String>,
}

impl Fits {
    /// The Queue control's label: the usual one, or a count once the instrument refuses
    /// some of the set.
    pub fn label(&self) -> String {
        match self.takes < self.of {
            true => format!("Add {} of {} to Sync", self.takes, self.of),
            false => Bulk::Queue.label().to_string(),
        }
    }
}

/// How much of a checked set the instrument takes, from [`fit`] on each local asset.
pub fn fits(checked: &[Item], workspace: &Workspace, state: &DeviceState) -> Fits {
    let mut held = Fits {
        takes: 0,
        of: 0,
        why: None,
    };
    let locals = checked
        .iter()
        .copied()
        .filter_map(Item::local)
        .filter_map(|id| workspace.get(id));
    for entity in locals {
        held.of += 1;
        let verdict = match Kind::of(entity).home() {
            Some(_) => fit(state, entity),
            None => Fit::Refuses(format!(
                "“{}” belongs in no folder the instrument has.",
                entity.name
            )),
        };
        match verdict.allowed() {
            true => held.takes += 1,
            false => held.why = held.why.or_else(|| verdict.why().map(str::to_string)),
        }
    }
    held
}

/// Whether a bundle would carry anything checked: a slot holding something, or an asset
/// of a kind [`crate::bundle::carries`].
pub fn bundled(checked: &[Item], workspace: &Workspace, state: &DeviceState) -> bool {
    checked.iter().any(|item| match *item {
        Item::Local(id) => workspace
            .get(id)
            .is_some_and(|entity| crate::bundle::carries(Kind::of(entity))),
        Item::Slot { class, at } => state.slot(class, at).flatten().is_some(),
        Item::Folder(_) | Item::Tag(_) => false,
    })
}

/// The acts one bulk action runs over the checked set.
pub fn bulk(action: Bulk, checked: &[Item], state: &DeviceState) -> Vec<Act> {
    match action {
        Bulk::Queue => match checked
            .iter()
            .copied()
            .filter_map(Item::local)
            .collect::<Vec<_>>()
        {
            ids if ids.is_empty() => Vec::new(),
            ids => vec![Act::SendChecked(ids)],
        },
        Bulk::Copy => {
            let mut by_class: Vec<(ObjectClass, Vec<Location>)> = Vec::new();
            for item in checked {
                // A slot the scan found empty holds nothing to ask the instrument for.
                let Item::Slot { class, at } = *item else {
                    continue;
                };
                if state.slot(class, at).flatten().is_none() {
                    continue;
                }
                match by_class.iter_mut().find(|(held, _)| *held == class) {
                    Some((_, slots)) => slots.push(at),
                    None => by_class.push((class, vec![at])),
                }
            }
            by_class
                .into_iter()
                .map(|(class, slots)| Act::CopyAll { class, slots })
                .collect()
        }
        Bulk::Export => checked
            .iter()
            .copied()
            .filter_map(Item::local)
            .map(Act::Export)
            .collect(),
        Bulk::Bundle => {
            let ids: Vec<u64> = checked.iter().copied().filter_map(Item::local).collect();
            let slots: Vec<(ObjectClass, Location)> = checked
                .iter()
                .filter_map(|item| match *item {
                    Item::Slot { class, at } => {
                        state.slot(class, at).flatten().map(|_| (class, at))
                    }
                    _ => None,
                })
                .collect();
            match ids.is_empty() && slots.is_empty() {
                true => Vec::new(),
                false => vec![Act::ExportBundle {
                    ids,
                    slots,
                    reading: Vec::new(),
                    gathered: false,
                }],
            }
        }
        Bulk::Delete => checked
            .iter()
            .filter_map(|item| match item {
                Item::Local(id) => Some(Act::Remove(*id)),
                // A slot the scan found empty holds nothing to delete, and asking would
                // cost a round trip that can only fail.
                Item::Slot { class, at } => {
                    state.slot(*class, *at).flatten().map(|_| Act::DeleteSlot {
                        class: *class,
                        at: *at,
                    })
                }
                Item::Folder(_) | Item::Tag(_) => None,
            })
            .collect(),
    }
}

/// Whether an act may run now.
enum Ready {
    Now,
    /// An asset it reads is still being read.
    Later,
    /// An asset it reads could not be read, and this says so.
    Never(String),
}

/// Whether every asset `act` reads has been read. One not read yet is asked for, and the
/// act waits for it. One whose read failed refuses the act.
fn ready(act: &Act, workspace: &mut Workspace) -> Ready {
    let mut later = false;
    for id in act.reads() {
        let Some(entity) = workspace.get(id).filter(|entity| entity.unread()) else {
            continue;
        };
        if let VerifyState::NotRead(why) = &entity.verify() {
            return Ready::Never(format!("“{}” could not be read: {why}.", entity.name));
        }
        workspace.hurry(id);
        later = true;
    }
    match later {
        true => Ready::Later,
        false => Ready::Now,
    }
}

/// Run what the browser asked for.
#[allow(clippy::too_many_arguments)]
pub fn apply(
    browser: &mut Browser,
    shell: &mut Shell,
    acts: Vec<Act>,
    workspace: &mut Workspace,
    device: &mut Device,
    tabs: &mut Tabs,
    queue: &mut Queue,
    builds: &mut Builds,
    log: &mut Log,
) {
    // An act asked for now asks again for what an earlier read could not read.
    for id in acts.iter().flat_map(Act::reads) {
        workspace.retry(id);
    }
    workspace.importing = Some(workspace.new_import());
    let mut held = std::mem::take(&mut browser.held);
    held.extend(acts);
    for act in held {
        match ready(&act, workspace) {
            Ready::Now => {}
            Ready::Later => {
                browser.held.push(act);
                continue;
            }
            Ready::Never(why) => {
                log.trouble(why);
                continue;
            }
        }
        workspace.read_now(act.reads(), log);
        match act {
            Act::Connect => device.connect(log),
            Act::Disconnect => device.disconnect(log),
            Act::OpenFiles => workspace.open_dialog(),
            Act::FetchDemos => {
                workspace.fetch_demos();
                log.say("Fetching the demo sounds…");
            }
            Act::Demos(files) => {
                crate::demo::file(files, workspace, &mut browser.folders, log);
            }
            Act::New(kind) => {
                if let Some(id) = workspace.create(kind, log) {
                    tabs.open(id);
                }
            }
            Act::NewFromWavs(making) => workspace.pick_wavs(making),
            Act::NewPianoLibrary => workspace.new_piano_setup(),
            Act::ReadAgain(class) => device.read_class(class),
            Act::Keep(id) => {
                workspace.keep(id, log);
                crate::device::link_kept(&device.state, workspace, id);
            }
            Act::Import { name, bytes } => import(browser, workspace, log, name, bytes),
            Act::Opened {
                name,
                bytes,
                import: with,
            } => {
                let now = std::mem::replace(&mut workspace.importing, with);
                import(browser, workspace, log, name, bytes);
                workspace.importing = now;
            }
            Act::Restore { id, bytes } => workspace.replace_bytes(id, bytes, Cause::Follow, log),
            Act::Take { from, dir, name } => take(browser, workspace, log, from, dir, name),
            Act::Unpack(read) => unpack(browser, workspace, log, read),
            Act::TakeOver { id, from } => take_over(workspace, log, id, from),
            Act::Overwrite { id, bytes, gone } => {
                if let Some(gone) = workspace.save_over(id, bytes, gone, log) {
                    remove(browser, workspace, tabs, queue, log, gone);
                }
                if let Some(entity) = workspace.get(id) {
                    log.say(format!("Replaced “{}”.", entity.name));
                }
            }
            Act::CopyOver { id, from } => copy_over(workspace, log, id, from),
            Act::MoveAs { id, folder, name } => match browser.folders.dir(folder) {
                Some(dir) => put(browser, workspace, log, id, dir, name),
                None => log.say("That folder is gone, so nothing moved."),
            },
            Act::KeepBoth(id) => keep_both(browser, workspace, log, id),
            Act::Build(id) => builds.start(id, workspace, &browser.folders, log),
            Act::BuildPiano(id) => workspace.ask_piano_build(crate::pianobuild::Ask::Over(id)),
            Act::RebuildPiano(id) => {
                workspace.ask_piano_build(crate::pianobuild::Ask::Rebuild(id));
            }
            Act::Forget(id) => browser.tags.forget(id),
            Act::NewFolder => new_folder(browser, workspace, None),
            Act::NewFolderIn(parent) => new_folder(browser, workspace, Some(parent)),
            Act::RemoveFolder(id) => remove_folder(browser, workspace, log, id, false),
            Act::RemoveFolderAndHidden(id) => remove_folder(browser, workspace, log, id, true),
            Act::ShowHidden(folder) => {
                browser.folders.all_files = true;
                browser.open.insert(super::tree::Branch::Folder(folder));
            }
            Act::DeleteHidden(path) => browser.folders.delete_hidden(&path),
            Act::File { id, folder } => {
                let (Some(dir), Some(entity)) = (browser.folders.dir(folder), workspace.get(id))
                else {
                    continue;
                };
                let name = match &entity.path {
                    Some(path) => path.leaf().to_string(),
                    None => crate::workspace::library_filename(entity),
                };
                put(browser, workspace, log, id, dir, name);
            }
            Act::Tag { ids, tag } => tag_all(browser, workspace, log, &ids, tag),
            Act::Untag { ids, tag } => browser.tags.untag(&ids, tag),
            Act::NewTag(ids) => match browser.tags.make("New tag") {
                // ⚠️ Edit the unique name chosen by `make`, not its generic seed: two
                // tags with one name would show as one row twice.
                Some(id) => {
                    tag_all(browser, workspace, log, &ids, id);
                    browser.tags.name_new(id);
                    let name = browser.tags.name_of(id).unwrap_or_default().to_string();
                    browser.start_rename(Item::Tag(id), &name);
                    browser.reveal(Item::Tag(id), workspace);
                    shell.browser_open = true;
                }
                None => log.trouble("The tag list is full, so there is no new tag."),
            },
            Act::RenameTag { id, name } => {
                if let Some(into) = browser.tags.rename(id, name) {
                    shell.filter.merge_tag(id, into);
                }
            }
            Act::RemoveTag(id) => {
                // ⚠️ A removed row cannot close its rename state; a reused id would inherit it.
                browser.forget_rename(Item::Tag(id));
                browser.tags.remove(id);
                shell.filter.keep_tags(&browser.tags);
            }
            Act::SendChecked(ids) => queue_all(workspace, device, queue, log, &ids),
            Act::Open(Item::Folder(folder)) => {
                crate::sessions::open_folder(
                    folder,
                    tabs,
                    workspace,
                    &browser.folders,
                    &browser.sessions,
                    log,
                );
            }
            Act::Open(Item::Tag(_)) => {}
            Act::Open(item @ Item::Local(id))
                if workspace
                    .get(id)
                    .is_some_and(|it| !crate::document::opens(it)) =>
            {
                browser.select(item);
                shell.browsing = tabs.active();
                shell.inspector_open = true;
            }
            Act::Open(Item::Local(id)) => {
                let folders = &browser.folders;
                crate::sessions::open(id, tabs, workspace, folders, &browser.sessions, log);
            }
            // ⚠️ One view per slot prevents divergent copies queued back to one address.
            Act::Open(Item::Slot { class, at }) => match workspace.view_of(class, at) {
                Some(id) => tabs.open(id),
                None => device.send(
                    DeviceCmd::Get {
                        class,
                        at,
                        why: Purpose::View,
                    },
                    log,
                ),
            },
            Act::Copy { class, at } => device.send(
                DeviceCmd::Get {
                    class,
                    at,
                    why: Purpose::Copy,
                },
                log,
            ),
            Act::CopyAll { class, slots } => device.send(DeviceCmd::CopyAll { class, slots }, log),
            Act::Arrive(fetched) => arrive(browser, workspace, &device.state, fetched),
            Act::ExportBundle {
                ids,
                slots,
                gathered,
                ..
            } => export_bundle(browser, workspace, device, log, ids, slots, gathered),
            Act::LoadOnInstrument { class, at } => {
                device.send(DeviceCmd::Select { class, at }, log)
            }
            Act::Send { id, class, at } => {
                send(browser, workspace, device, queue, log, id, class, at, true)
            }
            Act::Replace { id, class, at } => {
                send(browser, workspace, device, queue, log, id, class, at, false)
            }
            Act::SendTo(id) => {
                send_to(workspace, device, queue, log, id);
                if queue.holds(id) {
                    crate::bring::open(device, Some(id), log);
                }
            }
            Act::Link { id, class, at } => link_to(workspace, &device.state, log, id, class, at),
            Act::Unlink(id) => unlink(workspace, &device.state, log, id),
            Act::Retarget { id, class, at } => {
                retarget(workspace, device, queue, log, id, class, at)
            }
            Act::Sync(picked) => crate::bring::open(device, picked, log),
            Act::Unqueue(id) => {
                queue.forget(id);
                if let Some(entity) = workspace.get(id) {
                    log.say(format!(
                        "“{}” left out of Sync.",
                        crate::strings::display_name(&entity.name)
                    ));
                }
            }
            Act::SyncAll => crate::bring::apply(device, workspace, log),
            Act::Rearrange { class, from, to } => {
                device.send(DeviceCmd::Move { class, from, to }, log)
            }
            Act::RenameLocal { id, name } => rename(browser, workspace, device, log, id, name),
            Act::RenameFolder { id, name } => rename_folder(browser, workspace, log, id, name),
            Act::RenameSlot { class, at, name } => match shown_in(&device.state, class, at) {
                Ok(expect) => {
                    let cmd = DeviceCmd::Rename {
                        class,
                        at,
                        name,
                        expect,
                    };
                    device.send(cmd, log)
                }
                Err(why) => log.trouble(format!("The slot was not renamed: {why}.")),
            },
            Act::DuplicateLocal(id) => duplicate(browser, workspace, log, id),
            Act::DuplicateSlot { class, from, to } => {
                device.send(DeviceCmd::Duplicate { class, from, to }, log)
            }
            Act::DeleteSlot { class, at } => {
                browser.forget_rename(Item::Slot { class, at });
                device.send(DeviceCmd::Delete { class, at }, log)
            }
            Act::Remove(id) => remove(browser, workspace, tabs, queue, log, id),
            Act::Export(id) => workspace.export(id, log),
            Act::SaveDoc(id) => save_doc(browser, workspace, device, log, id, true),
            Act::WriteBack(id) => save_doc(browser, workspace, device, log, id, false),
            Act::Revert(id) => workspace.revert(id, log),
            Act::ShowTab(spot) => tabs.show(spot),
            Act::ShowClass(class) => {
                tabs.show(Spot::Keyboard);
                tabs.keyboard_on(class);
            }
            Act::Narrow(narrow) => shell.filter.narrow(narrow),
            Act::Reveal(item) => {
                browser.reveal(item, workspace);
                shell.browser_open = true;
            }
            Act::CloseTab => tabs.ask_close(tabs.showing()),
            Act::ToggleDock(dock) => shell.toggle(dock),
            Act::ToggleLog => {
                shell.log_open = !shell.log_open;
                shell.log_problems = false;
            }
            Act::ShowProblems => {
                shell.log_open = !shell.log_open || !shell.log_problems;
                shell.log_problems = true;
            }
            Act::CopyLog => workspace.ctx().copy_text(log.transcript()),
            Act::Refused(why) => log.say(why),
            // The app takes these before the browser's acts run.
            Act::PickLibrary
            | Act::OpenLibrary(_)
            | Act::OpenLibraryDiscarding(_)
            | Act::ReopenLibrary
            | Act::ReopenLibraryDiscarding
            | Act::Rescue(..)
            | Act::Settle(..)
            | Act::TakeKept { .. }
            | Act::DismissKept(_) => {}
            Act::ShowKept => browser.show_kept = true,
        }
    }
    workspace.importing = None;
}

/// Take an asset off this computer, and its file with it, or off the list only where the
/// library is read-only.
fn remove(
    browser: &mut Browser,
    workspace: &mut Workspace,
    tabs: &mut Tabs,
    queue: &mut Queue,
    log: &mut Log,
    id: u64,
) {
    tabs.close(Spot::Document(id));
    queue.forget(id);
    // ⚠️ A removed row cannot close its rename state; a reused id would inherit it.
    browser.forget_rename(Item::Local(id));
    browser.folders.missing.remove(&id);
    if !browser.folders.read_only() {
        return workspace.remove(id, log);
    }
    if let Some(gone) = workspace.forget(id) {
        log.say(format!(
            "Removed “{}”. The library is read-only, so its file stays and returns when \
             drawbar restarts.",
            gone.name
        ));
    }
}

/// How a folder is named in a sentence.
pub(super) fn spoken(dir: &LibPath) -> String {
    match dir.is_root() {
        true => "the top level of the library".to_string(),
        false => format!("“{dir}”"),
    }
}

/// Put an asset at `name` in `dir`, or ask what to do about what is already there.
///
/// ⚠️ A name the user typed is refused, never made portable behind their back, and an
/// existing entry is never replaced without asking.
fn put(
    browser: &mut Browser,
    workspace: &mut Workspace,
    log: &mut Log,
    id: u64,
    dir: LibPath,
    name: String,
) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    if let Some(why) = names::refusal(&name) {
        return log.trouble(format!("“{name}” cannot be a file's name: {why}."));
    }
    if entity.path.as_ref() == Some(&dir.join(&name)) {
        return;
    }
    match browser
        .folders
        .clash(&dir, &name, workspace, Some(Occupant::Asset(id)))
    {
        Clash::Free => {
            workspace.place(id, dir.join(&name));
            log.say(format!("“{name}” is in {}.", spoken(&dir)));
        }
        Clash::Ambiguous(held) => log.trouble(ambiguous(&held, &dir)),
        Clash::Taken(occupant) => {
            let folder = browser.folders.id_of(&dir);
            let free = browser.folders.free(&dir, &name, workspace);
            let both = vec![Act::MoveAs {
                id,
                folder,
                name: free.clone(),
            }];
            // One resting in its file is copied over by the library, never held whole.
            let over = match entity.rests() {
                Some(_) => overwritable(occupant, workspace)
                    .map(|held| vec![Act::CopyOver { id: held, from: id }]),
                None => match workspace.whole(id) {
                    Ok(bytes) => over(occupant, workspace, bytes.into_owned(), Some(id)),
                    Err(e) => {
                        log.error(format!("{}: {e}", entity.name));
                        None
                    }
                },
            };
            browser.ask_clash(&name, &dir, workspace, over, both, &free);
        }
    }
}

/// The overwrite a clash offers, or `None` when the entry there may not be overwritten:
/// a folder, a row whose file is gone, or an asset holding the only copy of something.
fn over(
    occupant: Occupant,
    workspace: &Workspace,
    bytes: Vec<u8>,
    gone: Option<u64>,
) -> Option<Vec<Act>> {
    let id = overwritable(occupant, workspace)?;
    Some(vec![Act::Overwrite { id, bytes, gone }])
}

/// The asset a clash may overwrite: not a folder, a row whose file is gone, or an asset
/// holding the only copy of something.
fn overwritable(occupant: Occupant, workspace: &Workspace) -> Option<u64> {
    let Occupant::Asset(held) = occupant else {
        return None;
    };
    // The queue is not consulted: an asset waiting to be sent can take new bytes, and
    // the queue diffs them again.
    (!workspace.get(held)?.is_unsaved()).then_some(held)
}

fn ambiguous(held: &[(String, Occupant)], dir: &LibPath) -> String {
    let names: Vec<&String> = held.iter().map(|(name, _)| name).collect();
    let said = format!(
        "{} in {} count as one name.",
        crate::strings::quoted_some(&names, names.len()),
        spoken(dir)
    );
    let hidden: Vec<&String> = held
        .iter()
        .filter(|(name, what)| *what == Occupant::Other && !crate::store::opens(name))
        .map(|(name, _)| name)
        .collect();
    let quoted = crate::strings::quoted_some(&hidden, hidden.len());
    match hidden.len() {
        0 => said,
        1 => format!("{said} {quoted} is a hidden file."),
        _ => format!("{said} {quoted} are hidden files."),
    }
}

/// Whether a file from outside may come in: one drawbar opens, or a bundle it unpacks.
pub fn comes_in(name: &str) -> bool {
    crate::store::opens(name) || crate::bundle::is_bundle(name)
}

/// Say that the files `names` were not taken in, since drawbar does not open them.
pub fn refuse_unopened(names: &[String], log: &mut Log) {
    let quoted = crate::strings::quoted_some(names, 3);
    match names.len() {
        0 => {}
        1 => log.trouble(format!(
            "Not imported, since drawbar does not open this kind of file: {quoted}."
        )),
        _ => log.trouble(format!(
            "Not imported, since drawbar does not open these kinds of file: {quoted}."
        )),
    }
}

/// A file opened from outside the library, into its top level.
fn import(
    browser: &mut Browser,
    workspace: &mut Workspace,
    log: &mut Log,
    name: String,
    bytes: Vec<u8>,
) {
    if crate::bundle::is_bundle(&name) {
        return log.trouble(format!(
            "Not imported, since the library cannot take files now: “{name}”."
        ));
    }
    if !comes_in(&name) {
        return refuse_unopened(&[name], log);
    }
    if let Some(why) = names::refusal(&name) {
        return log.trouble(format!("Not imported, since {why}: “{name}”."));
    }
    let root = LibPath::root();
    match browser.folders.clash(&root, &name, workspace, None) {
        Clash::Free => {
            let id = workspace.ingest(name.clone(), Origin::File(name.clone()), bytes, log);
            workspace.place(id, root.join(&name));
        }
        Clash::Ambiguous(held) => log.trouble(ambiguous(&held, &root)),
        Clash::Taken(occupant) => {
            let free = browser.folders.free(&root, &name, workspace);
            let both = vec![Act::Import {
                name: free.clone(),
                bytes: bytes.clone(),
            }];
            let over = over(occupant, workspace, bytes, None);
            browser.ask_clash(&name, &root, workspace, over, both, &free);
        }
    }
}

/// A file from outside the library, copied into the folder `dir` as `name`, where it is
/// then read as any file of the library's own.
fn take(
    browser: &mut Browser,
    workspace: &mut Workspace,
    log: &mut Log,
    from: Outside,
    dir: LibPath,
    name: String,
) {
    if crate::bundle::is_bundle(&name) {
        return workspace.unbundle(from, dir, name);
    }
    if !comes_in(&name) {
        return refuse_unopened(&[name], log);
    }
    if let Some(why) = names::refusal(&name) {
        return log.trouble(format!("Not imported, since {why}: “{name}”."));
    }
    let Some(len) = outside_len(&from) else {
        return log.trouble(format!("“{name}” could not be read."));
    };
    match browser.folders.clash(&dir, &name, workspace, None) {
        Clash::Free => {
            let origin = Origin::File(name.clone());
            workspace.arrive(dir.join(&name), origin, CopyOf::Outside(from), len);
        }
        Clash::Ambiguous(held) => log.trouble(ambiguous(&held, &dir)),
        Clash::Taken(occupant) => {
            let free = browser.folders.free(&dir, &name, workspace);
            let over = overwritable(occupant, workspace).map(|id| {
                vec![Act::TakeOver {
                    id,
                    from: from.clone(),
                }]
            });
            let both = vec![Act::Take {
                from,
                dir: dir.clone(),
                name: free.clone(),
            }];
            browser.ask_clash(&name, &dir, workspace, over, both, &free);
        }
    }
}

/// A bundle's members, each copied out of it into a new folder in `dir` named after the
/// bundle. The folder is flat: the archive's own folders are left behind.
fn unpack(browser: &mut Browser, workspace: &mut Workspace, log: &mut Log, read: Unbundled) {
    let Unbundled {
        from,
        dir,
        name,
        members,
    } = read;
    let members = match members {
        Ok(members) => members,
        Err(why) => return log.trouble(format!("“{name}” was not imported: {why}.")),
    };
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    let wanted = browser
        .folders
        .free(&dir, &names::portable(stem), workspace);
    if browser
        .folders
        .named_or_made(&dir, &wanted, workspace)
        .is_none()
    {
        return log.trouble(format!("“{name}” was not imported: “{wanted}” is taken."));
    }
    let folder = dir.join(&wanted);
    for member in &members {
        let leaf = browser
            .folders
            .free(&folder, &names::portable(member.leaf()), workspace);
        let len = member.bytes.end - member.bytes.start;
        let from = CopyOf::Part(Part {
            from: from.clone(),
            bytes: member.bytes.clone(),
            crc32: member.crc32,
        });
        workspace.arrive(folder.join(&leaf), Origin::File(leaf.clone()), from, len);
    }
    log.say(format!(
        "Imported the {} files of “{name}” into “{wanted}”.",
        members.len()
    ));
}

/// An object read off the instrument into a file, copied into the top level of the
/// library under its slot's name, numbered past any name taken there. The file goes once
/// the copy has answered.
fn arrive(browser: &Browser, workspace: &mut Workspace, state: &DeviceState, fetched: Fetched) {
    let root = LibPath::root();
    let wanted = names::portable(&format!("{}.{}", fetched.name, fetched.tag));
    let name = browser.folders.free(&root, &wanted, workspace);
    let (class, at) = (fetched.class, fetched.at);
    let origin = Origin::Device { class, at };
    let id = workspace.arrive_fetched(root.join(&name), origin, fetched.file, fetched.len);
    crate::device::link_copy(state, workspace, id, class, at, fetched.print);
}

/// Write `ids` and what they need as one bundle. Slots are copied to this computer first,
/// in one session per class, and so is what `ids` need that only the instrument holds,
/// unless it was `gathered` already. The bundle waits for the copies; see
/// [`Workspace::bundle_after`].
#[allow(clippy::too_many_arguments)]
fn export_bundle(
    browser: &mut Browser,
    workspace: &mut Workspace,
    device: &mut Device,
    log: &mut Log,
    ids: Vec<u64>,
    slots: Vec<(ObjectClass, Location)>,
    gathered: bool,
) {
    if !slots.is_empty() {
        log.say(format!(
            "Copying {} and what they play from the instrument for the bundle…",
            crate::strings::counted(slots.len(), "sound", "sounds")
        ));
        return gather(workspace, device, log, ids, slots, gathered);
    }
    match crate::bundle::lay_out(&ids, workspace, &device.state) {
        Ok(crate::bundle::Laid::Read(reading)) => browser.held.push(Act::ExportBundle {
            ids,
            slots: Vec::new(),
            reading,
            gathered,
        }),
        Ok(crate::bundle::Laid::Ready(export)) => {
            let there = match gathered {
                true => Vec::new(),
                false => crate::bundle::only_there(&export, workspace, &device.state),
            };
            if !there.is_empty() {
                log.say(format!(
                    "Copying {} the bundle needs from the instrument…",
                    crate::strings::counted(there.len(), "sound", "sounds")
                ));
                return gather(workspace, device, log, ids, there, true);
            }
            for why in &export.left_out {
                log.trouble(format!("Left out of the bundle: {why}."));
            }
            for why in crate::bundle::unmet(&export, workspace, &device.state) {
                log.trouble(why);
            }
            workspace.export_bundle(export);
        }
        Err(why) => log.trouble(format!("No bundle was written: {why}.")),
    }
}

/// Copy `slots` and what they play to this computer, and write them with `ids` as one
/// bundle once they are here.
fn gather(
    workspace: &mut Workspace,
    device: &mut Device,
    log: &mut Log,
    ids: Vec<u64>,
    slots: Vec<(ObjectClass, Location)>,
    gathered: bool,
) {
    if !device.state.connected() {
        return log.trouble("No instrument is attached.");
    }
    let (roots, also) = slots
        .into_iter()
        .partition(|(class, _)| matches!(class, ObjectClass::SetList | ObjectClass::Program));
    let request = workspace.bundle_after(ids, gathered);
    device.send(
        DeviceCmd::Gather {
            roots,
            also,
            request,
        },
        log,
    );
}

/// A file from outside the library, copied over the file of the asset `id`.
fn take_over(workspace: &mut Workspace, log: &mut Log, id: u64, from: Outside) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    let name = entity.name.clone();
    match outside_len(&from) {
        Some(len) => workspace.arrive_over(id, CopyOf::Outside(from), len),
        None => log.trouble(format!("The file to put over “{name}” could not be read.")),
    }
}

/// Rename an asset. A view's name is the slot's, and only a kept asset has a file.
fn rename(
    browser: &mut Browser,
    workspace: &mut Workspace,
    device: &mut Device,
    log: &mut Log,
    id: u64,
    name: String,
) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    if !entity.kept {
        let slot = slot_rename(&device.state, entity, &name);
        // The open copy is called what its slot will be.
        let name = match &slot {
            Some(Ok(DeviceCmd::Rename {
                class, name: typed, ..
            })) => match class.slot_name(typed) {
                Some(given) if given != *typed => given,
                _ => name,
            },
            _ => name,
        };
        workspace.rename(id, name.clone());
        log.say(format!("Renamed it “{name}”."));
        return match slot {
            Some(Ok(cmd)) => device.send(cmd, log),
            Some(Err(why)) => log.trouble(why),
            None => {}
        };
    }
    let Some(path) = entity.path.clone() else {
        workspace.rename(id, name.clone());
        return log.say(format!("Renamed it “{name}”."));
    };
    // A rename never changes a file's extension.
    let name = crate::strings::tagged(&entity.name, &name);
    put(browser, workspace, log, id, path.parent(), name);
}

/// The rename of the slot the view `entity` shows, once the view is named `name`, or why
/// that slot is not renamed. `None` where the keyboard renames no slot of its class.
fn slot_rename(
    state: &DeviceState,
    entity: &LocalEntity,
    name: &str,
) -> Option<Result<DeviceCmd, String>> {
    let (class, at) = entity.origin.slot().filter(|(class, _)| {
        !read_only(*class) && class.renames_and_copies() && class.names_its_slots()
    })?;
    // A view read off a slot is named without a tag, so what looks like one was typed.
    let typed = match crate::strings::carries_tag(&entity.name) {
        true => crate::strings::display_name(name),
        false => name,
    };
    let held = match state.connected() {
        true => still_holds(state, class, at, entity),
        false => Err("no instrument is attached".to_string()),
    };
    Some(match held {
        Ok(_) if class.slot_name(typed).is_none() => {
            Err("The slot was not renamed: a name needs an English letter or a number.".into())
        }
        Ok(expect) => Ok(DeviceCmd::Rename {
            class,
            at,
            name: typed.to_string(),
            expect,
        }),
        Err(why) => Err(format!("The slot was not renamed: {why}.")),
    })
}

/// What the list shows the slot `at` holding, or why nothing there can be changed.
fn shown_in(state: &DeviceState, class: ObjectClass, at: Location) -> Result<Expect, String> {
    let where_ = place(class, at);
    match state.slot(class, at) {
        None => Err(format!("{where_} has not been read")),
        Some(None) => Err(format!("{where_} is empty")),
        Some(holds) => Ok(Expect::of(holds)),
    }
}

/// What the slot `at` holds, or why the view `entity` of it must not change it: the slot is
/// unread, empty, or not what the view was read as or last written as. That is told by its
/// checksum and length, or, where it reports no checksum, by its name and length.
fn still_holds(
    state: &DeviceState,
    class: ObjectClass,
    at: Location,
    entity: &LocalEntity,
) -> Result<Expect, String> {
    let where_ = place(class, at);
    let Some(holds) = state.slot(class, at) else {
        return Err(format!("{where_} has not been read"));
    };
    let expect = Expect::of(holds);
    let unchanged = match (&expect, entity.saved_print()) {
        (Expect::Holds { crc, len, name }, Some(print)) => {
            let same = match crc {
                Some(crc) => *crc == print.crc,
                None => entity.slot_name() == Some(name),
            };
            *len == print.len && same
        }
        (Expect::Holds { .. }, None) | (Expect::Vacant, _) => false,
    };
    match unchanged {
        true => Ok(expect),
        false => Err(format!("{where_} changed on the instrument")),
    }
}

/// Copy the file the asset `from` rests in over the file of the asset `id`. `from` goes
/// once the copy has landed, and stays where it did not.
fn copy_over(workspace: &mut Workspace, log: &mut Log, id: u64, from: u64) {
    if !unapplied(workspace, log, from) {
        workspace.move_over(id, from);
    }
}

/// Refuse to copy an asset holding an edit that does not apply to the file it rests in,
/// saying so: no file holds what the edit makes of it.
fn unapplied(workspace: &Workspace, log: &mut Log, id: u64) -> bool {
    let (Some(entity), Some(why)) = (workspace.get(id), workspace.unapplied(id)) else {
        return false;
    };
    log.error(format!("{}: {why}", entity.name));
    log.trouble(format!(
        "“{}” was not copied: its edit does not apply to its file as it is now. Revert it, \
         or edit it again.",
        entity.name
    ));
    true
}

fn duplicate(browser: &mut Browser, workspace: &mut Workspace, log: &mut Log, id: u64) {
    let dir = workspace
        .get(id)
        .and_then(|entity| entity.path.as_ref())
        .map(LibPath::parent);
    if unapplied(workspace, log, id) {
        return;
    }
    // One resting in its file is copied by the library, never held whole.
    if let (Some(dir), Some(copy)) = (dir.clone(), workspace.copy_of(id)) {
        let Some(source) = workspace.get(id) else {
            return;
        };
        let named = crate::strings::display_name(&source.name);
        let wanted = names::portable(&crate::strings::tagged(
            &source.name,
            &format!("{named} copy"),
        ));
        let name = browser.folders.free(&dir, &wanted, workspace);
        let (origin, len) = (source.origin.clone(), source.size());
        workspace.arrive(dir.join(&name), origin, copy, len);
        return;
    }
    let Some(copy) = workspace.duplicate(id, log) else {
        return;
    };
    if let (Some(dir), Some(entity)) = (dir, workspace.get(copy)) {
        let wanted = crate::workspace::library_filename(entity);
        let name = browser.folders.free(&dir, &wanted, workspace);
        workspace.place(copy, dir.join(&name));
    }
}

/// Keep an edit as a new asset beside the file it was an edit of, named after it. The asset
/// takes its file as it is on disk once the new one is written.
fn keep_both(browser: &mut Browser, workspace: &mut Workspace, log: &mut Log, id: u64) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    let dir = entity
        .path
        .as_ref()
        .map_or_else(LibPath::root, LibPath::parent);
    if unapplied(workspace, log, id) {
        return;
    }
    let name = browser.folders.free(&dir, &entity.name, workspace);
    let origin = entity.origin.clone();
    // One resting in its file is copied by the library, with the edit held of it.
    let copy = match workspace.copy_of(id) {
        Some(from) => {
            let len = entity.size();
            workspace.arrive(dir.join(&name), origin, from, len)
        }
        None => {
            let mine = match workspace.whole(id) {
                Ok(mine) => mine.into_owned(),
                Err(e) => {
                    log.error(format!("{}: {e}", entity.name));
                    return log.trouble(format!("“{}” could not be read.", entity.name));
                }
            };
            let copy = workspace.ingest(name.clone(), origin, mine, log);
            workspace.place(copy, dir.join(&name));
            copy
        }
    };
    workspace.keep_in(copy, id);
    log.say(format!("Copying your edits to “{name}”…"));
}

fn new_folder(browser: &mut Browser, workspace: &Workspace, parent: Option<u64>) {
    let Some(dir) = browser.folders.dir(parent) else {
        return;
    };
    let id = browser.folders.make(&dir, workspace);
    if let Some(parent) = parent {
        browser.open.insert(super::tree::Branch::Folder(parent));
    }
    // ⚠️ Edit the unique name chosen by `make`, not its generic seed.
    let name = browser.folders.name_of(id).unwrap_or_default().to_string();
    browser.start_rename(Item::Folder(id), &name);
}

fn rename_folder(
    browser: &mut Browser,
    workspace: &mut Workspace,
    log: &mut Log,
    id: u64,
    name: String,
) {
    let Some(from) = browser.folders.path_of(id).cloned() else {
        return;
    };
    if let Some(why) = names::refusal(&name) {
        return log.trouble(format!("“{name}” cannot be a folder's name: {why}."));
    }
    let dir = from.parent();
    match browser
        .folders
        .clash(&dir, &name, workspace, Some(Occupant::Folder(id)))
    {
        Clash::Free => browser.folders.relocate(id, dir.join(&name), workspace),
        Clash::Ambiguous(held) => log.trouble(ambiguous(&held, &dir)),
        Clash::Taken(Occupant::Other) => log.trouble(format!(
            "A hidden file is already named “{}” in {}, so the folder kept its name.",
            browser
                .folders
                .hides(&dir, &name, workspace)
                .unwrap_or(name.clone()),
            spoken(&dir)
        )),
        Clash::Taken(_) => log.trouble(format!(
            "“{name}” is already in {}, so the folder kept its name.",
            spoken(&dir)
        )),
    }
}

/// Remove a folder, moving what was in it up a level. Nothing is deleted, and nothing
/// moves unless everything can. Hidden files directly in it move only once `hidden` says
/// the user knows of them, or while they are shown.
fn remove_folder(
    browser: &mut Browser,
    workspace: &mut Workspace,
    log: &mut Log,
    id: u64,
    hidden: bool,
) {
    let Some(path) = browser.folders.path_of(id).cloned() else {
        return;
    };
    let unwalked = browser.folders.unwalked.iter().find(|dir| dir.is_in(&path));
    if let Some(unwalked) = unwalked {
        return log.trouble(format!(
            "“{}” was not removed: drawbar could not read “{unwalked}”, so it cannot move \
             what is in it.",
            path.leaf()
        ));
    }
    let others = browser.folders.hidden_in(&path, workspace);
    if !others.is_empty() && !hidden && !browser.folders.all_files {
        return browser.ask_remove_hidden(id, &path, &others);
    }
    let up = path.parent();
    let assets: Vec<(u64, String)> = browser
        .folders
        .members(Some(id), workspace)
        .iter()
        .filter_map(|entity| Some((entity.id, entity.path.as_ref()?.leaf().to_string())))
        .collect();
    let folders: Vec<(u64, String)> = browser
        .folders
        .children(Some(id))
        .into_iter()
        .filter_map(|child| Some((child, browser.folders.name_of(child)?.to_string())))
        .collect();
    let names = assets.iter().chain(&folders).map(|(_, name)| name.as_str());
    let blocked = names
        .chain(others.iter().map(LibPath::leaf))
        .map(|name| (name, browser.folders.clash(&up, name, workspace, None)))
        .find(|(_, clash)| *clash != Clash::Free);
    if let Some((name, clash)) = blocked {
        let place = spoken(&up);
        return log.trouble(match clash {
            Clash::Taken(Occupant::Other) => format!(
                "The folder was not removed: a hidden file is already named “{}” in {place}.",
                browser
                    .folders
                    .hides(&up, name, workspace)
                    .unwrap_or(name.to_string())
            ),
            _ => format!("The folder was not removed: “{name}” is already in {place}."),
        });
    }
    for from in others {
        let to = up.join(from.leaf());
        browser.folders.move_hidden(&from, to);
    }
    for (asset, name) in assets {
        workspace.place(asset, up.join(&name));
    }
    for (child, name) in folders {
        browser.folders.relocate(child, up.join(&name), workspace);
    }
    // ⚠️ A removed row cannot close its rename state; a reused id would inherit it.
    browser.forget_rename(Item::Folder(id));
    browser.folders.remove(id);
}

/// Put a tag on every one of these assets.
///
/// ⚠️ The library tags files, and a view has none: the tag would be lost with the tab. A
/// view is kept first, as [`Act::Keep`] does, and the log says so; its tag is asked for
/// once its file is written.
fn tag_all(browser: &mut Browser, workspace: &mut Workspace, log: &mut Log, ids: &[u64], tag: u64) {
    let views: Vec<u64> = ids
        .iter()
        .copied()
        .filter(|id| workspace.is_view(*id))
        .collect();
    for id in &views {
        workspace.keep(*id, log);
    }
    if !views.is_empty() {
        log.say(match views.len() {
            1 => "Kept a copy on this computer to preserve its tag.".to_string(),
            n => format!("Kept copies of {n} views on this computer to preserve their tags."),
        });
    }
    browser.tags.tag(ids, tag);
}

/// The writes of a Sync plan, grouped by folder in plan order, pianos and samples first
/// so that a program lands after what it plays: an instrument session belongs to a folder. Each
/// expects its slot to hold what the sheet showed. Why none can start, where one cannot:
/// a file still being checked, one the instrument must not be sent, or a slot not read.
pub(crate) fn batches(
    writes: &[&crate::bring::Step],
    state: &DeviceState,
    workspace: &Workspace,
) -> Result<Vec<(ObjectClass, Vec<Outgoing>)>, String> {
    let mut by_class: Vec<(ObjectClass, Vec<Outgoing>)> = Vec::new();
    for step in writes {
        let row = &step.row;
        let (Some(entity), Some(at)) = (workspace.get(row.id), row.at) else {
            continue;
        };
        let name = &entity.name;
        // ⚠️ The sheet was drawn before this: an asset read since then may be one the
        // instrument refuses.
        if let Fit::Refuses(why) = fit(state, entity) {
            return Err(format!("“{name}” cannot be sent. {why}"));
        }
        if entity.awaits_check() {
            workspace.check_soon(row.id);
            return Err(format!("“{name}” is still being checked."));
        }
        let Some(expect) = step.slot.clone() else {
            return Err(format!("“{name}” waits for its slot to be read."));
        };
        let payload = Payload::of(entity).map_err(|e| format!("“{name}” cannot be sent: {e}."))?;
        let item = Outgoing {
            id: entity.id,
            at,
            name: name.clone(),
            payload,
            expect,
        };
        match by_class.iter_mut().find(|(class, _)| *class == row.class) {
            Some((_, items)) => items.push(item),
            None => by_class.push((row.class, vec![item])),
        }
    }
    by_class.sort_by_key(|(class, _)| !class.is_library());
    Ok(by_class)
}

/// What writing `writes` should be warned about, each warning once, in order.
pub fn send_warnings<'a>(
    writes: impl Iterator<Item = (ObjectClass, &'a LocalEntity)>,
    state: &DeviceState,
) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    for (class, entity) in writes {
        for warning in write_warnings(state, class, entity) {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
    }
    warnings
}

/// Warn when an outgoing format tag differs from every format tag read in the folder.
/// An unreadable tag or unscanned folder yields no warning; this never refuses a write.
pub fn foreign_format(outgoing: &str, resident: &[String]) -> Option<String> {
    let outgoing = outgoing.trim();
    // ⚠️ `?` means unreadable, not a format known to differ from the instrument.
    let readable = !outgoing.is_empty() && outgoing.chars().all(|c| c.is_ascii_alphanumeric());
    if !readable || resident.is_empty() {
        return None;
    }
    if resident
        .iter()
        .any(|held| held.trim().eq_ignore_ascii_case(outgoing))
    {
        return None;
    }
    let model = |tag: &str| Family::of_tag(tag).map(|family| family.label().to_string());
    let ours = model(outgoing);
    // Two formats of one model are told apart by their tags.
    let by_model = ours.is_some() && resident.iter().all(|held| model(held.trim()) != ours);
    let name = |tag: &str| match model(tag).filter(|_| by_model) {
        Some(model) => model,
        None => tag.to_string(),
    };
    let held: std::collections::BTreeSet<String> =
        resident.iter().map(|held| name(held.trim())).collect();
    let held: Vec<String> = held.into_iter().collect();
    Some(format!(
        "⚠️ This {} file goes in a folder of {} files and replaces what is in the slot.",
        name(outgoing),
        held.join(" and "),
    ))
}

/// The warnings for a write into `class`: what the attached instrument makes of the
/// asset's format, and what a write to the class disturbs beyond the slot.
pub(super) fn write_warnings(
    state: &DeviceState,
    class: ObjectClass,
    entity: &LocalEntity,
) -> impl Iterator<Item = String> {
    [
        fit(state, entity).why().map(str::to_string),
        write_warning(class).map(str::to_string),
    ]
    .into_iter()
    .flatten()
}

/// The same warnings as one note, for the dialog about a single slot.
fn write_note(state: &DeviceState, class: ObjectClass, entity: &LocalEntity) -> Option<String> {
    let note: Vec<String> = write_warnings(state, class, entity).collect();
    (!note.is_empty()).then(|| note.join("\n\n"))
}

/// Where queueing an asset for sending would put it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Bound {
    At(ObjectClass, Location),
    /// Its folder is on the instrument, but no slot there has been read and found empty.
    Full(ObjectClass),
    /// This slot of its library has its name, which no other slot may be given.
    Taken(ObjectClass, Location),
    /// The attached instrument does not take this format, and this is why.
    Refused(String),
    /// Nothing the instrument declares takes this kind, or this app will not write into
    /// the folder that would.
    Nowhere,
}

/// The first slot of a folder that a scan found empty and nothing in the queue is waiting
/// for: where a duplicate of a slot lands, and where an unlinked asset is queued.
///
/// ⚠️ Two writes to one address would leave only one.
pub(super) fn spare_slot(
    state: &DeviceState,
    class: ObjectClass,
    queue: &Queue,
) -> Option<Location> {
    state.first_free(class, &queue.waiting_in(class))
}

/// The slot an asset is linked to ([`crate::device::owed`]), or else where
/// [`bound_at`] files it: where a piano or sample gone from the keyboard goes, and an
/// asset with no link.
///
/// ⚠️ Free means read and found empty. A folder no scan has reached offers no slot, for
/// the reason [`crate::queue::Occupancy`] gives.
pub(crate) fn bound_for(entity: &LocalEntity, state: &DeviceState, queue: &Queue) -> Bound {
    bound_at(entity, state, queue, crate::device::owed(state, entity))
}

/// Where Send to… first puts an asset: the slot it already waits for; else, of the slots
/// its header or origin names that a walk has read, other than the one it is linked to or
/// one another asset waits for, the slot it came off, whatever that holds; else one holding
/// a sound of its name; else a free one, for a piano only in a bank of its kind. Failing
/// all of those, where [`bound_at`] files it, or, where the whole folder has been read and
/// holds no free slot, as live slots never do, the first slot named.
///
/// A piano or sample goes to the slot anywhere in its library that has its name
/// ([`namesake`]), whatever version that slot holds, and never to one holding another
/// name.
///
/// ⚠️ A header names a slot even for a file that never came off one, as a new file or a
/// library built here names the first, so a header alone picks a slot holding another sound
/// only where no slot is free, and a new file's name never picks one outside a library.
pub(crate) fn first_pick(entity: &LocalEntity, state: &DeviceState, queue: &Queue) -> Bound {
    if let Some(held) = queue.entry(entity.id) {
        return Bound::At(held.class, held.at);
    }
    let linked = crate::device::slot_of(state, entity);
    let label =
        crate::device::slot_label(&entity.name).filter(|_| !matches!(entity.origin, Origin::Fresh));
    let banks = piano_kind(entity)
        .map(banks_of)
        .filter(|banks| !banks.is_empty());
    let home = Kind::of(entity).home();
    let waited = |class, at| (queue.waiting(class, at)).is_some_and(|held| held.id != entity.id);
    let named: Vec<Location> = (home.into_iter())
        .flat_map(|class| {
            crate::device::named_slots(entity, class)
                .filter(move |at| state.slot(class, *at).is_some())
                .filter(move |at| Some((class, *at)) != linked)
                .filter(move |at| !waited(class, *at))
        })
        .collect();
    let same_name = home.and_then(|class| Some((class, namesake(state, class, entity)?.0)));
    let wanted = home.and_then(|class| {
        let came_off = |at: Location| match entity.origin {
            Origin::Device {
                class: from,
                at: off,
            } => from == class && off == at,
            Origin::Rescued { at: off } => off == at,
            Origin::File(_) | Origin::Fresh => false,
        };
        let rank = |at: Location| match state.slot(class, at)? {
            Some(_) if class.is_library() => None,
            _ if came_off(at) => Some(0),
            Some(held) => (label.as_deref() == Some(held.name.trim())).then_some(1),
            None => banks
                .is_none_or(|banks| in_bank(state, class, at, banks))
                .then_some(2),
        };
        (named.iter())
            .filter_map(|at| Some((rank(*at)?, *at)))
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, at)| (class, at))
    });
    let wanted = match same_name {
        Some(slot) => (Some(slot) != linked && !waited(slot.0, slot.1)).then_some(slot),
        None => wanted,
    };
    match (bound_at(entity, state, queue, wanted), named.first()) {
        (Bound::Full(class), Some(at)) if !class.is_library() && state.read_whole(class) => {
            Bound::At(class, *at)
        }
        (bound, _) => bound,
    }
}

/// `wanted` for an asset the attached instrument takes, or else where [`filed_at`] files
/// it, unless its library has a slot of its name.
fn bound_at(
    entity: &LocalEntity,
    state: &DeviceState,
    queue: &Queue,
    wanted: Option<(ObjectClass, Location)>,
) -> Bound {
    if let Fit::Refuses(why) = fit(state, entity) {
        return Bound::Refused(why);
    }
    if let Some((class, at)) = wanted {
        return Bound::At(class, at);
    }
    let home = Kind::of(entity).home();
    let Some(class) = home.filter(|class| !read_only(*class) && state.classes().contains(class))
    else {
        return Bound::Nowhere;
    };
    if let Some((at, _)) = namesake(state, class, entity) {
        return Bound::Taken(class, at);
    }
    match filed_at(entity, state, class, &queue.waiting_in(class)) {
        Some(at) => Bound::At(class, at),
        None => Bound::Full(class),
    }
}

/// The free slot of `class` an asset no slot is named for is filed in, passing over
/// `taken`: for a piano, the first in the first of its kind's banks the instrument has
/// with one; else the first of the folder.
///
/// ⚠️ `taken` holds addresses already claimed, for the reason [`DeviceState::first_free`]
/// gives.
pub(crate) fn filed_at(
    entity: &LocalEntity,
    state: &DeviceState,
    class: ObjectClass,
    taken: &[Location],
) -> Option<Location> {
    let in_kind = piano_kind(entity).and_then(|kind| {
        banks_of(kind).iter().find_map(|bank| {
            (state.free_slots(class))
                .find(|at| !taken.contains(at) && in_bank(state, class, *at, &[bank]))
        })
    });
    in_kind.or_else(|| state.first_free(class, taken))
}

/// Whether `at` lies in a bank the instrument names as one of `banks`.
fn in_bank(state: &DeviceState, class: ObjectClass, at: Location, banks: &[&str]) -> bool {
    crate::device::user_bank(at.bank)
        .and_then(|bank| state.bank_name(class, bank))
        .is_some_and(|name| banks.iter().any(|bank| name.eq_ignore_ascii_case(bank)))
}

/// The kind a piano library's file states, from its index or its decode, or as a read of
/// it found.
fn piano_kind(entity: &LocalEntity) -> Option<PianoKind> {
    let code = crate::document::piano::library_says(entity, |library| library.kind_code())
        .or_else(|| entity.remembered()?.piano_kind)?;
    PianoKind::from_code(code)
}

/// The piano banks, by the names instruments give them, that a library of `kind` is filed
/// in, the likeliest first; empty for a kind no bank is known for, which is filed as a
/// piano of no known kind is.
//
// Bank names: Grand, Upright, EPiano1, EPiano2, Clavinet and Harps on an Electro 5, and
// Grand, Upright, Electric, Clavinet and Digital on an Electro 7. Confirmed on hardware.
// Electric grand, electric piano, digital and hybrid on an Electro 7: confirmed on
// hardware; the vendor's electric grand, digital and hybrid libraries sit in those banks,
// and Nord Sound Manager filed an electric piano and a hybrid so. Wurlitzer, clavinet,
// upright and harpsichord on an Electro 7: inferred from specimens, the vendor's libraries
// of each kind in that bank; not confirmed on hardware. Grand, and every pairing on an
// Electro 5: inferred from the bank names; not confirmed on hardware.
fn banks_of(kind: PianoKind) -> &'static [&'static str] {
    match kind {
        PianoKind::ElectricGrand | PianoKind::Grand => &["Grand"],
        PianoKind::Upright => &["Upright"],
        PianoKind::ElectricPiano | PianoKind::Wurlitzer => &["Electric", "EPiano1", "EPiano2"],
        PianoKind::Clavinet => &["Clavinet"],
        PianoKind::Harpsichord => &["Harps", "Clavinet"],
        PianoKind::DigitalPiano | PianoKind::Hybrid => &["Digital"],
        PianoKind::Mallet => &[],
    }
}

/// Queue an asset for the slot [`first_pick`] gives, picked in the Sync sheet it opens.
fn send_to(workspace: &Workspace, device: &mut Device, queue: &mut Queue, log: &mut Log, id: u64) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    let bound = first_pick(entity, &device.state, queue);
    if let Bound::At(class, at) = bound {
        enqueue(workspace, device, queue, log, id, class, at);
        return;
    }
    log.say(match unqueued(&entity.name, bound, &device.state) {
        Some(said) => said,
        None => format!(
            "“{}” belongs in no folder the instrument has, so it was not added to Sync.",
            entity.name
        ),
    });
}

/// Why an asset bound nowhere it can go was not added to Sync. `None` for one bound for a slot,
/// or for no folder the instrument has, which [`queue_all`] counts.
fn unqueued(name: &str, bound: Bound, state: &DeviceState) -> Option<String> {
    match bound {
        Bound::Full(class) => Some(format!(
            "“{name}” was not added to Sync: no slot read in {} is free. Drag it onto a slot.",
            state.folder_name(class)
        )),
        Bound::Taken(class, at) => Some(format!(
            "“{name}” was not added to Sync. {}",
            crate::queue::taken(class, at)
        )),
        Bound::Refused(why) => Some(format!("“{name}” was not added to Sync. {why}")),
        Bound::At(..) | Bound::Nowhere => None,
    }
}

/// Link an asset to a slot of the attached keyboard that holds its saved body.
fn link_to(
    workspace: &mut Workspace,
    state: &DeviceState,
    log: &mut Log,
    id: u64,
    class: ObjectClass,
    at: Location,
) {
    let (Some(keyboard), Some(entity)) = (state.keyboard(), workspace.get(id)) else {
        return;
    };
    let Some(held) = state
        .slot(class, at)
        .flatten()
        .zip(entity.saved_print())
        .and_then(|(info, print)| crate::link::Held::new(class, at, &info.name, print))
    else {
        return;
    };
    let said = format!("“{}” is linked to {}.", entity.name, place(class, at));
    workspace.link(id, keyboard, held);
    log.say(said);
}

/// Unlink an asset from the attached keyboard, so nothing links it there on its own.
fn unlink(workspace: &mut Workspace, state: &DeviceState, log: &mut Log, id: u64) {
    let (Some(keyboard), Some(entity)) = (state.keyboard(), workspace.get(id)) else {
        return;
    };
    let said = match crate::device::slot_of(state, entity) {
        Some((class, at)) => format!("“{}” is unlinked from {}.", entity.name, place(class, at)),
        None => format!("“{}” is unlinked from the instrument.", entity.name),
    };
    let before = entity.held_on(keyboard).cloned();
    workspace.keep_off(id, keyboard);
    log.say(said);
    if let Some(held) = before {
        let keyboard = keyboard.clone();
        let left = workspace.get(id).and_then(|it| it.link_on(&keyboard));
        let links = vec![crate::log::Relinked {
            id,
            before: held,
            left: left.cloned(),
        }];
        log.offer(crate::log::Undo::Relink { keyboard, links });
    }
}

/// Queue a set of assets, each for the slot [`bound_for`] gives, and say what was not
/// queued.
///
/// Each entry joins the queue before the next is placed, so unlinked assets fill the
/// free slots in address order instead of all landing on the first.
///
/// A folder with no free slot is named in the log.
fn queue_all(
    workspace: &Workspace,
    device: &mut Device,
    queue: &mut Queue,
    log: &mut Log,
    ids: &[u64],
) {
    let mut nowhere = 0;
    let mut asked = 0;
    let mut fits = 0;
    for id in ids.iter().copied() {
        let Some(entity) = workspace.get(id) else {
            continue;
        };
        let name = entity.name.clone();
        asked += 1;
        let bound = bound_for(entity, &device.state, queue);
        fits += usize::from(!matches!(bound, Bound::Refused(_)));
        match bound {
            Bound::At(class, at) => {
                enqueue(workspace, device, queue, log, id, class, at);
            }
            Bound::Nowhere => nowhere += 1,
            Bound::Full(_) | Bound::Taken(..) | Bound::Refused(_) => {
                log.say(unqueued(&name, bound, &device.state).unwrap_or_default())
            }
        }
    }
    if let Some(said) = device
        .state
        .product()
        .and_then(|product| crate::strings::fitting(fits, asked, product))
    {
        log.say(format!("{said}."));
    }
    if nowhere > 0 {
        log.say(match nowhere {
            1 => "1 of them belongs in no folder the instrument has, so it was not added to Sync."
                .to_string(),
            n => format!(
                "{n} of them belong in no folder the instrument has, so they were not added to Sync."
            ),
        });
    }
}

/// What ⌘S does for each kind of document.
///
/// Saving a view writes it back to its slot at once, and its baseline moves when the
/// instrument confirms the write. Saving anything on this computer moves its baseline.
///
/// `ask` is false once the user has confirmed the write's warnings.
#[allow(clippy::too_many_arguments)]
fn save_doc(
    browser: &mut Browser,
    workspace: &mut Workspace,
    device: &mut Device,
    log: &mut Log,
    id: u64,
    ask: bool,
) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    if entity.kept {
        let name = entity.name.clone();
        if let Err(why) = workspace.lay_take(id) {
            log.error(format!("{name}: {why}"));
            return log.trouble(format!("“{name}” was not saved."));
        }
        let Some(entity) = workspace.get(id) else {
            return;
        };
        let saved = match browser.folders.read_only() {
            false => format!("“{}” is saved on this computer.", entity.name),
            true => format!(
                "“{}” is saved in memory only. The library is read-only, so its file is \
                 unchanged.",
                entity.name
            ),
        };
        workspace.mark_saved(id);
        log.say(saved);
        return;
    }
    let Some((class, at)) = crate::device::owed(&device.state, entity) else {
        return log.say(format!("“{}” cannot be saved to its slot.", entity.name));
    };
    if let Fit::Refuses(why) = fit(&device.state, entity) {
        return log.trouble(format!("“{}” was not saved. {why}", entity.name));
    }
    if entity.awaits_check() {
        workspace.check_soon(id);
    }
    // Refused before the write.
    let payload = match Payload::of(entity) {
        Ok(payload) => payload,
        Err(e) => {
            log.error(format!("{}: {e}", entity.name));
            return log.trouble(format!(
                "“{}” is not a file the instrument takes.",
                entity.name
            ));
        }
    };
    // The slot must still hold what the view was read as, or last saved as.
    if entity.saved_print().is_none() {
        return log.trouble(format!("“{}” cannot be saved to its slot.", entity.name));
    }
    let expect = match still_holds(&device.state, class, at, entity) {
        Ok(expect) => expect,
        Err(why) => return log.trouble(format!("“{}” was not saved: {why}.", entity.name)),
    };
    if let Some(note) = write_note(&device.state, class, entity).filter(|_| ask) {
        return browser.ask_write(&entity.name, place(class, at), note, Act::WriteBack(id));
    }
    device.send(
        DeviceCmd::Put {
            id,
            class,
            at,
            name: entity.name.clone(),
            payload,
            expect,
        },
        log,
    );
    workspace.queue_write(id);
}

/// Queue a local asset for a slot.
///
/// `ask` is false once the user has answered, so the answer does not ask again.
///
/// ⚠️ It asks only when the write both carries a warning (a foreign format, or a settings
/// write that reloads the panel) and replaces an occupant. Every other warning waits for
/// [`Act::Sync`], the confirmation before anything is written. An asset the instrument
/// refuses is not asked about: [`enqueue`] says why.
#[allow(clippy::too_many_arguments)]
fn send(
    browser: &mut Browser,
    workspace: &Workspace,
    device: &mut Device,
    queue: &mut Queue,
    log: &mut Log,
    id: u64,
    class: ObjectClass,
    at: Location,
    ask: bool,
) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    // Refused before anything is queued. One whose check has not answered is queued,
    // and asked to be checked, and a send of the queue before the check passes sends
    // nothing.
    if entity.awaits_check() {
        workspace.check_soon(id);
    } else if let Err(e) = entity.sendable() {
        log.error(format!("{}: {e}", entity.name));
        log.trouble(format!(
            "“{}” is not a file the instrument takes.",
            entity.name
        ));
        return;
    }
    let asks = ask && fit(&device.state, entity).allowed();
    let note = asks
        .then(|| write_note(&device.state, class, entity))
        .flatten();
    // The same evidence the queue entry will carry: an unread bank has no occupant to
    // name.
    let holds = Occupancy::of(&device.state, class, at);
    match (note, holds.occupant()) {
        (Some(note), Some(occupant)) => browser.ask_replace(
            &occupant.name,
            &entity.name,
            place(class, at),
            Some(note),
            Act::Replace { id, class, at },
        ),
        _ => {
            enqueue(workspace, device, queue, log, id, class, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tree::{slot_items, SlotItems};
    use super::*;
    use crate::link::Standing;
    use crate::strings::folder;
    use crate::testing::Bench;
    use crate::workspace::Origin;

    /// What one Sync of everything placed sends, folder by folder, as the click path runs
    /// it.
    fn sent_batches(bench: &mut Bench) -> Vec<(ObjectClass, Vec<Outgoing>)> {
        bench.sync();
        let queued = bench.device.queued().into_iter();
        queued
            .filter_map(|cmd| match cmd {
                DeviceCmd::SendAll { class, items } => Some((*class, items.clone())),
                _ => None,
            })
            .collect()
    }

    /// A program file named `name` playing the piano “Tine” and the sample “Marimba”.
    fn keys(bench: &mut Bench, name: &str) -> u64 {
        let id = |class, name| crate::plays::slot_key(class, name).1.to_string();
        let sets = [
            ("piano_panel.id".into(), id(ObjectClass::Piano, "Tine")),
            ("sample_panel.id".into(), id(ObjectClass::Sample, "Marimba")),
        ];
        let program = crate::fields::apply(&Fresh::Program.bytes().unwrap(), &sets);
        let (workspace, log) = (&mut bench.workspace, &mut bench.log);
        workspace.ingest(name.into(), Origin::Fresh, program.unwrap().1, log)
    }

    /// Check `id` and choose Export as bundle…. Gives what the instrument is asked to
    /// gather: roots, the rest, and the request.
    #[allow(clippy::type_complexity)]
    fn gathering(
        bench: &mut Bench,
        id: u64,
    ) -> (
        Vec<(ObjectClass, Location)>,
        Vec<(ObjectClass, Location)>,
        u64,
    ) {
        let acts = bulk(Bulk::Bundle, &[Item::Local(id)], &bench.device.state);
        bench.act(acts);
        let queued = bench.device.queued();
        let Some(DeviceCmd::Gather {
            roots,
            also,
            request,
        }) = queued.front()
        else {
            panic!("the instrument was asked for nothing");
        };
        (roots.clone(), also.clone(), *request)
    }

    #[test]
    fn a_program_here_exports_with_what_only_the_instrument_holds_linked_or_not() {
        use crate::device::{DeviceEvent, Purpose};

        for linked in [false, true] {
            let mut bench = Bench::new();
            let id = keys(&mut bench, "Keys.ne5p");
            let bytes = bench.workspace.get(id).unwrap().bytes.to_vec();
            let print = crate::workspace::print_of(&bytes).unwrap();
            let (piano, sample) = (Location::from_user(3, 1), Location::from_user(1, 2));
            let device = &mut bench.device;
            device.pretend_bodies(ObjectClass::Program, 1, &[Some(("Keys", print.crc))]);
            device.pretend_scanned(ObjectClass::Piano, 3, &["Tine"]);
            device.pretend_scanned(ObjectClass::Sample, 1, &["Other", "Marimba"]);
            if linked {
                let (class, at) = (ObjectClass::Program, Location::from_user(1, 1));
                let workspace = &mut bench.workspace;
                crate::device::link_copy(&bench.device.state, workspace, id, class, at, print);
                assert_eq!(
                    crate::device::slot_of(&bench.device.state, workspace.get(id).unwrap()),
                    Some((class, at))
                );
            }

            let (roots, also, request) = gathering(&mut bench, id);
            assert_eq!(roots, [], "linked: {linked}");
            let wanted = [(ObjectClass::Piano, piano), (ObjectClass::Sample, sample)];
            assert_eq!(also, wanted, "linked: {linked}");

            for ((class, at), bytes) in wanted
                .into_iter()
                .zip([crate::testing::piano(1), crate::testing::sample_bytes()])
            {
                let info = bench.device.state.slot(class, at).flatten().unwrap();
                let info = info.clone();
                bench.device.pretend(DeviceEvent::Got {
                    info,
                    origin: Origin::Device { class, at },
                    bytes,
                    why: Purpose::Copy,
                });
            }
            bench.land();
            bench.workspace.bundle_gathered(request, also);
            let (ids, gathered) = bench.workspace.bundle_ready().expect("both are copied");
            assert!(gathered, "the instrument is not asked for them again");
            let laid = crate::bundle::lay_out(&ids, &bench.workspace, &bench.device.state);
            let Ok(crate::bundle::Laid::Ready(export)) = laid else {
                panic!("the bundle was not laid out");
            };
            assert_eq!(export.plan.unmet, [], "linked: {linked}");
            assert_eq!(export.plan.members.len(), 3, "linked: {linked}");
        }
    }

    #[test]
    fn a_set_list_here_exports_with_the_program_only_the_instrument_holds() {
        use drawbar_format::formats::ne5;
        use drawbar_format::{Entity, Song};

        let mut bench = Bench::new();
        let two = (0, 1).try_into().unwrap();
        let song = ne5::song::new((0, 0).try_into().unwrap(), 1, [two; 4]).unwrap();
        let song = drawbar_format::to_bytes(&Entity::Song(Song::Electro5(song))).unwrap();
        let (workspace, log) = (&mut bench.workspace, &mut bench.log);
        let id = workspace.ingest("Sunday.ne5t".into(), Origin::Fresh, song, log);
        bench
            .device
            .pretend_scanned(ObjectClass::Program, 1, &["Other", "Keys"]);

        let (roots, also, _) = gathering(&mut bench, id);
        assert_eq!(
            roots,
            [(ObjectClass::Program, Location::from_user(1, 2))],
            "what the program plays is walked too"
        );
        assert_eq!(also, []);
    }

    #[test]
    fn a_sound_a_bundle_cannot_copy_is_left_out_and_says_why() {
        let mut bench = Bench::new();
        let id = keys(&mut bench, "Keys.ne5p");
        let marimba = |bench: &Bench| {
            let (workspace, state) = (&bench.workspace, &bench.device.state);
            let laid = crate::bundle::lay_out(&[id], workspace, state);
            let Ok(crate::bundle::Laid::Ready(export)) = laid else {
                panic!("the bundle was not laid out");
            };
            let there = crate::bundle::only_there(&export, workspace, state);
            assert_eq!(there, [], "nothing to copy");
            crate::bundle::unmet(&export, workspace, state).remove(1)
        };
        let unnamed = "Left out: an unknown sample, which “Keys” plays,";
        assert_eq!(
            marimba(&bench),
            format!("{unnamed} is not on this computer, and no instrument is attached.")
        );

        let class = ObjectClass::Sample;
        bench.device.pretend_scanned(class, 1, &["Other", ""]);
        assert_eq!(
            marimba(&bench),
            format!("{unnamed} is not on this computer, and the instrument is not fully read yet.")
        );
        bench.device.pretend_geometry(class, &[("Samples", 2)]);
        assert_eq!(
            marimba(&bench),
            format!("{unnamed} is on neither this computer nor the instrument.")
        );
        bench
            .device
            .pretend_scanned(class, 1, &["Marimba", "Marimba"]);
        assert_eq!(
            marimba(&bench),
            "Left out: “Marimba”, which “Keys” plays, is not on this computer, and more than \
             one slot holds it."
        );
    }

    /// A piano queued after the program that plays it is still written first.
    #[test]
    fn a_send_writes_pianos_before_programs() {
        let mut bench = Bench::new();
        let Bench {
            workspace,
            device,
            queue,
            log,
            ..
        } = &mut bench;
        let program = Fresh::Program.bytes().unwrap();
        let program = workspace.ingest("Keys.ne5p".into(), Origin::Fresh, program, log);
        let piano = crate::testing::piano(1);
        let piano = workspace.ingest("Tine.npno".into(), Origin::Fresh, piano, log);
        device.pretend_scanned(ObjectClass::Program, 1, &[""]);
        device.pretend_lengths(ObjectClass::Piano, 1, &[None, None]);
        let program_at = Location::from_user(1, 1);
        let piano_at = Location::from_user(1, 2);
        enqueue(
            workspace,
            device,
            queue,
            log,
            program,
            ObjectClass::Program,
            program_at,
        );
        enqueue(
            workspace,
            device,
            queue,
            log,
            piano,
            ObjectClass::Piano,
            piano_at,
        );

        let classes: Vec<ObjectClass> = sent_batches(&mut bench)
            .into_iter()
            .map(|(class, _)| class)
            .collect();
        assert_eq!(classes, [ObjectClass::Piano, ObjectClass::Program]);
    }

    fn at(slot: u32) -> Location {
        Location { bank: 6, slot }
    }

    /// Link a program to a slot of the attached keyboard, as what it is saved as.
    fn link(bench: &mut Bench, id: u64, at: Location) {
        let print = bench.workspace.get(id).unwrap().saved_print().unwrap();
        let class = ObjectClass::Program;
        crate::device::link_copy(
            &bench.device.state,
            &mut bench.workspace,
            id,
            class,
            at,
            print,
        );
        assert!(
            crate::device::standing_of(&bench.device.state, bench.workspace.get(id).unwrap())
                .is_some()
        );
    }

    /// A checked set: two assets on this computer and two slots on the instrument.
    fn checked() -> Vec<Item> {
        vec![
            Item::Local(1),
            Item::Local(2),
            Item::Slot {
                class: ObjectClass::Program,
                at: at(0),
            },
            Item::Slot {
                class: ObjectClass::SetList,
                at: at(3),
            },
        ]
    }

    #[test]
    fn several_refused_files_are_one_line_naming_the_first_three() {
        let mut log = Log::default();
        let names = ["a.pdf", "b.png", "c.zip", "d.doc", "e.mp3"].map(String::from);
        refuse_unopened(&names, &mut log);
        let said: Vec<&str> = log.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(
            said,
            [
                "Not imported, since drawbar does not open these kinds of file: “a.pdf”, “b.png”, \
                 “c.zip” and 2 more."
            ]
        );
    }

    /// What a walk or a write reports of a program slot at `at` holding `name`, with no
    /// checksum.
    fn program_slot(at: Location, name: &str) -> drawbar_usb::wire::ProgramInfo {
        drawbar_usb::wire::ProgramInfo {
            location: at,
            body_len: 121,
            format: "ne5p".into(),
            version: 4,
            crc32: None,
            modified: None,
            aux: u32::MAX,
            name: name.into(),
        }
    }

    /// Each batch asked for, as its items' ids and what each expects its slot to hold.
    fn batches(bench: &Bench) -> Vec<Vec<(u64, Expect)>> {
        let batches = bench
            .device
            .queued()
            .into_iter()
            .filter_map(|cmd| match cmd {
                DeviceCmd::SendAll { items, .. } => Some(
                    items
                        .iter()
                        .map(|item| (item.id, item.expect.clone()))
                        .collect(),
                ),
                _ => None,
            });
        batches.collect()
    }

    #[test]
    fn a_write_its_slot_refused_stays_queued_shows_the_slot_and_goes_with_the_next_send() {
        use crate::device::DeviceEvent;
        use crate::queue::Occupancy;

        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_scanned(class, 7, &[""]);
        let bytes = Fresh::Program.bytes().unwrap();
        let id = bench
            .workspace
            .ingest("Mine.ne5p".into(), Origin::Fresh, bytes, &mut bench.log);
        enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            id,
            class,
            at(0),
        );
        bench.sync();
        let shown = |name: &str| Expect::Holds {
            crc: None,
            len: 121,
            name: name.into(),
        };
        assert_eq!(batches(&bench), [vec![(id, Expect::Vacant)]]);
        bench.device.pump();

        bench.device.pretend(DeviceEvent::Changed {
            id,
            class,
            at: at(0),
            holds: Some(program_slot(at(0), "Squabble B")),
        });
        poll(&mut bench);
        let held = bench.queue.entry(id).expect("it is still queued");
        assert!(
            matches!(&held.replaces, Occupancy::Held(now) if now.name == "Squabble B"),
            "the sheet shows what the slot holds now"
        );
        assert!(
            held.failure.is_none(),
            "the read shows what is there instead"
        );
        let (_, said) = bench.log.status();
        assert!(said.contains("“Mine.ne5p” was not synced"), "{said}");
        assert!(
            bench.device.asks.sheet.is_some(),
            "the sheet reads the keyboard again"
        );
        bench.device.pretend(DeviceEvent::BankScanned {
            class,
            bank: 7,
            slots: vec![Some(program_slot(at(0), "Squabble B"))],
        });
        poll(&mut bench);
        assert_eq!(
            batches(&bench),
            Vec::<Vec<(u64, Expect)>>::new(),
            "nothing until pressed"
        );

        bench.sync();
        assert_eq!(
            batches(&bench).last(),
            Some(&vec![(id, shown("Squabble B"))]),
            "the next send expects what the sheet showed"
        );
    }

    #[test]
    fn an_entry_whose_slot_is_unread_is_not_sent() {
        let mut bench = Bench::new();
        bench.device.pretend_attached();
        let bytes = Fresh::Program.bytes().unwrap();
        let id = bench
            .workspace
            .ingest("Mine.ne5p".into(), Origin::Fresh, bytes, &mut bench.log);
        enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            id,
            ObjectClass::Program,
            at(0),
        );

        bench.sync();
        assert_eq!(batches(&bench), Vec::<Vec<(u64, Expect)>>::new());
        assert!(bench.queue.holds(id));
        let (_, said) = bench.log.status();
        assert!(said.contains("waits for its slot to be read"), "{said}");
    }

    /// A view of the slot 7:4 of `class`, renamed to `name`: the slot rename queued, if
    /// any, and what the user is told.
    fn view_renamed(bench: &mut Bench, class: ObjectClass, name: &str) -> (Option<String>, String) {
        let id = bench.workspace.view(
            "Africa Split".to_string(),
            Origin::Device { class, at: at(3) },
            Fresh::Program.bytes().unwrap(),
            &mut bench.log,
        );
        let name = name.to_string();
        bench.act(vec![Act::RenameLocal {
            id,
            name: name.clone(),
        }]);
        let queued = bench.device.queued();
        let sent = queued.iter().find_map(|cmd| match cmd {
            DeviceCmd::Rename {
                class: c,
                at: to,
                name,
                ..
            } if (*c, *to) == (class, at(3)) => Some(name.clone()),
            _ => None,
        });
        let copy = &bench.workspace.get(id).unwrap().name;
        assert_eq!(copy, sent.as_ref().unwrap_or(&name), "the open copy");
        (sent, bench.log.status().1.to_string())
    }

    /// Bank 7 with its fourth slot reporting `crc`.
    fn fourth_slot(bench: &mut Bench, class: ObjectClass, crc: u32) {
        let held = [None, None, None, Some(("Africa Split", crc))];
        bench.device.pretend_bodies(class, 7, &held);
    }

    #[test]
    fn renaming_a_view_renames_its_slot_and_both_take_the_name_the_slot_can_hold() {
        let bytes = Fresh::Program.bytes().unwrap();
        let crc = crate::workspace::print_of(&bytes).unwrap().crc;
        for class in [ObjectClass::Program, ObjectClass::SetList] {
            for (typed, given) in [
                ("LA Grand", Some("LA Grand")),
                ("J.Bach", Some("J-Bach")),
                ("Longer than sixteen", Some("Longer than sixt")),
                ("...", None),
            ] {
                let mut bench = Bench::new();
                fourth_slot(&mut bench, class, crc);
                let (sent, said) = view_renamed(&mut bench, class, typed);
                assert_eq!(sent.as_deref(), given, "{class:?}");
                let told = given != Some(typed);
                assert_eq!(
                    said.contains("16 letters") || said.contains("needs"),
                    told,
                    "{said}"
                );
            }
        }
    }

    /// The slot a view came from may hold another sound by now, or be on another keyboard.
    #[test]
    fn renaming_a_view_leaves_a_slot_that_no_longer_holds_it_alone_and_says_so() {
        let class = ObjectClass::Program;
        let mut bench = Bench::new();
        fourth_slot(&mut bench, class, 1);
        let (sent, said) = view_renamed(&mut bench, class, "LA Grand");
        assert_eq!(sent, None);
        assert_eq!(
            said,
            "The slot was not renamed: Programs 7:4 changed on the instrument."
        );

        let mut bench = Bench::new();
        bench.device.pretend_attached();
        let (sent, said) = view_renamed(&mut bench, class, "LA Grand");
        assert_eq!(sent, None);
        assert_eq!(
            said,
            "The slot was not renamed: Programs 7:4 has not been read."
        );

        let (sent, said) = view_renamed(&mut Bench::new(), class, "LA Grand");
        assert_eq!(sent, None);
        assert_eq!(said, "The slot was not renamed: no instrument is attached.");
    }

    /// The keyboard keeps the name a piano or sample was sent with, and gives live slots
    /// and the settings names of its own.
    #[test]
    fn renaming_a_view_the_keyboard_does_not_rename_stays_on_this_computer() {
        let bytes = Fresh::Program.bytes().unwrap();
        let crc = crate::workspace::print_of(&bytes).unwrap().crc;
        for class in [
            ObjectClass::Piano,
            ObjectClass::Sample,
            ObjectClass::Live,
            ObjectClass::Settings,
        ] {
            let mut bench = Bench::new();
            fourth_slot(&mut bench, class, crc);
            let (sent, said) = view_renamed(&mut bench, class, "LA Grand");
            assert_eq!(sent, None, "{class:?}");
            assert_eq!(said, "Renamed it “LA Grand”.", "{class:?}");
        }
    }

    /// A view saved back expects what the walk read its slot holding, and is not written
    /// while the slot is unread or reports a checksum other than the view's.
    #[test]
    fn a_view_saved_back_expects_its_slot_as_the_walk_read_it_and_is_refused_once_it_changed() {
        use crate::device::DeviceEvent;

        let mut bench = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        let read_as = crate::workspace::print_of(&bytes).expect("a container");
        bench.device.pretend_attached();
        let id = bench.workspace.view(
            "Africa Split.ne5p".to_string(),
            Origin::Device {
                class: ObjectClass::Program,
                at: at(3),
            },
            bytes.clone(),
            &mut bench.log,
        );
        let (_, edited) =
            crate::fields::apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();
        bench
            .workspace
            .replace_bytes(id, edited, crate::workspace::Cause::User, &mut bench.log);
        let saved = |bench: &mut Bench| {
            bench.act(vec![Act::SaveDoc(id)]);
            let put = bench
                .device
                .queued()
                .into_iter()
                .rev()
                .find_map(|cmd| match cmd {
                    DeviceCmd::Put { expect, .. } => Some(expect.clone()),
                    _ => None,
                });
            (put, bench.log.status().1.to_string())
        };
        let slot = |held| [None, None, None, held];

        let refused = "“Africa Split.ne5p” was not saved: Programs 7:4 has not been read.";
        assert_eq!(saved(&mut bench), (None, refused.to_string()));

        let other = Some(("Africa Split", read_as.crc ^ 1));
        bench
            .device
            .pretend_bodies(ObjectClass::Program, 7, &slot(other));
        let refused = "“Africa Split.ne5p” was not saved: Programs 7:4 changed on the instrument.";
        assert_eq!(saved(&mut bench), (None, refused.to_string()));

        bench.workspace.note_slot_name(id, "Africa Split");
        let unsummed = Some(("Africa Split", read_as.len));
        bench
            .device
            .pretend_lengths(ObjectClass::Program, 7, &slot(unsummed));
        let reported = Expect::Holds {
            crc: None,
            len: read_as.len,
            name: "Africa Split".into(),
        };
        assert_eq!(saved(&mut bench).0, Some(reported), "what the walk read");

        let same = Some(("Africa Split", read_as.crc));
        bench
            .device
            .pretend_bodies(ObjectClass::Program, 7, &slot(same));
        let as_read = Expect::Holds {
            crc: Some(read_as.crc),
            len: 121,
            name: "Africa Split".into(),
        };
        assert_eq!(saved(&mut bench).0, Some(as_read));

        bench.device.pretend(DeviceEvent::Changed {
            id,
            class: ObjectClass::Program,
            at: at(3),
            holds: Some(program_slot(at(3), "Squabble B")),
        });
        poll(&mut bench);
        assert!(bench.workspace.get(id).unwrap().is_unsaved());
        let (_, said) = bench.log.status();
        assert_eq!(
            said,
            "“Africa Split.ne5p” was not synced: Programs 7:4 changed on the instrument."
        );
    }

    #[test]
    fn a_name_matching_a_hidden_file_and_a_folder_names_the_hidden_file() {
        let held = [
            ("Scan.pdf".to_string(), Occupant::Folder(1)),
            ("scan.pdf".to_string(), Occupant::Other),
        ];
        assert_eq!(
            ambiguous(&held, &LibPath::root()),
            "“Scan.pdf” and “scan.pdf” in the top level of the library count as one name. \
             “scan.pdf” is a hidden file."
        );
    }

    /// A sample opened off Samples 7:4, which lists it as `Zoned` with no checksum, and
    /// edited, with the length its slot reports.
    fn edited_sample_view(bench: &mut Bench) -> (u64, u32) {
        use drawbar_format::formats::nsmp::codec::Layout;

        let class = ObjectClass::Sample;
        let bytes = crate::testing::zoned_sample(Layout::V2, 92);
        let body_len = crate::workspace::print_of(&bytes).expect("a container").len;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        lists_sample(bench, "Zoned", body_len);
        bench.device.pretend(crate::device::DeviceEvent::Got {
            info: drawbar_usb::wire::ProgramInfo {
                body_len,
                ..crate::device::reported(at(3), "Zoned")
            },
            origin: Origin::Device { class, at: at(3) },
            bytes: bytes.clone(),
            why: Purpose::View,
        });
        poll(bench);
        let id = bench.tabs.active().expect("a view opens in a tab");
        let sets = [("name".to_string(), "Vibes".to_string())];
        let edited = crate::document::sample::apply(&bytes, &sets).unwrap();
        bench
            .workspace
            .replace_bytes(id, edited, Cause::User, &mut bench.log);
        (id, body_len)
    }

    /// A walk finds Samples 7:4 holding `name`, `len` bytes long.
    fn lists_sample(bench: &mut Bench, name: &str, len: u32) {
        let slots = [None, None, None, Some((name, len))];
        bench.device.pretend_lengths(ObjectClass::Sample, 7, &slots);
    }

    /// What the last write queued expects its slot to hold.
    fn put_expects(bench: &Bench) -> Option<Expect> {
        let queued = bench.device.queued();
        queued.into_iter().rev().find_map(|cmd| match cmd {
            DeviceCmd::Put { expect, .. } => Some(expect.clone()),
            _ => None,
        })
    }

    #[test]
    fn a_sample_view_is_not_saved_over_another_sample_its_slot_holds_now() {
        for (name, longer) in [("Someone Else", 5000), ("Someone Else", 0), ("Zoned", 5000)] {
            let mut bench = Bench::new();
            let (id, len) = edited_sample_view(&mut bench);
            lists_sample(&mut bench, name, len + longer);
            bench.act(vec![Act::SaveDoc(id)]);
            assert_eq!(put_expects(&bench), None, "{name}, {longer} bytes longer");
            let refused = "“Zoned” was not saved: Samples 7:4 changed on the instrument.";
            assert_eq!(bench.log.status().1, refused);
            assert!(bench.workspace.get(id).unwrap().is_unsaved());
        }
    }

    #[test]
    fn a_sample_view_saves_to_its_slot_again_once_renamed_and_written() {
        let mut bench = Bench::new();
        let (id, len) = edited_sample_view(&mut bench);
        let class = ObjectClass::Sample;
        bench.workspace.rename(id, "Vibes".into());
        bench.act(vec![Act::SaveDoc(id)]);
        let as_read = Expect::Holds {
            crc: None,
            len,
            name: "Zoned".into(),
        };
        assert_eq!(put_expects(&bench), Some(as_read));

        let sent = bench.workspace.get(id).unwrap().bytes.to_vec();
        let len = crate::workspace::print_of(&sent).unwrap().len;
        bench.device.pretend(crate::device::DeviceEvent::Sent {
            id,
            class,
            at: at(3),
            name: "Vibes".into(),
            sent: crate::device::Payload::Bytes(sent),
        });
        poll(&mut bench);
        lists_sample(&mut bench, "Vibes", len);
        bench.act(vec![Act::SaveDoc(id)]);
        let as_written = Expect::Holds {
            crc: None,
            len,
            name: "Vibes".into(),
        };
        assert_eq!(put_expects(&bench), Some(as_written));
    }

    #[test]
    fn a_settings_view_renamed_here_saves_to_its_slot_again_once_written() {
        let mut bench = Bench::new();
        let class = ObjectClass::Settings;
        let at = Location { bank: 0, slot: 0 };
        let bytes = Fresh::Settings.bytes().unwrap();
        let body_len = crate::workspace::print_of(&bytes).unwrap().len;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench
            .device
            .pretend_lengths(class, 1, &[Some(("Settings", body_len))]);
        bench.device.pretend(crate::device::DeviceEvent::Got {
            info: drawbar_usb::wire::ProgramInfo {
                body_len,
                ..crate::device::reported(at, "Settings")
            },
            origin: Origin::Device { class, at },
            bytes: bytes.clone(),
            why: Purpose::View,
        });
        poll(&mut bench);
        let id = bench.tabs.active().expect("a view opens in a tab");
        bench.workspace.rename(id, "Stage rig".into());
        bench.device.pretend(crate::device::DeviceEvent::Sent {
            id,
            class,
            at,
            name: "Stage rig".into(),
            sent: crate::device::Payload::Bytes(bytes),
        });
        poll(&mut bench);
        bench.act(vec![Act::WriteBack(id)]);
        let settings = Expect::Holds {
            crc: None,
            len: body_len,
            name: "Settings".into(),
        };
        assert_eq!(put_expects(&bench), Some(settings));
    }

    /// ⌘S on a view writes it back to its slot at once. Nothing joins the queue, which
    /// holds only what this computer has to send.
    #[test]
    fn saving_a_view_writes_it_back_to_its_slot_and_queues_nothing() {
        let mut bench = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        bench.device.pretend_attached();
        let crc = crate::workspace::print_of(&bytes).unwrap().crc;
        let held = [None, None, None, Some(("Africa Split", crc))];
        bench.device.pretend_bodies(ObjectClass::Program, 7, &held);
        let id = bench.workspace.view(
            "Africa Split.ne5p".to_string(),
            Origin::Device {
                class: ObjectClass::Program,
                at: at(3),
            },
            bytes,
            &mut bench.log,
        );
        let held = bench.workspace.get(id).unwrap().bytes.to_vec();
        let (_, edited) =
            crate::fields::apply(&held, &[("center_panel.gain".into(), "96".into())]).unwrap();
        bench
            .workspace
            .replace_bytes(id, edited, Cause::User, &mut bench.log);

        bench.act(vec![Act::SaveDoc(id)]);

        assert!(
            bench.queue.is_empty(),
            "a write back does not join the queue"
        );
        let put = bench
            .device
            .queued()
            .front()
            .copied()
            .expect("a put was asked for");
        assert!(
            matches!(put, DeviceCmd::Put { id: sent, class, at: to, .. }
                if *sent == id && *class == ObjectClass::Program && *to == at(3)),
            "{}",
            put.label()
        );
        // The instrument has not answered yet, so the baseline has not moved.
        assert!(bench.workspace.get(id).unwrap().is_unsaved());
        bench.device.pretend(crate::device::DeviceEvent::Sent {
            id,
            class: ObjectClass::Program,
            at: at(3),
            name: "Sent.ne5p".into(),
            sent: crate::device::Payload::Bytes(bench.workspace.get(id).unwrap().bytes.to_vec()),
        });
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
        assert!(!bench.workspace.get(id).unwrap().is_unsaved());
    }

    #[test]
    fn a_sample_of_another_generation_is_neither_saved_to_its_slot_nor_asked_about() {
        let mut bench = Bench::new();
        let v2 = include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp");
        let class = ObjectClass::Sample;
        let at = Location::from_user(1, 1);
        bench.device.pretend_scanned(class, 1, &["Pad"]);
        bench.device.pretend_attached_as("Nord Electro 7");
        let puts = |bench: &Bench| {
            let queued = bench.device.queued();
            queued
                .iter()
                .filter(|cmd| matches!(cmd, DeviceCmd::Put { .. }))
                .count()
        };

        let view = bench.workspace.view(
            "Pad.nsmp".to_string(),
            Origin::Device { class, at },
            v2.to_vec(),
            &mut bench.log,
        );
        bench.workspace.settle_files(&mut bench.log);
        bench.act(vec![Act::SaveDoc(view)]);
        let (_, said) = bench.log.status();
        assert!(said.contains("was not saved"), "{said}");
        assert!(said.contains("plays v4"), "{said}");
        assert!(bench.browser.asking().is_none(), "nothing to confirm");
        assert_eq!(puts(&bench), 0);

        let id = bench.workspace.ingest(
            "Pad 2.nsmp".into(),
            Origin::Fresh,
            v2.to_vec(),
            &mut bench.log,
        );
        bench.act(vec![Act::Send { id, class, at }]);
        let (_, said) = bench.log.status();
        assert!(said.contains("plays v4"), "{said}");
        assert!(bench.browser.asking().is_none(), "no offer to replace");
        assert!(!bench.queue.holds(id));
    }

    /// A resting piano nothing has checked is queued by a send, which asks for its check.
    /// A send of the queue before the check has passed writes nothing and says why, and
    /// one after it writes the piano.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_send_of_a_resting_piano_checks_it_before_anything_is_written() {
        let mut bench = Bench::new();
        let dir = crate::testing::Temp::new();
        let file = crate::testing::on_disk(&dir, "Upright.npno", &crate::testing::piano(40));
        let id = crate::testing::rest_unchecked(&mut bench.workspace, "Upright.npno", file.clone());
        let verdict = |bench: &Bench| bench.workspace.get(id).unwrap().verify().badge();
        assert_eq!(verdict(&bench), "not checked");

        let class = ObjectClass::Piano;
        let at = Location::from_user(1, 1);
        bench.device.pretend_scanned(class, 1, &[""]);
        bench.act(vec![Act::Send { id, class, at }]);
        assert!(!bench.queue.is_empty(), "queued while its check runs");
        bench.workspace.poll(&mut bench.log);
        bench.sync();
        let batch = |bench: &Bench| {
            bench
                .device
                .queued()
                .into_iter()
                .any(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }))
        };
        assert!(
            !batch(&bench),
            "nothing is written before the check answers"
        );
        assert_eq!(
            bench.log.status().1,
            "Nothing was synced: “Upright.npno” is still being checked."
        );

        bench.workspace.settle_files(&mut bench.log);
        assert_eq!(verdict(&bench), "ok");
        assert_eq!(file.take_checks(), 1, "the check read it through");
        bench.sync();
        assert!(batch(&bench), "written once checked");
    }

    /// A piano resting in its file is queued and batched without being read: the batch
    /// carries the file, and once it lands the asset is linked to the slot with the
    /// checksum of the file, saved as the file, which nothing holds whole.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_resting_piano_is_sent_from_its_file_and_is_linked_to_the_slot_it_landed_in() {
        use std::sync::Arc;

        let mut bench = Bench::new();
        let dir = crate::testing::Temp::new();
        let file = crate::testing::on_disk(&dir, "Upright.npno", &crate::testing::piano(40));
        let id = crate::testing::rest(&mut bench.workspace, "Upright.npno", file.clone());
        bench.workspace.settle_files(&mut bench.log);
        let crc32 = bench.workspace.get(id).unwrap().saved.crc32();
        assert!(crc32.is_some(), "its check answered");
        file.take_reads();

        let class = ObjectClass::Piano;
        let at = Location::from_user(1, 1);
        bench.device.pretend_scanned(class, 1, &[""]);
        bench.act(vec![Act::Send { id, class, at }]);
        bench.sync();

        let Some(DeviceCmd::SendAll { items, .. }) = bench.device.queued().back().copied() else {
            panic!("a batch was asked for")
        };
        let [item] = items.as_slice() else {
            panic!("{} items", items.len())
        };
        let Payload::File {
            file: sent,
            print: said,
        } = &item.payload
        else {
            panic!("the batch carries bytes in place of the file")
        };
        assert!(Arc::ptr_eq(sent, &file), "the file it rests in");
        assert_eq!(Some(said.crc), crc32);
        assert_eq!(file.take_reads(), [], "nothing read it");
        let (sent, name) = (item.payload.clone(), item.name.clone());

        // Dispatching the write drops what the walk said of the bank it changes.
        bench.device.pump();
        bench.device.pretend(crate::device::DeviceEvent::Sent {
            id,
            class,
            at,
            name,
            sent,
        });
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );

        assert!(bench.queue.is_empty(), "it is no longer owed");
        let entity = bench.workspace.get(id).unwrap();
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let held = entity.held_on(&keyboard).expect("linked where it landed");
        assert_eq!(held.spot, crate::link::Spot::Named("Upright".into()));
        assert_eq!(Some(held.base.crc), crc32);
        assert!(entity.rests().is_some_and(|held| Arc::ptr_eq(held, &file)));
        assert!(!entity.is_unsaved());
        assert_eq!(entity.held_whole(), 0, "nothing holds it whole");
        assert_eq!(file.take_reads(), [], "and nothing read it");
    }

    #[test]
    fn saving_a_linked_asset_settles_its_baseline_and_leaves_it_to_sync() {
        let mut bench = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        let crc = crate::workspace::print_of(&bytes).unwrap().crc;
        bench.device.pretend_bodies(
            ObjectClass::Program,
            7,
            &[None, None, None, Some(("held", crc))],
        );
        let linked = bench.workspace.ingest(
            "Africa Split.ne5p".to_string(),
            Origin::Device {
                class: ObjectClass::Program,
                at: at(3),
            },
            bytes.clone(),
            &mut bench.log,
        );
        let alone = bench.workspace.ingest(
            "Squabble B.ne5p".to_string(),
            Origin::File("Squabble B.ne5p".into()),
            bytes,
            &mut bench.log,
        );
        link(&mut bench, linked, at(3));
        for id in [linked, alone] {
            let held = bench.workspace.get(id).unwrap().bytes.to_vec();
            let (_, edited) =
                crate::fields::apply(&held, &[("center_panel.gain".into(), "96".into())]).unwrap();
            bench
                .workspace
                .replace_bytes(id, edited, Cause::User, &mut bench.log);
        }

        bench.act(vec![Act::SaveDoc(linked), Act::SaveDoc(alone)]);

        assert!(!bench.workspace.get(linked).unwrap().is_unsaved());
        assert!(!bench.workspace.get(alone).unwrap().is_unsaved());
        assert!(bench.queue.is_empty(), "saving queues nothing");
        assert!(bench.device.queued().is_empty(), "and reads nothing");
        assert!(
            bench
                .log
                .transcript()
                .contains("“Africa Split.ne5p” is saved on this computer"),
            "{}",
            bench.log.transcript()
        );
        let rows = crate::bring::rows(&bench.device.state, &bench.workspace, &bench.queue);
        let rows: Vec<u64> = rows.iter().map(|row| row.id).collect();
        assert_eq!(rows, [linked], "only the one that belongs to a slot");
    }

    /// Queueing and exporting act on this computer's rows, copying on the instrument's,
    /// and deleting on all of them.
    #[test]
    fn each_action_over_a_checked_set_asks_only_about_the_rows_it_is_for() {
        let Bench { mut device, .. } = Bench::new();
        device.pretend_scanned(ObjectClass::Program, 7, &["Africa Split"]);
        device.pretend_scanned(ObjectClass::SetList, 7, &["", "", "", "Sunday"]);
        let state = &device.state;
        let checked = checked();

        let queued = bulk(Bulk::Queue, &checked, state);
        assert!(
            matches!(queued.as_slice(), [Act::SendChecked(ids)] if *ids == vec![1, 2]),
            "one queue act, for this computer's rows"
        );
        assert!(
            matches!(
                bulk(Bulk::Copy, &checked, state).as_slice(),
                [
                    Act::CopyAll { class: ObjectClass::Program, slots: programs },
                    Act::CopyAll { class: ObjectClass::SetList, slots: set_lists },
                ] if programs.len() == 1 && set_lists.len() == 1
            ),
            "one copy per class, of its slots"
        );
        assert!(
            matches!(
                bulk(Bulk::Export, &checked, state).as_slice(),
                [Act::Export(1), Act::Export(2)]
            ),
            "one export per asset on this computer"
        );
        assert!(matches!(
            bulk(Bulk::Delete, &checked, state).as_slice(),
            [
                Act::Remove(1),
                Act::Remove(2),
                Act::DeleteSlot { .. },
                Act::DeleteSlot { .. }
            ]
        ));
    }

    /// An empty answer disables the control.
    ///
    /// ⚠️ A slot the scan found empty has nothing to act on: asking the instrument for it
    /// costs a round trip that can only fail.
    #[test]
    fn an_action_with_nothing_to_act_on_asks_for_nothing() {
        let Bench { mut device, .. } = Bench::new();
        device.pretend_scanned(ObjectClass::Program, 7, &["Africa Split", ""]);
        let state = &device.state;
        let slots = vec![Item::Slot {
            class: ObjectClass::Program,
            at: at(0),
        }];
        let vacant = vec![Item::Slot {
            class: ObjectClass::Program,
            at: at(1),
        }];
        let locals = vec![Item::Local(1)];
        assert!(bulk(Bulk::Queue, &slots, state).is_empty());
        assert!(bulk(Bulk::Export, &slots, state).is_empty());
        assert!(bulk(Bulk::Copy, &locals, state).is_empty());
        assert!(bulk(Bulk::Delete, &[], state).is_empty());
        assert!(
            bulk(Bulk::Copy, &vacant, state).is_empty(),
            "7:2 was read and found empty"
        );
        assert!(
            bulk(Bulk::Delete, &vacant, state).is_empty(),
            "and deleting what is not there deletes nothing"
        );
    }

    /// Each asset goes to the slot it came from, or to the first free slot of its folder
    /// if it came from none. Bytes that belong in no folder the instrument has are not
    /// queued.
    #[test]
    fn queueing_a_checked_set_puts_each_of_them_where_it_is_bound() {
        let mut bench = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        // 7:1 is taken by the asset that came off it; 7:2 is the first free slot.
        bench
            .device
            .pretend_scanned(ObjectClass::Program, 7, &["Africa Split", "", ""]);
        let owed = bench.workspace.ingest(
            "Africa Split.ne5p".to_string(),
            Origin::Device {
                class: ObjectClass::Program,
                at: at(0),
            },
            bytes.clone(),
            &mut bench.log,
        );
        link(&mut bench, owed, at(0));
        let opened = bench.workspace.ingest(
            "Squabble B.ne5p".to_string(),
            Origin::File("Squabble B.ne5p".into()),
            bytes,
            &mut bench.log,
        );
        let nowhere = bench.workspace.ingest(
            "mystery.dat".to_string(),
            Origin::Fresh,
            vec![0x00, 0xff, 0x01, 0xfe],
            &mut bench.log,
        );

        bench.act(bulk(
            Bulk::Queue,
            &[Item::Local(owed), Item::Local(opened), Item::Local(nowhere)],
            &bench.device.state,
        ));

        assert_eq!(
            bench.queue.ids(),
            vec![opened],
            "its own slot is Sync's row"
        );
        let sheet = bench.device.asks.sheet.as_ref().expect("the sheet opens");
        assert_eq!(sheet.picked, Some(owed));
        assert_eq!(
            bench.queue.entry(opened).map(|held| held.at),
            Some(at(1)),
            "the first slot read and found free"
        );
        assert!(
            bench
                .log
                .transcript()
                .contains("1 of them belongs in no folder the instrument has"),
            "{}",
            bench.log.transcript()
        );
    }

    /// Assets that came from no slot take distinct free slots in address order, skipping
    /// slots the queue already holds. The asset past the last free slot is refused, and
    /// the log names its folder.
    #[test]
    fn a_queued_set_walks_down_the_free_slots_and_names_the_folder_that_runs_out() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        // Four empty slots, one of them already taken by the queue.
        bench
            .device
            .pretend_scanned(class, 7, &["", "Africa Split", "", "", "Squabble B", ""]);

        let bytes = Fresh::Program.bytes().unwrap();
        let ids: Vec<u64> = (0..5)
            .map(|n| {
                bench.workspace.ingest(
                    format!("sound {n}.ne5p"),
                    Origin::File(format!("sound {n}.ne5p")),
                    bytes.clone(),
                    &mut bench.log,
                )
            })
            .collect();
        enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            ids[0],
            class,
            at(2),
        );

        bench.act(bulk(
            Bulk::Queue,
            &ids[1..]
                .iter()
                .copied()
                .map(Item::Local)
                .collect::<Vec<_>>(),
            &bench.device.state,
        ));

        let landed: Vec<(u64, u32)> = bench
            .queue
            .entries()
            .iter()
            .map(|held| (held.id, held.at.slot))
            .collect();
        assert_eq!(
            landed,
            vec![(ids[0], 2), (ids[1], 0), (ids[2], 3), (ids[3], 5)],
            "each takes the next free slot, and the queue already held 7:3"
        );
        assert!(
            !bench.queue.holds(ids[4]),
            "the free slots ran out before it"
        );
        let said = bench.log.transcript();
        assert!(
            said.contains("“sound 4.ne5p” was not added to Sync: no slot read in Programs"),
            "{said}"
        );
    }

    /// The log says how much of the set fit.
    #[test]
    fn queueing_a_mixed_set_queues_only_what_the_instrument_takes() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_scanned(class, 7, &["", "", ""]);

        let bytes = Fresh::Program.bytes().unwrap();
        let mine = bench.workspace.ingest(
            "Africa Split.ne5p".to_string(),
            Origin::File("Africa Split.ne5p".into()),
            bytes,
            &mut bench.log,
        );
        let stage = bench
            .workspace
            .create(Fresh::Stage4Program, &mut bench.log)
            .unwrap();

        bench.act(bulk(
            Bulk::Queue,
            &[Item::Local(mine), Item::Local(stage)],
            &bench.device.state,
        ));

        assert_eq!(
            bench.queue.ids(),
            vec![mine],
            "only the Electro 5's own is waiting"
        );
        let said = bench.log.transcript();
        assert!(said.contains("1 of 2 fit the Nord Electro 5"), "{said}");
        assert!(said.contains("Stage 4"), "{said}");

        // The control says the same before it is clicked: the count in its label, and the
        // instrument's refusal for the one it leaves out.
        let checked = [Item::Local(mine), Item::Local(stage)];
        let held = fits(&checked, &bench.workspace, &bench.device.state);
        assert_eq!(held.label(), "Add 1 of 2 to Sync");
        assert!(held
            .why
            .as_deref()
            .is_some_and(|why| why.contains("Stage 4")));

        // Nothing it takes: the control is disabled, and the hover gives the instrument's
        // reason.
        let refused = fits(&[Item::Local(stage)], &bench.workspace, &bench.device.state);
        assert_eq!(refused.takes, 0);
        assert_eq!(refused.label(), "Add 0 of 1 to Sync");
        assert!(refused.why.is_some());

        // Everything it takes: the usual label, and no reason.
        let taken = fits(&[Item::Local(mine)], &bench.workspace, &bench.device.state);
        assert_eq!(taken.label(), Bulk::Queue.label());
        assert_eq!(taken.why, None);
    }

    /// A program copied from 7:1 whose bytes 7:3 also holds, with 7:2 empty.
    fn hinted(bench: &mut Bench) -> u64 {
        let bytes = Fresh::Program.bytes().unwrap();
        let id = bench.workspace.ingest(
            "Africa Split.ne5p".to_string(),
            Origin::Device {
                class: ObjectClass::Program,
                at: at(0),
            },
            bytes,
            &mut bench.log,
        );
        let crc = bench.workspace.get(id).unwrap().saved_print().unwrap().crc;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_bodies(
            ObjectClass::Program,
            7,
            &[Some(("Bright Wurly", 1)), None, Some(("First", crc))],
        );
        id
    }

    #[test]
    fn a_file_with_no_slot_offers_send_to_and_a_link_to_each_slot_holding_its_bytes() {
        let mut bench = Bench::new();
        let id = hinted(&mut bench);
        let items = slot_items(
            bench.workspace.get(id).unwrap(),
            &bench.workspace,
            &bench.device.state,
        );
        let class = ObjectClass::Program;
        assert_eq!(items.sends, [("Send to…".to_string(), Act::SendTo(id))]);
        assert_eq!(
            items.link_to,
            [(
                "7:3 First".to_string(),
                Act::Link {
                    id,
                    class,
                    at: at(2)
                }
            )]
        );
        assert_eq!(items.unlink, None);

        let unattached = crate::device::Device::new(eframe::egui::Context::default());
        let entity = bench.workspace.get(id).unwrap();
        let away = slot_items(entity, &bench.workspace, &unattached.state);
        assert_eq!(away, SlotItems::default(), "nothing to send to");
    }

    #[test]
    fn link_to_links_the_file_and_its_menu_then_offers_load_and_unlink() {
        let mut bench = Bench::new();
        let id = hinted(&mut bench);
        let class = ObjectClass::Program;
        bench.act(vec![Act::Link {
            id,
            class,
            at: at(2),
        }]);
        let entity = bench.workspace.get(id).unwrap();
        let linked = crate::device::standing_of(&bench.device.state, entity).unwrap();
        assert_eq!((linked.at, linked.standing), (Some(at(2)), Standing::Same));

        let items = slot_items(entity, &bench.workspace, &bench.device.state);
        let labels: Vec<&str> = items
            .sends
            .iter()
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(labels, [LOAD_ON_INSTRUMENT, "Send to another slot…"]);
        assert!(items.link_to.is_empty());
        assert_eq!(
            items.unlink,
            Some(("Unlink from 7:3".to_string(), Act::Unlink(id)))
        );

        bench.act(vec![Act::Unlink(id)]);
        let entity = bench.workspace.get(id).unwrap();
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        assert_eq!(
            crate::device::standing_of(&bench.device.state, entity),
            None
        );
        assert!(
            entity.kept_off(&keyboard),
            "nothing links it there on its own"
        );

        assert!(bench.log.press("is unlinked from"));
        bench.log.undo_pressed(&mut bench.workspace);
        let entity = bench.workspace.get(id).unwrap();
        let linked = crate::device::standing_of(&bench.device.state, entity).unwrap();
        assert_eq!((linked.at, linked.standing), (Some(at(2)), Standing::Same));
    }

    #[test]
    fn linked_settings_menu_offers_no_load_on_instrument() {
        let mut bench = Bench::new();
        let class = ObjectClass::Settings;
        let spot = Location { bank: 0, slot: 0 };
        let id = bench.workspace.ingest(
            "Settings.ne5s".to_string(),
            Origin::Fresh,
            Fresh::Settings.bytes().unwrap(),
            &mut bench.log,
        );
        let print = bench.workspace.get(id).unwrap().saved_print().unwrap();
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench
            .device
            .pretend_lengths(class, 1, &[Some(("Settings", print.len))]);
        crate::device::link_copy(
            &bench.device.state,
            &mut bench.workspace,
            id,
            class,
            spot,
            print,
        );
        let entity = bench.workspace.get(id).unwrap();
        let linked = crate::device::standing_of(&bench.device.state, entity).unwrap();
        assert_eq!((linked.at, linked.standing), (Some(spot), Standing::Same));

        let items = slot_items(entity, &bench.workspace, &bench.device.state);
        let labels: Vec<&str> = items
            .sends
            .iter()
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(labels, ["Send to another slot…"]);
    }

    #[test]
    fn send_to_queues_for_the_slot_the_file_came_off_and_opens_the_sheet_on_it() {
        let mut bench = Bench::new();
        let id = hinted(&mut bench);
        bench.act(vec![Act::SendTo(id)]);
        assert_eq!(bench.queue.entry(id).map(|held| held.at), Some(at(0)));
        let sheet = bench.device.asks.sheet.as_ref().expect("the sheet opens");
        assert_eq!(sheet.picked, Some(id));
    }

    #[test]
    fn send_to_on_a_file_newer_on_the_keyboard_is_refused_and_its_row_stays() {
        let mut bench = Bench::new();
        let id = hinted(&mut bench);
        let class = ObjectClass::Program;
        bench.act(vec![Act::Link {
            id,
            class,
            at: at(0),
        }]);
        bench.act(vec![Act::SendTo(id)]);
        assert!(!bench.queue.holds(id));
        assert!(bench.device.asks.sheet.is_none(), "nothing was placed");
        assert_eq!(bench.log.status().1, "Sync “Africa Split” first.");
        let rows = crate::bring::rows(&bench.device.state, &bench.workspace, &bench.queue);
        let own = rows.iter().find(|row| row.id == id).map(|row| &row.change);
        assert_eq!(own, Some(&crate::bring::Change::Theirs));
    }

    /// ⚠️ A refused asset never gets a queue entry, however it was aimed: a send writes
    /// the queue, so a foreign file in it would reach a delete-then-write.
    #[test]
    fn a_slot_named_outright_still_refuses_what_the_instrument_does_not_take() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_scanned(class, 7, &[""]);
        let stage = bench
            .workspace
            .create(Fresh::Stage4Program, &mut bench.log)
            .unwrap();

        bench.act(vec![Act::Send {
            id: stage,
            class,
            at: at(0),
        }]);

        assert!(bench.queue.is_empty(), "nothing is waiting");
        let said = bench.log.transcript();
        assert!(said.contains("cannot go to"), "{said}");
    }

    /// A drop means the same Send from any row, and one asset has one queue entry
    /// wherever it was dragged from.
    #[test]
    fn dropping_something_already_waiting_onto_a_slot_moves_its_entry() {
        let mut bench = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        let class = ObjectClass::Program;
        bench.device.pretend_scanned(class, 7, &["Africa Split"]);
        let id = bench.workspace.ingest(
            "Africa Split.ne5p".to_string(),
            Origin::Device { class, at: at(0) },
            bytes,
            &mut bench.log,
        );
        bench.act(vec![Act::Send {
            id,
            class,
            at: at(1),
        }]);
        assert_eq!(bench.queue.entry(id).map(|held| held.at), Some(at(1)));

        // What a queue row carries, dropped on a keyboard cell.
        let carried = crate::browser::Held {
            what: Item::Local(id),
            kind: crate::browser::Kind::Program,
            filed: None,
            fits: true,
        };
        let onto = crate::browser::Onto::Slot { class, at: at(3) };
        assert_eq!(
            crate::browser::landing(&carried, onto),
            Ok(Act::Send {
                id,
                class,
                at: at(3)
            })
        );

        bench.act(vec![Act::Send {
            id,
            class,
            at: at(3),
        }]);
        assert_eq!(bench.queue.ids(), vec![id], "one entry, moved");
        assert_eq!(bench.queue.entry(id).map(|held| held.at), Some(at(3)));
    }

    /// Nothing refuses a note by name. It has no object class, so `bound_for` returns
    /// `Nowhere`, as for any other kind with no folder.
    #[test]
    fn a_note_is_never_queued_because_it_belongs_in_no_folder() {
        let mut bench = Bench::new();
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench
            .device
            .pretend_scanned(ObjectClass::Program, 7, &["Africa Split", "", ""]);
        let note = bench.workspace.ingest(
            "Set 1.txt".to_string(),
            Origin::Fresh,
            b"Set 1\n".to_vec(),
            &mut bench.log,
        );
        let program = bench
            .workspace
            .create(Fresh::Program, &mut bench.log)
            .unwrap();

        bench.act(vec![Act::SendChecked(vec![note, program])]);

        assert_eq!(
            bench.queue.ids(),
            vec![program],
            "the program takes a free slot and the note is not queued"
        );
        assert_eq!(
            bound_for(
                bench.workspace.get(note).unwrap(),
                &bench.device.state,
                &bench.queue
            ),
            Bound::Nowhere
        );
    }

    /// Leaving a send placed by hand out of Sync deletes nothing from this computer.
    #[test]
    fn a_row_left_out_of_sync_leaves_the_queue_alone_and_deletes_nothing() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_scanned(class, 7, &["", "", ""]);
        let bytes = Fresh::Program.bytes().unwrap();
        let ids: Vec<u64> = (0..3)
            .map(|n| {
                bench.workspace.ingest(
                    format!("sound {n}.ne5p"),
                    Origin::File(format!("sound {n}.ne5p")),
                    bytes.clone(),
                    &mut bench.log,
                )
            })
            .collect();

        let queueing = bulk(
            Bulk::Queue,
            &ids.iter().copied().map(Item::Local).collect::<Vec<_>>(),
            &bench.device.state,
        );
        bench.act(queueing);
        assert_eq!(bench.queue.ids(), ids);

        bench.act(vec![Act::Unqueue(ids[1])]);
        assert_eq!(bench.queue.ids(), vec![ids[0], ids[2]]);
        assert_eq!(bench.log.status().1, "“sound 1” left out of Sync.");
        assert_eq!(
            bench.workspace.listed().count(),
            3,
            "leaving out deletes nothing"
        );
    }

    /// Queueing says where the asset is going on the status line and leaves the window as
    /// it was: the sheet opens only when asked for.
    #[test]
    fn placing_says_where_it_goes_without_opening_the_sheet() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_scanned(class, 7, &[""]);
        let bytes = Fresh::Program.bytes().unwrap();
        let id = bench.workspace.ingest(
            "Africa Split.ne5p".to_string(),
            Origin::File("Africa Split.ne5p".into()),
            bytes,
            &mut bench.log,
        );

        bench.act(vec![Act::Send {
            id,
            class,
            at: at(0),
        }]);

        assert!(bench.queue.holds(id));
        assert!(bench.device.asks.sheet.is_none());
        let (_, said) = bench.log.status();
        assert!(said.contains("goes to Programs 7:1 on Sync"), "{said}");
    }

    /// An instrument session belongs to a folder, so a batch is one command per folder, in queue
    /// order.
    #[test]
    fn a_batch_is_grouped_into_one_command_per_folder() {
        let mut bench = Bench::new();
        let Bench {
            workspace,
            device,
            queue,
            log,
            ..
        } = &mut bench;
        device.pretend_scanned(ObjectClass::Program, 7, &["", ""]);
        device.pretend_scanned(ObjectClass::SetList, 7, &[""]);
        let bytes = Fresh::Program.bytes().unwrap();
        for (class, slot) in [
            (ObjectClass::Program, 0),
            (ObjectClass::Program, 1),
            (ObjectClass::SetList, 0),
        ] {
            let id = workspace.ingest(
                format!("{}.ne5p", place(class, at(slot))),
                Origin::Device {
                    class,
                    at: at(slot),
                },
                bytes.clone(),
                log,
            );
            enqueue(workspace, device, queue, log, id, class, at(slot));
        }

        let grouped = sent_batches(&mut bench);
        assert_eq!(grouped.len(), 2, "one command per folder");
        let programs = grouped
            .iter()
            .find(|(class, _)| *class == ObjectClass::Program)
            .expect("programs are queued");
        assert_eq!(programs.1.len(), 2);
        let slots: Vec<u32> = programs.1.iter().map(|item| item.at.slot).collect();
        assert_eq!(slots, vec![0, 1], "in the order the queue holds them");
    }

    /// A send queues; the write happens when the queue is drained, and each item names
    /// the asset it came from, so the right queue entry is cleared.
    #[test]
    fn a_send_queues_and_the_drain_names_the_asset_it_writes() {
        let mut bench = Bench::new();
        bench
            .device
            .pretend_scanned(ObjectClass::Program, 7, &["Africa Split", ""]);
        let at = Location { bank: 6, slot: 1 };
        let bytes = Fresh::Program.bytes().unwrap();
        let id = bench.workspace.ingest(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at,
            },
            bytes,
            &mut bench.log,
        );

        bench.act(vec![Act::Send {
            id,
            class: ObjectClass::Program,
            at,
        }]);
        assert_eq!(
            bench.queue.ids(),
            vec![id],
            "queued, and nothing written yet"
        );
        assert!(
            bench.device.queued().is_empty(),
            "an empty slot carrying no warning asks nothing"
        );

        bench.sync();
        match bench
            .device
            .queued()
            .front()
            .copied()
            .expect("a batch was queued")
        {
            DeviceCmd::SendAll { class, items } => {
                assert_eq!(*class, ObjectClass::Program);
                assert_eq!(
                    items.iter().map(|item| item.id).collect::<Vec<_>>(),
                    vec![id]
                );
            }
            other => panic!("{}", other.label()),
        }
        assert_eq!(
            bench.queue.ids(),
            vec![id],
            "still queued until the write lands"
        );
    }

    /// The confirmation says what is known about each destination slot, and an unread
    /// bank is not reported as empty. With no warnings, nothing comes before the
    /// destinations.
    #[test]
    fn the_sheet_says_what_is_known_about_each_slot() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        // Bank 7 was scanned: 7:1 holds something and 7:2 is empty. Bank 8 was not read.
        bench
            .device
            .pretend_scanned(class, 7, &["Africa Split", ""]);
        let bytes = Fresh::Program.bytes().unwrap();
        for (bank, slot) in [(6, 0), (6, 1), (7, 0)] {
            let id = bench.workspace.ingest(
                format!("sound {bank}-{slot}"),
                Origin::Fresh,
                bytes.clone(),
                &mut bench.log,
            );
            enqueue(
                &bench.workspace,
                &mut bench.device,
                &mut bench.queue,
                &mut bench.log,
                id,
                class,
                Location { bank, slot },
            );
        }

        bench.act(vec![Act::Sync(None)]);
        bench.land();

        let mut said = Vec::new();
        for id in bench.queue.ids() {
            bench.device.asks.sheet.as_mut().expect("open").picked = Some(id);
            said.extend(painted_sheet(&mut bench));
        }
        for slot in [
            "replaces “Africa Split”",
            "new",
            "checking",
            "7:1",
            "7:2",
            "8:1",
        ] {
            assert!(said.iter().any(|word| word == slot), "{slot}: {said:?}");
        }
    }

    /// ⚠️ The sheet counts what the batch would write. An entry the attached instrument
    /// has refused stays in the queue and is not written, so counting it would promise a
    /// write that will not happen.
    #[test]
    fn the_sheet_counts_only_what_the_batch_would_write() {
        use crate::device::DeviceEvent;

        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench
            .device
            .pretend_scanned(class, 7, &["Africa Split", "Squabble B"]);
        let theirs = Fresh::Program.bytes().unwrap();
        let electro = bench.workspace.ingest(
            "Africa-Split.ne5p".into(),
            Origin::Fresh,
            theirs,
            &mut bench.log,
        );
        enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            electro,
            class,
            at(0),
        );

        // Another instrument in its place, which refuses the one already waiting.
        bench
            .device
            .pretend(DeviceEvent::Disconnected { lost: true });
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
        bench.device.pretend_attached_as("Nord Stage 4");
        let made = bench
            .workspace
            .create(Fresh::Stage4Program, &mut bench.log)
            .expect("a Stage 4 program");
        enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            made,
            class,
            at(1),
        );
        bench
            .device
            .pretend(DeviceEvent::Partitions(vec![crate::device::Partition {
                class,
                name: "Program".into(),
                native: false,
                unit: None,
            }]));
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
        assert_eq!(
            bench.queue.ids(),
            vec![electro, made],
            "both are still waiting"
        );

        bench.act(vec![Act::Sync(None)]);
        bench.land();

        let said = painted_sheet(&mut bench);
        for word in ["Sync with Nord Stage 4", "Sync 1"] {
            assert!(said.iter().any(|it| it == word), "{word}: {said:?}");
        }
    }

    /// Every string the sheet paints, after a frame to settle its layout.
    fn painted_sheet(bench: &mut Bench) -> Vec<String> {
        let mut said = Vec::new();
        for _ in 0..2 {
            let input = crate::testing::screen(eframe::egui::vec2(1280.0, 800.0), Vec::new());
            let output = crate::testing::run(&bench.ctx, input, |ctx| {
                let sync =
                    crate::bring::Rows::of(&bench.device.state, &bench.workspace, &bench.queue);
                crate::queue::sheet(
                    ctx,
                    &mut bench.device,
                    (&bench.queue, &sync),
                    &bench.workspace,
                    &mut Vec::new(),
                );
            });
            said = crate::testing::words(&output);
        }
        said
    }

    /// The queue outlives the instrument it was built for. An entry the attached
    /// instrument refuses is not written, stays in the queue with the reason, and does
    /// not stop the rest of the batch.
    #[test]
    fn a_send_re_checks_every_entry_against_the_instrument_attached_now() {
        use crate::device::DeviceEvent;

        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench
            .device
            .pretend_scanned(class, 7, &["Africa Split", "Squabble B"]);
        let theirs = Fresh::Program.bytes().unwrap();
        let electro = bench.workspace.ingest(
            "Africa-Split.ne5p".into(),
            Origin::Fresh,
            theirs,
            &mut bench.log,
        );
        enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            electro,
            class,
            at(0),
        );

        // Another instrument in its place, and something it does take waiting with it.
        bench
            .device
            .pretend(DeviceEvent::Disconnected { lost: true });
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
        bench
            .device
            .pretend_scanned(class, 7, &["Africa Split", ""]);
        bench.device.pretend_attached_as("Nord Stage 4");
        let made = bench
            .workspace
            .create(Fresh::Stage4Program, &mut bench.log)
            .expect("a Stage 4 program");
        enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            made,
            class,
            at(1),
        );
        assert_eq!(bench.queue.ids(), vec![electro, made]);

        // The instrument reports its partitions, and the queue marks the refusal before
        // Send is pressed.
        bench
            .device
            .pretend(DeviceEvent::Partitions(vec![crate::device::Partition {
                class,
                name: "Program".into(),
                native: false,
                unit: None,
            }]));
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
        assert!(bench
            .queue
            .entry(electro)
            .is_some_and(|held| held.failure.is_some()));

        bench.sync();

        let batch = bench
            .device
            .queued()
            .into_iter()
            .find(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }))
            .expect("the rest of the batch still goes");
        let DeviceCmd::SendAll { items, .. } = batch else {
            unreachable!()
        };
        assert_eq!(
            items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![made],
            "only what this instrument takes is written"
        );
        assert_eq!(
            bench.queue.ids(),
            vec![electro, made],
            "both are still waiting"
        );
        let refused = bench.queue.entry(electro).expect("it kept its place");
        assert!(
            refused
                .failure
                .as_deref()
                .is_some_and(|why| why.contains("Nord Stage 4")),
            "{:?}",
            refused.failure
        );
        assert!(
            bench
                .log
                .transcript()
                .contains("Africa-Split.ne5p” cannot go to"),
            "{}",
            bench.log.transcript()
        );
    }

    /// What a stopped batch did not write stays in the queue, with the reason on the
    /// entry it stopped at.
    #[test]
    fn a_batch_that_stops_leaves_the_rest_of_the_queue_waiting() {
        use crate::device::DeviceEvent;

        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench
            .device
            .pretend_scanned(class, 7, &["Africa Split", "Squabble B", "Bass Manual"]);
        let bytes = Fresh::Program.bytes().unwrap();
        let ids: Vec<u64> = (0..3)
            .map(|slot| {
                let id = bench.workspace.ingest(
                    format!("sound {slot}"),
                    Origin::Device {
                        class,
                        at: at(slot),
                    },
                    bytes.clone(),
                    &mut bench.log,
                );
                enqueue(
                    &bench.workspace,
                    &mut bench.device,
                    &mut bench.queue,
                    &mut bench.log,
                    id,
                    class,
                    at(slot),
                );
                id
            })
            .collect();

        bench.sync();
        let batch = bench
            .device
            .queued()
            .into_iter()
            .find(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }))
            .expect("one command for the folder");
        let DeviceCmd::SendAll { items, .. } = batch else {
            unreachable!()
        };
        assert_eq!(
            items.iter().map(|item| item.id).collect::<Vec<_>>(),
            ids,
            "in the order the queue holds them"
        );
        assert_eq!(
            bench
                .device
                .queued()
                .into_iter()
                .filter(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }))
                .count(),
            1,
        );

        // ⚠️ One command runs at a time, so the slot reads must finish before the batch
        // runs.
        let waiting = |device: &Device| {
            device
                .queued()
                .into_iter()
                .any(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }))
        };
        while waiting(&bench.device) {
            bench.device.pump();
            if waiting(&bench.device) {
                bench.device.pretend(DeviceEvent::Finished);
                bench.device.poll(
                    &mut bench.log,
                    &mut bench.workspace,
                    &mut bench.tabs,
                    &mut bench.queue,
                );
            }
        }

        // The instrument takes the first and refuses the second.
        bench.device.pretend(DeviceEvent::Sent {
            id: ids[0],
            class,
            at: at(0),
            name: "Sent.ne5p".into(),
            sent: crate::device::Payload::Bytes(
                bench.workspace.get(ids[0]).unwrap().bytes.to_vec(),
            ),
        });
        bench.device.pretend(DeviceEvent::OpFailed(
            "Programs 7:2 is occupied, and the instrument does not overwrite in place".into(),
        ));
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );

        assert_eq!(
            bench.queue.ids(),
            ids[1..],
            "what was not written is still queued"
        );
        assert!(
            bench.log.transcript().contains("7:2"),
            "the log names the slot"
        );
    }

    /// A double-click on a slot opens a view: a tab and a document, with no new row in
    /// the list. Keeping the view adds the row.
    #[test]
    fn opening_a_slot_does_not_put_it_on_this_computer() {
        use crate::device::DeviceEvent;
        let mut bench = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        let at = Location { bank: 6, slot: 3 };
        let origin = Origin::Device {
            class: ObjectClass::Program,
            at,
        };

        bench.device.pretend(DeviceEvent::Got {
            info: crate::device::reported(at, "Africa-Split.ne5p"),
            origin,
            bytes,
            why: Purpose::View,
        });
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );

        let id = bench.tabs.active().expect("a view opens in a tab");
        assert!(bench.workspace.is_view(id));
        assert_eq!(
            bench.workspace.listed().count(),
            0,
            "nothing joined the list"
        );
        // It still knows the slot it came from, so it can be sent back.
        assert_eq!(
            bench.workspace.get(id).unwrap().origin.slot(),
            Some((ObjectClass::Program, at))
        );

        bench.act(vec![Act::Keep(id)]);
        assert!(!bench.workspace.is_view(id));
        assert_eq!(bench.workspace.listed().count(), 1);
    }

    /// ⚠️ The editor opens on the folder's actual name. Prefilled with the generic name
    /// `make` starts from, one Enter beside a folder already called that would make two
    /// folders with one name, which `make` avoided.
    #[test]
    fn a_new_folder_opens_its_editor_on_the_name_it_was_given() {
        let mut bench = Bench::new();
        let mut new_folder = || {
            bench.act(vec![Act::NewFolder]);
            let rename = bench.browser.rename.as_ref().expect("the editor is open");
            let Item::Folder(id) = rename.what else {
                panic!("it is open on the folder");
            };
            (id, rename.text.clone())
        };

        let (first, typed) = new_folder();
        assert_eq!(typed, "New folder");
        let (second, typed) = new_folder();
        assert_eq!(typed, "New folder 2", "the name it actually has");
        assert_eq!(bench.browser.folders.name_of(second), Some(typed.as_str()));
        assert_ne!(first, second);
    }

    /// Removing a folder during its rename closes the editor: no row will be drawn to
    /// close it, and the next folder to reuse the id would inherit it.
    #[test]
    fn removing_a_folder_mid_rename_takes_the_editor_with_it() {
        let mut bench = Bench::new();
        bench.act(vec![Act::NewFolder]);
        let Some(Item::Folder(id)) = bench.browser.rename.as_ref().map(|r| r.what) else {
            panic!("a new folder opens its editor");
        };

        bench.act(vec![Act::RemoveFolder(id)]);
        assert!(bench.browser.rename.is_none(), "the editor went with it");
        assert!(bench.browser.selection.sole().is_none());

        // The id `make` hands out again has no editor left open on it.
        bench.act(vec![Act::NewFolder]);
        let Some(Item::Folder(again)) = bench.browser.rename.as_ref().map(|r| r.what) else {
            panic!("the new one opens its own");
        };
        assert_eq!(again, id, "the id was reused");
        assert_eq!(
            bench.browser.rename.as_ref().map(|r| r.text.as_str()),
            Some("New folder")
        );
    }

    /// Removing an asset during its rename closes the editor and drops it from the
    /// selection: no row will be drawn to close either, and the next asset to reuse the
    /// id would inherit both.
    #[test]
    fn removing_an_asset_mid_rename_takes_the_editor_with_it() {
        let mut bench = Bench::new();
        let id = bench
            .workspace
            .create(Fresh::Program, &mut bench.log)
            .unwrap();
        bench.browser.start_rename(Item::Local(id), "Africa Split");
        assert!(bench.browser.selection.holds(Item::Local(id)));

        bench.act(vec![Act::Remove(id)]);

        assert!(bench.browser.rename.is_none(), "the editor went with it");
        assert!(
            !bench.browser.selection.holds(Item::Local(id)),
            "and the selection holds no removed row"
        );
    }

    /// A selected tag the library's view no longer names leaves the selection, so the
    /// inspector does not go on describing a row nothing draws.
    #[test]
    fn a_selected_tag_the_library_drops_leaves_the_selection() {
        let mut bench = Bench::new();
        let named = std::collections::BTreeSet::from(["Gig".to_string()]);
        bench.browser.tags.project(named, Default::default());
        let tag = bench.browser.tags.all()[0].id;
        bench.browser.selection.only(Item::Tag(tag));

        bench
            .browser
            .tags
            .project(Default::default(), Default::default());
        bench.browser.forget_gone(&bench.workspace);

        assert!(!bench.browser.selection.holds(Item::Tag(tag)));
    }

    /// Nothing may be written to a read-only library, so deleting or saving there only
    /// changes what drawbar holds in memory, and the question and the status say so.
    #[test]
    fn a_read_only_library_never_reports_a_change_as_done() {
        let mut bench = Bench::new();
        bench.browser.folders.place = Some(crate::folders::Where {
            read_only: true,
            ..Default::default()
        });
        let id = bench
            .workspace
            .create(Fresh::Program, &mut bench.log)
            .unwrap();

        let entity = bench.workspace.get(id).unwrap();
        bench.browser.ask_delete_file(entity);
        let note = bench.browser.ask.take().and_then(|ask| ask.note);
        let note = note.expect("a note");
        assert!(note.contains("its file stays"), "{note}");
        assert!(note.contains("returns when drawbar restarts"), "{note}");
        (bench.browser).ask_discard(&[Item::Local(id)], &bench.workspace, Vec::new());
        let note = bench.browser.ask.take().and_then(|ask| ask.note);
        let note = note.expect("a note");
        assert!(note.contains("its file stays"), "{note}");
        assert!(note.contains("returns when drawbar restarts"), "{note}");
        assert!(!note.contains("deleted from this computer"), "{note}");

        bench.act(vec![Act::SaveDoc(id)]);
        let (_, said) = bench.log.status();
        assert!(said.contains("in memory only"), "{said}");

        bench.act(vec![Act::Remove(id)]);
        let (_, said) = bench.log.status();
        assert!(said.contains("its file stays"), "{said}");
        assert!(said.contains("returns when drawbar restarts"), "{said}");
        assert!(!said.contains("from this computer"), "{said}");
    }

    /// Files this app has nothing to show of: bytes that did not decode, and a format no
    /// editor has a view for, its checksum sound and not.
    fn unreadable() -> [(&'static str, Vec<u8>); 3] {
        let song = crate::fields::blank::stage3_song();
        let mut flipped = song.clone();
        *flipped.last_mut().unwrap() ^= 0xff;
        [
            ("junk.ne5p", vec![0x00, 0xff, 0x01, 0xfe]),
            ("song.ns3s", song),
            ("flipped.ns3s", flipped),
        ]
    }

    #[test]
    fn opening_a_file_this_app_cannot_read_selects_it_and_opens_no_tab() {
        let mut bench = Bench::new();
        let front = bench
            .workspace
            .create(crate::workspace::Fresh::Program, &mut bench.log);
        let front = front.unwrap();
        bench.act(vec![Act::Open(Item::Local(front))]);
        for (name, bytes) in unreadable() {
            let name = name.to_string();
            bench.act(vec![Act::Import { name, bytes }]);
            let id = bench.workspace.listed().last().unwrap().id;
            assert!(!bench.tabs.holds(id), "adding it opens nothing");

            bench.shell.inspector_open = false;
            bench.act(vec![Act::Open(Item::Local(id))]);
            assert_eq!(bench.tabs.documents().collect::<Vec<_>>(), [front]);
            assert_eq!(bench.tabs.active(), Some(front), "the tab in front stays");
            assert_eq!(bench.browser.picked().sole(), Some(Item::Local(id)));
            assert!(bench.shell.inspector_open);
        }
    }

    #[test]
    fn opening_a_slot_this_app_cannot_read_opens_no_tab_and_keeps_no_view() {
        let (class, at) = (ObjectClass::SetList, Location { bank: 0, slot: 1 });
        for (name, bytes) in unreadable() {
            let mut bench = Bench::new();
            bench.device.pretend(crate::device::DeviceEvent::Got {
                info: crate::device::reported(at, name),
                origin: Origin::Device { class, at },
                bytes,
                why: Purpose::View,
            });
            bench.device.poll(
                &mut bench.log,
                &mut bench.workspace,
                &mut bench.tabs,
                &mut bench.queue,
            );
            assert_eq!(bench.tabs.documents().count(), 0, "{name}");
            let said = bench.log.status().1;
            assert!(!said.contains("Viewing"), "{name}: {said}");
            let tabs = &bench.tabs;
            (bench.workspace).close_views(|id| tabs.holds(id), &bench.queue, &mut bench.log);
            assert!(bench.workspace.entities().is_empty(), "{name}");
        }
    }

    /// ⚠️ One view per slot. A second read of a slot already viewed would make two
    /// working copies of one place, edited separately and both queued back to it in one
    /// batch, where the last written wins.
    #[test]
    fn opening_a_slot_that_is_already_open_activates_its_tab() {
        use crate::device::DeviceEvent;
        let mut bench = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        let class = ObjectClass::Program;
        let at = Location { bank: 6, slot: 3 };
        bench
            .device
            .pretend_scanned(class, 7, &["", "", "", "Africa Split"]);

        bench.device.pretend(DeviceEvent::Got {
            info: crate::device::reported(at, "Africa-Split.ne5p"),
            origin: Origin::Device { class, at },
            bytes,
            why: Purpose::View,
        });
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
        let first = bench.tabs.active().expect("a view opened");

        bench.tabs.close(Spot::Document(first));
        bench.act(vec![Act::Open(Item::Slot { class, at })]);
        assert!(bench.device.queued().is_empty(), "nothing was read again");
        assert_eq!(bench.tabs.active(), Some(first), "its own tab came forward");
        assert_eq!(bench.workspace.entities().len(), 1, "and there is one copy");

        let elsewhere = Location { bank: 6, slot: 4 };
        bench.act(vec![Act::Open(Item::Slot {
            class,
            at: elsewhere,
        })]);
        assert_eq!(
            bench.device.queued().len(),
            1,
            "a slot with no open view is read"
        );
    }

    /// ⚠️ Sending a file the instrument does not want costs the slot's occupant, and the
    /// New menu makes another model's program one click away. This warns and does not
    /// refuse, because no instrument has been seen to refuse such a file.
    #[test]
    fn a_file_of_another_model_is_warned_about_and_not_refused() {
        let held =
            |tags: &[&str]| -> Vec<String> { tags.iter().map(|tag| tag.to_string()).collect() };
        let warning = foreign_format("ns4p", &held(&["ne5p"])).expect("a Stage 4 file here");
        assert!(
            warning.contains("Stage 4") && warning.contains("Electro 5"),
            "{warning}"
        );
        assert!(warning.contains("replaces"), "{warning}");

        // What the folder is already holding raises nothing, whitespace and case included.
        assert_eq!(foreign_format("ne5p", &held(&["ne5p"])), None);
        assert_eq!(foreign_format(" ne5p ", &held(&["NE5P "])), None);
        assert_eq!(foreign_format("ne5p", &held(&["ne5p", "ne5l"])), None);

        // An unscanned folder raises nothing, and neither does a file whose own format
        // tag could not be read.
        assert_eq!(foreign_format("ns4p", &[]), None);
        assert_eq!(
            foreign_format("?", &held(&["ne5p"])),
            None,
            "no tag to judge"
        );
        assert_eq!(foreign_format("", &held(&["ne5p"])), None);
    }

    #[test]
    fn a_sync_reads_every_folder_again() {
        let mut bench = Bench::new();
        bench
            .device
            .pretend_scanned(ObjectClass::Program, 7, &["Africa Split"]);
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        let classes = bench.device.state.classes();
        assert!(classes.len() > 1, "{classes:?}");

        bench.act(vec![Act::Sync(None)]);
        for class in classes {
            let progress = bench.device.state.scan.progress(class);
            assert!(
                progress.is_some_and(|progress| progress.running),
                "{}",
                folder(class)
            );
        }
    }

    /// A bench whose new programs have files in the top level of the library.
    fn placed(bench: &mut Bench, count: usize) -> Vec<u64> {
        let ids = (0..count)
            .map(|_| {
                bench
                    .workspace
                    .create(Fresh::Program, &mut bench.log)
                    .unwrap()
            })
            .collect();
        crate::folders::place_new(&mut bench.workspace, &bench.browser.folders);
        ids
    }

    fn name(bench: &Bench, id: u64) -> &str {
        &bench.workspace.get(id).expect("held").name
    }

    #[test]
    fn a_name_windows_keeps_for_a_device_is_refused_at_rename() {
        let mut bench = Bench::new();
        let [id] = placed(&mut bench, 1)[..] else {
            unreachable!()
        };
        bench.act(vec![Act::RenameLocal {
            id,
            name: "CON".into(),
        }]);
        assert_eq!(name(&bench, id), "untitled.ne5p", "the name stays");
        let said = bench.log.status().1;
        assert!(
            said.contains("“CON.ne5p”") && said.contains("device"),
            "{said}"
        );
    }

    #[test]
    fn a_rename_never_changes_a_files_extension() {
        let mut bench = Bench::new();
        let note = bench.workspace.create(Fresh::Text, &mut bench.log).unwrap();
        let [program] = placed(&mut bench, 1)[..] else {
            unreachable!()
        };
        for (id, typed, named) in [
            (program, "Choir.wav", "Choir.wav.ne5p"),
            (program, "Grand.NE5P", "Grand.NE5P"),
            (note, "notes.md", "notes.md.txt"),
        ] {
            bench.act(vec![Act::RenameLocal {
                id,
                name: typed.into(),
            }]);
            assert_eq!(name(&bench, id), named, "{typed}");
        }
    }

    #[test]
    fn a_rename_with_a_dot_keeps_the_extension_and_keep_both_does_too() {
        let mut bench = Bench::new();
        let [first, second] = placed(&mut bench, 2)[..] else {
            unreachable!()
        };
        for id in [first, second] {
            bench.act(vec![Act::RenameLocal {
                id,
                name: "E.Piano".into(),
            }]);
        }
        assert_eq!(name(&bench, first), "E.Piano.ne5p");
        let acts = bench.browser.answer("Keep both");
        bench.act(acts);
        assert_eq!(name(&bench, second), "E.Piano 2.ne5p");
    }

    #[test]
    fn a_rename_onto_a_taken_name_asks_and_an_overwrite_keeps_the_other_id() {
        let mut bench = Bench::new();
        let [kept, renamed] = placed(&mut bench, 2)[..] else {
            unreachable!()
        };
        let incoming = with_gain(&bench.workspace.get(renamed).unwrap().bytes);
        bench
            .workspace
            .replace_bytes(renamed, incoming.clone(), Cause::User, &mut bench.log);
        bench.workspace.mark_saved(renamed);

        bench.act(vec![Act::RenameLocal {
            id: renamed,
            name: "UNTITLED.ne5p".into(),
        }]);
        let (title, answers) = bench.browser.asking().expect("a question");
        assert_eq!(
            title,
            "“UNTITLED.ne5p” is already in the top level of the library"
        );
        assert_eq!(answers, ["Cancel", "Keep both", "Overwrite"]);
        assert_eq!(
            name(&bench, renamed),
            "untitled 2.ne5p",
            "nothing moved yet"
        );

        let acts = bench.browser.answer("Overwrite");
        bench.act(acts);
        assert_eq!(bench.workspace.get(kept).unwrap().bytes, incoming);
        assert_eq!(name(&bench, kept), "untitled.ne5p");
        assert!(
            bench.workspace.get(renamed).is_some(),
            "the one renamed stays until the overwrite is saved"
        );
    }

    /// Overwriting the only copy of an edit is not a choice.
    #[test]
    fn an_asset_with_unsaved_edits_is_not_offered_for_overwrite() {
        let mut bench = Bench::new();
        let [held, moving] = placed(&mut bench, 2)[..] else {
            unreachable!()
        };
        let edited = with_gain(&bench.workspace.get(held).unwrap().bytes);
        bench
            .workspace
            .replace_bytes(held, edited, Cause::User, &mut bench.log);

        bench.act(vec![Act::RenameLocal {
            id: moving,
            name: "untitled.ne5p".into(),
        }]);
        let (_, answers) = bench.browser.asking().expect("a question");
        assert_eq!(answers, ["Cancel", "Keep both"]);
    }

    #[test]
    fn a_file_opened_under_a_taken_name_lands_only_once_asked() {
        let mut bench = Bench::new();
        placed(&mut bench, 1);
        let bytes = Fresh::Program.bytes().unwrap();

        bench.act(vec![Act::Import {
            name: "Untitled.ne5p".into(),
            bytes,
        }]);
        assert_eq!(bench.workspace.listed().count(), 1, "nothing landed yet");
        let (title, _) = bench.browser.asking().expect("a question");
        assert_eq!(
            title,
            "“Untitled.ne5p” is already in the top level of the library"
        );

        let acts = bench.browser.answer("Keep both");
        bench.act(acts);
        let names: Vec<&str> = bench
            .workspace
            .listed()
            .map(|entity| entity.name.as_str())
            .collect();
        assert_eq!(names, ["untitled.ne5p", "Untitled 2.ne5p"]);
    }

    #[test]
    fn removing_a_folder_moves_what_is_in_it_up_and_deletes_nothing() {
        let mut bench = Bench::new();
        let [inside] = placed(&mut bench, 1)[..] else {
            unreachable!()
        };
        let root = crate::store::LibPath::root();
        let folder = bench.browser.folders.make(&root, &bench.workspace);
        let within = bench.browser.folders.path_of(folder).unwrap().clone();
        let nested = bench.browser.folders.make(&within, &bench.workspace);
        bench.act(vec![Act::RenameFolder {
            id: nested,
            name: "Strings".into(),
        }]);
        bench
            .browser
            .folders
            .file(&mut bench.workspace, inside, Some(folder));
        bench.browser.folders.take_ops();

        bench.act(vec![Act::RemoveFolder(folder)]);
        let path = bench.workspace.get(inside).unwrap().path.clone().unwrap();
        assert_eq!(path.as_str(), "untitled.ne5p");
        assert_eq!(
            bench
                .browser
                .folders
                .path_of(nested)
                .map(|path| path.as_str()),
            Some("Strings")
        );
        assert!(bench.browser.folders.path_of(folder).is_none());
        let ops = bench.browser.folders.take_ops();
        assert_eq!(
            ops.last(),
            Some(&crate::folders::Op::RemoveDir(within)),
            "removed once what was in it has moved: {ops:?}"
        );
    }

    #[test]
    fn a_folder_whose_contents_would_collide_a_level_up_stays() {
        let mut bench = Bench::new();
        let [outside, inside] = placed(&mut bench, 2)[..] else {
            unreachable!()
        };
        let root = crate::store::LibPath::root();
        let folder = bench.browser.folders.make(&root, &bench.workspace);
        let within = bench
            .browser
            .folders
            .path_of(folder)
            .unwrap()
            .join("untitled.ne5p");
        bench.workspace.place(inside, within.clone());

        bench.act(vec![Act::RemoveFolder(folder)]);
        assert!(bench.browser.folders.path_of(folder).is_some());
        assert_eq!(
            bench.workspace.get(inside).unwrap().path.as_ref(),
            Some(&within)
        );
        assert_eq!(name(&bench, outside), "untitled.ne5p");
        let said = bench.log.status().1;
        assert!(said.contains("was not removed"), "{said}");
    }

    /// A folder named `Gig` holding these hidden files, with their paths in the library.
    fn gig_hiding(bench: &mut Bench, hidden: &[&str]) -> u64 {
        let root = crate::store::LibPath::root();
        let folder = bench.browser.folders.make(&root, &bench.workspace);
        bench.act(vec![Act::RenameFolder {
            id: folder,
            name: "Gig".into(),
        }]);
        let others = hidden.iter().map(|path| LibPath::parse(path).unwrap());
        bench.browser.folders.others = others.collect();
        bench.browser.folders.take_ops();
        folder
    }

    #[test]
    fn removing_a_folder_that_holds_hidden_files_asks_before_moving_them_up() {
        let mut bench = Bench::new();
        let names = [
            "Gig/a.pdf",
            "Gig/b.pdf",
            "Gig/c.pdf",
            "Gig/d.pdf",
            "Gig/Set/e.pdf",
        ];
        let folder = gig_hiding(&mut bench, &names);

        bench.act(vec![Act::RemoveFolder(folder)]);
        assert!(bench.browser.folders.path_of(folder).is_some(), "not yet");
        let (title, answers) = bench.browser.asking().expect("a question");
        assert_eq!(
            title, "“Gig” holds 4 hidden files",
            "only those directly in it"
        );
        assert_eq!(answers, ["Cancel", "Show them", "Move them up too"]);
        assert_eq!(bench.browser.expected(), Some("Move them up too"));

        let acts = bench.browser.answer("Move them up too");
        bench.act(acts);
        assert!(bench.browser.folders.path_of(folder).is_none());
        let others: Vec<&str> = bench
            .browser
            .folders
            .others
            .iter()
            .map(LibPath::as_str)
            .collect();
        assert_eq!(
            others,
            ["Gig/Set/e.pdf", "a.pdf", "b.pdf", "c.pdf", "d.pdf"]
        );
        let ops = bench.browser.folders.take_ops();
        assert_eq!(
            ops.first(),
            Some(&crate::folders::Op::MoveFile {
                from: LibPath::parse("Gig/a.pdf").unwrap(),
                to: LibPath::parse("a.pdf").unwrap(),
            }),
            "{ops:?}"
        );
        assert_eq!(
            ops.last(),
            Some(&crate::folders::Op::RemoveDir(
                LibPath::parse("Gig").unwrap()
            )),
            "{ops:?}"
        );
    }

    #[test]
    fn show_them_shows_the_hidden_files_in_the_open_folder_and_keeps_it() {
        let mut bench = Bench::new();
        let folder = gig_hiding(&mut bench, &["Gig/notes.pdf"]);

        bench.act(vec![Act::RemoveFolder(folder)]);
        let acts = bench.browser.answer("Show them");
        bench.act(acts);
        assert!(bench.browser.folders.all_files);
        let open = &bench.browser.open;
        assert!(open.contains(&super::super::tree::Branch::Folder(folder)));
        assert!(bench.browser.folders.path_of(folder).is_some());
        assert!(bench.browser.folders.take_ops().is_empty());
    }

    #[test]
    fn removing_a_folder_while_hidden_files_are_shown_moves_them_without_asking() {
        let mut bench = Bench::new();
        let folder = gig_hiding(&mut bench, &["Gig/notes.pdf"]);
        bench.browser.folders.all_files = true;

        bench.act(vec![Act::RemoveFolder(folder)]);
        assert!(bench.browser.asking().is_none());
        assert!(bench.browser.folders.path_of(folder).is_none());
        let others: Vec<&str> = bench
            .browser
            .folders
            .others
            .iter()
            .map(LibPath::as_str)
            .collect();
        assert_eq!(others, ["notes.pdf"]);
    }

    #[test]
    fn a_hidden_file_a_level_up_with_the_same_name_keeps_the_folder_and_is_named_hidden() {
        let mut bench = Bench::new();
        let folder = gig_hiding(&mut bench, &["Gig/notes.pdf", "NOTES.pdf"]);

        bench.act(vec![Act::RemoveFolderAndHidden(folder)]);
        assert!(bench.browser.folders.path_of(folder).is_some());
        assert!(bench.browser.folders.take_ops().is_empty());
        assert_eq!(
            bench.log.status().1,
            "The folder was not removed: a hidden file is already named “NOTES.pdf” in the \
             top level of the library."
        );
    }

    #[test]
    fn a_folder_renamed_to_a_hidden_files_name_keeps_its_name_and_says_why() {
        let mut bench = Bench::new();
        let folder = gig_hiding(&mut bench, &["notes"]);

        bench.act(vec![Act::RenameFolder {
            id: folder,
            name: "Notes".into(),
        }]);
        assert_eq!(bench.browser.folders.name_of(folder), Some("Gig"));
        assert_eq!(
            bench.log.status().1,
            "A hidden file is already named “notes” in the top level of the library, so \
             the folder kept its name."
        );
    }

    #[test]
    fn a_rename_onto_a_hidden_files_name_says_it_is_hidden_and_offers_only_keep_both() {
        let mut bench = Bench::new();
        let unknown = vec![0xA5; 64];
        let id = bench
            .workspace
            .ingest("scan".into(), Origin::Fresh, unknown, &mut bench.log);
        let filed = crate::workspace::library_filename(bench.workspace.get(id).unwrap());
        assert_eq!(
            filed, "scan.bin",
            "bytes of no format are filed as a hidden file"
        );
        bench.workspace.place(id, LibPath::root().join(&filed));
        bench.browser.folders.others = vec![LibPath::parse("notes.bin").unwrap()];

        bench.act(vec![Act::RenameLocal {
            id,
            name: "NOTES".into(),
        }]);
        let (title, answers) = bench.browser.asking().expect("a question");
        assert_eq!(
            title,
            "A hidden file is already named “notes.bin” in the top level of the library"
        );
        assert_eq!(answers, ["Cancel", "Keep both"]);
    }

    #[test]
    fn a_folder_holding_a_subfolder_drawbar_could_not_read_stays() {
        let mut bench = Bench::new();
        let folder = gig_hiding(&mut bench, &[]);
        let locked = LibPath::parse("Gig/Locked").unwrap();
        bench.browser.folders.unwalked.insert(locked);

        bench.act(vec![Act::RemoveFolder(folder)]);
        assert!(bench.browser.folders.path_of(folder).is_some());
        assert_eq!(
            bench.log.status().1,
            "“Gig” was not removed: drawbar could not read “Gig/Locked”, so it cannot move \
             what is in it."
        );
    }

    fn with_gain(bytes: &[u8]) -> Vec<u8> {
        crate::fields::apply(bytes, &[("center_panel.gain".into(), "96".into())])
            .unwrap()
            .1
    }

    /// Deleting a slot lets go of its row, and a sound linked to it stops claiming to be
    /// on the keyboard once the bank is read again.
    #[test]
    fn a_deleted_slot_leaves_the_selection_and_its_sound_leaves_the_keyboard() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        let id = bench
            .workspace
            .create(Fresh::Program, &mut bench.log)
            .unwrap();
        let print = bench.workspace.get(id).unwrap().saved_print().unwrap();
        bench
            .device
            .pretend_bodies(class, 7, &[Some(("New program", print.crc))]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let held = crate::link::Held::new(class, at(0), "", print).unwrap();
        bench.workspace.link(id, &keyboard, held);
        let linked = |bench: &Bench| {
            let entity = bench.workspace.get(id).unwrap();
            crate::device::standing_of(&bench.device.state, entity).map(|linked| linked.at)
        };
        assert_eq!(linked(&bench), Some(Some(at(0))));
        let slot = Item::Slot { class, at: at(0) };
        bench.browser.selection.only(slot);

        bench.act(vec![Act::DeleteSlot { class, at: at(0) }]);
        assert!(!bench.browser.selection.holds(slot), "still selected");

        bench.device.pump();
        bench
            .device
            .pretend(crate::device::DeviceEvent::OpOk("deleted".into()));
        bench.device.pretend(crate::device::DeviceEvent::Finished);
        poll(&mut bench);
        assert_eq!(linked(&bench), None);
        assert!(
            bench.workspace.get(id).is_some(),
            "it stays on this computer"
        );
    }

    #[test]
    fn a_rescue_is_an_unlinked_file_whose_send_to_opens_on_the_slot_it_came_from() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        let id = bench.workspace.ingest(
            "Africa Split".into(),
            Origin::Rescued { at: at(2) },
            Fresh::Program.bytes().unwrap(),
            &mut bench.log,
        );
        bench.device.pretend_bodies(class, 7, &[None, None, None]);
        poll(&mut bench);
        let entity = bench.workspace.get(id).unwrap();
        assert_eq!(
            crate::device::standing_of(&bench.device.state, entity),
            None
        );
        assert_eq!(
            first_pick(entity, &bench.device.state, &bench.queue),
            Bound::At(class, at(2))
        );
    }

    /// Send to… never opens on a slot a file's header names that holds something else,
    /// as a library built here names the first: it opens on the first free one, and on
    /// the named one where that holds the file's namesake.
    #[test]
    fn send_to_passes_over_a_header_slot_holding_something_else() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        let mut bytes = Fresh::Program.bytes().unwrap();
        bytes[12..16].copy_from_slice(&6u32.to_le_bytes());
        let mut ingest = |name: &str| {
            bench.workspace.ingest(
                name.into(),
                Origin::File(name.into()),
                bytes.clone(),
                &mut bench.log,
            )
        };
        let (over, home) = (ingest("Africa Split.ne5p"), ingest("Main Piano.ne5p"));
        bench
            .device
            .pretend_scanned(class, 7, &["Main Piano", "", "Other"]);
        poll(&mut bench);
        let pick = |id| {
            first_pick(
                bench.workspace.get(id).unwrap(),
                &bench.device.state,
                &bench.queue,
            )
        };
        assert_eq!(pick(over), Bound::At(class, at(1)), "the first free slot");
        assert_eq!(pick(home), Bound::At(class, at(0)), "its namesake's slot");
    }

    /// Send to… opens on the slot an asset came off before any slot its header names,
    /// whether that one holds another sound, nothing, or the asset's namesake.
    #[test]
    fn send_to_opens_on_the_slot_an_asset_came_off_before_its_header_slot() {
        let class = ObjectClass::Program;
        for header in ["Main Piano", "", "Pad"] {
            let mut bench = Bench::new();
            bench.device.pretend_partitions(&crate::device::ELECTRO5);
            let mut bytes = Fresh::Program.bytes().unwrap();
            bytes[12..16].copy_from_slice(&6u32.to_le_bytes());
            let id = bench.workspace.ingest(
                "Pad.ne5p".into(),
                Origin::Device { class, at: at(2) },
                bytes,
                &mut bench.log,
            );
            bench
                .device
                .pretend_scanned(class, 7, &[header, "", "Other"]);
            poll(&mut bench);
            let pick = first_pick(
                bench.workspace.get(id).unwrap(),
                &bench.device.state,
                &bench.queue,
            );
            assert_eq!(
                pick,
                Bound::At(class, at(2)),
                "header slot holding {header:?}"
            );
        }
    }

    /// Send to… passes over a slot an asset came off that no walk has read, or that the
    /// attached instrument does not have.
    #[test]
    fn send_to_passes_over_a_slot_it_came_off_that_no_walk_has_read() {
        let class = ObjectClass::Program;
        for off in [at(0), Location { bank: 99, slot: 0 }] {
            let mut bench = Bench::new();
            bench.device.pretend_partitions(&crate::device::ELECTRO5);
            let id = bench.workspace.ingest(
                "Pad.ne5p".into(),
                Origin::Device { class, at: off },
                Fresh::Program.bytes().unwrap(),
                &mut bench.log,
            );
            bench.device.pretend_scanned(class, 8, &["", ""]);
            poll(&mut bench);
            let pick = first_pick(
                bench.workspace.get(id).unwrap(),
                &bench.device.state,
                &bench.queue,
            );
            assert_eq!(pick, Bound::At(class, Location::from_user(8, 1)), "{off:?}");
        }
    }

    /// Send to files a piano library in the first bank of its kind that the instrument
    /// names, with a free slot, and not in the Grand slot a built library's header names;
    /// a kind whose banks the instrument lacks takes the first free slot, and a kind with
    /// no known bank the header's slot if free.
    #[test]
    fn send_to_files_a_piano_in_its_kinds_bank() {
        use drawbar_format::formats::npno::{encode::Kind as Of, Piano};
        let class = ObjectClass::Piano;
        let picks = |banks: &[&str], grand: &[&str], kinds: &[Of], header: Location| {
            let mut bench = Bench::new();
            bench.device.pretend_partitions(&crate::device::ELECTRO5);
            let geometry: Vec<(&str, u32)> = banks.iter().map(|name| (*name, 2)).collect();
            bench.device.pretend_geometry(class, &geometry);
            bench.device.pretend_scanned(class, 1, grand);
            for bank in 2..=banks.len() as u32 {
                bench.device.pretend_scanned(class, bank, &["", ""]);
            }
            let ids: Vec<u64> = (kinds.iter())
                .map(|kind| {
                    let tone =
                        include_bytes!("../../../drawbar-format/tests/fixtures/npno/tone-v6.npno");
                    let piano = Piano::read_from(&mut std::io::Cursor::new(&tone[..])).unwrap();
                    let mut library = piano.library().unwrap();
                    library.set_kind(*kind);
                    let mut piano = library.to_piano().unwrap();
                    let (bank, slot) = (header.bank as u16, header.slot as u16);
                    piano.file.header.set_slot((bank, slot));
                    let mut out = std::io::Cursor::new(Vec::new());
                    piano.write_to(&mut out).unwrap();
                    let name = format!("{}.npno", kind.word());
                    (bench.workspace).ingest(name, Origin::Fresh, out.into_inner(), &mut bench.log)
                })
                .collect();
            poll(&mut bench);
            (ids.iter())
                .map(|id| {
                    let entity = bench.workspace.get(*id).unwrap();
                    assert_eq!(
                        crate::device::named_slots(entity, class).collect::<Vec<_>>(),
                        [header]
                    );
                    first_pick(entity, &bench.device.state, &bench.queue)
                })
                .collect::<Vec<Bound>>()
        };
        let at = |bank, slot| Bound::At(class, Location::from_user(bank, slot));
        let kinds = [
            Of::ElectricPiano,
            Of::Harpsichord,
            Of::Hybrid,
            Of::Grand,
            Of::Mallet,
        ];

        let grand = Location::from_user(1, 1);
        let electro7 = ["Grand", "Upright", "Electric", "Clavinet", "Digital"];
        assert_eq!(
            picks(&electro7, &["", ""], &kinds, grand),
            [at(3, 1), at(4, 1), at(5, 1), at(1, 1), at(1, 1)],
            "an Electro 7: Electric, Clavinet, Digital, the header's Grand slot twice"
        );
        assert_eq!(
            picks(
                &drawbar_format::bundle::ELECTRO5_PIANO_BANKS,
                &["Taken", ""],
                &kinds,
                grand
            ),
            [at(3, 1), at(6, 1), at(1, 2), at(1, 2), at(1, 2)],
            "an Electro 5: EPiano1, Harps, the first free slot thrice"
        );
        let upright = Location::from_user(2, 1);
        assert_eq!(
            picks(&electro7, &["", ""], &[Of::Mallet, Of::Hybrid], upright),
            [at(2, 1), at(5, 1)],
            "a free header slot: a mallet's, but not a hybrid's"
        );
    }

    /// A slot of the library a [`library_bench`] has: free, or holding a name at the
    /// length of the asset or at another.
    #[derive(Clone, Copy, Debug)]
    enum Has {
        Free,
        Same(&'static str),
        Other(&'static str),
    }

    /// A bench whose keyboard has one bank of `class` holding `held`, and a piano or sample
    /// called `Tone` from `origin`, linked to nothing.
    fn library_bench(class: ObjectClass, origin: Origin, held: &[Has]) -> (Bench, u64) {
        let (name, bytes) = match class {
            ObjectClass::Piano => ("Tone.npno", crate::testing::piano(1)),
            _ => ("Tone.nsmp", crate::testing::sample_bytes()),
        };
        let len = crate::workspace::print_of(&bytes).unwrap().len;
        let held: Vec<Option<(&str, u32)>> = (held.iter())
            .map(|has| match *has {
                Has::Free => None,
                Has::Same(name) => Some((name, len)),
                Has::Other(name) => Some((name, len + 1)),
            })
            .collect();
        let mut bench = Bench::new();
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        (bench.device).pretend_geometry(class, &[("Grand", held.len() as u32)]);
        bench.device.pretend_lengths(class, 1, &held);
        let id = (bench.workspace).ingest(name.into(), origin, bytes, &mut bench.log);
        poll(&mut bench);
        bench.act(vec![Act::Unlink(id)]);
        assert!(bench.device.state.read_whole(class));
        (bench, id)
    }

    fn picked(bench: &Bench, id: u64) -> Bound {
        let entity = bench.workspace.get(id).unwrap();
        first_pick(entity, &bench.device.state, &bench.queue)
    }

    const LIBRARIES: [ObjectClass; 2] = [ObjectClass::Piano, ObjectClass::Sample];

    /// Every origin a piano or sample can have, those naming a slot naming the first.
    fn origins(class: ObjectClass) -> [(&'static str, Origin); 4] {
        let at = Location::from_user(1, 1);
        [
            ("new", Origin::Fresh),
            ("a file", Origin::File("Tone".into())),
            ("a copy", Origin::Device { class, at }),
            ("a rescue", Origin::Rescued { at }),
        ]
    }

    #[test]
    fn send_to_never_opens_on_a_slot_holding_another_piano_or_sample() {
        use Has::{Free, Other};
        for class in LIBRARIES {
            for (held, expected) in [
                (&[Other("One"), Other("Two")][..], Bound::Full(class)),
                (
                    &[Other("One"), Other("Two"), Free][..],
                    Bound::At(class, Location::from_user(1, 3)),
                ),
            ] {
                for (what, origin) in origins(class) {
                    let (bench, id) = library_bench(class, origin, held);
                    assert_eq!(picked(&bench, id), expected, "{class:?}, {what}: {held:?}");
                }
            }
        }
    }

    #[test]
    fn send_to_opens_on_the_slot_with_a_piano_or_samples_name_whatever_version_it_holds() {
        use Has::{Free, Other, Same};
        for class in LIBRARIES {
            for (held, slot) in [
                ([Other("Tone"), Free], 1),
                ([Free, Other("Tone")], 2),
                ([Other("One"), Other("Tone")], 2),
                ([Same("Tone"), Free], 1),
                ([Other("One"), Same("Tone")], 2),
            ] {
                for (what, origin) in origins(class) {
                    let (mut bench, id) = library_bench(class, origin, &held);
                    let at = Location::from_user(1, slot);
                    let expected = Bound::At(class, at);
                    assert_eq!(picked(&bench, id), expected, "{class:?}, {what}: {held:?}");
                    bench.act(vec![Act::SendTo(id)]);
                    assert_eq!(
                        crate::queue::placed_words(id, &bench.queue),
                        "replaces “Tone”"
                    );
                }
            }
        }
    }

    #[test]
    fn send_to_opens_on_the_slot_a_piano_or_sample_came_off_while_it_is_free() {
        for class in LIBRARIES {
            for (what, origin) in origins(class).into_iter().skip(2) {
                let (bench, id) = library_bench(class, origin, &[Has::Free, Has::Other("Two")]);
                let expected = Bound::At(class, Location::from_user(1, 1));
                assert_eq!(picked(&bench, id), expected, "{class:?}, {what}");
            }
        }
    }

    /// The instrument keeps one of each name, so a write to either slot would be refused.
    #[test]
    fn a_piano_or_sample_whose_name_two_slots_have_is_not_queued_and_the_log_says_why() {
        for class in LIBRARIES {
            let held = [Has::Other("Tone"), Has::Other("Tone")];
            let (mut bench, id) = library_bench(class, Origin::Fresh, &held);
            bench.act(vec![Act::SendTo(id)]);
            assert!(!bench.queue.holds(id), "{class:?}");
            let second = place(class, Location::from_user(1, 2));
            let said = bench.log.status().1;
            assert!(said.contains(&format!("{second} has this name")), "{said}");
        }
    }

    #[test]
    fn a_linked_piano_sent_to_another_slot_is_told_its_own_slot_has_its_name() {
        let class = ObjectClass::Piano;
        let at = Location::from_user(1, 1);
        let (mut bench, id) = library_bench(
            class,
            Origin::Fresh,
            &[Has::Other("Tone"), Has::Other("Two")],
        );
        let entity = bench.workspace.get(id).unwrap();
        let print = entity.saved_print().unwrap();
        let state = &bench.device.state;
        crate::device::link_copy(state, &mut bench.workspace, id, class, at, print);
        assert_eq!(picked(&bench, id), Bound::Taken(class, at));
    }

    #[test]
    fn a_piano_with_no_slot_to_go_to_is_not_queued_and_the_log_says_what_to_do() {
        let class = ObjectClass::Piano;
        for (what, origin) in origins(class) {
            let held = [Has::Other("One"), Has::Other("Two")];
            let (mut bench, id) = library_bench(class, origin, &held);
            bench.act(vec![Act::SendTo(id)]);
            assert!(!bench.queue.holds(id), "{what}");
            assert_eq!(
                bench.log.status().1,
                "“Tone.npno” was not added to Sync: no slot read in Pianos is free. Drag it onto a \
                 slot."
            );
        }
    }

    #[test]
    fn a_linked_piano_stays_bound_for_its_slot_and_a_slot_picked_by_hand_is_kept() {
        let class = ObjectClass::Piano;
        let at = Location::from_user(1, 1);
        let held = [Has::Other("One"), Has::Other("Two")];
        let (mut bench, id) = library_bench(class, Origin::Fresh, &held);
        bench.act(vec![Act::Send { id, class, at }]);
        assert_eq!(bench.queue.entry(id).map(|it| it.at), Some(at), "by hand");
        bench.act(vec![Act::Unqueue(id)]);

        let print = bench.workspace.get(id).unwrap().saved_print().unwrap();
        crate::device::link_copy(
            &bench.device.state,
            &mut bench.workspace,
            id,
            class,
            at,
            print,
        );
        let entity = bench.workspace.get(id).unwrap();
        assert_eq!(
            bound_for(entity, &bench.device.state, &bench.queue),
            Bound::At(class, at)
        );
    }

    #[test]
    fn a_new_file_send_to_opens_on_a_free_slot_not_the_occupied_one_its_header_names() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_scanned(class, 1, &["Main", ""]);
        let id = bench
            .workspace
            .create(Fresh::Program, &mut bench.log)
            .unwrap();
        poll(&mut bench);
        let entity = bench.workspace.get(id).unwrap();
        assert_eq!(
            crate::device::named_slots(entity, class).next(),
            Some(Location::from_user(1, 1)),
            "a new file is addressed to the first slot"
        );
        assert_eq!(
            first_pick(entity, &bench.device.state, &bench.queue),
            Bound::At(class, Location::from_user(1, 2))
        );
    }

    #[test]
    fn repeating_send_to_leaves_a_queued_file_where_it_waits() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_geometry(class, &[("1", 2)]);
        bench.device.pretend_scanned(class, 1, &["Main", ""]);
        let id = bench
            .workspace
            .create(Fresh::Program, &mut bench.log)
            .unwrap();
        poll(&mut bench);
        for press in ["first", "second", "third"] {
            send_to(
                &bench.workspace,
                &mut bench.device,
                &mut bench.queue,
                &mut bench.log,
                id,
            );
            assert_eq!(
                bench.queue.entry(id).map(|held| held.at),
                Some(Location::from_user(1, 2)),
                "{press} time"
            );
        }
    }

    #[test]
    fn a_new_file_whose_folder_has_no_free_slot_opens_send_to_on_the_slot_its_header_names() {
        for (fresh, class, held) in [
            (Fresh::Live, ObjectClass::Live, &["A", "B", "C"][..]),
            (Fresh::Settings, ObjectClass::Settings, &["Settings"][..]),
            (Fresh::Program, ObjectClass::Program, &["Main", "Keys"][..]),
        ] {
            let mut bench = Bench::new();
            bench.device.pretend_partitions(&crate::device::ELECTRO5);
            let slots = held.len() as u32;
            bench.device.pretend_geometry(class, &[("1", slots)]);
            bench.device.pretend_scanned(class, 1, held);
            let id = bench.workspace.create(fresh, &mut bench.log).unwrap();
            poll(&mut bench);
            let entity = bench.workspace.get(id).unwrap();
            assert_eq!(
                first_pick(entity, &bench.device.state, &bench.queue),
                Bound::At(class, Location::from_user(1, 1)),
                "{fresh:?}"
            );

            bench
                .device
                .pretend_geometry(class, &[("1", slots), ("2", slots)]);
            assert_eq!(
                first_pick(entity, &bench.device.state, &bench.queue),
                Bound::Full(class),
                "{fresh:?}: the second bank is unread and may have a free slot"
            );
        }
    }

    #[test]
    fn a_rescued_sample_is_unlinked_and_queued_for_a_free_slot() {
        let mut bench = Bench::new();
        let class = ObjectClass::Sample;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_geometry(class, &[("Samples", 4)]);
        bench.device.pretend_scanned(class, 1, &["", "", "", ""]);
        let id = bench.workspace.ingest(
            "drawbar-pad.nsmp".into(),
            Origin::Rescued {
                at: Location::from_user(1, 3),
            },
            crate::testing::sample_bytes(),
            &mut bench.log,
        );
        poll(&mut bench);
        let entity = bench.workspace.get(id).unwrap();
        assert_eq!(
            crate::device::standing_of(&bench.device.state, entity),
            None
        );
        assert_eq!(
            bound_for(entity, &bench.device.state, &bench.queue),
            Bound::At(class, Location::from_user(1, 1))
        );
    }

    #[test]
    fn a_rescued_program_sent_to_another_slot_stays_linked_there_after_a_rescan() {
        let mut bench = Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_attached();
        let bytes = Fresh::Program.bytes().unwrap();
        let id = bench.workspace.ingest(
            "Africa Split".into(),
            Origin::Rescued { at: at(2) },
            bytes.clone(),
            &mut bench.log,
        );
        let crc = bench.workspace.get(id).unwrap().saved.crc32().unwrap();

        bench.device.pretend(crate::device::DeviceEvent::Sent {
            id,
            class,
            at: at(1),
            name: "Sent.ne5p".into(),
            sent: Payload::Bytes(bytes),
        });
        poll(&mut bench);
        bench
            .device
            .pretend_bodies(class, 7, &[None, Some(("Africa Split", crc)), None]);
        poll(&mut bench);

        let entity = bench.workspace.get(id).unwrap();
        assert_eq!(
            crate::device::slot_of(&bench.device.state, entity),
            Some((class, at(1)))
        );
        assert_eq!(
            bound_for(entity, &bench.device.state, &bench.queue),
            Bound::At(class, at(1))
        );
    }

    /// A sample the slot of its name holds, at its length, is linked to that slot and
    /// queued to replace it. Sent to any other slot it is refused before it reaches the
    /// queue.
    #[test]
    fn a_sample_whose_name_the_library_has_goes_to_that_slot_and_nowhere_else() {
        let mut bench = Bench::new();
        let class = ObjectClass::Sample;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        let bytes = crate::testing::sample_bytes();
        let len = crate::workspace::print_of(&bytes).unwrap().len;
        bench.device.pretend_lengths(
            class,
            1,
            &[
                Some(("drawbar-tine", 9)),
                None,
                Some(("drawbar-pad", len)),
                None,
            ],
        );
        let id = bench.workspace.ingest(
            "drawbar-pad.nsmp".into(),
            Origin::File("drawbar-pad.nsmp".into()),
            bytes,
            &mut bench.log,
        );
        poll(&mut bench);
        let holder = Location::from_user(1, 3);
        assert_eq!(
            bound_for(
                bench.workspace.get(id).unwrap(),
                &bench.device.state,
                &bench.queue
            ),
            Bound::At(class, holder)
        );

        bench.act(vec![Act::Send {
            id,
            class,
            at: Location::from_user(1, 2),
        }]);
        assert!(!bench.queue.holds(id), "queued for a slot it cannot take");
        let said = bench.log.status().1;
        assert!(said.contains("Samples 1:3 has this name"), "{said}");

        bench.act(vec![Act::Send {
            id,
            class,
            at: holder,
        }]);
        assert!(
            !bench.queue.holds(id),
            "the slot it is linked to is Sync's row"
        );
        let sheet = bench.device.asks.sheet.as_ref().expect("the sheet opens");
        assert_eq!(sheet.picked, Some(id));
    }

    /// Two sounds of one name cannot both wait for a library, and a name the instrument
    /// gains after a sound was queued holds that sound back from the next send.
    #[test]
    fn a_library_name_already_waiting_or_newly_taken_holds_a_sample_back() {
        let mut bench = Bench::new();
        let class = ObjectClass::Sample;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_scanned(class, 1, &["", "", ""]);
        let ids: Vec<u64> = ["lead.nsmp", "lead.nsmp"]
            .into_iter()
            .map(|name| {
                bench.workspace.ingest(
                    name.into(),
                    Origin::File(name.into()),
                    crate::testing::sample_bytes(),
                    &mut bench.log,
                )
            })
            .collect();
        let slot = |n| Location::from_user(1, n);

        bench.act(vec![
            Act::Send {
                id: ids[0],
                class,
                at: slot(1),
            },
            Act::Send {
                id: ids[1],
                class,
                at: slot(2),
            },
        ]);
        assert_eq!(bench.queue.ids(), vec![ids[0]]);
        let said = bench.log.status().1;
        assert!(
            said.contains("Something going to Samples 1:1 on Sync"),
            "{said}"
        );

        bench.device.pretend_scanned(class, 1, &["", "", "lead"]);
        crate::queue::refit(
            &bench.workspace,
            &bench.device.state,
            &mut bench.queue,
            &mut bench.log,
        );
        let failure = bench
            .queue
            .entry(ids[0])
            .and_then(|held| held.failure.clone());
        assert!(
            failure.is_some_and(|why| why.contains("Samples 1:3 has this name")),
            "the entry would be sent into a refusal"
        );
    }

    /// A second sound of one name may still take the first one's place in the queue, and
    /// a rename that gives two waiting sounds one name holds the later one back.
    #[test]
    fn a_library_name_is_checked_against_the_queue_as_it_stands() {
        let mut bench = Bench::new();
        let class = ObjectClass::Sample;
        bench.device.pretend_partitions(&crate::device::ELECTRO5);
        bench.device.pretend_scanned(class, 1, &["", "", ""]);
        let ids: Vec<u64> = ["lead.nsmp", "lead.nsmp", "pad.nsmp"]
            .into_iter()
            .map(|name| {
                bench.workspace.ingest(
                    name.into(),
                    Origin::File(name.into()),
                    crate::testing::sample_bytes(),
                    &mut bench.log,
                )
            })
            .collect();
        let slot = |n| Location::from_user(1, n);
        let send = |id, at| Act::Send { id, class, at };

        bench.act(vec![send(ids[0], slot(1)), send(ids[1], slot(1))]);
        assert_eq!(bench.queue.ids(), vec![ids[1]], "the second takes the slot");

        bench.act(vec![send(ids[2], slot(2))]);
        bench.workspace.rename(ids[2], "lead.nsmp".into());
        crate::queue::refit(
            &bench.workspace,
            &bench.device.state,
            &mut bench.queue,
            &mut bench.log,
        );
        let failure = |id| bench.queue.entry(id).and_then(|held| held.failure.clone());
        assert_eq!(failure(ids[1]), None, "the first in the queue goes");
        assert!(
            failure(ids[2])
                .is_some_and(|why| why.contains("Something going to Samples 1:1 on Sync")),
            "the renamed one would be refused after the first landed"
        );
    }

    fn poll(bench: &mut Bench) {
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
    }
}
