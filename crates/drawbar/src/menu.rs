//! The menus: every command the app offers from them, one table of shortcuts, and the
//! in-window menus that draw them.
//!
//! The macOS menu bar (`crate::menubar`), the in-window menus, and the shortcuts all
//! read [`menus`], `DrawbarApp::offer`, and [`shortcut`], so a command is named, bound,
//! and gated in one place.

use std::hash::Hash;

use drawbar_usb::ObjectClass;
use eframe::egui;

use crate::app::{accent, DrawbarApp, ThemeChoice};
use crate::browser::{bulk, Act, Bulk};
use crate::device::NO_USB;
use crate::document::Editors;
use crate::icon::{sized, Glyph};
use crate::libraries::Picking;
use crate::newproject::Making;
use crate::platform::{written, Platform};
use crate::shell::Dock;
use crate::store::Store;
use crate::strings::folder;
use crate::tabs::Spot;
use crate::timeline::{Aim, Asked, Next, Went};
use crate::workspace::Fresh;
use crate::zoom::Step;

/// Everything a menu item can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Copy picked files into the library, as a drop does.
    Import,
    /// Take back this session's last edit or change to the library.
    Undo,
    /// Make again the change undone last.
    Redo,
    /// Let go of the rows picked in the library.
    ClearSelection,
    New(Fresh),
    FromWavs(Making),
    /// New ▸ Piano from recordings…: WAVs copied into a session.
    PianoLibrary,
    NewFolder,
    /// Open another folder as the library.
    PickLibrary,
    /// Switch to the recent library at this place in [`crate::folders::Folders::libraries`].
    Recent(usize),
    /// Forget every recent library but the open one.
    #[cfg(not(target_arch = "wasm32"))]
    ForgetRecent,
    RevealLibrary,
    /// Download a copy of the library, where it is in the browser.
    #[cfg(target_arch = "wasm32")]
    SaveCopy,
    /// Open a copy of a library into the browser's own, while it holds no files.
    #[cfg(target_arch = "wasm32")]
    OpenCopy,
    Save,
    Revert,
    Export,
    CloseTab,
    Quit,
    Keyboard,
    Document,
    Browser,
    Inspector,
    Activity,
    Zoom(Step),
    AllFiles,
    Theme(ThemeChoice),
    Connect,
    Disconnect,
    ReadAgain,
    Sync,
    Unqueue,
    Guide,
    /// Open the guide's page on installing the desktop app.
    #[cfg(target_arch = "wasm32")]
    DesktopApp,
    WhatsNew,
    Welcome,
    ReportProblem,
    SendFeedback,
    #[cfg(target_arch = "wasm32")]
    ShareUsage,
    Privacy,
    CopyLog,
    About,
}

/// One line of a menu.
pub enum Entry {
    Do(Command),
    Rule,
    Sub(&'static str, Vec<Entry>),
    /// The recent libraries, as a submenu of [`Command::Recent`] lines, left out while it
    /// would list only the open, working library.
    Recent,
}

/// One menu: its title and its lines.
pub struct Menu {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

/// What a command looks like in a menu right now.
pub struct Offer {
    pub label: String,
    pub enabled: bool,
    /// Whether the item carries a check, and if so whether it is checked.
    pub checked: Option<bool>,
    /// Why a disabled item cannot be used.
    pub hint: Option<&'static str>,
}

impl Offer {
    /// A command as its item looks when nothing about the moment changes it.
    fn of(command: Command) -> Offer {
        Offer {
            label: label(command),
            enabled: true,
            checked: None,
            hint: hint(command),
        }
    }
}

/// The words of a command's item, before anything about the moment changes them. A New
/// line that makes a Nord file names its file type.
pub fn label(command: Command) -> String {
    match command {
        Command::Import => IMPORT,
        Command::Undo => "Undo",
        Command::Redo => "Redo",
        Command::ClearSelection => "Clear selection",
        Command::New(kind) if Fresh::LOOSE.contains(&kind) => kind.label(),
        Command::New(kind) => return format!("{} (.{})", kind.label(), kind.tag()),
        Command::FromWavs(making) => {
            return format!("{} (.{})…", making.item().0, making.extension());
        }
        Command::PianoLibrary => crate::newpiano::MENU_ITEM,
        Command::NewFolder => "New folder",
        Command::PickLibrary => OPEN_FOLDER,
        Command::Recent(_) => "Recent library",
        #[cfg(not(target_arch = "wasm32"))]
        Command::ForgetRecent => "Clear",
        Command::RevealLibrary => SHOW_FOLDER,
        #[cfg(target_arch = "wasm32")]
        Command::SaveCopy => EXPORT_LIBRARY,
        #[cfg(target_arch = "wasm32")]
        Command::OpenCopy => IMPORT_LIBRARY,
        Command::Save => "Save",
        Command::Revert => "Revert",
        Command::Export => "Export…",
        Command::CloseTab => "Close tab",
        Command::Quit => "Quit",
        Command::Keyboard => "Keyboard",
        Command::Document => "Document",
        Command::Browser => "Browser panel",
        Command::Inspector => "Inspector panel",
        Command::Activity => "Activity log",
        Command::Zoom(Step::In) => "Zoom in",
        Command::Zoom(Step::Out) => "Zoom out",
        Command::Zoom(Step::Reset) => "Reset zoom",
        Command::AllFiles => crate::folders::SHOW_HIDDEN_FILES,
        Command::Theme(choice) => choice.name(),
        Command::Connect => "Connect…",
        Command::Disconnect => "Disconnect",
        Command::ReadAgain => "Read again",
        Command::Sync => "Sync…",
        Command::Unqueue => "Leave out of Sync",
        Command::Guide => "User guide",
        #[cfg(target_arch = "wasm32")]
        Command::DesktopApp => "Get the desktop app",
        Command::WhatsNew => "What's new",
        Command::Welcome => "Welcome",
        Command::ReportProblem => "Report a problem…",
        Command::SendFeedback => "Send feedback…",
        #[cfg(target_arch = "wasm32")]
        Command::ShareUsage => "Share anonymous usage",
        Command::Privacy => "Privacy",
        Command::CopyLog => "Copy activity log",
        Command::About => "About drawbar",
    }
    .to_string()
}

/// What a command's item says on hover, when it has more to say than its label.
fn hint(command: Command) -> Option<&'static str> {
    match command {
        Command::New(kind) => kind.note(),
        Command::FromWavs(making) => Some(making.item().1),
        Command::PianoLibrary => Some(crate::newpiano::MENU_HINT),
        Command::NewFolder => {
            Some("a folder in the library on this computer; the instrument never sees it")
        }
        _ => None,
    }
}

/// The New menu. Above the separator are Nord's file types: each family's defaults, and
/// what is built from WAVs. Below it are drawbar's own: a text note and a folder.
///
/// ⚠️ One menu wherever "New" is offered: the tree's context menu, the File menu, the top
/// bar and the tab row. Connecting an instrument makes nothing on this computer, so it is
/// on the top bar's pill and in Instrument ▸ Connect… instead.
pub fn new_menu(ui: &mut egui::Ui, acts: &mut Vec<Act>) {
    drop_down_style(ui);
    new_lines(ui, &new_entries(), acts);
}

fn new_lines(ui: &mut egui::Ui, entries: &[Entry], acts: &mut Vec<Act>) {
    for entry in entries {
        match entry {
            Entry::Recent => {}
            Entry::Rule => {
                ui.separator();
            }
            Entry::Sub(title, inner) => submenu(ui, title, |ui| new_lines(ui, inner, acts)),
            Entry::Do(command) => {
                if item_button(ui, &Offer::of(*command), None) {
                    acts.extend(made(*command));
                    ui.close();
                }
            }
        }
    }
}

/// What a New line asks for.
fn made(command: Command) -> Option<Act> {
    match command {
        Command::New(kind) => Some(Act::New(kind)),
        Command::FromWavs(making) => Some(Act::NewFromWavs(making)),
        Command::PianoLibrary => Some(Act::NewPianoLibrary),
        Command::NewFolder => Some(Act::NewFolder),
        _ => None,
    }
}

/// The menus in the order they are shown, as this platform arranges them.
pub fn menus(platform: Platform) -> Vec<Menu> {
    use Command as C;
    use Entry::{Do, Rule};

    let mut file = vec![Entry::Sub("New", new_entries()), Do(C::Import)];
    #[cfg(target_arch = "wasm32")]
    file.push(Do(C::OpenCopy));
    file.extend([
        Rule,
        Do(C::PickLibrary),
        Entry::Recent,
        Do(C::RevealLibrary),
        Rule,
        Do(C::Save),
        Do(C::Revert),
        Do(C::Export),
    ]);
    #[cfg(target_arch = "wasm32")]
    file.push(Do(C::SaveCopy));
    file.extend([Rule, Do(C::CloseTab)]);
    if platform.quits_from_file() {
        file.push(Do(C::Quit));
    }
    let view = vec![
        Do(C::Keyboard),
        Do(C::Document),
        Rule,
        Do(C::Browser),
        Do(C::Inspector),
        Do(C::Activity),
        Do(C::AllFiles),
        Rule,
        Do(C::Zoom(Step::In)),
        Do(C::Zoom(Step::Out)),
        Do(C::Zoom(Step::Reset)),
        Rule,
        Entry::Sub(
            "Theme",
            ThemeChoice::ALL
                .iter()
                .map(|choice| Do(C::Theme(*choice)))
                .collect(),
        ),
    ];
    let mut help = vec![Do(C::Guide)];
    #[cfg(target_arch = "wasm32")]
    help.push(Do(C::DesktopApp));
    help.extend([
        Do(C::WhatsNew),
        Do(C::Welcome),
        Rule,
        Do(C::ReportProblem),
        Do(C::SendFeedback),
    ]);
    // The desktop sends no usage counts, so it has no switch for them.
    #[cfg(target_arch = "wasm32")]
    help.push(Do(C::ShareUsage));
    help.extend([Do(C::Privacy), Rule]);
    help.push(Do(C::CopyLog));
    // The Mac's About is the first item of the app menu.
    if platform != Platform::Mac {
        help.push(Do(C::About));
    }
    vec![
        Menu {
            title: "File",
            entries: file,
        },
        Menu {
            title: "Edit",
            entries: vec![Do(C::Undo), Do(C::Redo), Rule, Do(C::ClearSelection)],
        },
        Menu {
            title: "View",
            entries: view,
        },
        Menu {
            title: "Instrument",
            entries: instrument_entries(),
        },
        Menu {
            title: "Help",
            entries: help,
        },
    ]
}

/// The Instrument menu's lines, which the attached instrument's pill also opens.
fn instrument_entries() -> Vec<Entry> {
    use Command as C;
    use Entry::{Do, Rule};

    vec![
        Do(C::Connect),
        Do(C::Disconnect),
        Rule,
        Do(C::ReadAgain),
        Rule,
        Do(C::Sync),
        Do(C::Unqueue),
    ]
}

/// New's lines: each instrument's kinds under its name, what is made from WAVs, then
/// drawbar's own.
fn new_entries() -> Vec<Entry> {
    use Entry::{Do, Rule};

    let mut entries: Vec<Entry> = Fresh::FAMILIES
        .iter()
        .map(|family| {
            Entry::Sub(
                family.label,
                family
                    .kinds
                    .iter()
                    .map(|kind| Do(Command::New(*kind)))
                    .collect(),
            )
        })
        .collect();
    entries.extend(Making::FROM_WAVS.map(|making| Do(Command::FromWavs(making))));
    entries.push(Do(Command::PianoLibrary));
    entries.push(Rule);
    entries.extend(Fresh::LOOSE.map(|kind| Do(Command::New(kind))));
    entries.push(Do(Command::NewFolder));
    entries
}

/// The key bound to a command on `platform`, if any. `mac` is whether the keyboard is a
/// Mac's, which on the web decides the modifier for the keys a browser keeps.
pub fn shortcut(command: Command, platform: Platform, mac: bool) -> Option<egui::KeyboardShortcut> {
    use egui::{Key, KeyboardShortcut as Shortcut, Modifiers as With};

    // ⚠️ A browser keeps ⌘W, ⌘Q and ⌘1–⌘9 for its tabs. The web build binds those
    // commands to ⌥ instead, except on a Mac, where a browser reports ⌥W as the "∑" it
    // types and egui never sees a W; there ⌃ stands in.
    let tab_key = |key| match (platform.windowed(), mac) {
        (true, _) => Shortcut::new(With::COMMAND, key),
        (false, true) => Shortcut::new(With::CTRL, key),
        (false, false) => Shortcut::new(With::ALT, key),
    };
    let command_and = |with, key| Shortcut::new(With::COMMAND.plus(with), key);
    Some(match command {
        Command::Import => Shortcut::new(With::COMMAND, Key::O),
        Command::Undo => Shortcut::new(With::COMMAND, Key::Z),
        Command::Redo => command_and(With::SHIFT, Key::Z),
        Command::Save => Shortcut::new(With::COMMAND, Key::S),
        Command::Export => command_and(With::SHIFT, Key::E),
        Command::CloseTab => tab_key(Key::W),
        Command::Quit if platform.windowed() && platform != Platform::Windows => {
            Shortcut::new(With::COMMAND, Key::Q)
        }
        Command::Keyboard => tab_key(Key::Num2),
        Command::Document => tab_key(Key::Num3),
        Command::Browser => command_and(With::ALT, Key::B),
        Command::Inspector => command_and(With::ALT, Key::I),
        Command::Activity => command_and(With::ALT, Key::L),
        Command::Sync => command_and(With::SHIFT, Key::S),
        // A browser zooms its page with these, so the web build leaves them to it.
        Command::Zoom(step) if platform.windowed() => Shortcut::new(
            With::COMMAND,
            match step {
                Step::In => Key::Plus,
                Step::Out => Key::Minus,
                Step::Reset => Key::Num0,
            },
        ),
        _ => return None,
    })
}

/// A second key a command takes, never written beside it: ⌘= is ⌘+ without the Shift a
/// US layout needs for `+`.
fn unwritten(command: Command, platform: Platform) -> Option<egui::KeyboardShortcut> {
    (command == Command::Zoom(Step::In) && platform.windowed())
        .then(|| egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Equals))
}

/// Whether `event` presses `keys`, matched as egui matches a shortcut.
fn presses(event: &egui::Event, keys: egui::KeyboardShortcut) -> bool {
    matches!(
        event,
        egui::Event::Key { key, modifiers, pressed: true, .. }
            if *key == keys.logical_key && modifiers.matches_logically(keys.modifiers)
    )
}

/// Whether a command undoes or redoes, which a field being typed in does for itself.
pub(crate) fn undoes(command: Command) -> bool {
    matches!(command, Command::Undo | Command::Redo)
}

/// The key that puts the cursor in the search box.
pub fn search_key() -> egui::KeyboardShortcut {
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K)
}

/// The key text beside a command, as this platform writes it.
pub fn key_text(command: Command, platform: Platform, mac: bool) -> Option<String> {
    match (command, platform) {
        // Windows closes a window with its own key, which the app does not bind.
        (Command::Quit, Platform::Windows) => Some("Alt+F4".to_string()),
        // Written, not bound: `Browser::let_go` takes Escape, after a rename or a question.
        (Command::ClearSelection, _) => {
            let escape = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Escape);
            Some(written(escape, mac))
        }
        _ => shortcut(command, platform, mac).map(|keys| written(keys, mac)),
    }
}

/// The commands with keys, in the order a key press is matched against them.
///
/// ⚠️ egui matches a shortcut's modifiers logically, so an extra Shift is ignored: ⇧⌘S
/// must be taken before ⌘S, or asking to Sync would save the open
/// document and lose its revert. A bound key is consumed whether or not its command is
/// offered now, so it never falls through to a shorter one. In a browser, `index.html`
/// also keeps each of these keys from the browser's own action.
const KEYED: [Command; 16] = [
    Command::Sync,
    Command::Redo,
    Command::Undo,
    Command::Export,
    Command::Browser,
    Command::Inspector,
    Command::Activity,
    Command::Import,
    Command::Save,
    Command::CloseTab,
    Command::Quit,
    Command::Keyboard,
    Command::Document,
    Command::Zoom(Step::In),
    Command::Zoom(Step::Out),
    Command::Zoom(Step::Reset),
];

pub const IMPORT: &str = "Import…";

pub const OPEN_FOLDER: &str = "Open folder…";

pub const SHOW_FOLDER: &str = "Show library folder";

pub const EXPORT_LIBRARY: &str = "Export library";

pub const IMPORT_LIBRARY: &str = "Import library…";

/// The title of [`Entry::Recent`]'s submenu.
pub const RECENT: &str = "Open recent";

/// The minimum width of a drop-down menu, so its width does not change with which items
/// are enabled and a long label keeps a gap before its key text.
const MENU: f32 = 260.0;

/// The minimum width of a context menu, so one of a few short words is not a sliver.
const CONTEXT: f32 = 180.0;

/// The height of a menu item, and of a section's title in the one-button menu.
const ITEM: f32 = 28.0;
const SECTION: f32 = 24.0;

/// The room a drop-down keeps under its last line: its frame and a gap above the window's
/// bottom edge.
pub(crate) const MENU_FOOT: f32 = 16.0;

/// The padding at each end of a title in Windows' menu bar.
const TITLE_PAD: f32 = 9.0;

/// The check column's glyph.
const CHECK: f32 = 13.0;

/// Whether a modal was up last frame, so a key or a native menu pick this frame would act
/// on what it covers.
pub(crate) fn covered(ctx: &egui::Context) -> bool {
    ctx.memory(|memory| memory.top_modal_layer()).is_some()
}

/// Whether a text field has the keyboard, and with it undo keys of its own.
fn typing(ctx: &egui::Context) -> bool {
    let focused = ctx.memory(|memory| memory.focused());
    // egui keeps a text field's cursor under the field's id from its first frame.
    focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}

/// The commands that act on nothing the too-small notice or a modal covers, so both leave
/// them working.
pub(crate) fn zooms_or_quits(command: Command) -> bool {
    matches!(command, Command::Zoom(_) | Command::Quit)
}

impl DrawbarApp {
    /// What a key or the Mac's menu bar may do with `command` now: its [`Self::offer`],
    /// disabled behind a modal unless [`zooms_or_quits`] admits it.
    pub(crate) fn offer_now(&self, ctx: &egui::Context, command: Command) -> Option<Offer> {
        let mut offer = self.offer(command)?;
        offer.enabled &= zooms_or_quits(command) || !covered(ctx);
        offer.enabled &= !(undoes(command) && typing(ctx));
        Some(offer)
    }

    /// What the Mac's menu bar offers for `command` now: its [`Self::offer_now`],
    /// disabled where `admit` would drop its pick.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn offer_admitted(
        &self,
        ctx: &egui::Context,
        command: Command,
        admit: fn(Command) -> bool,
    ) -> Option<Offer> {
        let mut offer = self.offer_now(ctx, command)?;
        offer.enabled &= admit(command);
        Some(offer)
    }

    /// What `command` looks like in a menu now, or `None` when it is not offered: an
    /// in-window menu leaves the line out, and the Mac's menu bar disables it.
    pub(crate) fn offer(&self, command: Command) -> Option<Offer> {
        let attached = self.attached();
        let active = self.tabs.active();
        let plain = Offer::of(command);
        let check = |on| Offer {
            checked: Some(on),
            ..Offer::of(command)
        };
        let relabeled = |label: String| Offer {
            label,
            ..Offer::of(command)
        };
        Some(match command {
            Command::Import
            | Command::New(_)
            | Command::FromWavs(_)
            | Command::PianoLibrary
            | Command::NewFolder
            | Command::Guide
            | Command::WhatsNew
            | Command::Welcome
            | Command::CopyLog
            | Command::About => plain,
            #[cfg(target_arch = "wasm32")]
            Command::DesktopApp => plain,
            Command::PickLibrary => match crate::libraries::picking() {
                Picking::On => plain,
                Picking::TurnedOff => Offer {
                    enabled: false,
                    hint: Some(crate::libraries::TURNED_OFF),
                    ..plain
                },
                Picking::Absent => return None,
            },
            Command::Recent(at) => {
                let folders = &self.browser.folders;
                let offered = crate::browser::offers_recent(folders);
                let library = folders.libraries.get(at).filter(|_| offered)?;
                Offer {
                    label: library.name.clone(),
                    ..check(library.open)
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Command::ForgetRecent => self.recent_to_forget().then_some(plain)?,
            Command::RevealLibrary => {
                let place = self.browser.folders.place.as_ref();
                place.and_then(|at| at.reveal.as_ref()).map(|_| plain)?
            }
            #[cfg(target_arch = "wasm32")]
            Command::SaveCopy => self.store.as_ref().map(|_| plain)?,
            #[cfg(target_arch = "wasm32")]
            Command::OpenCopy => {
                let store = self.store.as_ref()?;
                (*store.root() == crate::store::Root::Private).then_some(())?;
                let why = self.copy_refused();
                Offer {
                    enabled: why.is_none(),
                    hint: why,
                    ..plain
                }
            }
            Command::AllFiles => check(self.browser.folders.all_files),
            Command::ReportProblem | Command::SendFeedback | Command::Privacy => plain,
            #[cfg(target_arch = "wasm32")]
            Command::ShareUsage => {
                use crate::telemetry::Sharing;
                let sharing = crate::telemetry::sharing();
                let why = match sharing {
                    Sharing::On | Sharing::Off => {
                        "Counts of visits, errors and instrument operations, with no names, \
                         files or identifiers. See Privacy."
                    }
                    Sharing::Refused => {
                        "Your browser asks sites not to track it, so drawbar sends nothing."
                    }
                    Sharing::Elsewhere => "Only drawbar.app sends usage counts.",
                };
                Offer {
                    enabled: matches!(sharing, Sharing::On | Sharing::Off),
                    hint: Some(why),
                    ..check(sharing == Sharing::On)
                }
            }
            Command::Undo | Command::Redo => {
                let store = self.store.as_ref();
                // An edit step needs no library, but waits while a change sent to one, as
                // a save of what it holds is, has not been answered, and while a save of
                // its document is asked and not sent.
                let goes = |next: &Next| match next {
                    Next::Library { .. } => store.is_some_and(Store::undoes),
                    Next::Edit { id, .. } => {
                        !store.is_some_and(Store::changing)
                            && !self.document.awaits_save(*id, &self.workspace)
                    }
                };
                let next = match command {
                    Command::Undo => self.timeline.next_undo(),
                    _ => self.timeline.next_redo(),
                };
                match next.filter(goes) {
                    Some(next) => relabeled(format!("{} {}", label(command), next.label())),
                    None => Offer {
                        enabled: false,
                        ..plain
                    },
                }
            }
            Command::ClearSelection => Offer {
                enabled: self.browser.picked().items().next().is_some(),
                ..plain
            },
            Command::Save => active.map(|_| plain)?,
            Command::Export => (!self.exports().is_empty()).then_some(plain)?,
            Command::Revert => {
                let unsaved = self
                    .workspace
                    .get(active?)
                    .is_some_and(crate::workspace::LocalEntity::is_unsaved);
                unsaved.then_some(plain)?
            }
            Command::CloseTab => (self.tabs.showing() != Spot::Library).then_some(plain)?,
            Command::Quit => match self.platform {
                Platform::Mac => relabeled("Quit drawbar".to_string()),
                Platform::Windows | Platform::Linux | Platform::Web => plain,
            },
            Command::Keyboard => attached.then(|| check(self.tabs.showing() == Spot::Keyboard))?,
            Command::Document => {
                let spot = self.tabs.last_document()?;
                check(self.tabs.showing() == spot)
            }
            Command::Browser => check(self.shell.open(Dock::Browser)),
            Command::Inspector => check(self.shell.open(Dock::Inspector)),
            Command::Activity => check(self.shell.log_open),
            Command::Zoom(step) => Offer {
                enabled: self.zoom.after(step, self.room).is_ok(),
                ..plain
            },
            Command::Theme(choice) => check(self.theme == choice),
            Command::Connect => {
                let usb = self.device.usb();
                (!attached).then_some(Offer {
                    enabled: usb,
                    hint: (!usb).then_some(NO_USB),
                    ..plain
                })?
            }
            Command::Disconnect | Command::Sync => attached.then_some(plain)?,
            Command::ReadAgain => {
                let class = self.open_class().filter(|_| attached)?;
                relabeled(format!("Read {} again", folder(class)))
            }
            Command::Unqueue => (attached && !self.queued_picks().is_empty()).then_some(plain)?,
        })
    }

    /// Whether a key or the Mac's menu bar may run `command` now. Undo and Redo ask their
    /// offer when they run, once the frame's edits are recorded.
    pub(crate) fn may_run(&self, ctx: &egui::Context, command: Command) -> bool {
        undoes(command)
            || self
                .offer_now(ctx, command)
                .is_some_and(|offer| offer.enabled)
    }

    /// What `command` would take now, where it is Undo or Redo.
    pub(crate) fn aim(&self, command: Command) -> Option<Aim> {
        match command {
            Command::Undo => Some(self.timeline.aim_undo()),
            Command::Redo => Some(self.timeline.aim_redo()),
            _ => None,
        }
    }

    /// Run the Undo and Redo asked for this frame, in order, once its edits are recorded.
    /// The first runs only while the step it named is still there to take, and each after
    /// it is aimed at what the one before did, so all after one that did nothing are
    /// dropped.
    pub(crate) fn undo_asked(&mut self, ctx: &egui::Context) {
        let asked = std::mem::take(&mut self.undoing);
        if !asked.first().is_some_and(|aim| self.timeline.holds(*aim)) {
            return;
        }
        for aim in asked {
            let (command, again) = match aim {
                Aim::Undo(_) => (Command::Undo, false),
                Aim::Redo(_) => (Command::Redo, true),
            };
            if !self
                .offer_now(ctx, command)
                .is_some_and(|offer| offer.enabled)
            {
                return;
            }
            ctx.request_repaint();
            if !self.undo(again) {
                return;
            }
        }
    }

    /// Undo the step the timeline names next, or redo it `again`: a library step is asked
    /// of the library, and an edit step brings its document to the front. Returns whether
    /// a step moved.
    fn undo(&mut self, again: bool) -> bool {
        let mut documents = Editors {
            document: &mut self.document,
            workspace: &mut self.workspace,
            log: &mut self.log,
        };
        let went = match again {
            false => self.timeline.undo(&mut documents),
            true => self.timeline.redo(&mut documents),
        };
        if !matches!(went, Went::Nowhere) {
            self.session_tabs.forget_writes();
        }
        let taken = match went {
            Went::Nowhere => return false,
            Went::Edit(id) if self.tabs.holds(id) => {
                self.tabs.open(id);
                return true;
            }
            Went::Edit(id) => {
                let (folders, sessions) = (&self.browser.folders, &self.browser.sessions);
                let (tabs, log) = (&mut self.tabs, &mut self.log);
                crate::sessions::open(id, tabs, &self.workspace, folders, sessions, log);
                return true;
            }
            Went::Library(taken) => taken,
        };
        let asked = match self.store.as_mut() {
            Some(store) if again => store.redo(taken),
            Some(store) => store.undo(taken),
            None => Err(taken),
        };
        let Err(taken) = asked else {
            return true;
        };
        self.timeline.put_back(match again {
            true => Asked::Redo(taken),
            false => Asked::Undo(taken),
        });
        false
    }

    /// Do what `command` names, now, except Undo and Redo, which wait for the frame's
    /// edits to be recorded.
    pub(crate) fn run(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        command: Command,
        acts: &mut Vec<Act>,
    ) {
        let active = self.tabs.active();
        match command {
            Command::Import => acts.push(Act::OpenFiles),
            Command::Undo | Command::Redo => self.undoing.extend(self.aim(command)),
            Command::ClearSelection => self.browser.unpick(),
            Command::New(_) | Command::FromWavs(_) | Command::PianoLibrary | Command::NewFolder => {
                acts.extend(made(command))
            }
            Command::PickLibrary => acts.push(Act::PickLibrary),
            Command::Recent(at) => {
                let folders = &self.browser.folders;
                let chosen = folders.libraries.get(at);
                acts.extend(chosen.and_then(|library| crate::browser::recent(folders, library)));
            }
            #[cfg(not(target_arch = "wasm32"))]
            Command::ForgetRecent => self.forget_recent(),
            Command::RevealLibrary => {
                let place = self.browser.folders.place.as_ref();
                if let Some(url) = place.and_then(|at| at.reveal.as_ref()) {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            }
            #[cfg(target_arch = "wasm32")]
            Command::SaveCopy => {
                if let Some(store) = &mut self.store {
                    self.log.say("Saving a copy of the library…");
                    store.save_copy();
                }
            }
            #[cfg(target_arch = "wasm32")]
            Command::OpenCopy => self.open_copy(ctx),
            Command::AllFiles => {
                let folders = &mut self.browser.folders;
                folders.all_files = !folders.all_files;
            }
            Command::Save => acts.extend(active.map(Act::SaveDoc)),
            Command::Revert => acts.extend(active.map(Act::Revert)),
            Command::Export => acts.extend(self.exports()),
            Command::CloseTab => acts.push(Act::CloseTab),
            Command::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Command::Keyboard => acts.push(Act::ShowTab(Spot::Keyboard)),
            Command::Document => acts.extend(self.tabs.last_document().map(Act::ShowTab)),
            Command::Browser => acts.push(Act::ToggleDock(Dock::Browser)),
            Command::Inspector => acts.push(Act::ToggleDock(Dock::Inspector)),
            Command::Activity => acts.push(Act::ToggleLog),
            Command::Zoom(step) => {
                if let Ok(zoom) = self.zoom.after(step, self.room) {
                    self.pick_zoom(ctx, frame, zoom);
                }
            }
            Command::Theme(choice) => self.pick_theme(ctx, frame, choice),
            Command::Connect => acts.push(Act::Connect),
            Command::Disconnect => acts.push(Act::Disconnect),
            Command::ReadAgain => acts.extend(self.open_class().map(Act::ReadAgain)),
            Command::Sync => acts.push(Act::Sync(None)),
            Command::Unqueue => acts.extend(self.queued_picks().into_iter().map(Act::Unqueue)),
            Command::Guide => ctx.open_url(egui::OpenUrl::new_tab(crate::shell::GUIDE)),
            #[cfg(target_arch = "wasm32")]
            Command::DesktopApp => ctx.open_url(egui::OpenUrl::new_tab(format!(
                "{}getting-started/install.html#on-the-desktop",
                crate::shell::GUIDE
            ))),
            Command::WhatsNew => self.whats_new(ctx),
            Command::Welcome => self.splash.open_welcome(),
            Command::ReportProblem => {
                self.report = Some(crate::report::Report::problem(
                    &self.device,
                    &self.workspace,
                    self.store.as_ref(),
                ))
            }
            Command::SendFeedback => {
                self.report = Some(crate::report::Report::feedback(
                    &self.device,
                    &self.workspace,
                    self.store.as_ref(),
                ))
            }
            #[cfg(target_arch = "wasm32")]
            Command::ShareUsage => {
                let on = crate::telemetry::sharing() == crate::telemetry::Sharing::On;
                crate::telemetry::share(!on);
            }
            Command::Privacy => ctx.open_url(egui::OpenUrl::new_tab(crate::telemetry::PRIVACY)),
            Command::CopyLog => acts.push(Act::CopyLog),
            Command::About => self.about = true,
        }
    }

    /// Run the commands this frame's keys ask for, of those `admit` lets through, in the
    /// order the keys were pressed.
    pub(crate) fn shortcuts(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        admit: fn(Command) -> bool,
        acts: &mut Vec<Act>,
    ) {
        let (platform, mac) = (self.platform, crate::platform::mac_keyboard(ctx));
        // ⚠️ A field being typed in takes its own undo keys.
        let typing = typing(ctx);
        let bound = |command: Command, event: &egui::Event| {
            let mut keys = shortcut(command, platform, mac)
                .into_iter()
                .chain(unwritten(command, platform));
            !(undoes(command) && typing) && keys.any(|keys| presses(event, keys))
        };
        let pressed = ctx.input_mut(|input| {
            let mut pressed = Vec::new();
            input.events.retain(|event| {
                let command = KEYED.into_iter().find(|command| bound(*command, event));
                pressed.extend(command);
                command.is_none()
            });
            pressed
        });
        for command in pressed {
            if admit(command) && self.may_run(ctx, command) {
                self.run(ctx, frame, command, acts);
            }
        }
    }

    /// The class of the slot the open document stands for, for the item that reads that
    /// folder again. A document that stands for no slot has none.
    pub(crate) fn open_class(&self) -> Option<ObjectClass> {
        let id = self.tabs.active()?;
        let entity = self.workspace.get(id)?;
        let (class, _) = crate::device::slot_of(&self.device.state, entity)?;
        Some(class)
    }

    /// What File ▸ Export… exports: the checked assets on this computer, as the
    /// Selection card's Export… does, or else the open document.
    fn exports(&self) -> Vec<Act> {
        let checked: Vec<_> = self.browser.picked().items().collect();
        let exports = bulk(Bulk::Export, &checked, &self.device.state);
        match exports.is_empty() {
            true => self.tabs.active().map(Act::Export).into_iter().collect(),
            false => exports,
        }
    }

    /// The selected assets that are waiting to be sent.
    fn queued_picks(&self) -> Vec<u64> {
        self.browser
            .picked()
            .locals()
            .into_iter()
            .filter(|id| self.queue.holds(*id))
            .collect()
    }

    /// Windows' menus: a row of titles, each opening its drop-down.
    pub(crate) fn menu_bar(
        &mut self,
        ui: &mut egui::Ui,
        frame: &mut eframe::Frame,
        acts: &mut Vec<Act>,
    ) {
        let menus = menus(self.platform);
        // ⚠️ A menu bar takes all the width it is given, so it is given only what its
        // titles need. Otherwise it would leave the search no room in the top bar.
        let font = crate::app::ui().resolve(ui.style());
        let gap = ui.spacing().item_spacing.x;
        let titles: f32 = menus
            .iter()
            .map(|menu| {
                let text = ui.painter().layout_no_wrap(
                    menu.title.to_owned(),
                    font.clone(),
                    egui::Color32::PLACEHOLDER,
                );
                text.size().x + 2.0 * TITLE_PAD + gap
            })
            .sum();
        ui.allocate_ui(egui::vec2(titles, ITEM), |ui| {
            egui::containers::menu::MenuBar::new().ui(ui, |ui| {
                for menu in &menus {
                    title_style(ui);
                    button(ui, menu.title, |ui| {
                        drop_down_style(ui);
                        self.entries(ui, frame, &menu.entries, acts);
                    });
                }
            });
        });
    }

    /// Linux's and the web's menus: one button at the right of the bar, holding every
    /// menu as a titled section, or as a submenu each when the sections would run past
    /// the bottom of the window.
    pub(crate) fn menu_button(
        &mut self,
        ui: &mut egui::Ui,
        frame: &mut eframe::Frame,
        acts: &mut Vec<Act>,
    ) {
        let menus = menus(self.platform);
        let ink = ui.visuals().widgets.inactive.fg_stroke.color;
        let glyph = egui::Button::image(sized(Glyph::Menu, 16.0, ink))
            .image_tint_follows_text_color(false)
            .frame(false)
            .min_size(egui::Vec2::splat(30.0));
        // F10 opens it, as it opens a GTK app's primary menu.
        let f10 = ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F10));
        let response = egui::containers::menu::MenuButton::from_button(glyph)
            .ui(ui, |ui| {
                drop_down_style(ui);
                let flat = egui::Id::new("menu_flat_height");
                let tall = ui.ctx().data(|data| data.get_temp::<f32>(flat));
                if tall.is_some_and(|tall| tall > room(ui)) {
                    for menu in &menus {
                        button(ui, menu.title, |ui| {
                            drop_down_style(ui);
                            self.entries(ui, frame, &menu.entries, acts);
                        });
                    }
                    return;
                }
                for (index, menu) in menus.iter().enumerate() {
                    if index > 0 {
                        ui.separator();
                    }
                    section_title(ui, menu.title);
                    self.entries(ui, frame, &menu.entries, acts);
                }
                // ⚠️ Measured only while flat, so the nested form never decides it fits.
                let height = ui.min_rect().height();
                ui.ctx().data_mut(|data| data.insert_temp(flat, height));
            })
            .0;
        if f10 {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
        }
        response.on_hover_text("Menu  F10");
    }

    /// The Instrument menu, dropping down from `pill` when it is clicked.
    pub(crate) fn instrument_menu(
        &mut self,
        pill: &egui::Response,
        frame: &mut eframe::Frame,
        acts: &mut Vec<Act>,
    ) {
        egui::Popup::menu(pill).show(|ui| {
            drop_down_style(ui);
            self.entries(ui, frame, &instrument_entries(), acts);
        });
    }

    /// A menu's lines, leaving out what is not offered now and any rule left with
    /// nothing between it and the last.
    fn entries(
        &mut self,
        ui: &mut egui::Ui,
        frame: &mut eframe::Frame,
        entries: &[Entry],
        acts: &mut Vec<Act>,
    ) {
        let mut drawn = false;
        let mut owed_rule = false;
        for entry in entries {
            match entry {
                Entry::Rule => owed_rule = drawn,
                Entry::Recent => {
                    let recent = self.recent();
                    if recent.is_empty() {
                        continue;
                    }
                    rule_if(ui, &mut owed_rule);
                    list_submenu(ui, RECENT, |ui| {
                        for (command, offer) in &recent {
                            if self.item(ui, *command, offer) {
                                self.run(ui.ctx(), frame, *command, acts);
                                ui.close();
                            }
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        if let Some(offer) = self.offer(Command::ForgetRecent) {
                            ui.separator();
                            if self.item(ui, Command::ForgetRecent, &offer) {
                                self.run(ui.ctx(), frame, Command::ForgetRecent, acts);
                                ui.close();
                            }
                        }
                    });
                    drawn = true;
                }
                Entry::Sub(title, inner) => {
                    rule_if(ui, &mut owed_rule);
                    submenu(ui, title, |ui| self.entries(ui, frame, inner, acts));
                    drawn = true;
                }
                Entry::Do(command) => {
                    let Some(offer) = self.offer(*command) else {
                        continue;
                    };
                    rule_if(ui, &mut owed_rule);
                    if self.item(ui, *command, &offer) {
                        self.run(ui.ctx(), frame, *command, acts);
                        ui.close();
                    }
                    drawn = true;
                }
            }
        }
    }

    /// The lines of [`Entry::Recent`], as they are offered now.
    pub(crate) fn recent(&self) -> Vec<(Command, Offer)> {
        (0..)
            .map(Command::Recent)
            .map_while(|command| Some((command, self.offer(command)?)))
            .collect()
    }

    /// One menu item: the check column, the label, and the key text at the right.
    fn item(&self, ui: &mut egui::Ui, command: Command, offer: &Offer) -> bool {
        let mac = crate::platform::mac_keyboard(ui.ctx());
        item_button(ui, offer, key_text(command, self.platform, mac))
    }
}

/// [`egui::Ui::menu_button`], marking a submenu with an arrow the app's faces have.
///
/// egui's own arrow is `⏵`, which none of them covers.
pub fn button<'a, R>(
    ui: &mut egui::Ui,
    atoms: impl egui::IntoAtoms<'a>,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    use egui::containers::menu::{is_in_menu, MenuButton, SubMenuButton};
    let (response, inner) = match is_in_menu(ui) {
        true => SubMenuButton::from_button(egui::Button::new(atoms).right_text(SUBMENU))
            .ui(ui, contents),
        false => MenuButton::new(atoms).ui(ui, contents),
    };
    egui::InnerResponse::new(inner.map(|inner| inner.inner), response)
}

/// The height the one-button menu, hanging from the top bar where `ui` starts, has before
/// [`MENU_FOOT`] above the window's bottom edge.
fn room(ui: &egui::Ui) -> f32 {
    ui.ctx().screen_rect().bottom() - ui.min_rect().top() - MENU_FOOT
}

/// A submenu, or a menu where `ui` is in none, whose lines are a [`scrolled`] list.
pub(crate) fn list_button<'a>(
    ui: &mut egui::Ui,
    atoms: impl egui::IntoAtoms<'a>,
    contents: impl FnOnce(&mut egui::Ui),
) {
    use egui::containers::menu::{is_in_menu, MenuButton, SubMenuButton};
    let config = lists(ui);
    let contents = |ui: &mut egui::Ui| scrolled(ui, contents);
    match is_in_menu(ui) {
        true => {
            let button = egui::Button::new(atoms).right_text(SUBMENU);
            SubMenuButton::from_button(button)
                .config(config)
                .ui(ui, contents);
        }
        false => {
            MenuButton::new(atoms).config(config).ui(ui, contents);
        }
    }
}

/// `anchor`'s menu, whose lines are a [`scrolled`] list.
pub(crate) fn list_popup(anchor: &egui::Response, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::menu(anchor)
        .close_behavior(lists_close())
        .show(|ui| scrolled(ui, contents));
}

/// The config of a menu holding a [`scrolled`] list.
fn lists(ui: &egui::Ui) -> egui::containers::menu::MenuConfig {
    egui::containers::menu::MenuConfig::find(ui).close_behavior(lists_close())
}

/// ⚠️ egui's default closes a menu on any click, a click on the scroll bar included, so a
/// list closes only on a click outside it, and each of its lines closes it.
fn lists_close() -> egui::PopupCloseBehavior {
    egui::PopupCloseBehavior::CloseOnClickOutside
}

/// A menu's `contents`, scrolling where they would be taller than the window less
/// [`MENU_FOOT`] at each end. egui moves a menu that fits up into the window.
fn scrolled(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    let tallest = ui.ctx().screen_rect().height() - 2.0 * MENU_FOOT;
    // egui starts a popup at a fixed height, which the list would scroll at.
    ui.set_max_height(tallest);
    let mut list = egui::ScrollArea::vertical().max_height(tallest);
    if !ui.memory(|memory| memory.areas().visible_last_frame(&ui.layer_id())) {
        list = list.vertical_scroll_offset(0.0);
    }
    let list = list.show(ui, |ui| {
        contents(ui);
        scroll_to_focus(ui);
    });
    // egui sizes a popup before its scroll bar shows, which would take its room from the
    // widest line.
    if ui.is_sizing_pass() && list.content_size.y > list.inner_rect.height() {
        ui.set_min_width(list.content_size.x + ui.spacing().scroll.allocated_width());
    }
}

/// Scroll to the line of `ui` the keyboard has just moved to, which egui leaves out of view.
///
/// ⚠️ `Response::gained_focus` is never true of a line an arrow key reached: egui moves
/// that focus at the end of a pass, and the next pass takes it for the one before.
fn scroll_to_focus(ui: &egui::Ui) {
    let focused = ui.memory(|memory| memory.focused());
    let last = ui.data_mut(|data| {
        let last = data.get_temp_mut_or_default::<Option<egui::Id>>(ui.id().with("focused"));
        std::mem::replace(last, focused)
    });
    if focused == last {
        return;
    }
    let line = focused.and_then(|id| ui.ctx().read_response(id));
    if let Some(line) = line.filter(|line| line.layer_id == ui.layer_id()) {
        line.scroll_to_me(None);
    }
}

/// `response`'s context menu, at least [`CONTEXT`] wide.
pub(crate) fn context(response: &egui::Response, contents: impl FnOnce(&mut egui::Ui)) {
    response.context_menu(|ui| {
        ui.set_min_width(CONTEXT);
        contents(ui);
    });
}

/// Whether the open menu of `of` still shows the items `shows` stands for. Where it does
/// not, it closes, so that no item takes another's place under the pointer.
pub(crate) fn steady(ui: &egui::Ui, of: impl Hash, shows: impl Hash) -> bool {
    let (key, shows) = (ui.id().with(("steady", of)), egui::Id::new(shows));
    let frame = ui.ctx().cumulative_frame_nr();
    let last = ui.data(|data| data.get_temp::<(u64, egui::Id)>(key));
    ui.data_mut(|data| data.insert_temp(key, (frame, shows)));
    let steady = last.is_none_or(|(drawn, held)| drawn + 1 < frame || held == shows);
    if !steady {
        ui.close();
    }
    steady
}

/// The mark at the right of an item that opens a submenu.
pub(crate) const SUBMENU: &str = "▸";

/// One menu item: the check column, the label, and `keys` at the right. Its hint shows
/// on hover, enabled or not.
fn item_button(ui: &mut egui::Ui, offer: &Offer, keys: Option<String>) -> bool {
    let mut button = check(ui, &offer.label, offer.checked == Some(true));
    if let Some(keys) = keys {
        button =
            button.shortcut_text(egui::RichText::new(keys).font(egui::FontId::monospace(10.5)));
    }
    let response = ui.add_enabled(offer.enabled, button);
    let response = match offer.hint {
        Some(hint) => response.on_hover_text(hint).on_disabled_hover_text(hint),
        None => response,
    };
    response.clicked()
}

/// A menu item with a check mark showing whether what it names is on, closing the menu
/// when it is picked.
///
/// ⚠️ A check at the left, not a selected button or a `selectable_label`: both fill the
/// row with `selection.bg_fill`, the instrument's red, which reads as a warning in a menu
/// of ordinary items. Every checkable menu item in the app uses this or `check`.
pub fn marked(ui: &mut egui::Ui, label: &str, on: bool) -> bool {
    let clicked = ui.add(check(ui, label, on)).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// A submenu's line in a drop-down: its label in the column the other items' labels
/// start at, past the empty check column, and the arrow at the right.
fn submenu(ui: &mut egui::Ui, title: &str, content: impl FnOnce(&mut egui::Ui)) {
    let button = check(ui, title, false).right_text(SUBMENU);
    egui::containers::menu::SubMenuButton::from_button(button).ui(ui, |ui| {
        drop_down_style(ui);
        content(ui);
    });
}

/// [`submenu`], whose lines are a [`scrolled`] list.
fn list_submenu(ui: &mut egui::Ui, title: &str, content: impl FnOnce(&mut egui::Ui)) {
    let button = check(ui, title, false).right_text(SUBMENU);
    let config = lists(ui);
    egui::containers::menu::SubMenuButton::from_button(button)
        .config(config)
        .ui(ui, |ui| {
            drop_down_style(ui);
            scrolled(ui, content);
        });
}

/// The button behind a checkable item: the check column, then the label.
fn check<'a>(ui: &egui::Ui, label: &'a str, on: bool) -> egui::Button<'a> {
    let tint = match on {
        true => accent(ui.visuals()),
        false => egui::Color32::TRANSPARENT,
    };
    egui::Button::image_and_text(sized(Glyph::Check, CHECK, tint), label)
        .image_tint_follows_text_color(false)
        .min_size(egui::vec2(0.0, ITEM))
}

/// A rule owed before the next drawn line.
fn rule_if(ui: &mut egui::Ui, owed: &mut bool) {
    if std::mem::take(owed) {
        ui.separator();
    }
}

/// A menu title in Windows' bar: 12.5 px, 28 px tall, rounded.
fn title_style(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    style.override_text_style = Some(crate::app::ui());
    style.spacing.button_padding = egui::vec2(TITLE_PAD, 5.0);
    for state in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        state.corner_radius = egui::CornerRadius::same(7);
        state.bg_stroke = egui::Stroke::NONE;
    }
    style.visuals.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
}

/// The inside of a drop-down: at least [`MENU`] wide, 28 px items rounded at 6, filled
/// only under the pointer.
fn drop_down_style(ui: &mut egui::Ui) {
    ui.set_min_width(MENU);
    let style = ui.style_mut();
    style.override_text_style = Some(crate::app::ui());
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    for state in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        state.corner_radius = egui::CornerRadius::same(6);
        state.bg_stroke = egui::Stroke::NONE;
    }
    style.visuals.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
}

/// A section's title in the one-button menu: quiet, bold, and not a control.
///
/// ⚠️ As wide as its words, not the available width: a popup's first frame is a sizing
/// pass with no width limit, and the popup keeps whatever width that pass took.
fn section_title(ui: &mut egui::Ui, title: &str) {
    let ink = crate::app::caption(ui.visuals());
    let galley = ui.painter().layout_no_wrap(
        title.to_owned(),
        egui::FontId::new(11.5, crate::app::bold()),
        ink,
    );
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 16.0, SECTION),
        egui::Sense::hover(),
    );
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(rect.left() + 8.0, top), galley, ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, context, words};

    /// ⚠️ Everything built from audio is on the New menu. One pick of WAVs can make any
    /// of them, and a menu offering only some would hide what the dialog does.
    #[test]
    fn the_new_menu_offers_everything_a_pick_of_wavs_makes() {
        let output = testing::run(&context(), egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| new_menu(ui, &mut Vec::new()));
        });
        let said = words(&output);
        for making in Making::FROM_WAVS {
            let item = label(Command::FromWavs(making));
            assert!(said.contains(&item), "{item} is missing");
        }
        assert!(said.iter().any(|word| word == "New folder"));
    }

    /// ⚠️ The New menu's separator splits Nord's file types from drawbar's own. A kind on
    /// the wrong side would misstate what the new file is.
    #[test]
    fn the_new_menu_parts_nord_files_from_drawbars_own() {
        let output = testing::run(&context(), egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| new_menu(ui, &mut Vec::new()));
        });
        let said = words(&output);
        let at = |word: &str| {
            said.iter()
                .position(|held| held == word)
                .unwrap_or_else(|| panic!("{word} is missing: {said:?}"))
        };
        let rule = Fresh::FAMILIES
            .iter()
            .map(|family| at(family.label))
            .chain(
                Making::FROM_WAVS
                    .iter()
                    .map(|making| at(&label(Command::FromWavs(*making)))),
            )
            .max()
            .expect("the Nord files are above it");
        for item in Fresh::LOOSE
            .iter()
            .map(|kind| label(Command::New(*kind)))
            .chain(["New folder".to_string()])
        {
            assert!(at(&item) > rule, "{item} belongs below the rule: {said:?}");
        }
    }

    #[test]
    fn a_new_line_names_the_file_type_of_a_nord_file_only() {
        assert_eq!(label(Command::New(Fresh::SetList)), "Set list (.ne5t)");
        assert_eq!(
            label(Command::FromWavs(Making::Project)),
            "Sample Editor project (.nsmpproj)…"
        );
        assert_eq!(label(Command::New(Fresh::Text)), "Text note");
    }

    fn commands(entries: &[Entry], into: &mut Vec<Command>) {
        for entry in entries {
            match entry {
                Entry::Do(command) => into.push(*command),
                Entry::Sub(_, inner) => commands(inner, into),
                Entry::Rule | Entry::Recent => {}
            }
        }
    }

    fn every(platform: Platform) -> Vec<Command> {
        let mut all = Vec::new();
        for menu in menus(platform) {
            commands(&menu.entries, &mut all);
        }
        all
    }

    #[test]
    fn export_takes_the_checked_assets_before_the_open_document() {
        use crate::browser::Item;

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        let exports = |app: &mut DrawbarApp| {
            let enabled = app.offer(Command::Export).map(|offer| offer.enabled);
            let mut acts = Vec::new();
            app.run(
                &ctx,
                &mut eframe::Frame::_new_kittest(),
                Command::Export,
                &mut acts,
            );
            (enabled, acts)
        };
        assert_eq!(exports(&mut app), (None, vec![]), "nothing to export");

        let mut fresh = || app.workspace.create(Fresh::Program, &mut app.log).unwrap();
        let (open, checked) = (fresh(), fresh());
        app.tabs.open(open);
        assert_eq!(exports(&mut app), (Some(true), vec![Act::Export(open)]));

        app.browser.check(Item::Slot {
            class: ObjectClass::Program,
            at: drawbar_usb::Location { bank: 0, slot: 0 },
        });
        assert_eq!(
            exports(&mut app),
            (Some(true), vec![Act::Export(open)]),
            "a checked slot is not on this computer"
        );

        app.browser.check(Item::Local(checked));
        assert_eq!(exports(&mut app), (Some(true), vec![Act::Export(checked)]));
    }

    fn shown(offer: Option<Offer>) -> Option<(String, bool, Option<bool>)> {
        offer.map(|offer| (offer.label, offer.enabled, offer.checked))
    }

    #[test]
    fn the_too_small_filter_keeps_zoom_and_quit_offered_and_disables_the_rest() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        app.zoom = crate::zoom::Zoom::read("150");
        app.room = crate::zoom::Room {
            native: 2.0,
            screen: egui::vec2(800.0, 500.0),
        };
        let gated = |command| shown(app.offer_admitted(&ctx, command, zooms_or_quits));
        let now = |command| shown(app.offer_now(&ctx, command));
        let enabled = |offer: Option<(String, bool, Option<bool>)>| offer.map(|(_, on, _)| on);

        let offered = [Command::Zoom(Step::Out), Command::Zoom(Step::Reset)];
        for command in offered.into_iter().chain([Command::Quit]) {
            assert_eq!(enabled(now(command)), Some(true), "{command:?} with room");
        }
        let rest: Vec<Command> = menus(Platform::Mac)
            .iter()
            .filter_map(|menu| {
                let mut all = Vec::new();
                commands(&menu.entries, &mut all);
                all.into_iter().find(|command| {
                    !zooms_or_quits(*command) && enabled(now(*command)) == Some(true)
                })
            })
            .collect();
        assert!(rest.contains(&Command::Guide), "{rest:?}");
        for command in rest {
            assert_eq!(enabled(gated(command)), Some(false), "{command:?}");
        }
        for command in [Step::In, Step::Out, Step::Reset]
            .map(Command::Zoom)
            .into_iter()
            .chain([Command::Quit])
        {
            assert_eq!(gated(command), now(command), "{command:?}");
        }
    }

    #[test]
    fn quit_is_in_the_file_menu_only_where_the_window_is_the_apps_to_close() {
        assert!(every(Platform::Windows).contains(&Command::Quit));
        assert!(every(Platform::Linux).contains(&Command::Quit));
        assert!(
            !every(Platform::Mac).contains(&Command::Quit),
            "the app menu has it"
        );
        assert!(
            !every(Platform::Web).contains(&Command::Quit),
            "a tab cannot quit"
        );
    }

    #[test]
    fn the_mac_says_about_from_its_app_menu_and_not_from_help() {
        assert!(!every(Platform::Mac).contains(&Command::About));
        assert!(every(Platform::Windows).contains(&Command::About));
    }

    #[test]
    fn every_kind_new_can_make_is_offered_once_but_an_electro_7_live_slot() {
        let all = every(Platform::Linux);
        for kind in Fresh::ALL {
            let times = all.iter().filter(|it| **it == Command::New(kind)).count();
            let offered = usize::from(kind != Fresh::Electro7Live);
            assert_eq!(times, offered, "{kind:?}");
        }
        for making in Making::FROM_WAVS {
            let times = all
                .iter()
                .filter(|it| **it == Command::FromWavs(making))
                .count();
            assert_eq!(times, 1, "{making:?}");
        }
    }

    #[test]
    fn the_web_moves_the_keys_a_browser_keeps_and_leaves_the_rest() {
        use egui::{Key, KeyboardShortcut as Shortcut, Modifiers as With};

        let web = |command, mac| shortcut(command, Platform::Web, mac);
        assert_eq!(
            web(Command::CloseTab, false),
            Some(Shortcut::new(With::ALT, Key::W))
        );
        assert_eq!(
            web(Command::Keyboard, false),
            Some(Shortcut::new(With::ALT, Key::Num2))
        );
        assert_eq!(
            web(Command::CloseTab, true),
            Some(Shortcut::new(With::CTRL, Key::W))
        );
        assert_eq!(web(Command::Quit, true), None, "a tab cannot quit");
        assert_eq!(
            web(Command::Import, true),
            shortcut(Command::Import, Platform::Mac, true),
            "a page may take ⌘O"
        );
        assert_eq!(
            key_text(Command::CloseTab, Platform::Mac, true).as_deref(),
            Some("⌘W")
        );
    }

    #[test]
    fn a_browser_keeps_its_zoom_keys_and_a_window_takes_them() {
        for step in [Step::In, Step::Out, Step::Reset] {
            let zoom = Command::Zoom(step);
            assert_eq!(shortcut(zoom, Platform::Web, true), None, "{step:?}");
            assert_eq!(unwritten(zoom, Platform::Web), None, "{step:?}");
            assert!(
                shortcut(zoom, Platform::Windows, false).is_some(),
                "{step:?}"
            );
        }
        assert_eq!(
            key_text(Command::Zoom(Step::In), Platform::Windows, false).as_deref(),
            Some("Ctrl+Plus")
        );
    }

    #[test]
    fn windows_writes_its_own_close_key_for_quit_and_binds_none() {
        assert_eq!(
            key_text(Command::Quit, Platform::Windows, false).as_deref(),
            Some("Alt+F4")
        );
        assert_eq!(shortcut(Command::Quit, Platform::Windows, false), None);
        assert_eq!(
            key_text(Command::Quit, Platform::Linux, false).as_deref(),
            Some("Ctrl+Q")
        );
    }

    /// The page stops the browser acting on a key, by its modifiers and its key's name.
    fn page_name(keys: egui::KeyboardShortcut) -> String {
        let with = keys.modifiers;
        let mut held: Vec<String> = [
            (with.command, "mod"),
            (with.ctrl && !with.command, "ctrl"),
            (with.alt, "alt"),
            (with.shift, "shift"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_string())
        .collect();
        held.push(keys.logical_key.name().to_lowercase());
        held.join("+")
    }

    /// ⚠️ A browser acts on ⌘S and the rest even when the app takes them: it would save
    /// the page instead of the document. Every key the web build binds is kept from it,
    /// and no other key is, so the browser's own keys, reload among them, still work.
    #[test]
    fn the_page_keeps_the_keys_the_web_build_binds_from_the_browser_and_no_others() {
        let page = include_str!("../index.html");
        let (_, list) = page
            .split_once("const TAKEN = new Set([")
            .expect("the list");
        let (list, _) = list.split_once("])").expect("its end");
        let taken: std::collections::BTreeSet<&str> = list
            .split(',')
            .map(|key| key.trim().trim_matches('"'))
            .filter(|key| !key.is_empty())
            .collect();
        let bound: std::collections::BTreeSet<String> = [true, false]
            .into_iter()
            .flat_map(|mac| {
                KEYED
                    .iter()
                    .filter_map(move |command| shortcut(*command, Platform::Web, mac))
                    .chain([search_key()])
            })
            .map(page_name)
            .collect();
        let bound: std::collections::BTreeSet<&str> = bound.iter().map(String::as_str).collect();
        assert_eq!(taken, bound);
    }

    /// ⚠️ A key with more modifiers is matched before any key it contains, or egui's
    /// logical matching would hand ⇧⌘S to ⌘S.
    #[test]
    fn a_key_is_matched_before_any_shorter_key_it_contains() {
        for platform in [
            Platform::Mac,
            Platform::Windows,
            Platform::Linux,
            Platform::Web,
        ] {
            let keys: Vec<_> = KEYED
                .iter()
                .filter_map(|command| shortcut(*command, platform, true))
                .collect();
            for (at, later) in keys.iter().enumerate() {
                for earlier in &keys[..at] {
                    assert!(
                        !(later.logical_key == earlier.logical_key
                            && later.modifiers.contains(earlier.modifiers)
                            && later.modifiers != earlier.modifiers),
                        "{platform:?}: {later:?} is matched after {earlier:?}, which it contains"
                    );
                }
            }
        }
    }

    #[test]
    fn a_context_menu_of_one_short_word_keeps_its_minimum_width() {
        let ctx = context();
        let size = egui::vec2(800.0, 600.0);
        let frame = |events: Vec<egui::Event>| {
            testing::run(&ctx, testing::screen(size, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    super::context(&ui.button("Row"), |ui| {
                        let _ = ui.button("Go");
                    });
                });
            })
        };
        let row = testing::where_(&testing::painted(&frame(Vec::new())), "Row").center();
        let secondary = |pressed| egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![
            egui::Event::PointerMoved(row),
            secondary(true),
            secondary(false),
        ]);
        let output = frame(Vec::new());
        let go = testing::where_(&testing::painted(&output), "Go");
        let widest = testing::rects(&output)
            .into_iter()
            .map(|drawn| drawn.rect)
            .filter(|rect| rect.contains_rect(go) && rect.width() < size.x)
            .map(|rect| rect.width())
            .fold(0.0, f32::max);
        assert!(widest >= CONTEXT, "the menu is {widest} wide");
    }
}
