//! The app: the light and dark themes, and the routing between the regions.
//!
//! The regions themselves (the top bar, the two side cards, the status line) live in
//! [`crate::shell`]; `DrawbarApp::update` sets only the order they claim space in.

use eframe::egui;

use crate::browser::{self, Browser};
use crate::device::{Device, DeviceCard};
use crate::document::{Document, Editors};
use crate::keyboard::Keyboard;
use crate::library::Library;
use crate::log::Log;
use crate::platform::Platform;
use crate::queue::Queue;
use crate::shell::{pressed_inside, Dock, Shell};
use crate::store::older::Found;
use crate::store::{Pass, Store};
use crate::tabs::{Spot, Tabs};
use crate::timeline::{Gesture, Timeline};
use crate::workspace::{Working, Workspace};
use crate::zoom::{Room, Zoom};

/// A theme-specific success color with enough contrast for small text.
pub fn good(visuals: &egui::Visuals) -> egui::Color32 {
    match visuals.dark_mode {
        true => egui::Color32::from_rgb(0x60, 0xc0, 0x70),
        false => egui::Color32::from_rgb(0x0f, 0x62, 0x2a),
    }
}

pub fn warn(visuals: &egui::Visuals) -> egui::Color32 {
    match visuals.dark_mode {
        true => egui::Color32::from_rgb(0xe0, 0xa0, 0x30),
        false => egui::Color32::from_rgb(0x8a, 0x4b, 0x00),
    }
}

pub fn bad(visuals: &egui::Visuals) -> egui::Color32 {
    match visuals.dark_mode {
        true => egui::Color32::from_rgb(0xe0, 0x50, 0x40),
        false => egui::Color32::from_rgb(0xa3, 0x14, 0x0c),
    }
}

/// The instrument's own red: a lit lamp, a knob's traveled arc, a selected row.
pub fn accent(visuals: &egui::Visuals) -> egui::Color32 {
    match visuals.dark_mode {
        true => egui::Color32::from_rgb(0xd6, 0x46, 0x3a),
        false => egui::Color32::from_rgb(0xb0, 0x1e, 0x12),
    }
}

/// The text color of a [`micro`] header, a step quieter than the body text under it.
pub fn caption(visuals: &egui::Visuals) -> egui::Color32 {
    match visuals.dark_mode {
        true => egui::Color32::from_gray(0xa0),
        false => egui::Color32::from_gray(0x28),
    }
}

/// The text color of something named that is not there: plainly dimmer than the body text
/// beside it, and still readable.
pub fn gone(visuals: &egui::Visuals) -> egui::Color32 {
    visuals.text_color().gamma_multiply(0.62)
}

/// The unlit half of a control, kept visible against either panel.
pub fn unlit(visuals: &egui::Visuals) -> egui::Color32 {
    match visuals.dark_mode {
        true => egui::Color32::from_gray(0x5a),
        false => egui::Color32::from_gray(0x82),
    }
}

/// The ivory of a white key or a unison drawbar stop.
///
/// Both themes share it: a key is the same color in either theme, and the stops are the
/// instrument's own plastic, not part of the app's styling.
pub const STOP_WHITE: egui::Color32 = rgb(0xe4e1da);

/// The ebony of a black key or a mutation drawbar stop.
pub const STOP_BLACK: egui::Color32 = rgb(0x303036);

/// The persisted theme choice. `System` follows the host preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

/// How far a session tab's contents sit in from the card's left edge, in points.
const SESSION_INSET: i8 = 6;

impl ThemeChoice {
    /// Where the choice is kept between sessions.
    pub(crate) const KEY: &'static str = "drawbar.theme";

    fn read(text: &str) -> ThemeChoice {
        match text {
            "light" => ThemeChoice::Light,
            "dark" => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        }
    }

    pub(crate) fn stored(self) -> &'static str {
        match self {
            ThemeChoice::System => "system",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
        }
    }

    /// Every choice, in the order the theme button cycles through them.
    pub(crate) const ALL: [ThemeChoice; 3] =
        [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];

    pub(crate) fn next(self) -> ThemeChoice {
        match self {
            ThemeChoice::System => ThemeChoice::Light,
            ThemeChoice::Light => ThemeChoice::Dark,
            ThemeChoice::Dark => ThemeChoice::System,
        }
    }

    /// The choice's name in the Theme menu.
    pub(crate) fn name(self) -> &'static str {
        match self {
            ThemeChoice::System => "Auto",
            ThemeChoice::Light => "Light",
            ThemeChoice::Dark => "Dark",
        }
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            ThemeChoice::System => "following the system — click for light",
            ThemeChoice::Light => "always light — click for dark",
            ThemeChoice::Dark => "always dark — click to follow the system again",
        }
    }

    pub(crate) fn preference(self) -> egui::ThemePreference {
        match self {
            ThemeChoice::System => egui::ThemePreference::System,
            ThemeChoice::Light => egui::ThemePreference::Light,
            ThemeChoice::Dark => egui::ThemePreference::Dark,
        }
    }
}

/// A small filled dot: something changed here, or something is attached here.
///
/// `size` is the box it takes. The dot keeps a pixel of margin on each side, so a row of
/// dots does not merge into a line.
///
/// ⚠️ Painted, not drawn as text. The bundled fonts have no glyph for `●`, and a missing
/// glyph renders as an empty box that looks like a checkbox.
pub fn dot(ui: &mut egui::Ui, color: egui::Color32, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), size / 2.0 - 1.0, color);
    response
}

/// Let a frame that asks to be drawn again be drawn as often as a document header needs.
pub(crate) fn passes(ctx: &egui::Context) {
    ctx.options_mut(|options| options.max_passes = crate::document::PASSES);
}

/// What the activity log says when drawbar offers a crash report.
#[cfg(not(target_arch = "wasm32"))]
const CRASHED: &str = "drawbar crashed. A report was kept.";

pub struct DrawbarApp {
    pub(crate) workspace: Workspace,
    pub(crate) device: Device,
    pub(crate) browser: Browser,
    pub(crate) library: Library,
    pub(crate) keyboard: Keyboard,
    pub(crate) queue: Queue,
    pub(crate) shell: Shell,
    pub(crate) tabs: Tabs,
    pub(crate) document: Document,
    pub(crate) builds: crate::builds::Builds,
    /// The overviews of the sessions tabs are open on.
    pub(crate) session_tabs: crate::sessions::SessionTabs,
    pub(crate) log: Log,
    pub(crate) theme: ThemeChoice,
    pub(crate) zoom: Zoom,
    /// What the display and the window allowed the zoom to be, as of this frame.
    pub(crate) room: Room,
    pub(crate) splash: crate::splash::Splash,
    /// Whether the About box is showing. Not kept between sessions.
    pub(crate) about: bool,
    /// The report sheet while it is showing. Not kept between sessions.
    pub(crate) report: Option<crate::report::Report>,
    #[cfg(not(target_arch = "wasm32"))]
    crashes: crate::crash::Watch,
    /// Where this build runs, and who draws the window's frame on this run.
    pub(crate) platform: Platform,
    pub(crate) chrome: crate::platform::Frame,
    #[cfg(target_os = "macos")]
    menubar: Option<crate::menubar::MenuBar>,
    /// What the menu bar's Undo and Redo name, which a pick of either takes.
    #[cfg(target_os = "macos")]
    named: (crate::timeline::Aim, crate::timeline::Aim),
    /// The library open in this window. `None` where the system names no folder for
    /// the default one.
    pub(crate) store: Option<Store>,
    /// The steps Undo and Redo take, the library's among them.
    pub(crate) timeline: Timeline,
    /// The Undo and Redo asked for this frame, in order, which run once its edits are
    /// recorded.
    pub(crate) undoing: Vec<crate::timeline::Aim>,
    /// The libraries opened lately.
    #[cfg(not(target_arch = "wasm32"))]
    recent: crate::libraries::Recent,
    #[cfg(not(target_arch = "wasm32"))]
    picker: crate::libraries::Picker,
    /// The libraries opened lately, and the browser's answers about them.
    #[cfg(target_arch = "wasm32")]
    libraries: crate::libraries::Libraries,
    /// The library to open once the open one has no answer outstanding, and whether the
    /// user agreed to lose what the open one cannot keep.
    #[cfg(target_arch = "wasm32")]
    waiting: Option<(crate::store::Root, bool)>,
    /// A copy of a library to open into the browser's own once the open library has no
    /// answer outstanding.
    #[cfg(target_arch = "wasm32")]
    restoring: Option<crate::store::Outside>,
    /// Whether this run told the user what may delete the browser's own library.
    #[cfg(target_arch = "wasm32")]
    told_risk: bool,
    /// The list of This computer an older drawbar kept in eframe's store, until a
    /// library takes it in.
    older: Option<crate::store::older::List>,
    /// The list's revision at the last full pass.
    synced: u64,
    /// When the last full pass ran, in egui time.
    synced_at: f64,
    /// The selection's revision when its first assets were last asked for.
    picked: Option<u64>,
    /// Where the pointer was last seen while files from outside hovered over the window.
    /// The desktop's windowing may not say, and a drop then lands at the top level.
    #[cfg(not(target_arch = "wasm32"))]
    dragged_at: Option<egui::Pos2>,
}

impl DrawbarApp {
    /// The app over the library open last, or the default library.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(cc: &eframe::CreationContext<'_>) -> DrawbarApp {
        let recent = cc
            .storage
            .map(crate::libraries::Recent::restore)
            .unwrap_or_default();
        let started = crate::store::starting(recent.last(), crate::store::default_root());
        let store = match &started {
            Ok(root) => root.clone().map(|root| library(&cc.egui_ctx, root)),
            Err(_) => None,
        };
        let mut app = DrawbarApp::with_library(cc, store);
        if let Err(why) = started {
            app.log.trouble(why);
        }
        app
    }

    /// The app over the browser's own library, or, where the browser opens folders, the
    /// library open last once the list of them has been read back.
    #[cfg(target_arch = "wasm32")]
    pub fn new(cc: &eframe::CreationContext<'_>) -> DrawbarApp {
        if crate::libraries::picking() != crate::libraries::Picking::On {
            let store = crate::store::default_root().map(|root| library(&cc.egui_ctx, root));
            return DrawbarApp::with_library(cc, store);
        }
        let app = DrawbarApp::with_library(cc, None);
        app.libraries.restore(&cc.egui_ctx);
        app
    }

    /// The app over `store`, or over no library at all.
    pub(crate) fn with_library(
        cc: &eframe::CreationContext<'_>,
        store: Option<Store>,
    ) -> DrawbarApp {
        // Without this every `Glyph` draws as egui's broken-image warning.
        crate::icon::install(&cc.egui_ctx);
        cc.egui_ctx.set_fonts(fonts());
        // Both themes are set up front, so a system switch between light and dark
        // mid-run uses this app's colors, not egui's defaults.
        cc.egui_ctx.set_visuals_of(egui::Theme::Dark, dark());
        cc.egui_ctx.set_visuals_of(egui::Theme::Light, light());
        // ⚠️ Both themes, not only the visible one: egui keeps a `Style` per theme, and
        // resolving a named text style that a theme lacks panics.
        cc.egui_ctx.all_styles_mut(metrics);
        passes(&cc.egui_ctx);
        let theme = cc
            .storage
            .and_then(|storage| storage.get_string(ThemeChoice::KEY))
            .map_or(ThemeChoice::default(), |text| ThemeChoice::read(&text));
        cc.egui_ctx.set_theme(theme.preference());
        let zoom = cc
            .storage
            .and_then(|storage| storage.get_string(Zoom::KEY))
            .map_or(Zoom::default(), |text| Zoom::read(&text));
        cc.egui_ctx.set_zoom_factor(zoom.factor());
        // egui's own keys step by a tenth and reset to 100%, off the steps drawbar offers.
        cc.egui_ctx
            .options_mut(|options| options.zoom_with_keyboard = false);
        let older = cc
            .storage
            .map_or(Found::Nothing, crate::store::older::found);
        let mut app = DrawbarApp {
            workspace: Workspace::new(cc.egui_ctx.clone()),
            device: Device::new(cc.egui_ctx.clone()),
            browser: Browser::default(),
            library: Library::default(),
            keyboard: Keyboard::default(),
            queue: Queue::default(),
            shell: Shell::default(),
            tabs: Tabs::default(),
            document: Document::default(),
            builds: crate::builds::Builds::default(),
            session_tabs: crate::sessions::SessionTabs::default(),
            log: Log::default(),
            theme,
            zoom,
            room: Room::of(&cc.egui_ctx),
            splash: crate::splash::Splash::new(&cc.egui_ctx),
            about: false,
            report: None,
            #[cfg(not(target_arch = "wasm32"))]
            crashes: crate::crash::Watch::installed(),
            platform: Platform::current(),
            chrome: crate::platform::Frame::of(Platform::current()),
            #[cfg(target_os = "macos")]
            menubar: None,
            #[cfg(target_os = "macos")]
            named: (
                crate::timeline::Aim::Undo(None),
                crate::timeline::Aim::Redo(None),
            ),
            store,
            timeline: Timeline::default(),
            undoing: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            recent: cc
                .storage
                .map(crate::libraries::Recent::restore)
                .unwrap_or_default(),
            #[cfg(not(target_arch = "wasm32"))]
            picker: crate::libraries::Picker::default(),
            #[cfg(target_arch = "wasm32")]
            libraries: crate::libraries::Libraries::default(),
            #[cfg(target_arch = "wasm32")]
            waiting: None,
            #[cfg(target_arch = "wasm32")]
            restoring: None,
            #[cfg(target_arch = "wasm32")]
            told_risk: false,
            older: None,
            synced: 0,
            synced_at: 0.0,
            picked: None,
            #[cfg(not(target_arch = "wasm32"))]
            dragged_at: None,
        };
        if let Some(storage) = cc.storage {
            app.shell.restore(storage);
            app.library.restore(storage);
            app.browser.folders.all_files =
                storage.get_string(crate::folders::ALL_FILES_KEY).as_deref() == Some("true");
        }
        match older {
            Found::Nothing => {}
            Found::Unknown => app.log.trouble(crate::store::older::UNKNOWN),
            Found::List(list) => {
                if list.unreadable > 0 {
                    app.log
                        .trouble(crate::store::older::unreadable(list.unreadable));
                }
                app.older = Some(list);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        app.opened();
        app.synced = app.workspace.revision();
        app
    }

    /// The app with the macOS menu bar installed and its window's title bar fitted to the
    /// top bar. Only the window's own app, never a test, may own the one menu bar the
    /// system has.
    #[cfg(target_os = "macos")]
    pub fn in_mac_window(mut self, cc: &eframe::CreationContext<'_>) -> DrawbarApp {
        match crate::menubar::MenuBar::install(&cc.egui_ctx) {
            Ok(bar) => self.menubar = Some(bar),
            Err(e) => {
                self.log.error(format!("the menu bar: {e}"));
                self.log.trouble("drawbar could not build its menu bar.");
            }
        }
        crate::platform::center_traffic_lights(cc);
        self
    }

    /// Run what was picked from the macOS menu bar, of what `admit` lets through.
    #[cfg(target_os = "macos")]
    fn menu_bar_picks(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        admit: fn(crate::menu::Command) -> bool,
        acts: &mut Vec<browser::Act>,
    ) {
        let Some(bar) = &self.menubar else {
            return;
        };
        let picked = bar.picked();
        // ⚠️ A pick from the menu bar is not an egui event, so nothing else asks for the
        // frame that shows what it did.
        if !picked.is_empty() {
            ctx.request_repaint();
        }
        let (undo, redo) = self.named;
        for command in picked.into_iter().filter(|command| admit(*command)) {
            match command {
                crate::menu::Command::Undo => self.undoing.push(undo),
                crate::menu::Command::Redo => self.undoing.push(redo),
                _ if self.may_run(ctx, command) => self.run(ctx, frame, command, acts),
                _ => {}
            }
        }
    }

    /// Bring the macOS menu bar's items up to date as the frame ends, and with them the
    /// steps its Undo and Redo name. A command `admit` drops is disabled.
    #[cfg(target_os = "macos")]
    fn show_menu_bar(&mut self, ctx: &egui::Context, admit: fn(crate::menu::Command) -> bool) {
        self.named = (self.timeline.aim_undo(), self.timeline.aim_redo());
        if let Some(mut bar) = self.menubar.take() {
            bar.refresh(|command| self.offer_admitted(ctx, command, admit));
            self.menubar = Some(bar);
        }
    }

    /// A screen too small for the shell: a browser tab of any size, or a window too small
    /// at this zoom.
    ///
    /// Only the notice and the window's frame draw, so no input reaches a shell with no
    /// room to lay out, and its state is untouched. Only the zoom and Quit still answer
    /// their keys and menu items.
    fn gated(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // A press in a frame not drawn is never seen, so the gesture it began must not
        // join the one before it.
        self.timeline.close();
        let admit = crate::menu::zooms_or_quits;
        let mut acts = Vec::new();
        #[cfg(target_os = "macos")]
        self.menu_bar_picks(ctx, frame, admit, &mut acts);
        self.shortcuts(ctx, frame, admit, &mut acts);
        let smaller = self.zoom.after(crate::zoom::Step::Out, self.room).ok();
        self.frame_alone(ctx);
        if let Some(zoom) = crate::shell::too_small_notice(ctx, smaller) {
            self.pick_zoom(ctx, frame, zoom);
        }
        #[cfg(target_os = "macos")]
        self.show_menu_bar(ctx, admit);
    }

    /// Copy anything dropped on the window into the library, in the folder it was dropped
    /// on, or hand it to the New dialog while one is open and it is a WAV. While the New ▸
    /// Piano from recordings… sheet is open, only WAVs, and on desktop folders of them, are
    /// taken, into the sheet. A library that cannot take a copy holds it in memory. A file drawbar does not open is refused.
    ///
    /// The native backend fills `path` and the web backend fills `bytes`, which in the
    /// browser only a drop the page did not catch carries.
    fn take_dropped_files(&mut self, ctx: &egui::Context) -> Vec<browser::Act> {
        #[cfg(not(target_arch = "wasm32"))]
        let at = self.dropped_at(ctx);
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let drafting = self.workspace.draft_mut().is_some();
        let sheet = self.workspace.piano_setup_mut().is_some();
        let takes = !drafting && !sheet && self.store.as_ref().is_some_and(Store::takes_files);
        let mut joining = Vec::new();
        let mut imports = Vec::new();
        let mut refused = Vec::new();
        let dropped = match sheet {
            true => {
                self.drop_piano_wavs(dropped);
                Vec::new()
            }
            false => dropped,
        };
        for file in dropped {
            let name = match (file.name.is_empty(), &file.path) {
                (false, _) => file.name.clone(),
                (true, Some(path)) => path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                (true, None) => "dropped".to_string(),
            };
            if !browser::comes_in(&name) {
                refused.push(name);
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let (true, Some(path)) = (takes, &file.path) {
                imports.push(browser::Act::Take {
                    from: path.clone(),
                    dir: self.browser.landing_dir(at),
                    name,
                });
                continue;
            }
            let bytes = match (&file.bytes, &file.path) {
                (Some(bytes), _) => Some(bytes.to_vec()),
                (None, Some(path)) => match std::fs::read(path) {
                    Ok(bytes) => Some(bytes),
                    Err(e) => {
                        self.log.error(format!("{name}: {e}"));
                        self.log.trouble(format!("Could not read {name}."));
                        None
                    }
                },
                (None, None) => {
                    self.log
                        .trouble(format!("{name} arrived with no contents."));
                    None
                }
            };
            let Some(bytes) = bytes else { continue };
            match drafting && crate::newproject::is_wav_name(&name) {
                true => joining.push((name, bytes)),
                false => imports.push(browser::Act::Import { name, bytes }),
            }
        }
        if let Some(draft) = self.workspace.draft_mut() {
            draft.add(joining);
        }
        #[cfg(target_arch = "wasm32")]
        {
            for (from, at) in crate::dropped::take() {
                let dir = self.browser.landing_dir(Some(at));
                imports.extend(self.take_in(from, dir, takes, &mut refused));
            }
            crate::dropped::catch(ctx, takes);
        }
        browser::refuse_unopened(&refused, &mut self.log);
        imports
    }

    /// Hand the WAVs in `dropped` to the open New ▸ Piano from recordings… sheet, and on
    /// desktop the WAVs directly in a dropped folder, read off the window's thread. Anything
    /// else is refused.
    fn drop_piano_wavs(&mut self, dropped: Vec<egui::DroppedFile>) {
        if dropped.is_empty() {
            return;
        }
        let mut wavs = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        let mut paths = Vec::new();
        let mut refused = Vec::new();
        for file in dropped {
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(path) = file.path {
                let wav = path
                    .file_name()
                    .is_some_and(|name| crate::newproject::is_wav_name(&name.to_string_lossy()));
                match path.is_dir() || wav {
                    true => paths.push(path),
                    false => refused.push(path.display().to_string()),
                }
                continue;
            }
            match (crate::newproject::is_wav_name(&file.name), file.bytes) {
                (true, Some(bytes)) => wavs.push((file.name, bytes.to_vec())),
                _ => refused.push(file.name),
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.workspace.drop_piano_wavs(paths);
        if let Some(setup) = self.workspace.piano_setup_mut() {
            setup.add(wavs);
        }
        if !refused.is_empty() {
            let quoted = crate::strings::quoted_some(&refused, 3);
            self.log.trouble(format!("{quoted}: not a WAV."));
        }
    }

    /// Where files dropped this frame landed: the pointer as last seen while they hovered,
    /// where the windowing reported it moving then.
    #[cfg(not(target_arch = "wasm32"))]
    fn dropped_at(&mut self, ctx: &egui::Context) -> Option<egui::Pos2> {
        let (hovering, dropped, moved) = ctx.input(|i| {
            let moved = i.raw.events.iter().rev().find_map(|event| match event {
                egui::Event::PointerMoved(at) => Some(*at),
                _ => None,
            });
            let hovering = !i.raw.hovered_files.is_empty();
            (hovering, !i.raw.dropped_files.is_empty(), moved)
        });
        if hovering {
            self.dragged_at = moved.or(self.dragged_at);
        }
        let at = self.dragged_at.filter(|_| dropped);
        if !hovering {
            self.dragged_at = None;
        }
        at
    }

    /// The files File ▸ Import… picked, copied into the top level of the library, or held
    /// in memory by a library that cannot take a copy.
    fn take_picked(&mut self) -> Vec<browser::Act> {
        let takes = self.store.as_ref().is_some_and(Store::takes_files);
        let picked = self.workspace.take_picked();
        let mut refused = Vec::new();
        let acts = picked
            .into_iter()
            .filter_map(|from| {
                self.take_in(from, crate::store::LibPath::root(), takes, &mut refused)
            })
            .collect();
        browser::refuse_unopened(&refused, &mut self.log);
        acts
    }

    /// Copy `from` into the folder `dir`, where the library `takes` a copy, and otherwise
    /// read it into memory. A file drawbar does not open joins `refused` instead.
    fn take_in(
        &mut self,
        from: crate::store::Outside,
        dir: crate::store::LibPath,
        takes: bool,
        refused: &mut Vec<String>,
    ) -> Option<browser::Act> {
        let name = crate::store::outside_name(&from);
        if !browser::comes_in(&name) {
            refused.push(name);
            return None;
        }
        if takes {
            return Some(browser::Act::Take { from, dir, name });
        }
        self.workspace.read_outside(name, from);
        None
    }

    /// Record what this frame's edits made of each document they changed, as steps Undo
    /// takes back, and let go of the steps Undo and Redo would take whose documents moved
    /// on.
    fn record(&mut self, ctx: &egui::Context, began: Option<egui::Id>) {
        let shown = self.timeline.shown();
        let documents = Editors {
            document: &mut self.document,
            workspace: &mut self.workspace,
            log: &mut self.log,
        };
        let notes = documents.workspace.take_notes();
        let changes = notes.into_iter().filter_map(|note| {
            let workspace = &*documents.workspace;
            let after = documents.document.working(workspace, note.id)?;
            let name = &workspace.get(note.id)?.name;
            let label = match note.revert {
                true => format!("Revert “{name}”"),
                false => format!("Edit “{name}”"),
            };
            Some(Change {
                id: note.id,
                label,
                before: note.before,
                after,
                revert: note.revert,
            })
        });
        let changes: Vec<_> = changes.collect();
        follow(&mut self.timeline, ctx, began, changes, &documents);
        if self.timeline.shown() != shown {
            ctx.request_repaint();
        }
    }

    /// Hold a send to the instrument until the library's files have been checked for
    /// changes made outside this app. The store lets it go once they have.
    fn hold_sends(&mut self, acts: Vec<browser::Act>) -> Vec<browser::Act> {
        let sending = acts.iter().any(|act| matches!(act, browser::Act::SyncAll));
        let Some(store) = self.store.as_mut().filter(|_| sending) else {
            return acts;
        };
        if !store.hold_send() {
            return acts;
        }
        acts.into_iter()
            .filter(|act| !matches!(act, browser::Act::SyncAll))
            .collect()
    }

    /// What changed in the running version. The web build shows the change list in the
    /// app, where it can fetch the notes; the native build opens the release page.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn whats_new(&mut self, ctx: &egui::Context) {
        self.splash.open_news(ctx);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn whats_new(&mut self, ctx: &egui::Context) {
        let page = crate::about::release_page(crate::sheet::VERSION);
        ctx.open_url(egui::OpenUrl::new_tab(page));
    }

    /// Bring the library level with the list from the frame that changed it; an idle
    /// egui window may not repaint. Files are written at once, and what was read is
    /// summarized at most every few seconds, because dragging changes the list every
    /// frame.
    fn keep_up(&mut self, ctx: &egui::Context) {
        /// The least time between full passes, in seconds.
        const EVERY: f64 = 2.0;

        let Some(store) = &mut self.store else {
            return;
        };
        if self.workspace.revision() == self.synced && !self.browser.folders.changed() {
            return;
        }
        let now = ctx.input(|i| i.time);
        let pass = match now - self.synced_at >= EVERY {
            true => Pass::Full,
            false => Pass::Files,
        };
        let before = self.workspace.revision();
        let synced = store.sync(&mut self.workspace, &mut self.browser, pass);
        // What the store changed as it synced, as a save it refused, shows in a frame.
        if self.workspace.revision() != before {
            ctx.request_repaint();
        }
        // A full pass that could not finish, as during a rescan, waits out the cadence too,
        // since each one summarizes every asset.
        if pass == Pass::Full {
            self.synced_at = now;
        }
        if synced && pass == Pass::Full {
            self.synced = self.workspace.revision();
            return;
        }
        // Nothing else may request a frame, and a full pass is still to run.
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

/// The store over the library at `root`, named for the browser unless it is the default
/// library.
fn library(ctx: &egui::Context, root: crate::store::Root) -> Store {
    #[cfg(not(target_arch = "wasm32"))]
    let name = crate::libraries::name(&root, crate::store::default_root().as_deref());
    #[cfg(target_arch = "wasm32")]
    let name = root.name();
    #[cfg(not(target_arch = "wasm32"))]
    let backend = {
        let local = crate::store::local_root(&root);
        crate::store::Backend::start(ctx, root, local)
    };
    #[cfg(target_arch = "wasm32")]
    let backend = crate::store::Backend::start(ctx, root);
    let store = Store::start(backend);
    #[cfg(not(target_arch = "wasm32"))]
    let store = store.shelving(crate::device::shelf());
    match name {
        Some(name) => store.named(name),
        None => store,
    }
}

impl DrawbarApp {
    /// Run the acts that pick or open a library, and pass the rest on.
    fn switch_libraries(
        &mut self,
        ctx: &egui::Context,
        acts: Vec<browser::Act>,
    ) -> Vec<browser::Act> {
        let mut rest = Vec::new();
        for act in acts {
            match act {
                #[cfg(not(target_arch = "wasm32"))]
                browser::Act::PickLibrary => self.picker.pick(ctx),
                #[cfg(not(target_arch = "wasm32"))]
                browser::Act::OpenLibrary(root) => self.open_library(ctx, root, false),
                #[cfg(not(target_arch = "wasm32"))]
                browser::Act::OpenLibraryDiscarding(root) => self.open_library(ctx, root, true),
                #[cfg(target_arch = "wasm32")]
                browser::Act::PickLibrary => self.libraries.pick(ctx),
                #[cfg(target_arch = "wasm32")]
                browser::Act::OpenLibrary(root) => self.libraries.allow(ctx, root),
                #[cfg(target_arch = "wasm32")]
                browser::Act::OpenLibraryDiscarding(root) => self.waiting = Some((root, true)),
                browser::Act::ReopenLibrary => self.reopen_library(ctx, false),
                browser::Act::ReopenLibraryDiscarding => self.reopen_library(ctx, true),
                act => rest.push(act),
            }
        }
        rest
    }

    /// Run what the user chose to do with the slots' former occupants interrupted writes
    /// left, and pass the rest on.
    fn rescue(&mut self, ctx: &egui::Context, acts: Vec<browser::Act>) -> Vec<browser::Act> {
        let mut rest = Vec::new();
        for act in acts {
            let act = match (act, self.store.as_mut()) {
                (browser::Act::Settle(orphan, how), Some(store)) => {
                    store.settle_unfinished(orphan, how);
                    continue;
                }
                (browser::Act::TakeKept { run, changes }, Some(store)) => {
                    store.take_kept(*run, changes);
                    continue;
                }
                (browser::Act::DismissKept(run), Some(store)) => {
                    store.dismiss_kept(*run);
                    continue;
                }
                (
                    browser::Act::Settle(..)
                    | browser::Act::TakeKept { .. }
                    | browser::Act::DismissKept(_),
                    None,
                ) => continue,
                (act, _) => act,
            };
            let browser::Act::Rescue(rescue, what) = act else {
                rest.push(act);
                continue;
            };
            let Some(store) = self.store.as_mut() else {
                continue;
            };
            let shown = store.rescue(rescue, what, &mut self.browser, &mut self.log);
            if let Some(url) = shown {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
        }
        rest
    }

    /// Open the library at `root` in place of the one open now.
    ///
    /// The open library is written first. Its assets then leave the window; the views of
    /// slots stay. Where the open library cannot keep something unsaved, it asks first
    /// unless `discard` says the user already agreed to lose it.
    ///
    /// ⚠️ On the desktop it waits for the library's saves in flight to land, as quitting
    /// does. The browser cannot wait, so there it is called once [`Store::settled`].
    pub(crate) fn open_library(
        &mut self,
        ctx: &egui::Context,
        root: crate::store::Root,
        discard: bool,
    ) {
        if self
            .store
            .as_ref()
            .is_some_and(|store| *store.root() == root)
        {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(why) = crate::store::openable(&root, crate::store::default_root().as_deref()) {
            self.log.trouble(why);
            return;
        }
        let unkept = self
            .store
            .as_ref()
            .map(|store| store.unkept(&self.workspace))
            .unwrap_or_default();
        if !discard && !unkept.is_empty() {
            self.browser.ask_leave(&unkept, root);
            return;
        }
        self.switch_library(ctx, root);
    }

    /// Let the open library go and open the one at `root`, which may be the same one.
    fn switch_library(&mut self, ctx: &egui::Context, root: crate::store::Root) {
        self.let_library_go();
        self.store = Some(library(ctx, root));
        self.opened();
        self.synced = self.workspace.revision();
    }

    /// Let the open library go, and its assets leave the window.
    fn let_library_go(&mut self) {
        if let Some(store) = self.store.take() {
            let written = store.hand_over(
                &mut self.workspace,
                &mut self.browser,
                &self.queue,
                &mut self.timeline,
                &mut self.log,
            );
            for written in written {
                self.session_tabs.written(&written, &self.workspace);
            }
        }
        self.timeline.forget_library();
        let gone = self.workspace.close_library();
        let unqueued = gone.iter().filter(|id| self.queue.holds(**id)).count();
        for id in gone {
            self.queue.forget(id);
            self.document.forget(id);
        }
        if unqueued > 0 {
            self.log
                .say(format!("{unqueued} left out of Sync with their library."));
        }
        self.browser.leave_library();
        self.shell.filter.keep_tags(&self.browser.tags);
        let (folders, sessions) = (&self.browser.folders, &self.browser.sessions);
        self.tabs.prune(&self.workspace, folders, sessions);
    }

    /// Let go of the library open now and open it again, asking first, as
    /// [`DrawbarApp::open_library`] does, unless `discard` says the user already agreed
    /// to lose what it cannot keep.
    fn reopen_library(&mut self, ctx: &egui::Context, discard: bool) {
        let Some(store) = &self.store else {
            return;
        };
        let unkept = store.unkept(&self.workspace);
        if !discard && !unkept.is_empty() {
            self.browser.ask_reopen(&unkept);
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let root = store.root().to_path_buf();
        #[cfg(target_arch = "wasm32")]
        let root = store.root().clone();
        self.switch_library(ctx, root);
    }

    /// Let go of the list an older drawbar kept, leaving its keys as they are, once the
    /// library holds it durably, or at once where it holds nothing to take in.
    fn let_older_go(&mut self, storage: &mut dyn eframe::Storage) {
        let Some(list) = &self.older else {
            return;
        };
        let store = self.store.as_ref();
        let kept = |store: &Store| store.handed_over(&list.hash, &self.workspace);
        if list.is_empty() || store.is_some_and(kept) {
            crate::store::older::let_go(storage, &list.hash);
            self.older = None;
        }
    }

    /// Let go of a library drawbar can no longer reach: one whose thread or worker
    /// stopped, so that opening it again starts a fresh one, or in the browser a picked
    /// folder the browser no longer lets it into, which the private library stands in
    /// for until the user chooses the folder again.
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_variables))]
    fn let_lost_library_go(&mut self, ctx: &egui::Context) {
        let Some(store) = &self.store else {
            return;
        };
        match store.stopped() {
            Some(why) => {
                self.log.trouble(format!(
                    "The library was closed, since {why}. Open it again from File ▸ {}.",
                    crate::menu::RECENT
                ));
                self.let_library_go();
                self.opened();
            }
            #[cfg(target_arch = "wasm32")]
            None => self.let_denied_library_go(ctx),
            #[cfg(not(target_arch = "wasm32"))]
            None => {}
        }
    }

    /// Let go of a picked folder the browser no longer lets the page into.
    #[cfg(target_arch = "wasm32")]
    fn let_denied_library_go(&mut self, ctx: &egui::Context) {
        let Some(store) = &self.store else {
            return;
        };
        if !store.denied() {
            return;
        }
        let name = store.root().name().unwrap_or_default();
        self.log.trouble(format!(
            "This browser no longer lets drawbar into {name}, so it was closed. Choose it \
             in File ▸ {} to open it again. Until then the library is {}.",
            crate::menu::RECENT,
            crate::libraries::THIS_COMPUTER
        ));
        self.switch_library(ctx, crate::store::Root::Private);
    }

    /// Offer the report of a crash, last time or just now, while no report sheet is open.
    #[cfg(not(target_arch = "wasm32"))]
    fn offer_crash(&mut self) {
        self.crashes.share(&self.log);
        if let Some(report) = &self.report {
            if !report.carries_crash() {
                self.crashes.forget();
            }
            return;
        }
        let Some(crash) = self.crashes.due() else {
            return;
        };
        if self.crashes.news() {
            self.log.trouble(CRASHED);
        }
        let report =
            crate::report::Report::problem(&self.device, &self.workspace, self.store.as_ref());
        self.report = Some(report.with_crash(crash));
    }

    /// Put the library just opened first among the recent ones.
    #[cfg(not(target_arch = "wasm32"))]
    fn opened(&mut self) {
        let default = crate::store::default_root();
        let open = self.store.as_ref().map(|store| store.root().to_path_buf());
        if let Some(open) = &open {
            self.recent.opened(open);
        }
        self.browser.folders.libraries = self.recent.offered(default.as_deref(), open.as_deref());
    }

    /// Whether the recent libraries hold one [`Self::forget_recent`] would forget.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn recent_to_forget(&self) -> bool {
        let default = crate::store::default_root();
        let open = self.store.as_ref().map(|store| store.root().to_path_buf());
        self.recent
            .holds_others(open.as_deref(), default.as_deref())
    }

    /// Forget every recent library but the open one. Each folder stays where it is.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn forget_recent(&mut self) {
        let open = self.store.as_ref().map(|store| store.root().to_path_buf());
        self.recent.keep_only(open.as_deref());
        self.opened();
    }

    /// Put the library just opened first among the recent ones.
    #[cfg(target_arch = "wasm32")]
    fn opened(&mut self) {
        let open = self.store.as_ref().map(|store| store.root().clone());
        if let Some(open) = &open {
            self.libraries.opened(open);
        }
        self.browser.folders.libraries = self.libraries.offered(open.as_ref());
    }

    /// Fold in what the browser answered about libraries, and open the one waiting once
    /// the open library has no answer outstanding.
    #[cfg(target_arch = "wasm32")]
    fn follow_libraries(&mut self, ctx: &egui::Context) {
        use crate::libraries::Heard;
        use crate::store::Root;

        while let Some(heard) = self.libraries.heard() {
            match heard {
                Heard::Restored { recent, permitted } => {
                    self.libraries.restored(recent);
                    let last = self.libraries.last().cloned();
                    let (root, denied) = match last {
                        Some(last @ Root::Picked(_)) if !permitted => (Root::Private, Some(last)),
                        last => (last.unwrap_or(Root::Private), None),
                    };
                    self.store = Some(library(ctx, root));
                    self.timeline.forget_library();
                    self.opened();
                    if let Some(denied) = denied {
                        let name = denied.name().unwrap_or_default();
                        self.log.say(format!(
                            "{name} opens again once you let this browser into it: choose it \
                             in File ▸ {}. Until then the library is {}.",
                            crate::menu::RECENT,
                            crate::libraries::THIS_COMPUTER
                        ));
                    }
                }
                Heard::Open(root) => self.waiting = Some((root, false)),
                Heard::Copy(from) => self.restoring = Some(from),
                Heard::Trouble(why) => self.log.trouble(why),
            }
        }
        if self.waiting.is_none() && self.restoring.is_none() {
            return;
        }
        let settled = match &mut self.store {
            Some(store) => store.settled(&mut self.workspace, &mut self.browser),
            None => true,
        };
        if !settled {
            return;
        }
        if let Some(from) = self.restoring.take() {
            self.restore_library(ctx, from);
        }
        if let Some((root, discard)) = self.waiting.take() {
            self.open_library(ctx, root, discard);
        }
    }

    /// Pick a copy of a library to open into the browser's own, which must hold no
    /// files.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn open_copy(&mut self, ctx: &egui::Context) {
        if let Some(why) = self.copy_refused() {
            return self.log.say(why);
        }
        self.libraries.pick_copy(ctx);
    }

    /// Why a copy cannot open into the browser's library now, or `None` when it can: it
    /// holds no file, hidden ones included, or a copy it was opening stopped partway.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn copy_refused(&self) -> Option<&'static str> {
        if self.store.as_ref().is_some_and(Store::opening_copy) {
            return None;
        }
        let folders = &self.browser.folders;
        let files = folders.count(None, &self.workspace) > 0;
        match (files, folders.others.is_empty()) {
            (true, _) => Some("drawbar imports a library only into an empty one, and this one holds files."),
            (false, false) => {
                Some("drawbar imports a library only into an empty one, and this one holds hidden files.")
            }
            (false, true) => None,
        }
    }

    /// Let the library go, and open the copy `from` into the browser's own library,
    /// which then opens.
    #[cfg(target_arch = "wasm32")]
    fn restore_library(&mut self, ctx: &egui::Context, from: crate::store::Outside) {
        self.let_library_go();
        let backend = crate::store::Backend::start(ctx, crate::store::Root::Private);
        self.store = Some(Store::restore(backend, from));
        self.opened();
        self.synced = self.workspace.revision();
    }

    /// Tell the user once a run what may delete the library, where it is the
    /// browser's own and something may.
    #[cfg(target_arch = "wasm32")]
    fn tell_risk(&mut self) {
        use crate::store::Risk;

        let risk = self.store.as_ref().and_then(Store::risk);
        let Some(risk) = risk.filter(|_| !self.told_risk) else {
            return;
        };
        self.told_risk = true;
        let what = match risk {
            Risk::Unvisited => {
                "This browser deletes it after seven days of use without a visit to \
                 drawbar."
            }
            Risk::Pressure => "This browser may clear it when space runs low.",
        };
        let elsewhere = match crate::libraries::picking() {
            crate::libraries::Picking::On => format!(
                " File ▸ {} keeps it in a folder on this computer instead.",
                crate::menu::OPEN_FOLDER
            ),
            _ => String::new(),
        };
        self.log.say(format!(
            "The library is kept only in this browser's storage. {what} Keep a copy with \
             File ▸ {}.{elsewhere}",
            crate::menu::EXPORT_LIBRARY
        ));
    }
}

impl eframe::App for DrawbarApp {
    /// How long a change may sit unwritten.
    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }

    /// eframe calls this on a timer and at exit, so edits are kept without an explicit
    /// save.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(store) = &mut self.store {
            if store.sync(&mut self.workspace, &mut self.browser, Pass::Full) {
                self.synced = self.workspace.revision();
            }
        }
        storage.set_string(ThemeChoice::KEY, self.theme.stored().to_string());
        storage.set_string(Zoom::KEY, self.zoom.percent().to_string());
        #[cfg(not(target_arch = "wasm32"))]
        self.recent.keep(storage);
        storage.set_string(
            crate::folders::ALL_FILES_KEY,
            self.browser.folders.all_files.to_string(),
        );
        // Unlike the theme, these are not written from the frame that changed them: a
        // divider moves on every frame of a drag, and each write rewrites the whole
        // store.
        self.shell.keep(storage);
        self.library.keep(storage);
    }

    /// eframe calls this once at exit, after `save`.
    #[cfg(not(target_arch = "wasm32"))]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.device.release();
        if let Some(store) = &mut self.store {
            store.close(
                &mut self.workspace,
                &mut self.browser,
                &self.queue,
                &mut self.timeline,
                &mut self.log,
            );
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let began = ctx.memory(|memory| memory.focused());
        self.room = Room::of(ctx);
        #[cfg(target_arch = "wasm32")]
        crate::telemetry::visit(
            !crate::shell::too_small(ctx.screen_rect().size()),
            self.device.usb(),
        );
        if crate::shell::too_small(ctx.screen_rect().size()) {
            self.gated(ctx, frame);
            return;
        }
        self.log.tick(ctx);
        // A pass drawn again is the same frame, and the library is polled once a frame.
        let polled = match ctx.current_pass_index() {
            0 => self.workspace.poll(&mut self.log),
            _ => Vec::new(),
        };
        let mut arrived: Vec<browser::Act> = polled
            .into_iter()
            .map(|(name, bytes)| browser::Act::Import { name, bytes })
            .collect();
        // What is open is needed whatever is drawn, so the library keeps it. The first
        // of what is picked is asked for once each time the selection changes: an act on
        // the rest reads what it needs.
        for id in self.tabs.documents() {
            self.workspace.hurry(id);
        }
        self.document.keep_wavs(self.tabs.documents());
        let picked = self.browser.picked();
        if self.picked != Some(picked.revision()) {
            self.picked = Some(picked.revision());
            let locals = picked.items().filter_map(browser::Item::local);
            self.workspace.select(locals.take(crate::inspector::MANY));
        }
        let mut storage = frame.storage_mut();
        let released = match &mut self.store {
            Some(store) => {
                #[cfg(target_arch = "wasm32")]
                let here = crate::presence::here(ctx);
                #[cfg(not(target_arch = "wasm32"))]
                let here = ctx.input(|input| input.focused);
                store.focus(here);
                let released = store.poll(
                    &mut self.workspace,
                    &mut self.browser,
                    &self.queue,
                    &mut self.timeline,
                    &mut self.log,
                );
                self.shell.filter.keep_tags(&self.browser.tags);
                let left = store.take_left().into_iter();
                arrived.extend(left.map(browser::Act::Remove));
                for id in store.take_let_go() {
                    self.document.let_go(id, &self.workspace);
                }
                for written in store.take_written() {
                    self.session_tabs.written(&written, &self.workspace);
                }
                if let Some(list) = &self.older {
                    let (workspace, browser) = (&mut self.workspace, &mut self.browser);
                    let storage = storage.as_deref_mut();
                    store.take_in(list, storage, workspace, browser, &mut self.log);
                }
                released
            }
            None => false,
        };
        self.let_lost_library_go(ctx);
        if let Some(storage) = storage {
            self.let_older_go(storage);
        }
        self.device.poll(
            &mut self.log,
            &mut self.workspace,
            &mut self.tabs,
            &mut self.queue,
        );
        let kept = self.device.take_kept();
        match &mut self.store {
            Some(store) => {
                store.attached(self.device.state.card().map(DeviceCard::instrument));
                if !kept.is_empty() {
                    store.rescue_due();
                }
                if self.device.state.in_flight.is_none() {
                    store.look_for_rescues(&mut self.workspace, &mut self.browser, &mut self.log);
                }
            }
            None => {
                for at in kept {
                    self.log.trouble(format!(
                        "{} may be empty. What was in it is kept on this computer, and goes \
                         into the library drawbar opens next.",
                        crate::strings::shown(at)
                    ));
                }
            }
        }
        let (folders, sessions) = (&self.browser.folders, &self.browser.sessions);
        self.tabs.prune(&self.workspace, folders, sessions);
        let kept = self
            .workspace
            .close_views(|id| self.tabs.holds(id), &self.queue, &mut self.log);
        for id in kept {
            crate::device::link_kept(&self.device.state, &mut self.workspace, id);
        }
        arrived.extend(self.take_dropped_files(ctx));
        arrived.extend(self.take_picked());
        if self.device.take_failed() && self.workspace.give_up_bundle() {
            self.log
                .trouble("The bundle was not written: the instrument did not finish a read.");
        }
        if let Some((request, slots)) = self.device.take_gathered() {
            self.workspace.bundle_gathered(request, slots);
        }
        if let Some((ids, gathered)) = self.workspace.bundle_ready() {
            let slots = Vec::new();
            let reading = Vec::new();
            arrived.push(browser::Act::ExportBundle {
                ids,
                slots,
                reading,
                gathered,
            });
        }
        let fetched = self.device.take_fetched();
        arrived.extend(fetched.into_iter().map(browser::Act::Arrive));
        let unbundled = self.workspace.take_unbundled();
        arrived.extend(unbundled.into_iter().map(browser::Act::Unpack));
        self.browser.forget_targets();
        #[cfg(not(target_arch = "wasm32"))]
        arrived.extend(self.picker.picked().map(browser::Act::OpenLibrary));
        #[cfg(target_arch = "wasm32")]
        {
            self.follow_libraries(ctx);
            self.tell_risk();
        }
        if released {
            arrived.push(browser::Act::SyncAll);
        }
        let adding =
            self.workspace.draft_mut().is_some() || self.workspace.piano_setup_mut().is_some();
        drop_hint(ctx, adding);
        // Drawn before anything else this frame: it is a modal over the whole window.
        if let Some(made) = crate::newproject::dialog(
            ctx,
            &mut self.workspace,
            &mut self.browser.folders,
            &mut self.log,
        ) {
            self.tabs.open(made);
        }
        let detecting: Vec<crate::store::LibPath> = (self.session_tabs.detecting())
            .filter_map(|folder| self.browser.folders.path_of(folder).cloned())
            .collect();
        let held: Vec<(crate::store::LibPath, bool)> = (self.session_tabs.held_decays())
            .filter_map(|(folder, on)| Some((self.browser.folders.path_of(folder)?.clone(), on)))
            .collect();
        let built = crate::pianobuild::dialog(
            ctx,
            &mut self.workspace,
            &self.browser.sessions,
            &detecting,
            &held,
            &mut self.log,
        );
        if let Some(built) = built {
            self.tabs.open(built);
        }
        if let Some(folder) = crate::newpiano::dialog(
            ctx,
            &mut self.workspace,
            &mut self.browser.folders,
            &mut self.log,
        ) {
            // The folder is the session: it opens as its tab, on its first WAV, and the
            // browser, where it is open, goes to it.
            if self.shell.browser_open {
                self.browser.go_to_folder(folder);
            }
            let first = (self.browser.folders.path_of(folder)).and_then(|dir| {
                crate::sessions::first_in(dir, &self.workspace, &self.browser.sessions)
            });
            if let Some(first) = first {
                self.tabs.open_session(folder, first);
            }
        }
        crate::sessions::open_waiting(
            &mut self.tabs,
            &self.workspace,
            &self.browser.folders,
            &self.browser.sessions,
            &mut self.log,
            ctx,
        );
        let asked = self.splash.show(ctx, crate::splash::Usb::of(&self.device));
        if crate::about::dialog(ctx, &mut self.about) {
            self.report = Some(crate::report::Report::problem(
                &self.device,
                &self.workspace,
                self.store.as_ref(),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.offer_crash();
        crate::report::dialog(ctx, &mut self.report, &self.log);
        #[cfg(not(target_arch = "wasm32"))]
        if self.report.is_none() {
            self.crashes.settle();
        }

        // Before the panels, so an editor open this frame still has focus when Escape is
        // handled. A hit's or a tab's name being typed takes Escape for itself, and so does
        // an overlay: the activity log, the zoom popover, or any modal up last frame, which
        // an Escape this frame has already closed.
        let naming = self.tabs.naming()
            || (self.tabs.active()).is_some_and(|id| self.document.names_hit(id));
        let overlaid = crate::menu::covered(ctx) || self.shell.log_open || self.shell.zoom_open;
        if !overlaid && !naming {
            self.browser.let_go(ctx);
        }

        // Outside in: each panel claims its space from what the earlier ones left.
        let mut acts = self
            .document
            .released(ctx, &mut self.workspace, &mut self.log);
        acts.extend(arrived);
        acts.extend(asked);
        // A library still being listed may hold a demo it has not listed yet.
        if !self.store.as_ref().is_some_and(Store::listing) {
            acts.extend(self.workspace.take_demos().map(browser::Act::Demos));
        }
        let admit: fn(crate::menu::Command) -> bool = |_| true;
        #[cfg(target_os = "macos")]
        self.menu_bar_picks(ctx, frame, admit, &mut acts);
        self.shortcuts(ctx, frame, admit, &mut acts);
        self.browser.dialog(ctx, &mut acts);
        self.changing(ctx);
        self.backdrop(ctx);
        self.top_bar(ctx, frame, &mut acts);
        self.status_line(ctx, &mut acts);
        self.browser_card(ctx, &mut acts);
        self.inspector_cards(ctx, &mut acts);
        self.center(ctx, &mut acts);
        if self.shell.log_open {
            self.shell.log_open =
                self.log
                    .popover(ctx, &mut self.shell.log_problems, self.shell.status_rect);
        }
        if self.shell.zoom_open {
            self.shell.zoom_open = self.zoom_popover(ctx, frame);
        }
        self.asks(ctx, &mut acts);

        // ⚠️ Between the panels and the acts they requested: a piano library's plan is
        // not in its bytes yet, and any act that would carry those bytes waits here until
        // it is.
        let sync = crate::bring::writes(&self.device);
        let acts = self
            .document
            .settle(ctx, acts, &mut self.workspace, &sync, &mut self.log);
        let acts = match released {
            true => acts,
            false => self.hold_sends(acts),
        };
        let acts = self.switch_libraries(ctx, acts);
        let acts = self.rescue(ctx, acts);
        browser::apply(
            &mut self.browser,
            &mut self.shell,
            acts,
            &mut self.workspace,
            &mut self.device,
            &mut self.tabs,
            &mut self.queue,
            &mut self.builds,
            &mut self.log,
        );
        let held = self.store.as_ref().is_some_and(Store::holds_send);
        crate::bring::let_go(&mut self.device, held || self.document.holds_sync());
        self.builds.poll(
            &mut self.workspace,
            &self.browser.folders,
            &mut self.tabs,
            &mut self.log,
        );
        self.record(ctx, began);
        self.undo_asked(ctx);
        #[cfg(target_os = "macos")]
        self.show_menu_bar(ctx, admit);
        self.device
            .keep_occupants_in(self.store.as_ref().and_then(Store::tmp));
        // Last, so a command the user just requested takes the protocol's single slot
        // ahead of the background tree read.
        self.device.pump();

        self.keep_up(ctx);
        #[cfg(target_arch = "wasm32")]
        crate::closing::ask_while(self.leaving_loses());
    }
}

impl DrawbarApp {
    /// Whether the page going away now would lose something: an edit the library has not
    /// kept, a write to the instrument or a read the user asked for, cut short, or the WAVs
    /// picked for an open New sheet.
    #[cfg(any(test, target_arch = "wasm32"))]
    fn leaving_loses(&self) -> bool {
        let store = self.store.as_ref();
        store.is_some_and(|store| store.losing(&self.workspace, &self.browser))
            || self.device.must_finish()
            || self.workspace.holds_picked_wavs()
    }

    /// The Sync sheet, and an Undo pressed in the activity log.
    fn asks(&mut self, ctx: &egui::Context, acts: &mut Vec<browser::Act>) {
        let sync = self
            .library
            .synced(&self.workspace, &self.device, &self.queue);
        let (device, workspace, log) = (&mut self.device, &mut self.workspace, &mut self.log);
        crate::queue::sheet(ctx, device, (&self.queue, &sync), workspace, acts);
        crate::bring::show_picked(device, &sync, log);
        log.undo_pressed(workspace);
    }

    /// The row of tabs between the two panel toggles, and the front tab's view in the
    /// document card under it.
    fn center(&mut self, ctx: &egui::Context, acts: &mut Vec<browser::Act>) {
        let gutter = crate::panel::GUTTER as i8;
        let margin = egui::Margin {
            left: gutter,
            right: gutter,
            top: 0,
            bottom: gutter,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.inner_margin(margin))
            .show(ctx, |ui| {
                let front = self.tabs.active();
                let empty = self.browser.picked().items().next().is_none();
                if self
                    .shell
                    .browsing
                    .is_some_and(|over| Some(over) != front || empty || pressed_inside(ui))
                {
                    self.shell.browsing = None;
                    // ⚠️ The inspector is drawn before the center, so it follows a press
                    // here only in a frame of its own.
                    ui.ctx().request_repaint();
                }
                self.tab_row(ui, acts);
                self.session_tabs.keep(self.tabs.sessions());
                self.close_session(ui.ctx(), acts);
                let rect = ui.available_rect_before_wrap();
                let mut inside = crate::shell::card(ui, rect);
                let ui_ = &mut inside;
                match self.tabs.showing() {
                    Spot::Library => {
                        self.document.leave();
                        acts.extend(self.library.ui(
                            ui_,
                            &mut self.browser,
                            &self.workspace,
                            &self.device,
                            &self.queue,
                            &self.shell,
                        ));
                    }
                    Spot::Keyboard => {
                        self.document.leave();
                        acts.extend(self.keyboard.ui(
                            ui_,
                            &mut self.browser,
                            &self.workspace,
                            &self.device,
                            &self.queue,
                            &self.tabs,
                        ));
                    }
                    Spot::Document(id) => self.open_document(ui_, id, acts),
                    Spot::Session { folder, picked } => self.session_tab(ui_, folder, picked, acts),
                }
                crate::shell::round_off(ui, rect);
            });
    }

    /// A session tab: the session's row and overview over the picked WAV's hit editor, a
    /// few points in from the card's edge so nothing drawn at a lane's start is cut off.
    fn session_tab(
        &mut self,
        ui: &mut egui::Ui,
        folder: u64,
        picked: u64,
        acts: &mut Vec<browser::Act>,
    ) {
        let margin = egui::Margin {
            left: SESSION_INSET,
            right: 0,
            top: 0,
            bottom: 0,
        };
        egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
            let folders = &self.browser.folders;
            let chosen = self.session_tabs.ui(
                ui,
                folder,
                picked,
                self.document.hit_of(picked),
                &mut self.workspace,
                folders,
                &self.browser.sessions,
                acts,
            );
            if let Some(store) = self.store.as_mut() {
                for (folder, writer, takes) in self.session_tabs.take_writes() {
                    let wavs = takes.iter().map(|(id, _)| *id).collect();
                    let log = &mut self.log;
                    let ticket = store.write_takes(takes, Some(writer), &self.workspace, log);
                    self.session_tabs.sent(folder, ticket, wavs);
                }
            }
            if let Some((wav, pick)) = chosen {
                self.tabs.open_session(folder, wav);
                self.document.pick(wav, pick);
                ui.ctx().request_repaint();
            }
            ui.separator();
            self.document.in_session = true;
            self.document.taken = self.session_tabs.taken(folder, picked);
            self.document.decays = self.session_tabs.decays(folder);
            self.document.releases = self.session_tabs.releases(folder, picked);
            self.document.release_unders = self.session_tabs.release_unders(folder);
            self.open_document(ui, picked, acts);
            self.document.in_session = false;
            self.document.taken.clear();
            self.document.decays = None;
            self.document.releases.clear();
            self.document.release_unders.clear();
            if let Some(forward) = self.document.take_step() {
                if let Some(wav) = self.session_tabs.beside(folder, picked, forward) {
                    let pick = match forward {
                        true => crate::document::overview::Pick::First,
                        false => crate::document::overview::Pick::Last,
                    };
                    self.tabs.open_session(folder, wav);
                    self.document.pick(wav, pick);
                    ui.ctx().request_repaint();
                }
            }
        });
    }

    /// Close the session tab the user is closing: at once where none of its WAVs holds an
    /// unsaved edit, and otherwise once asked whether to save or discard them all.
    fn close_session(&mut self, ctx: &egui::Context, acts: &mut Vec<browser::Act>) {
        let Some(folder) = self.tabs.closing else {
            return;
        };
        let folders = &self.browser.folders;
        let unsaved =
            crate::sessions::unsaved_in(folder, &self.workspace, folders, &self.browser.sessions);
        let answer = match unsaved.is_empty() {
            true => Some(crate::sessions::Closing::DiscardAll),
            false => {
                let name = folders
                    .path_of(folder)
                    .map_or("", |dir| dir.leaf())
                    .to_string();
                crate::sessions::ask_close(ctx, &name, unsaved.len())
            }
        };
        let Some(answer) = answer else {
            return;
        };
        self.tabs.closing = None;
        let each: fn(u64) -> browser::Act = match answer {
            crate::sessions::Closing::SaveAll => browser::Act::SaveDoc,
            crate::sessions::Closing::DiscardAll => browser::Act::Revert,
            crate::sessions::Closing::Cancel => return,
        };
        acts.extend(unsaved.into_iter().map(each));
        self.tabs.close_session(folder);
    }

    /// The browser's toggle, the tabs, and the inspector's toggle, across the top of the
    /// center.
    fn tab_row(&mut self, ui: &mut egui::Ui, acts: &mut Vec<browser::Act>) {
        let row = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), crate::tabs::HEIGHT),
        );
        let along = |ui: &mut egui::Ui, layout| {
            ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout))
        };
        let mut start = along(ui, egui::Layout::left_to_right(egui::Align::Center));
        self.panel_toggle(&mut start, Dock::Browser, acts);
        let mut end = along(ui, egui::Layout::right_to_left(egui::Align::Center));
        self.panel_toggle(&mut end, Dock::Inspector, acts);
        let strip = egui::Rect::from_min_max(
            egui::pos2(start.min_rect().right() + 4.0, row.top()),
            egui::pos2(end.min_rect().left() - 4.0, row.bottom()),
        );
        let mut tabs = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(strip)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let followed = self.described() == self.tabs.active();
        self.tabs.ui(
            &mut tabs,
            &self.workspace,
            &self.browser.folders,
            followed,
            acts,
        );
        ui.advance_cursor_after_rect(row);
    }

    /// A document owns its own room: the header is full bleed and the body inside it
    /// keeps the margin.
    fn open_document(&mut self, ui: &mut egui::Ui, id: u64, acts: &mut Vec<browser::Act>) {
        let sync = self
            .library
            .synced(&self.workspace, &self.device, &self.queue);
        let around = crate::document::Around {
            queue: &self.queue,
            sync: &sync,
            builds: &self.builds,
            folders: &self.browser.folders,
        };
        let wants = self.document.ui(
            ui,
            id,
            &mut self.workspace,
            &mut self.device,
            &mut self.log,
            &around,
        );
        if let Some((class, at)) = wants.load {
            acts.push(browser::Act::LoadOnInstrument { class, at });
        }
        if wants.pick {
            acts.push(browser::Act::SendTo(id));
        }
        if wants.save {
            acts.push(browser::Act::SaveDoc(id));
        }
        if wants.keep {
            acts.push(browser::Act::Keep(id));
        }
        if wants.build {
            acts.push(browser::Act::Build(id));
        }
        if wants.sync {
            acts.push(browser::Act::Sync(Some(id)));
        }
        if let Some(item) = wants.open {
            acts.push(browser::Act::Open(item));
        }
        if let Some(name) = wants.rename {
            acts.push(browser::Act::RenameLocal { id, name });
        }
    }
}

/// What one frame made of what an editor holds of a document.
struct Change {
    id: u64,
    label: String,
    before: Working,
    after: Working,
    revert: bool,
}

/// Record `changes`, the frame's, under the gesture they belong to, and settle the
/// timeline as the frame ends. `began` is the widget that had focus as the frame began.
///
/// A press ends the step before it. A change in its frame, or in the frame focus leaves a
/// widget, where that widget had focus as the frame began, is the widget committing: it
/// joins the widget's step, which then closes. That holds even for another control's
/// change, as a slider's jump, since a document is noted once a frame. Otherwise the
/// change begins the step the press goes on with. A revert is a step of its own.
fn follow(
    timeline: &mut Timeline,
    ctx: &egui::Context,
    began: Option<egui::Id>,
    changes: Vec<Change>,
    documents: &impl crate::timeline::Documents,
) {
    let gesture = gesture(ctx);
    let pressed = ctx.input(|i| i.pointer.any_pressed());
    let left = |began: &egui::Id| pressed || gesture != Gesture::Focused(*began);
    let committed = began.filter(left).map(Gesture::Focused);
    if pressed && committed.is_none() {
        timeline.close();
    }
    for change in changes {
        let made = match change.revert {
            true => Gesture::Over,
            false => committed.unwrap_or(gesture),
        };
        timeline.record(change.id, change.label, change.before, change.after, made);
    }
    if committed.is_some() {
        timeline.close();
    }
    timeline.settle(gesture, documents);
}

/// The gesture going on as a frame ends.
fn gesture(ctx: &egui::Context) -> Gesture {
    if let Some(id) = ctx.memory(|memory| memory.focused()) {
        return Gesture::Focused(id);
    }
    let pointer = |i: &egui::InputState| i.pointer.any_down() || i.pointer.any_released();
    match ctx.input(pointer) {
        true => Gesture::Dragging,
        false => Gesture::Over,
    }
}

/// Dim the window while files hover, so a drop has somewhere it visibly lands: into an
/// open dialog's WAVs when `adding`, else into the library.
fn drop_hint(ctx: &egui::Context, adding: bool) {
    if ctx.input(|i| i.raw.hovered_files.is_empty()) {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("drop_hint"),
    ));
    let screen = ctx.screen_rect();
    painter.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(180));
    painter.text(
        screen.center(),
        egui::Align2::CENTER_CENTER,
        match adding {
            true => "Drop to add",
            false => "Drop to open",
        },
        egui::FontId::proportional(28.0),
        egui::Color32::WHITE,
    );
}

/// The dark theme, like the instrument panel, with accent colors reserved for status.
fn dark() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = rgb(0x18191c);
    visuals.window_fill = rgb(0x1f2024);
    visuals.faint_bg_color = rgb(0x26272b);
    visuals.extreme_bg_color = rgb(0x121316);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = rgb(0x1d1e21);
    widgets.noninteractive.bg_stroke.color = rgb(0x2c2d31);
    // ⚠️ Both slots use the body text color: `Visuals::text_color` returns
    // `noninteractive`, so a painted row and a button would otherwise differ. The quieter
    // caption color is `caption`.
    widgets.noninteractive.fg_stroke.color = egui::Color32::from_gray(0xc8);
    widgets.inactive.fg_stroke.color = egui::Color32::from_gray(0xc8);
    fill(&mut widgets.inactive, rgb(0x2b2c30));
    fill(&mut widgets.hovered, rgb(0x35363b));
    widgets.hovered.bg_stroke.color = rgb(0x4d4e54);
    widgets.hovered.fg_stroke.color = rgb(0xf2f2f4);
    fill(&mut widgets.active, rgb(0x3d3e44));
    widgets.active.bg_stroke.color = rgb(0x6a6b72);
    widgets.active.fg_stroke.color = rgb(0xf6f6f7);
    fill(&mut widgets.open, rgb(0x2a2b2f));
    widgets.open.bg_stroke.color = rgb(0x36373c);
    widgets.open.fg_stroke.color = rgb(0xd6d7db);
    visuals.selection.bg_fill = rgb(0x4b2420);
    // ⚠️ This also colors drop targets and focused knobs; inheriting egui's blue would
    // introduce a second accent.
    visuals.selection.stroke.color = rgb(0xffd9d1);
    // Slot numbers and knob captions use the weak text color.
    visuals.weak_text_alpha = 0.85;
    visuals.hyperlink_color = bad(&visuals);
    softened(visuals, egui::Color32::from_black_alpha(107))
}

/// The light theme, with stronger text and marks than egui's defaults.
fn light() -> egui::Visuals {
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = rgb(0xf4f3f0);
    visuals.window_fill = rgb(0xfbfaf8);
    visuals.faint_bg_color = rgb(0xe9e6df);
    visuals.selection.bg_fill = rgb(0xf3d4cd);
    visuals.selection.stroke.color = rgb(0x3a1410);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.fg_stroke.color = egui::Color32::from_gray(0x1c);
    widgets.inactive.fg_stroke.color = egui::Color32::from_gray(0x1c);
    widgets.noninteractive.bg_stroke.color = rgb(0xdedad2);
    fill(&mut widgets.inactive, rgb(0xeae8e3));
    fill(&mut widgets.hovered, rgb(0xe0ddd6));
    widgets.hovered.bg_stroke.color = rgb(0xb9b5ac);
    fill(&mut widgets.active, rgb(0xd4d0c7));
    widgets.active.bg_stroke.color = rgb(0x8d8980);
    fill(&mut widgets.open, rgb(0xe6e3dd));
    widgets.open.bg_stroke.color = rgb(0xd2cec6);
    widgets.open.fg_stroke.color = rgb(0x4a4a4c);
    visuals.weak_text_alpha = 0.9;
    visuals.hyperlink_color = bad(&visuals);
    softened(
        visuals,
        egui::Color32::from_rgba_unmultiplied(40, 30, 20, 41),
    )
}

/// An opaque color written as `0xrrggbb`.
const fn rgb(hex: u32) -> egui::Color32 {
    egui::Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// A widget state's resting fill, for both the filled and the frameless widgets.
fn fill(state: &mut egui::style::WidgetVisuals, color: egui::Color32) {
    state.bg_fill = color;
    state.weak_bg_fill = color;
}

/// The shape both themes share: rounded controls, and menus and sheets that float on a
/// soft shadow of `shade`.
fn softened(mut visuals: egui::Visuals, shade: egui::Color32) -> egui::Visuals {
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.corner_radius = egui::CornerRadius::same(CONTROL_RADIUS);
    }
    visuals.window_corner_radius = egui::CornerRadius::same(POPUP_RADIUS);
    visuals.menu_corner_radius = egui::CornerRadius::same(POPUP_RADIUS);
    let shadow = egui::Shadow {
        offset: [0, 14],
        blur: 36,
        spread: 0,
        color: shade,
    };
    visuals.popup_shadow = shadow;
    visuals.window_shadow = shadow;
    visuals
}

/// The rounding of a button, a field, or any other control.
pub const CONTROL_RADIUS: u8 = 5;

/// The rounding of a menu, a popover, or a sheet.
pub const POPUP_RADIUS: u8 = 10;

/// The window behind the cards: the gaps between the panels, and the bars at the top and
/// bottom, which sit on it with no fill of their own.
pub fn canvas(visuals: &egui::Visuals) -> egui::Color32 {
    match visuals.dark_mode {
        true => rgb(0x0f1013),
        false => rgb(0xe7e4dd),
    }
}

/// `color` thinned to `alpha` over whatever is under it: the fill of a chip, a pill, or a
/// row that carries a signal. Text on it keeps the full-strength color.
pub fn tint(color: egui::Color32, alpha: f32) -> egui::Color32 {
    color.gamma_multiply(alpha)
}

/// The bold family, used only for the word mark.
pub fn bold() -> egui::FontFamily {
    egui::FontFamily::Name("bold".into())
}

/// Ubuntu Regular for the body and Ubuntu Bold beside it, Hack for the monospace runs,
/// and drawbar's own glyphs under every family.
///
/// The Ubuntu faces in `assets/fonts` derive from the Ubuntu font family 0.83, under the
/// Ubuntu Font Licence 1.0 beside them; Hack in `assets/fonts/egui` is egui's copy.
/// `scripts/fonts.py` writes all three with only the tables egui reads.
/// `drawbar-glyphs.ttf` draws the characters drawbar's text uses that no other face has;
/// `scripts/glyphs.py` generates it.
///
/// ⚠️ These four faces are all the app ships. egui's default set would add Ubuntu Light
/// and two emoji faces, a megabyte of glyphs, so a character none of these covers draws
/// as Hack's `◻`, emoji included.
pub(crate) fn fonts() -> egui::FontDefinitions {
    const UBUNTU: &str = "Ubuntu derivative drawbar";
    const UBUNTU_BOLD: &str = "Ubuntu derivative drawbar Bold";
    const HACK: &str = "Hack";
    const GLYPHS: &str = "drawbar-glyphs";
    let mut fonts = egui::FontDefinitions::empty();
    for (face, ttf) in [
        (
            UBUNTU,
            include_bytes!("../assets/fonts/Ubuntu-derivative-drawbar-R.ttf").as_slice(),
        ),
        (
            UBUNTU_BOLD,
            include_bytes!("../assets/fonts/Ubuntu-derivative-drawbar-B.ttf").as_slice(),
        ),
        (
            HACK,
            include_bytes!("../assets/fonts/egui/Hack-Regular.ttf").as_slice(),
        ),
        (
            GLYPHS,
            include_bytes!("../assets/fonts/drawbar-glyphs.ttf").as_slice(),
        ),
    ] {
        fonts.font_data.insert(
            face.to_owned(),
            std::sync::Arc::new(egui::FontData::from_static(ttf)),
        );
    }
    // drawbar's glyphs come before Hack in the body families, so its arrows and key
    // symbols keep Ubuntu's size and weight. Hack covers what other text brings, like `─`.
    for (family, faces) in [
        (egui::FontFamily::Proportional, [UBUNTU, GLYPHS, HACK]),
        (bold(), [UBUNTU_BOLD, GLYPHS, HACK]),
        (egui::FontFamily::Monospace, [HACK, UBUNTU, GLYPHS]),
    ] {
        fonts
            .families
            .insert(family, faces.map(str::to_owned).to_vec());
    }
    fonts
}

/// The text of the shell itself: menus, tabs, tree rows and cells.
///
/// A function rather than a const because [`egui::TextStyle::Name`] holds an `Arc<str>`.
pub fn ui() -> egui::TextStyle {
    egui::TextStyle::Name("ui".into())
}

/// The smallest text: the document editors' captions, which are also uppercased.
pub fn micro() -> egui::TextStyle {
    egui::TextStyle::Name("micro".into())
}

/// The text of a section label or a column head in the shell: bold, in sentence case.
pub fn section() -> egui::TextStyle {
    egui::TextStyle::Name("section".into())
}

/// The spacing both themes share: the size of a control and the space around it.
///
/// It is independent of the theme, so switching between light and dark moves nothing.
pub(crate) fn metrics(style: &mut egui::Style) {
    let spacing = &mut style.spacing;
    spacing.item_spacing = egui::vec2(8.0, 4.0);
    spacing.button_padding = egui::vec2(8.0, 2.0);
    // Panels own their inner padding, so the shared margin claims none of it.
    spacing.window_margin = egui::Margin::same(0);
    spacing.menu_margin = egui::Margin::same(5);
    spacing.indent = 18.0;
    spacing.interact_size.y = 22.0;
    spacing.slider_rail_height = 4.0;
    // ⚠️ Floating only so the track can be transparent: the bar claims the width a solid
    // one would, and content laid out beside it never runs under the thumb.
    let solid = egui::style::ScrollStyle {
        bar_width: 8.0,
        ..egui::style::ScrollStyle::solid()
    };
    spacing.scroll = egui::style::ScrollStyle {
        floating: true,
        floating_width: solid.bar_width,
        floating_allocated_width: solid.allocated_width(),
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 1.0,
        active_handle_opacity: 1.0,
        interact_handle_opacity: 1.0,
        ..solid
    };
    style.animation_time = 0.14;
    for (style_, font) in [
        (egui::TextStyle::Body, egui::FontId::proportional(13.0)),
        (egui::TextStyle::Button, egui::FontId::proportional(13.0)),
        (egui::TextStyle::Small, egui::FontId::proportional(10.0)),
        (ui(), egui::FontId::proportional(12.5)),
        (micro(), egui::FontId::proportional(9.5)),
        (section(), egui::FontId::new(11.5, bold())),
    ] {
        style.text_styles.insert(style_, font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{DeviceCmd, DeviceEvent, Purpose};
    use crate::workspace::Origin;
    use drawbar_usb::{Location, ObjectClass};

    /// eframe's store holding a list as drawbar 0.10 kept it, one program saved under the
    /// name Grand, beside a preference.
    fn kept_before() -> crate::testing::Fake {
        use base64::prelude::{Engine as _, BASE64_STANDARD};

        let program = crate::workspace::Fresh::Program.bytes().unwrap();
        let assets = format!(
            "drawbar 1\n2\n1\tfresh\tGrand\t{}\n",
            BASE64_STANDARD.encode(program)
        );
        let mut storage = crate::testing::Fake::default();
        for (key, text) in [
            ("drawbar.this_computer", assets.as_str()),
            ("drawbar.folders", "drawbar folders 1\n"),
            ("drawbar.tags", "drawbar tags 1\n"),
            (ThemeChoice::KEY, "dark"),
        ] {
            eframe::Storage::set_string(&mut storage, key, text.to_string());
        }
        storage
    }

    #[test]
    fn leaving_loses_a_write_or_a_read_asked_for_until_all_it_leaves_to_do_is_done() {
        use crate::device::{DeviceCmd, DeviceEvent, Expect, Outgoing, Payload, Purpose};
        use drawbar_usb::{Location, ObjectClass};

        let class = ObjectClass::Program;
        let (at, to) = (Location::from_user(7, 1), Location::from_user(7, 2));
        let name = || "Grand".to_string();
        let payload = || Payload::Bytes(crate::workspace::Fresh::Program.bytes().unwrap());
        let asked = [
            DeviceCmd::Put {
                id: 1,
                class,
                at,
                name: name(),
                payload: payload(),
                expect: Expect::Vacant,
            },
            DeviceCmd::SendAll {
                class,
                items: vec![Outgoing {
                    id: 1,
                    at,
                    name: name(),
                    payload: payload(),
                    expect: Expect::Vacant,
                }],
            },
            DeviceCmd::Move {
                class,
                from: at,
                to,
            },
            DeviceCmd::Duplicate {
                class,
                from: at,
                to,
            },
            DeviceCmd::Delete { class, at },
            DeviceCmd::Rename {
                class,
                at,
                name: name(),
                expect: Expect::Vacant,
            },
            DeviceCmd::Get {
                class,
                at,
                why: Purpose::View,
            },
            DeviceCmd::CopyAll {
                class,
                slots: vec![at],
            },
            DeviceCmd::Gather {
                roots: vec![(class, at)],
                also: Vec::new(),
                request: 1,
            },
            DeviceCmd::Select { class, at },
            DeviceCmd::SlotInfo { class, at },
            DeviceCmd::Deps { class, at },
        ];
        let polled = |app: &mut DrawbarApp| {
            let (log, workspace) = (&mut app.log, &mut app.workspace);
            app.device
                .poll(log, workspace, &mut app.tabs, &mut app.queue);
        };
        for cmd in asked {
            let label = cmd.label();
            let reloads = matches!(
                cmd,
                DeviceCmd::Put { .. } | DeviceCmd::SendAll { .. } | DeviceCmd::Rename { .. }
            );
            let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
            let mut app = DrawbarApp::with_library(&cc, None);
            app.device.pretend_attached();
            app.device.pretend_focused(class, at);
            polled(&mut app);
            assert!(!app.leaving_loses(), "{label}: attached and idle");

            app.device.send(cmd, &mut app.log);
            let mut reloaded = false;
            while let Some(next) = app.device.queued().front().copied() {
                reloaded |= matches!(next, DeviceCmd::Reload { .. });
                let step = next.label();
                assert!(app.leaving_loses(), "{label}: {step} waiting");
                app.device.pump();
                assert!(app.leaving_loses(), "{label}: {step} running");
                app.device.pretend(DeviceEvent::Finished);
                polled(&mut app);
            }
            assert_eq!(reloaded, reloads, "{label}: the panel's reload follows");
            assert!(!app.leaving_loses(), "{label}: nothing left to do");
        }
    }

    #[test]
    fn leaving_loses_nothing_while_drawbar_lists_the_instrument() {
        let class = drawbar_usb::ObjectClass::Program;
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut app = DrawbarApp::with_library(&cc, None);
        app.device.pretend_attached();
        app.device.read_class(class);
        assert!(!app.leaving_loses(), "waiting");
        app.device.pump();
        assert!(app.device.state.in_flight.is_some(), "running");
        assert!(!app.leaving_loses(), "running");
    }

    #[test]
    fn leaving_loses_the_wavs_in_an_open_piano_from_recordings_sheet() {
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut app = DrawbarApp::with_library(&cc, None);
        app.workspace.new_piano_setup();
        assert!(!app.leaving_loses(), "no WAVs yet");

        let setup = app.workspace.piano_setup_mut().unwrap();
        setup.add(vec![("Grand-C3.wav".into(), Vec::new())]);
        assert!(app.leaving_loses(), "a WAV added");

        app.workspace.take_piano_setup();
        assert!(!app.leaving_loses(), "made or canceled");
    }

    #[test]
    fn leaving_loses_the_wavs_picked_for_a_sample_instrument_or_project() {
        use crate::newproject::Making;

        for making in [Making::Instrument, Making::Project] {
            let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
            let mut app = DrawbarApp::with_library(&cc, None);
            let files = vec![("Pad-C3.wav".into(), crate::testing::wav_bytes())];
            app.workspace.draft_from(making, files);
            assert!(app.leaving_loses(), "picked");

            app.workspace.take_draft();
            assert!(!app.leaving_loses(), "made or canceled");
        }
    }

    #[test]
    fn a_library_imports_only_into_one_holding_no_file_hidden_ones_included() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        assert_eq!(app.copy_refused(), None, "an empty library takes an import");

        app.browser.folders.others = vec![crate::store::LibPath::root().join("scan.pdf")];
        assert_eq!(
            app.copy_refused(),
            Some("drawbar imports a library only into an empty one, and this one holds hidden files.")
        );

        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        app.workspace
            .place(id, crate::store::LibPath::root().join("Grand.ne5p"));
        assert_eq!(
            app.copy_refused(),
            Some("drawbar imports a library only into an empty one, and this one holds files.")
        );
    }

    #[test]
    fn files_dropped_together_that_drawbar_does_not_open_are_refused_in_one_line() {
        use eframe::App as _;

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        let program = crate::workspace::Fresh::Program.bytes().unwrap();
        let dropped = [
            ("scan.pdf", b"%PDF".to_vec()),
            ("Grand.ne5p", program),
            ("cover.jpg", b"JFIF".to_vec()),
        ];
        let mut input = crate::testing::screen(egui::vec2(1280.0, 720.0), Vec::new());
        input.dropped_files = dropped
            .into_iter()
            .map(|(name, bytes)| egui::DroppedFile {
                name: name.into(),
                bytes: Some(bytes.into()),
                ..Default::default()
            })
            .collect();
        let mut frame = eframe::Frame::_new_kittest();
        crate::testing::run(&ctx, input, |ctx| app.update(ctx, &mut frame));

        let refusals: Vec<&str> = app
            .log
            .iter()
            .map(|entry| entry.text.as_str())
            .filter(|text| text.contains("not copied in"))
            .collect();
        let [refusal] = refusals[..] else {
            panic!("one refusal line: {refusals:?}");
        };
        assert!(
            refusal.contains("“scan.pdf”") && refusal.contains("“cover.jpg”"),
            "{refusal}"
        );
        assert_eq!(app.workspace.listed().count(), 1, "the program came in");
    }

    fn held(storage: &crate::testing::Fake, key: &str) -> String {
        eframe::Storage::get_string(storage, key).unwrap_or_default()
    }

    /// The app over the library in `root`, with what `storage` holds.
    #[cfg(not(target_arch = "wasm32"))]
    fn kept_over(
        storage: &crate::testing::Fake,
        root: &crate::testing::Temp,
    ) -> (egui::Context, DrawbarApp) {
        let ctx = egui::Context::default();
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = Some(storage);
        let backend = crate::testing::backend(&ctx, root);
        let app = DrawbarApp::with_library(&cc, Some(Store::start(backend)));
        (ctx, app)
    }

    /// How long a test waits on the library's thread: far longer than a stalled CI runner
    /// has kept one waiting, since only a failure waits it out.
    #[cfg(not(target_arch = "wasm32"))]
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

    /// Run frames until `done`, which `what` names.
    #[cfg(not(target_arch = "wasm32"))]
    fn until(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        what: &str,
        done: impl Fn(&DrawbarApp) -> bool,
    ) {
        let began = std::time::Instant::now();
        while began.elapsed() < PATIENCE {
            frame(ctx, app);
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{what}: not after {PATIENCE:?}");
    }

    /// A sample instrument in a library over `root`, read and in front, renamed Vibes by
    /// an edit held over the file it rests in.
    #[cfg(not(target_arch = "wasm32"))]
    fn edited_sample(root: &crate::testing::Temp) -> (egui::Context, DrawbarApp, u64) {
        let vibes = crate::rewrite::Edit::Sample(vec![("name".into(), "Vibes".into())]);
        edited_file(root, "Marimba.nsmp", crate::testing::sample_bytes(), vibes)
    }

    /// `bytes` as the file `name` of a library over `root`, read and in front, with `edit`
    /// held over it.
    #[cfg(not(target_arch = "wasm32"))]
    fn edited_file(
        root: &crate::testing::Temp,
        name: &str,
        bytes: Vec<u8>,
        edit: crate::rewrite::Edit,
    ) -> (egui::Context, DrawbarApp, u64) {
        std::fs::write(root.at(name), bytes).unwrap();
        let (ctx, mut app) = opened_over(root);
        app.platform = crate::platform::Platform::Web;
        let named = |app: &DrawbarApp| {
            let mut listed = app.workspace.listed();
            listed
                .find(|entity| entity.name == name)
                .map(|entity| entity.id)
        };
        until(&ctx, &mut app, "the library lists it", |app| {
            named(app).is_some()
        });
        let id = named(&app).expect("listed");
        app.tabs.open(id);
        until(&ctx, &mut app, "it is read", |app| {
            idle(app) && app.workspace.get(id).is_some_and(|entity| !entity.unread())
        });
        app.workspace
            .hold_edit(id, Some(edit), crate::workspace::Cause::User);
        input(&ctx, &mut app, Vec::new());
        assert_eq!(undo_line(&app), (format!("Undo Edit “{name}”"), true));
        (ctx, app, id)
    }

    /// Keep both leaves the edit in its open document until the copy has landed, and the
    /// document then shows the file as it is, with no step for it to undo.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keep_both_of_an_open_document_lets_its_edit_go_once_the_copy_lands() {
        use crate::rewrite::Edit;

        let vibes = Edit::Sample(vec![("name".into(), "Vibes".into())]);
        let trimmed = Edit::Piano(crate::document::piano::Plan::trimmed("Trimmed", 60, 0));
        let cleaned = Edit::Wav(crate::document::wav::Take::new(
            drawbar_format::wav::Marks::default(),
            drawbar_format::wav::Settings {
                clean: Some(true),
                ..Default::default()
            },
        ));
        for (tag, bytes, edit) in [
            ("nsmp", crate::testing::sample_bytes(), vibes),
            ("npno", crate::testing::piano(1), trimmed),
            ("wav", crate::testing::wav_bytes(), cleaned),
        ] {
            let root = crate::testing::Temp::new();
            let name = format!("Sound.{tag}");
            let (ctx, mut app, id) = edited_file(&root, &name, bytes.clone(), edit.clone());
            act(&ctx, &mut app, vec![browser::Act::KeepBoth(id)]);
            assert_eq!(app.workspace.edit(id), Some(&edit), "{tag}: held");
            until(&ctx, &mut app, "the copy lands", |app| {
                idle(app) && !app.workspace.get(id).unwrap().is_unsaved()
            });
            for _ in 0..3 {
                input(&ctx, &mut app, Vec::new());
            }
            assert!(root.at(&format!("Sound 2.{tag}")).exists(), "{tag}");
            assert!(root.read(&name) == bytes, "{tag}: theirs is left as it is");
            assert!(!app.workspace.get(id).unwrap().is_unsaved(), "{tag}");
            assert_ne!(app.workspace.edit(id), Some(&edit), "{tag}: let go");
            assert_eq!(steps(&app), (2, 0), "{tag}: the edit and the copy");
        }
    }

    /// Drag the piano in front's instrument gain up, as one gesture.
    #[cfg(not(target_arch = "wasm32"))]
    fn drag_gain(ctx: &egui::Context, app: &mut DrawbarApp) {
        input(ctx, app, Vec::new());
        let said = input(ctx, app, Vec::new());
        let gain = said.iter().find(|word| word.text.ends_with(" dB"));
        let gain = gain.expect("the gain is painted").rect.center();
        input(ctx, app, vec![egui::Event::PointerMoved(gain)]);
        input(ctx, app, vec![crate::testing::button(gain, true)]);
        let mut at = gain;
        for _ in 0..3 {
            at += egui::vec2(8.0, -8.0);
            input(ctx, app, vec![egui::Event::PointerMoved(at)]);
        }
        input(ctx, app, vec![crate::testing::button(at, false)]);
        input(ctx, app, Vec::new());
    }

    /// Edit the piano `id`, named `name`, revert it, and undo and redo each. Whatever was
    /// done before, which the menu named as `older`, stays done.
    #[cfg(not(target_arch = "wasm32"))]
    fn piano_steps(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        id: u64,
        name: &str,
        older: (String, bool),
    ) {
        let unsaved = |app: &DrawbarApp| app.workspace.get(id).unwrap().is_unsaved();
        let holds = |app: &DrawbarApp| app.document.working(&app.workspace, id);
        let (edit, revert) = (
            (format!("Undo Edit “{name}”"), true),
            (format!("Undo Revert “{name}”"), true),
        );
        let (count, _) = steps(app);
        let opened = holds(app);
        assert!(!unsaved(app));

        drag_gain(ctx, app);
        assert!(unsaved(app), "the drag edits it");
        assert_eq!(undo_line(app), edit);
        let edited = holds(app);
        assert!(edited != opened);
        assert_eq!(steps(app), (count + 1, 0), "one drag is one step");

        input(ctx, app, vec![undo_key(false)]);
        assert!(holds(app) == opened && !unsaved(app));
        assert_eq!(undo_line(app), older, "the older step is still to undo");
        let redo = app.offer(crate::menu::Command::Redo).unwrap();
        assert_eq!(redo.label, format!("Redo Edit “{name}”"));
        input(ctx, app, vec![undo_key(true)]);
        assert!(holds(app) == edited && unsaved(app));

        act(ctx, app, vec![browser::Act::Revert(id)]);
        input(ctx, app, Vec::new());
        assert!(holds(app) == opened && !unsaved(app));
        assert_eq!(undo_line(app), revert);
        input(ctx, app, vec![undo_key(false)]);
        assert!(holds(app) == edited && unsaved(app));
        assert_eq!(undo_line(app), edit);
        assert_eq!(steps(app), (count + 1, 1));
    }

    /// A piano library is edited in the file it rests in, or, where its bytes came in with
    /// the window open, over the body in memory. Undo takes back either's edits, and a
    /// save ends that.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_edit_and_a_revert_of_a_library_piano_are_steps_until_a_save() {
        for resting in [true, false] {
            let root = crate::testing::Temp::new();
            let (name, piano) = ("Grand.npno", crate::testing::piano(1));
            if resting {
                std::fs::write(root.at(name), &piano).unwrap();
            }
            let (ctx, mut app) = opened_over(&root);
            app.platform = crate::platform::Platform::Web;
            if !resting {
                let (name, bytes) = (name.to_string(), piano.clone());
                act(&ctx, &mut app, vec![browser::Act::Import { name, bytes }]);
            }
            until(&ctx, &mut app, "the library holds it", |app| {
                idle(app) && app.workspace.listed().count() == 1 && root.at(name).exists()
            });
            let id = app.workspace.listed().next().unwrap().id;
            app.tabs.open(id);
            until(&ctx, &mut app, "it is read", |app| {
                idle(app) && !app.workspace.get(id).unwrap().unread()
            });
            let rests = app.workspace.get(id).unwrap().rests().is_some();
            assert_eq!(rests, resting);
            app.browser.tags.make("Encore").expect("a new tag");
            input(&ctx, &mut app, Vec::new());
            until(&ctx, &mut app, "the tag is made", idle);
            let tagged = ("Undo New tag “Encore”".to_string(), true);
            assert_eq!(undo_line(&app), tagged);

            piano_steps(&ctx, &mut app, id, name, tagged.clone());

            input(&ctx, &mut app, vec![save_key()]);
            until(&ctx, &mut app, "the save writes the file", |app| {
                idle(app) && !app.workspace.get(id).unwrap().is_unsaved()
            });
            assert!(root.read(name) != piano, "the edit is saved");
            let save = (format!("Undo Save “{name}”"), true);
            assert_eq!(undo_line(&app), save, "resting {resting}");
            input(&ctx, &mut app, vec![undo_key(false)]);
            until(&ctx, &mut app, "the save is undone", |app| {
                idle(app) && root.read(name) == piano
            });
            for _ in 0..3 {
                input(&ctx, &mut app, Vec::new());
            }
            assert_eq!(undo_line(&app), tagged, "resting {resting}");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_edit_and_a_revert_of_a_slots_piano_are_steps() {
        let (ctx, mut app) = keyed();
        let at = drawbar_usb::Location { bank: 0, slot: 0 };
        let class = drawbar_usb::ObjectClass::Piano;
        let id = app.workspace.view(
            "Grand.npno".into(),
            Origin::Device { class, at },
            crate::testing::piano(1),
            &mut app.log,
        );
        app.tabs.open(id);
        input(&ctx, &mut app, Vec::new());
        let nothing = ("Undo".to_string(), false);
        piano_steps(&ctx, &mut app, id, "Grand.npno", nothing);
    }

    fn save_key() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }
    }

    /// An Undo of an edit waits while a save asked of its document waits to be sent, as
    /// it does behind a rescan. Once the save lands, Undo takes the save back, and with it
    /// the edit the file now holds.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn undo_of_an_edit_waits_while_its_save_waits() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app, id) = edited_sample(&root);
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::from_secs(10));
        store.fault(crate::store::Fault::Stall);
        store.rescan();
        input(&ctx, &mut app, vec![save_key()]);
        assert!(
            app.workspace.saving_edit(id),
            "the save waits on the rescan"
        );
        assert_eq!(undo_line(&app), ("Undo".into(), false));
        input(&ctx, &mut app, vec![undo_key(false)]);
        assert!(app.workspace.edit(id).is_some(), "nothing was undone");
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::ZERO);

        let root = crate::testing::Temp::new();
        let (ctx, mut app, id) = edited_sample(&root);
        input(&ctx, &mut app, vec![save_key()]);
        until(&ctx, &mut app, "the save keeps the edit", |app| {
            idle(app) && !app.workspace.saving_edit(id)
        });
        assert!(!app.workspace.get(id).unwrap().is_unsaved(), "it saved");
        // The edit is in the file now, so the save's undo takes it back.
        assert_eq!(undo_line(&app), ("Undo Save “Marimba.nsmp”".into(), true));
        input(&ctx, &mut app, vec![undo_key(false)]);
        until(&ctx, &mut app, "the undo is answered", idle);
        assert!(root.read("Marimba.nsmp") == crate::testing::sample_bytes());
        let held = app.document.working(&app.workspace, id);
        assert!(
            matches!(
                held,
                Some(crate::workspace::Working::Edit { edit: None, .. })
            ),
            "the document holds what the file does"
        );
    }

    /// The list is let go of only once the library holds it, its keys left as they were,
    /// and a list the library holds already, as after a crash before it was let go of, is
    /// let go of without being taken in again.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_older_drawbars_list_is_let_go_of_once_the_library_took_it_in() {
        use eframe::App as _;

        let root = crate::testing::Temp::new();
        let mut storage = kept_before();
        let assets = held(&storage, "drawbar.this_computer");
        let (ctx, mut app) = kept_over(&storage, &root);
        let hash = app.older.as_ref().expect("the list").hash.clone();
        app.let_older_go(&mut storage);
        assert_eq!(
            held(&storage, "drawbar.this_computer"),
            assets,
            "kept until it lands"
        );

        let taken = |app: &DrawbarApp| {
            app.store
                .as_ref()
                .is_some_and(|store| store.has_taken_in(&hash))
        };
        until(&ctx, &mut app, "the library takes the list in", taken);
        app.let_older_go(&mut storage);
        assert_eq!(crate::store::older::found(&storage), Found::Nothing);
        assert_eq!(
            held(&storage, "drawbar.this_computer"),
            assets,
            "left for an earlier drawbar"
        );
        assert_eq!(
            held(&storage, ThemeChoice::KEY),
            "dark",
            "a preference stays"
        );
        assert_eq!(root.names(""), [".drawbar", "Grand.ne5p"]);
        app.on_exit(None);

        let again = kept_before();
        let (ctx, mut app) = kept_over(&again, &root);
        let mut again = again;
        let idle = |app: &DrawbarApp| {
            let store = app.store.as_ref();
            store.is_some_and(|store| !store.listing() && !store.deciding())
        };
        until(&ctx, &mut app, "the library is idle", idle);
        app.let_older_go(&mut again);
        assert_eq!(crate::store::older::found(&again), Found::Nothing);
        assert_eq!(root.names(""), [".drawbar", "Grand.ne5p"], "taken in once");
    }

    /// A sound that came with an unsaved edit holds the list until its edit is kept as
    /// any unsaved edit is, which the next save does.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_older_drawbars_list_stays_until_its_unsaved_edits_are_kept() {
        use base64::prelude::{Engine as _, BASE64_STANDARD};
        use eframe::App as _;

        let root = crate::testing::Temp::new();
        let program = crate::workspace::Fresh::Program.bytes().unwrap();
        let edited = crate::fields::apply(&program, &[("center_panel.gain".into(), "40".into())])
            .unwrap()
            .1;
        let assets = format!(
            "drawbar 2\n2\n1\tfresh\tGrand\t{}\t{}\n",
            BASE64_STANDARD.encode(&program),
            BASE64_STANDARD.encode(&edited)
        );
        let mut storage = kept_before();
        eframe::Storage::set_string(&mut storage, "drawbar.this_computer", assets.clone());
        let (ctx, mut app) = kept_over(&storage, &root);
        // No full pass, which keeps unsaved edits, runs until the save below.
        app.synced_at = f64::INFINITY;
        let hash = app.older.as_ref().expect("the list").hash.clone();
        let taken = |app: &DrawbarApp| {
            let store = app.store.as_ref();
            store.is_some_and(|store| store.has_taken_in(&hash))
        };
        until(&ctx, &mut app, "the library takes the list in", taken);
        app.let_older_go(&mut storage);
        assert_eq!(
            held(&storage, "drawbar.this_computer"),
            assets,
            "the edit is not kept"
        );

        app.save(&mut crate::testing::Fake::default());
        let kept = |app: &DrawbarApp| {
            let store = app.store.as_ref();
            store.is_some_and(|store| store.handed_over(&hash, &app.workspace))
        };
        until(&ctx, &mut app, "the save keeps the edit", kept);
        app.let_older_go(&mut storage);
        assert_eq!(crate::store::older::found(&storage), Found::Nothing);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_older_drawbars_list_the_library_did_not_take_in_stays_for_the_next_launch() {
        let root = crate::testing::Temp::new();
        let mut storage = kept_before();
        let assets = held(&storage, "drawbar.this_computer");
        let (ctx, mut app) = kept_over(&storage, &root);
        let store = app.store.as_ref().expect("a library");
        store.fault(crate::store::Fault::Refuse(
            |io| matches!(io, toshokan::Io::Write { path, .. } if path.as_str().contains("/tmp/")),
        ));
        let failed = |app: &DrawbarApp| {
            app.log
                .iter()
                .any(|entry| entry.text.contains("could not bring"))
        };
        until(&ctx, &mut app, "the take-in is refused", failed);
        app.let_older_go(&mut storage);
        assert_eq!(held(&storage, "drawbar.this_computer"), assets);
        assert_eq!(root.names(""), [".drawbar"]);
    }

    #[test]
    fn an_older_drawbars_list_with_nothing_in_it_is_let_go_of_at_once() {
        let mut storage = crate::testing::Fake::default();
        eframe::Storage::set_string(
            &mut storage,
            "drawbar.this_computer",
            "drawbar 2\n9\n".into(),
        );
        eframe::Storage::set_string(&mut storage, "drawbar.tags", "drawbar tags 1\n".into());
        let mut app = open(&storage);
        app.let_older_go(&mut storage);
        assert_eq!(crate::store::older::found(&storage), Found::Nothing);
        assert_eq!(held(&storage, "drawbar.tags"), "drawbar tags 1\n");
    }

    #[test]
    fn an_older_drawbars_list_this_build_cannot_read_is_left_and_said_once() {
        let mut storage = crate::testing::Fake::default();
        eframe::Storage::set_string(
            &mut storage,
            "drawbar.this_computer",
            "drawbar 3\n9\n".into(),
        );
        let mut app = open(&storage);
        app.let_older_go(&mut storage);
        assert_eq!(held(&storage, "drawbar.this_computer"), "drawbar 3\n9\n");
        let said = app
            .log
            .iter()
            .filter(|entry| entry.text == crate::store::older::UNKNOWN);
        assert_eq!(said.count(), 1);
    }

    /// The app over a library in `root`, once it has opened.
    #[cfg(not(target_arch = "wasm32"))]
    fn opened_over(root: &crate::testing::Temp) -> (egui::Context, DrawbarApp) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let backend = crate::testing::backend(&ctx, root);
        let mut app = DrawbarApp::with_library(&cc, Some(Store::start(backend)));
        until_open(&ctx, &mut app);
        (ctx, app)
    }

    /// Open recent ▸ Clear forgets every recent library but the open one, and leaves each
    /// folder where it is. It is offered only while there is one to forget.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn clearing_open_recent_forgets_all_but_the_open_library() {
        use crate::menu::Command;

        let (root, elsewhere) = (crate::testing::Temp::new(), crate::testing::Temp::new());
        let (ctx, mut app) = opened_over(&root);
        let open = app.store.as_ref().expect("a library").root().to_path_buf();
        let offered = |app: &DrawbarApp| app.offer(Command::ForgetRecent).is_some();
        assert!(!offered(&app), "the open library is all there is to keep");

        app.recent.opened(&elsewhere.0);
        app.opened();
        let listed = |app: &DrawbarApp| -> Vec<std::path::PathBuf> {
            let libraries = &app.browser.folders.libraries;
            libraries
                .iter()
                .map(|library| library.root.clone())
                .collect()
        };
        assert!(listed(&app).contains(&elsewhere.0), "{:?}", listed(&app));
        assert!(app
            .offer(Command::ForgetRecent)
            .is_some_and(|offer| offer.enabled));

        let mut window = eframe::Frame::_new_kittest();
        let mut acts = Vec::new();
        app.run(&ctx, &mut window, Command::ForgetRecent, &mut acts);
        let now = listed(&app);
        assert_eq!(now.first(), Some(&open), "the open library stays: {now:?}");
        assert!(!now.contains(&elsewhere.0), "{now:?}");
        assert!(!offered(&app), "nothing is left to forget");
        assert!(elsewhere.0.is_dir() && open.is_dir(), "both folders stay");
    }

    /// A frame may be drawn as often as a document header asks, and however often it is
    /// drawn the library is polled once.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_frame_drawn_again_polls_the_library_once() {
        use eframe::App as _;

        let root = crate::testing::Temp::new();
        let (ctx, mut app) = opened_over(&root);
        let before = app.workspace.polls();
        let mut frame = eframe::Frame::_new_kittest();
        let output = crate::testing::run(
            &ctx,
            crate::testing::screen(egui::vec2(1280.0, 720.0), Vec::new()),
            |ctx| {
                app.update(ctx, &mut frame);
                ctx.request_discard("a header still settling");
            },
        );
        assert_eq!(
            output.platform_output.num_completed_passes,
            crate::document::PASSES.get(),
            "the frame was drawn as often as a header may ask"
        );
        assert_eq!(app.workspace.polls(), before + 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_crash_sheet_settles_its_report_only_once_it_closes() {
        use eframe::App as _;

        let reports = crate::testing::Temp::new();
        crate::crash::kept_at(&reports.0, "a.rs:1:1");
        let pending = || {
            crate::crash::Watch::at(Some(reports.0.clone()))
                .due()
                .is_some()
        };
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        app.crashes = crate::crash::Watch::at(Some(reports.0.clone()));
        let mut window = eframe::Frame::_new_kittest();
        let mut run = |app: &mut DrawbarApp, events| {
            let input = crate::testing::screen(egui::vec2(1280.0, 720.0), events);
            crate::testing::run(&ctx, input, |ctx| app.update(ctx, &mut window));
        };
        run(&mut app, Vec::new());
        run(&mut app, Vec::new());
        assert!(app.report.is_some(), "the sheet opened");
        assert!(pending(), "still pending while it is open");
        run(&mut app, vec![crate::testing::key(egui::Key::Escape)]);
        assert!(app.report.is_none(), "the sheet closed");
        assert!(!pending(), "settled once it closed");
    }

    /// On the frame the crash sheet opens, egui does not yet count it as covering the
    /// window, so a key or a menu bar pick that frame can still open another sheet.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_sheet_opened_over_the_crash_sheet_leaves_the_crash_pending() {
        use crate::menu::Command;
        use eframe::App as _;

        let reports = crate::testing::Temp::new();
        crate::crash::kept_at(&reports.0, "a.rs:1:1");
        let pending = || {
            crate::crash::Watch::at(Some(reports.0.clone()))
                .due()
                .is_some()
        };
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        app.crashes = crate::crash::Watch::at(Some(reports.0.clone()));
        let mut window = eframe::Frame::_new_kittest();
        let mut run = |app: &mut DrawbarApp,
                       events,
                       then: &mut dyn FnMut(
            &mut DrawbarApp,
            &egui::Context,
            &mut eframe::Frame,
        )| {
            let input = crate::testing::screen(egui::vec2(1280.0, 720.0), events);
            crate::testing::run(&ctx, input, |ctx| {
                app.update(ctx, &mut window);
                then(app, ctx, &mut window);
            });
        };
        run(&mut app, Vec::new(), &mut |app, ctx, window| {
            assert!(app
                .report
                .as_ref()
                .is_some_and(|report| report.carries_crash()));
            app.run(ctx, window, Command::SendFeedback, &mut Vec::new());
        });
        run(&mut app, Vec::new(), &mut |app, ctx, _| {
            for command in [Command::ReportProblem, Command::SendFeedback] {
                let offer = app.offer_now(ctx, command).expect("offered");
                assert!(!offer.enabled, "{command:?} is disabled behind a sheet");
            }
        });
        run(
            &mut app,
            vec![crate::testing::key(egui::Key::Escape)],
            &mut |_, _, _| {},
        );
        assert!(app.report.is_none(), "the feedback sheet closed");
        assert!(pending(), "the crash it did not carry is still pending");
        run(&mut app, Vec::new(), &mut |_, _, _| {});
        let report = app.report.as_ref().expect("a sheet opened");
        let said = app.log.iter().filter(|entry| entry.text == CRASHED).count();
        assert_eq!(said, 1, "one crash, said once");
        assert!(report.carries_crash(), "the crash is offered again");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_crash_sheet_turned_to_feedback_and_closed_settles_the_crash() {
        use eframe::App as _;

        let reports = crate::testing::Temp::new();
        crate::crash::kept_at(&reports.0, "a.rs:1:1");
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        app.crashes = crate::crash::Watch::at(Some(reports.0.clone()));
        let mut window = eframe::Frame::_new_kittest();
        let mut run = |app: &mut DrawbarApp, events| {
            let input = crate::testing::screen(egui::vec2(1280.0, 720.0), events);
            let output = crate::testing::run(&ctx, input, |ctx| app.update(ctx, &mut window));
            crate::testing::painted(&output)
        };
        run(&mut app, Vec::new());
        let said = run(&mut app, Vec::new());
        assert!(app
            .report
            .as_ref()
            .is_some_and(|report| report.carries_crash()));
        let feedback = crate::testing::where_(&said, "Send feedback").center();
        run(&mut app, crate::testing::click(feedback));
        run(&mut app, Vec::new());
        run(&mut app, vec![crate::testing::key(egui::Key::Escape)]);
        assert!(app.report.is_none(), "the sheet closed");
        run(&mut app, Vec::new());
        assert!(app.report.is_none(), "no sheet reopens");
        let pending = crate::crash::Watch::at(Some(reports.0.clone())).due();
        assert_eq!(pending, None, "the crash was offered");
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn frame(ctx: &egui::Context, app: &mut DrawbarApp) {
        use eframe::App as _;

        let mut frame = eframe::Frame::_new_kittest();
        crate::testing::run(
            ctx,
            crate::testing::screen(egui::vec2(1280.0, 720.0), Vec::new()),
            |ctx| app.update(ctx, &mut frame),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_change_unanswered_for_two_seconds_shows_what_it_is_doing() {
        use eframe::App as _;

        let root = crate::testing::Temp::new();
        let (ctx, mut app) = opened_over(&root);
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::from_secs(10));
        store.fault(crate::store::Fault::Stall);
        app.browser.tags.make("Live").expect("a new tag");
        let mut at = |time: f64| {
            let mut window = eframe::Frame::_new_kittest();
            let mut input = crate::testing::screen(egui::vec2(1280.0, 720.0), Vec::new());
            input.time = Some(time);
            let output = crate::testing::run(&ctx, input, |ctx| app.update(ctx, &mut window));
            let doing = "Making tag “Live”…";
            crate::testing::words(&output)
                .iter()
                .any(|word| word == doing)
        };
        assert!(!at(0.0), "not while it is sent");
        assert!(!at(1.0), "not as it is first seen unanswered");
        assert!(!at(2.9), "not before two seconds");
        assert!(at(3.0), "once two seconds have gone");
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::ZERO);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_dialog_of_a_change_with_a_long_name_fits_the_window() {
        use eframe::App as _;

        let root = crate::testing::Temp::new();
        let (ctx, mut app) = opened_over(&root);
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::from_secs(10));
        store.fault(crate::store::Fault::Stall);
        app.browser.tags.make(&"x".repeat(250)).expect("a new tag");
        for time in [0.0, 1.0, 3.0, 3.1] {
            let mut window = eframe::Frame::_new_kittest();
            let mut input = crate::testing::screen(egui::vec2(1280.0, 720.0), Vec::new());
            input.time = Some(time);
            crate::testing::run(&ctx, input, |ctx| app.update(ctx, &mut window));
        }
        let shown = ctx.memory(|memory| memory.area_rect(egui::Id::new("changing")));
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::ZERO);
        let shown = shown.expect("the dialog shows");
        assert!(ctx.screen_rect().contains_rect(shown), "{shown:?}");
    }

    /// The browser build's ⌘Z undoes the last change to the library, and ⇧⌘Z redoes it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_web_builds_undo_and_redo_keys_reach_the_library() {
        use eframe::App as _;

        let root = crate::testing::Temp::new();
        let (ctx, mut app) = opened_over(&root);
        app.platform = crate::platform::Platform::Web;
        app.browser.tags.make("Live").expect("a new tag");
        type Done = fn(&DrawbarApp) -> bool;
        let press = |app: &mut DrawbarApp, keys: Vec<egui::Event>, what: &str, done: Done| {
            let mut window = eframe::Frame::_new_kittest();
            let input = crate::testing::screen(egui::vec2(1280.0, 720.0), keys);
            crate::testing::run(&ctx, input, |ctx| app.update(ctx, &mut window));
            until(&ctx, app, what, done);
        };
        fn undoes(app: &DrawbarApp) -> bool {
            app.store.as_ref().is_some_and(Store::undoes)
        }
        let undoable: Done = |app| app.timeline.next_undo().is_some() && undoes(app);
        let redoable: Done = |app| app.timeline.next_redo().is_some() && undoes(app);
        press(&mut app, Vec::new(), "the tag is made", undoable);
        let key = |modifiers| egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let command = egui::Modifiers::COMMAND;
        press(&mut app, vec![key(command)], "⌘Z undid it", redoable);
        let shift = command.plus(egui::Modifiers::SHIFT);
        let redone: Done = |app| app.timeline.next_redo().is_none() && undoes(app);
        press(&mut app, vec![key(shift)], "⇧⌘Z redid it", redone);
    }

    /// A save refused where nothing may be written is said without waiting for input.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_save_refused_in_a_read_only_library_asks_for_the_frame_that_says_so() {
        use eframe::App as _;

        let (root, _) = crate::store::tests::newer_drawbar_wrote();
        let (ctx, mut app, id) = edited_sample(&root);
        let run = |app: &mut DrawbarApp, time: f64| {
            let mut window = eframe::Frame::_new_kittest();
            let mut input = crate::testing::screen(egui::vec2(1280.0, 720.0), Vec::new());
            input.time = Some(time);
            crate::testing::run(&ctx, input, |ctx| app.update(ctx, &mut window))
        };
        for n in 0..40 {
            run(&mut app, 100.0 + f64::from(n) * 0.1);
        }
        act(&ctx, &mut app, vec![browser::Act::Export(id)]);
        assert!(app.document.awaits_save(id, &app.workspace));

        let output = run(&mut app, 104.2);

        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert_eq!(
            delay,
            std::time::Duration::ZERO,
            "another frame is asked for"
        );
        run(&mut app, 104.21);
        assert!(!app.document.awaits_save(id, &app.workspace));
    }

    /// The app over no library, taking its keys as the browser build does.
    fn keyed() -> (egui::Context, DrawbarApp) {
        let ctx = crate::testing::context();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        app.platform = crate::platform::Platform::Web;
        (ctx, app)
    }

    /// One frame with `events`, and every word it painted.
    fn input(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        events: Vec<egui::Event>,
    ) -> Vec<crate::testing::Word> {
        use eframe::App as _;

        let mut window = eframe::Frame::_new_kittest();
        let input = crate::testing::screen(egui::vec2(1280.0, 720.0), events);
        let output = crate::testing::run(ctx, input, |ctx| app.update(ctx, &mut window));
        crate::testing::painted(&output)
    }

    /// ⌘Z, or ⇧⌘Z where it redoes.
    fn undo_key(redo: bool) -> egui::Event {
        let shift = match redo {
            true => egui::Modifiers::SHIFT,
            false => egui::Modifiers::NONE,
        };
        egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND.plus(shift),
        }
    }

    /// A new document of `kind`, in front, and the words its first frames painted.
    fn in_front(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        kind: crate::workspace::Fresh,
    ) -> (u64, Vec<crate::testing::Word>) {
        let id = app.workspace.create(kind, &mut app.log).unwrap();
        app.tabs.open(id);
        input(ctx, app, Vec::new());
        (id, input(ctx, app, Vec::new()))
    }

    fn bytes(app: &DrawbarApp, id: u64) -> Vec<u8> {
        app.workspace.get(id).expect("still open").bytes.to_vec()
    }

    /// The middle of the knob captioned `caption`, whose stored number is painted under
    /// it.
    fn dial(said: &[crate::testing::Word], caption: &str) -> egui::Pos2 {
        let at = said
            .iter()
            .position(|word| word.text == caption)
            .unwrap_or_else(|| panic!("{caption} was never painted"));
        let number = said[at + 1].rect;
        egui::pos2(number.left() + 21.0, number.top() - 23.0)
    }

    /// What the Undo line reads, and whether it may be picked.
    fn undo_line(app: &DrawbarApp) -> (String, bool) {
        let offer = app
            .offer(crate::menu::Command::Undo)
            .expect("always offered");
        (offer.label, offer.enabled)
    }

    /// How many steps Undo and Redo reach.
    fn steps(app: &DrawbarApp) -> (usize, usize) {
        let (_, done, undone) = app.timeline.shown();
        (done, undone)
    }

    #[test]
    fn a_frame_reads_each_gesture_off_its_input_as_egui_reports_it() {
        let ctx = crate::testing::context();
        let at = egui::pos2(100.0, 100.0);
        let gesture_of = |events: Vec<egui::Event>| {
            let input = crate::testing::screen(egui::vec2(400.0, 400.0), events);
            crate::testing::run(&ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut text = String::new();
                    ui.put(
                        egui::Rect::from_min_size(egui::pos2(10.0, 300.0), egui::vec2(200.0, 30.0)),
                        egui::TextEdit::singleline(&mut text).id(egui::Id::new("box")),
                    );
                });
            });
            super::gesture(&ctx)
        };
        assert_eq!(
            gesture_of(vec![egui::Event::PointerMoved(at)]),
            Gesture::Over
        );
        assert_eq!(
            gesture_of(vec![crate::testing::button(at, true)]),
            Gesture::Dragging,
            "a press begins a gesture in its own frame"
        );
        let below = at + egui::vec2(0.0, 30.0);
        assert_eq!(
            gesture_of(vec![egui::Event::PointerMoved(below)]),
            Gesture::Dragging
        );
        assert_eq!(
            gesture_of(vec![crate::testing::button(below, false)]),
            Gesture::Dragging,
            "the frame of the release is the gesture's last"
        );
        assert_eq!(gesture_of(Vec::new()), Gesture::Over);

        let in_box = egui::pos2(50.0, 315.0);
        gesture_of(crate::testing::click(in_box));
        assert_eq!(
            gesture_of(vec![egui::Event::Text("a".into())]),
            Gesture::Focused(egui::Id::new("box"))
        );
        assert_eq!(
            gesture_of(vec![crate::testing::button(at, true)]),
            Gesture::Dragging,
            "a press elsewhere takes the box's focus in the frame of the press"
        );
    }

    /// egui's own controls, drawn in the same places each frame, which change one
    /// document.
    #[derive(Default)]
    struct Controls {
        level: f64,
        clicks: u32,
        text: String,
        /// Two boxes that change the document only when they are left.
        typed: [String; 2],
        kept: [String; 2],
    }

    const SLIDER: egui::Pos2 = egui::pos2(10.0, 100.0);
    const A: egui::Pos2 = egui::pos2(40.0, 212.0);
    const B: egui::Pos2 = egui::pos2(130.0, 212.0);
    const BOX: egui::Pos2 = egui::pos2(60.0, 312.0);
    const NOWHERE: egui::Pos2 = egui::pos2(300.0, 380.0);
    const FIELDS: [egui::Pos2; 2] = [egui::pos2(10.0, 340.0), egui::pos2(120.0, 340.0)];

    impl Controls {
        fn draw(&mut self, ui: &mut egui::Ui) {
            let at = |left: egui::Pos2, width: f32| {
                egui::Rect::from_min_size(left, egui::vec2(width, 24.0))
            };
            let slider = egui::Slider::new(&mut self.level, -12.7..=12.7).show_value(false);
            ui.put(at(SLIDER, 200.0), slider);
            if ui
                .put(at(A - egui::vec2(30.0, 12.0), 60.0), egui::Button::new("A"))
                .clicked()
            {
                self.clicks += 1;
            }
            if ui
                .put(at(B - egui::vec2(30.0, 12.0), 60.0), egui::Button::new("B"))
                .clicked()
            {
                self.clicks += 10;
            }
            let text = egui::TextEdit::singleline(&mut self.text).id(egui::Id::new("box"));
            ui.put(at(BOX - egui::vec2(50.0, 12.0), 200.0), text);
            for (field, left) in FIELDS.into_iter().enumerate() {
                let text = egui::TextEdit::singleline(&mut self.typed[field]);
                if ui.put(at(left, 100.0), text).lost_focus() {
                    self.kept[field].clone_from(&self.typed[field]);
                }
            }
        }

        fn working(&self) -> Working {
            let [first, second] = &self.kept;
            let held = format!(
                "{} {} {} {first} {second}",
                self.level, self.clicks, self.text
            );
            Working::Body(held.into_bytes().into())
        }
    }

    impl crate::timeline::Documents for Controls {
        fn holds(&self, _: u64, working: &mut Working) -> bool {
            *working == self.working()
        }

        fn hold(&mut self, _: u64, _: &Working) -> bool {
            false
        }
    }

    /// [`Controls`] in a window, followed frame by frame as the app follows a document.
    struct Bench {
        ctx: egui::Context,
        controls: Controls,
        timeline: Timeline,
    }

    impl Bench {
        fn new() -> Bench {
            Bench {
                ctx: crate::testing::context(),
                controls: Controls::default(),
                timeline: Timeline::default(),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let began = self.ctx.memory(|memory| memory.focused());
            let before = self.controls.working();
            let input = crate::testing::screen(egui::vec2(400.0, 400.0), events);
            let controls = &mut self.controls;
            crate::testing::run(&self.ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| controls.draw(ui));
            });
            let after = self.controls.working();
            let change = Change {
                id: 1,
                label: "Edit".to_string(),
                before,
                after,
                revert: false,
            };
            let changes = (change.before != change.after).then_some(change);
            follow(
                &mut self.timeline,
                &self.ctx,
                began,
                changes.into_iter().collect(),
                &self.controls,
            );
        }

        /// The pointer goes down at `at` in one frame and up in the next.
        fn click(&mut self, at: egui::Pos2) {
            self.frame(vec![
                egui::Event::PointerMoved(at),
                crate::testing::button(at, true),
            ]);
            self.frame(vec![crate::testing::button(at, false)]);
        }

        fn focused(&self) -> Option<egui::Id> {
            self.ctx.memory(|memory| memory.focused())
        }

        fn steps(&self) -> usize {
            self.timeline.shown().1
        }
    }

    #[test]
    fn two_clicks_with_no_idle_frame_between_are_two_steps() {
        let mut bench = Bench::new();
        bench.frame(Vec::new());

        bench.click(A);
        bench.click(A);
        bench.frame(Vec::new());

        assert_eq!(bench.controls.clicks, 2);
        assert_eq!(bench.steps(), 2);
    }

    #[test]
    fn a_slider_drag_is_one_step_from_its_press_to_its_release() {
        let mut bench = Bench::new();
        let off_the_handle = SLIDER + egui::vec2(20.0, 12.0);
        bench.frame(vec![egui::Event::PointerMoved(off_the_handle)]);

        bench.frame(vec![crate::testing::button(off_the_handle, true)]);
        assert_ne!(bench.controls.level, 0.0, "the press moved the handle");
        let mut at = off_the_handle;
        for _ in 0..3 {
            at += egui::vec2(20.0, 0.0);
            bench.frame(vec![egui::Event::PointerMoved(at)]);
        }
        bench.frame(vec![crate::testing::button(at, false)]);
        bench.frame(Vec::new());

        assert_eq!(bench.steps(), 1);
    }

    #[test]
    fn typing_in_a_box_is_one_step_until_the_pointer_is_pressed() {
        let mut bench = Bench::new();
        bench.frame(Vec::new());
        bench.click(BOX);
        for typed in ["a", "b"] {
            bench.frame(vec![egui::Event::Text(typed.into())]);
        }
        assert_eq!(bench.steps(), 1, "the typing so far is one step");

        bench.click(BOX + egui::vec2(-40.0, 0.0));
        assert_eq!(bench.focused(), Some(egui::Id::new("box")));
        bench.frame(vec![egui::Event::Text("c".into())]);
        bench.click(NOWHERE);
        bench.frame(Vec::new());

        assert!(bench.controls.text.contains('c'));
        assert_eq!(bench.steps(), 2);
    }

    #[test]
    fn a_box_left_with_tab_and_the_box_tab_goes_to_are_two_steps() {
        let mut bench = Bench::new();
        bench.frame(Vec::new());
        bench.click(FIELDS[0] + egui::vec2(20.0, 12.0));
        bench.frame(vec![egui::Event::Text("a".into())]);
        assert_eq!(bench.steps(), 0, "the box changes nothing until it is left");

        bench.frame(vec![crate::testing::key(egui::Key::Tab)]);
        bench.frame(vec![egui::Event::Text("b".into())]);
        bench.click(NOWHERE);
        bench.frame(Vec::new());

        assert_eq!(bench.controls.kept, ["a", "b"]);
        assert_eq!(bench.steps(), 2);
    }

    #[test]
    fn arrow_keys_on_a_focused_control_are_one_step_until_a_press() {
        let mut bench = Bench::new();
        bench.frame(Vec::new());
        bench.frame(vec![crate::testing::key(egui::Key::Tab)]);
        bench.frame(Vec::new());
        assert!(bench.focused().is_some(), "Tab focused the slider");

        for _ in 0..2 {
            bench.frame(vec![crate::testing::key(egui::Key::ArrowRight)]);
        }
        assert!(bench.controls.level > 0.0, "the arrows moved the slider");
        assert_eq!(bench.steps(), 1);
        bench.click(B);
        bench.frame(Vec::new());

        assert_eq!(bench.controls.clicks, 10);
        assert_eq!(bench.steps(), 2);
    }

    #[test]
    fn a_focused_control_that_keeps_focus_while_controls_are_clicked_merges_nothing() {
        let mut bench = Bench::new();
        bench.frame(Vec::new());
        for _ in 0..2 {
            bench.frame(vec![crate::testing::key(egui::Key::Tab)]);
        }
        bench.frame(Vec::new());
        let a = bench.focused().expect("Tab focused the button A");

        bench.click(A);
        bench.click(A);
        assert_eq!(bench.focused(), Some(a), "a click on A leaves it focused");
        bench.click(B);
        assert_eq!(bench.focused(), None, "a press elsewhere takes its focus");
        bench.frame(Vec::new());

        assert_eq!(bench.controls.clicks, 12);
        assert_eq!(bench.steps(), 3);
    }

    #[test]
    fn dragging_a_knob_through_several_values_is_one_step_that_undo_takes_back_whole() {
        let (ctx, mut app) = keyed();
        let (id, said) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let on_dial = dial(&said, "PROGRAM LEVEL");
        let before = bytes(&app, id);

        input(&ctx, &mut app, vec![egui::Event::PointerMoved(on_dial)]);
        input(&ctx, &mut app, vec![crate::testing::button(on_dial, true)]);
        let mut values = Vec::new();
        for up in [20.0, 40.0, 60.0] {
            let at = on_dial - egui::vec2(0.0, up);
            input(&ctx, &mut app, vec![egui::Event::PointerMoved(at)]);
            values.push(bytes(&app, id));
        }
        let top = on_dial - egui::vec2(0.0, 60.0);
        input(&ctx, &mut app, vec![crate::testing::button(top, false)]);
        input(&ctx, &mut app, Vec::new());
        values.dedup();
        assert!(values.len() >= 2, "the drag passed through several values");
        assert_eq!(steps(&app), (1, 0));

        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), before, "the value before the drag is back");
    }

    #[test]
    fn each_click_on_a_button_is_a_step_of_its_own() {
        let (ctx, mut app) = keyed();
        let (id, said) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let plus = crate::testing::where_(&said, "+").center();
        let before = bytes(&app, id);

        input(&ctx, &mut app, vec![egui::Event::PointerMoved(plus)]);
        input(&ctx, &mut app, vec![crate::testing::button(plus, true)]);
        input(&ctx, &mut app, vec![crate::testing::button(plus, false)]);
        let once = bytes(&app, id);
        input(&ctx, &mut app, vec![crate::testing::button(plus, true)]);
        input(&ctx, &mut app, vec![crate::testing::button(plus, false)]);
        input(&ctx, &mut app, Vec::new());
        assert_ne!(once, before, "the first click changed the value");
        assert_ne!(bytes(&app, id), once, "and so did the second");

        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), once, "the second click is undone alone");
        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), before);
    }

    #[test]
    fn typing_in_a_note_is_one_step_once_focus_leaves_it() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Text);
        let page = egui::pos2(600.0, 500.0);
        let before = bytes(&app, id);

        input(&ctx, &mut app, crate::testing::click(page));
        input(&ctx, &mut app, Vec::new());
        for typed in ["a", "b", "c"] {
            input(&ctx, &mut app, vec![egui::Event::Text(typed.into())]);
        }
        assert_eq!(bytes(&app, id), b"abc");
        let outside = egui::pos2(150.0, 600.0);
        input(&ctx, &mut app, crate::testing::click(outside));
        input(&ctx, &mut app, Vec::new());
        assert_eq!(steps(&app), (1, 0), "the visit is one step");

        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), before);
    }

    #[test]
    fn a_box_committed_by_a_press_on_a_knob_and_the_drag_that_press_begins_are_two_steps() {
        let (ctx, mut app) = keyed();
        let (id, said) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let on_dial = dial(&said, "PROGRAM LEVEL");
        let before = bytes(&app, id);
        let click = || {
            vec![
                crate::testing::button(on_dial, true),
                crate::testing::button(on_dial, false),
            ]
        };
        input(&ctx, &mut app, vec![egui::Event::PointerMoved(on_dial)]);
        input(&ctx, &mut app, click());
        input(&ctx, &mut app, click());
        input(&ctx, &mut app, Vec::new());
        input(&ctx, &mut app, vec![egui::Event::Text("5".into())]);
        assert_eq!(
            bytes(&app, id),
            before,
            "the box commits only when it is left"
        );

        input(&ctx, &mut app, vec![crate::testing::button(on_dial, true)]);
        let typed = bytes(&app, id);
        assert_ne!(typed, before, "the press elsewhere committed the box");
        for up in [20.0, 40.0] {
            let at = on_dial - egui::vec2(0.0, up);
            input(&ctx, &mut app, vec![egui::Event::PointerMoved(at)]);
        }
        let top = on_dial - egui::vec2(0.0, 40.0);
        input(&ctx, &mut app, vec![crate::testing::button(top, false)]);
        input(&ctx, &mut app, Vec::new());
        assert_ne!(bytes(&app, id), typed, "the drag turned the knob");

        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), typed, "the drag is undone alone");
        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), before);
    }

    #[test]
    fn a_frame_with_no_edit_records_nothing() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        turn_gain(&ctx, &mut app, id, "40");
        let shown = app.timeline.shown();

        input(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(egui::pos2(600.0, 400.0))],
        );
        input(
            &ctx,
            &mut app,
            crate::testing::click(egui::pos2(600.0, 700.0)),
        );
        input(&ctx, &mut app, Vec::new());

        assert_eq!(app.timeline.shown(), shown);
    }

    /// The app with the session `Ivy` of two WAVs, its tab open on the first, and the ids
    /// of its folder and WAVs.
    fn in_session() -> (egui::Context, DrawbarApp, u64, [u64; 2]) {
        use drawbar_format::{take::folder::SetShape, wav};
        let (ctx, mut app) = keyed();
        let dir = crate::store::LibPath::parse("Ivy").unwrap();
        let settings = wav::Settings {
            shape: Some(SetShape::PerNote),
            ..wav::Settings::default()
        };
        let ids = [("Ivy_C3.wav", 48), ("Ivy_D3.wav", 50)].map(|(name, note)| {
            let take = crate::newpiano::tests::take(&[(note, -6.0)]);
            let bytes = wav::with_settings(&take, &settings).unwrap();
            let origin = crate::workspace::Origin::Fresh;
            let id = app
                .workspace
                .ingest(name.to_string(), origin, bytes, &mut app.log);
            app.workspace.place(id, dir.join(name));
            id
        });
        let root = crate::store::LibPath::root();
        app.browser
            .folders
            .named_or_made(&root, "Ivy", &app.workspace)
            .unwrap();
        let folder = app.browser.folders.id_of(&dir).unwrap();
        app.tabs.open_session(folder, ids[0]);
        (0..3).for_each(|_| _ = input(&ctx, &mut app, Vec::new()));
        (ctx, app, folder, ids)
    }

    /// Mark a hit in the WAV `id`, as an edit of it does.
    fn mark_hit(ctx: &egui::Context, app: &mut DrawbarApp, id: u64) {
        use drawbar_format::wav;
        let marks = wav::Marks {
            regions: vec![wav::Region {
                start: 0,
                frames: 1000,
                label: "048-b0-v00".into(),
            }],
            loops: Vec::new(),
        };
        let marked = wav::with_marks(&bytes(app, id), &marks).unwrap();
        let cause = crate::workspace::Cause::User;
        app.workspace.replace_bytes(id, marked, cause, &mut app.log);
        input(ctx, app, Vec::new());
        assert!(app.workspace.get(id).unwrap().is_unsaved());
    }

    #[test]
    fn undo_and_redo_in_a_session_leave_its_tab_in_front_of_one_to_its_right() {
        let (ctx, mut app, folder, [picked, _]) = in_session();
        let program = crate::workspace::Fresh::Program;
        let other = app.workspace.create(program, &mut app.log).unwrap();
        app.tabs.open(other);
        app.tabs.open_session(folder, picked);
        input(&ctx, &mut app, Vec::new());
        let before = bytes(&app, picked);
        mark_hit(&ctx, &mut app, picked);
        let marked = bytes(&app, picked);

        for (redo, holds) in [(false, before), (true, marked)] {
            input(&ctx, &mut app, vec![undo_key(redo)]);
            input(&ctx, &mut app, Vec::new());
            assert!(bytes(&app, picked) == holds, "redo {redo}: the edit moved");
            assert_eq!(
                app.tabs.showing(),
                Spot::Session { folder, picked },
                "redo {redo}"
            );
        }
    }

    #[test]
    fn undo_of_an_edit_of_another_wav_of_the_session_picks_it_in_the_sessions_tab() {
        let (ctx, mut app, folder, [first, second]) = in_session();
        let before = bytes(&app, first);
        mark_hit(&ctx, &mut app, first);
        app.tabs.open_session(folder, second);
        input(&ctx, &mut app, Vec::new());

        input(&ctx, &mut app, vec![undo_key(false)]);
        input(&ctx, &mut app, Vec::new());

        assert!(bytes(&app, first) == before, "the edit was taken back");
        let picked = first;
        assert_eq!(app.tabs.showing(), Spot::Session { folder, picked });
        assert_eq!(app.tabs.documents().count(), 1, "the session's tab alone");
    }

    /// A WAV of a session can have a tab of its own too, as one opened before it joined.
    #[test]
    fn undo_of_an_edit_stays_in_the_wavs_own_tab_or_the_sessions_whichever_is_in_front() {
        let (ctx, mut app, folder, [picked, other]) = in_session();
        let own = Spot::Document(picked);
        let session = Spot::Session { folder, picked };
        app.tabs.open_session(folder, other);
        app.tabs.open(picked);
        let cases = [
            (other, own, own),
            (picked, own, own),
            (picked, session, session),
            (picked, Spot::Library, own),
        ];
        for (shown, front, after) in cases {
            app.tabs.open_session(folder, shown);
            app.tabs.show(front);
            input(&ctx, &mut app, Vec::new());
            let before = bytes(&app, picked);
            mark_hit(&ctx, &mut app, picked);

            input(&ctx, &mut app, vec![undo_key(false)]);
            input(&ctx, &mut app, Vec::new());

            let case = format!("the session on WAV {shown}, {front:?} in front");
            assert!(bytes(&app, picked) == before, "{case}: taken back");
            assert_eq!(app.tabs.showing(), after, "{case}");
            assert_eq!(app.tabs.documents().count(), 2, "{case}: no tab is added");
        }
    }

    #[test]
    fn close_tab_asks_before_closing_a_session_with_unsaved_wavs() {
        let (ctx, mut app, folder, [picked, _]) = in_session();
        let close = |app: &mut DrawbarApp| {
            let mut window = eframe::Frame::_new_kittest();
            let mut acts = Vec::new();
            app.run(&ctx, &mut window, crate::menu::Command::CloseTab, &mut acts);
            act(&ctx, app, acts);
            (0..2).for_each(|_| _ = input(&ctx, app, Vec::new()));
        };
        mark_hit(&ctx, &mut app, picked);
        close(&mut app);
        assert_eq!(app.tabs.showing(), Spot::Session { folder, picked });
        assert_eq!(app.tabs.closing, Some(folder), "the session asked about");
        assert!(app.workspace.get(picked).unwrap().is_unsaved());

        app.tabs.closing = None;
        app.workspace.revert(picked, &mut app.log);
        close(&mut app);
        assert_eq!(
            app.tabs.sessions().count(),
            0,
            "nothing unsaved, no question"
        );
    }

    #[test]
    fn removing_the_wav_a_session_shows_moves_its_tab_to_another_until_none_is_left() {
        let (ctx, mut app, folder, ids) = in_session();
        for (gone, left) in [(ids[0], Some(ids[1])), (ids[1], None)] {
            app.workspace.remove(gone, &mut app.log);
            (0..3).for_each(|_| _ = input(&ctx, &mut app, Vec::new()));
            let shown = left.map_or(Spot::Library, |picked| Spot::Session { folder, picked });
            assert_eq!(app.tabs.showing(), shown, "after {gone} went");
        }
        assert_eq!(
            app.tabs.documents().count(),
            0,
            "no tab is left on the folder"
        );
    }

    #[test]
    fn removing_the_folder_of_a_session_leaves_its_wav_in_a_tab_of_its_own() {
        let (ctx, mut app, folder, [picked, _]) = in_session();
        act(&ctx, &mut app, vec![browser::Act::RemoveFolder(folder)]);
        input(&ctx, &mut app, Vec::new());
        assert_eq!(app.browser.folders.path_of(folder), None, "it was removed");
        assert_eq!(app.tabs.showing(), Spot::Document(picked));
        assert_eq!(app.tabs.sessions().count(), 0);
    }

    #[test]
    fn view_document_brings_a_session_forward_and_is_checked_on_it() {
        use crate::menu::Command;
        let (ctx, mut app, folder, [picked, _]) = in_session();
        app.tabs.show(Spot::Library);
        let mut window = eframe::Frame::_new_kittest();
        let mut acts = Vec::new();
        app.run(&ctx, &mut window, Command::Document, &mut acts);
        act(&ctx, &mut app, acts);
        assert_eq!(app.tabs.showing(), Spot::Session { folder, picked });
        let offer = app.offer_now(&ctx, Command::Document).unwrap();
        assert_eq!(offer.checked, Some(true));
    }

    #[test]
    fn undo_of_an_edit_brings_its_document_to_the_front() {
        let (ctx, mut app) = keyed();
        let (edited, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        turn_gain(&ctx, &mut app, edited, "40");
        let (other, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        assert_eq!(app.tabs.active(), Some(other));

        input(&ctx, &mut app, vec![undo_key(false)]);

        assert_eq!(app.tabs.active(), Some(edited));
    }

    #[test]
    fn the_undo_key_takes_back_an_edit_while_a_control_that_is_no_field_has_focus() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let before = bytes(&app, id);
        turn_gain(&ctx, &mut app, id, "40");
        input(&ctx, &mut app, vec![crate::testing::key(egui::Key::Tab)]);
        input(&ctx, &mut app, Vec::new());
        let focused = ctx.memory(|memory| memory.focused()).expect("Tab focused");
        assert!(egui::TextEdit::load_state(&ctx, focused).is_none());

        input(&ctx, &mut app, vec![undo_key(false)]);

        assert_eq!(bytes(&app, id), before);
    }

    #[test]
    fn the_undo_key_in_a_field_being_typed_in_takes_back_no_step() {
        let (ctx, mut app) = keyed();
        let (program, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let turned = turn_gain(&ctx, &mut app, program, "40");
        in_front(&ctx, &mut app, crate::workspace::Fresh::Text);
        input(
            &ctx,
            &mut app,
            crate::testing::click(egui::pos2(600.0, 500.0)),
        );
        input(&ctx, &mut app, Vec::new());
        input(&ctx, &mut app, vec![egui::Event::Text("a".into())]);
        let shown = steps(&app);

        input(&ctx, &mut app, vec![undo_key(false)]);

        assert_eq!(bytes(&app, program), turned);
        assert_eq!(steps(&app).1, shown.1, "nothing went to Redo");
    }

    #[test]
    fn revert_is_a_step_whose_undo_brings_the_edits_back() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let changed = turn_gain(&ctx, &mut app, id, "40");
        act(&ctx, &mut app, vec![browser::Act::Revert(id)]);
        input(&ctx, &mut app, Vec::new());
        assert!(!app.workspace.get(id).unwrap().is_unsaved());
        assert_eq!(
            undo_line(&app),
            ("Undo Revert “untitled.ne5p”".into(), true)
        );

        input(&ctx, &mut app, vec![undo_key(false)]);

        assert_eq!(bytes(&app, id), changed);
        assert_eq!(undo_line(&app).0, "Undo Edit “untitled.ne5p”");
    }

    #[test]
    fn a_revert_picked_while_typing_is_a_step_whose_undo_brings_the_typing_back() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Text);
        input(
            &ctx,
            &mut app,
            crate::testing::click(egui::pos2(600.0, 500.0)),
        );
        input(&ctx, &mut app, Vec::new());
        for typed in ["a", "b"] {
            input(&ctx, &mut app, vec![egui::Event::Text(typed.into())]);
        }
        let typing = app.timeline.open();
        assert!(matches!(typing, Some(Gesture::Focused(_))), "{typing:?}");

        let mut acts = Vec::new();
        let mut window = eframe::Frame::_new_kittest();
        app.run(&ctx, &mut window, crate::menu::Command::Revert, &mut acts);
        act(&ctx, &mut app, acts);
        input(&ctx, &mut app, Vec::new());
        let focused = ctx.memory(|memory| memory.focused()).map(Gesture::Focused);
        assert_eq!(focused, typing, "the page keeps its focus");
        assert_eq!(bytes(&app, id), b"");
        input(
            &ctx,
            &mut app,
            crate::testing::click(egui::pos2(150.0, 600.0)),
        );
        input(&ctx, &mut app, vec![undo_key(false)]);

        assert_eq!(bytes(&app, id), b"ab");
        assert_eq!(undo_line(&app).0, "Undo Edit “untitled.txt”");
    }

    /// Run `acts` as a frame runs what its panels asked for.
    fn act(ctx: &egui::Context, app: &mut DrawbarApp, acts: Vec<browser::Act>) {
        let sync = crate::bring::writes(&app.device);
        let acts = app
            .document
            .settle(ctx, acts, &mut app.workspace, &sync, &mut app.log);
        browser::apply(
            &mut app.browser,
            &mut app.shell,
            acts,
            &mut app.workspace,
            &mut app.device,
            &mut app.tabs,
            &mut app.queue,
            &mut app.builds,
            &mut app.log,
        );
    }

    /// Turn the gain of the program `id` to `gain`, as a control does, in one frame.
    fn turn_gain(ctx: &egui::Context, app: &mut DrawbarApp, id: u64, gain: &str) -> Vec<u8> {
        let sets = [("center_panel.gain".into(), gain.into())];
        let changed = crate::fields::apply(&bytes(app, id), &sets).unwrap().1;
        app.workspace.replace_bytes(
            id,
            changed.clone(),
            crate::workspace::Cause::User,
            &mut app.log,
        );
        input(ctx, app, Vec::new());
        changed
    }

    /// The app over a library in `root`, taking its keys as the browser build does, with
    /// a new program filed in it and open in front.
    #[cfg(not(target_arch = "wasm32"))]
    fn filed(root: &crate::testing::Temp) -> (egui::Context, DrawbarApp, u64) {
        let (ctx, mut app) = opened_over(root);
        app.platform = crate::platform::Platform::Web;
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        app.tabs.open(id);
        until(&ctx, &mut app, "the library makes the file", |app| {
            idle(app) && app.timeline.next_undo().is_some()
        });
        (ctx, app, id)
    }

    fn idle(app: &DrawbarApp) -> bool {
        app.store.as_ref().is_some_and(Store::undoes)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn undo_after_a_save_takes_the_edit_back_and_leaves_the_file_as_saved() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app, id) = filed(&root);
        let before = bytes(&app, id);
        let changed = turn_gain(&ctx, &mut app, id, "40");
        let save = egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        input(&ctx, &mut app, vec![save]);
        until(&ctx, &mut app, "the save writes the file", |app| {
            idle(app) && root.read("untitled.ne5p") == changed
        });
        assert_eq!(
            undo_line(&app),
            ("Undo Edit “untitled.ne5p”".into(), true),
            "the save is passed over"
        );

        input(&ctx, &mut app, vec![undo_key(false)]);

        assert_eq!(bytes(&app, id), before);
        assert_eq!(
            root.read("untitled.ne5p"),
            changed,
            "the file stays as saved"
        );
        assert!(app.workspace.get(id).unwrap().is_unsaved());
        assert_eq!(undo_line(&app).0, "Undo Save “untitled.ne5p”");

        input(&ctx, &mut app, vec![undo_key(true)]);

        assert_eq!(bytes(&app, id), changed);
        assert!(!app.workspace.get(id).unwrap().is_unsaved());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_undo_whose_named_step_was_let_go_in_its_frame_takes_back_nothing() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app, id) = filed(&root);
        let changed = turn_gain(&ctx, &mut app, id, "40");
        let save = egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        input(&ctx, &mut app, vec![save]);
        until(&ctx, &mut app, "the save writes the file", |app| {
            idle(app) && root.read("untitled.ne5p") == changed
        });
        assert_eq!(undo_line(&app).0, "Undo Edit “untitled.ne5p”");
        let outside = replaced_outside(&mut app, id);

        input(&ctx, &mut app, vec![undo_key(false)]);
        until(&ctx, &mut app, "the library is idle", idle);

        assert_eq!(bytes(&app, id), outside);
        assert!(
            root.read("untitled.ne5p") == changed,
            "the file stays as saved"
        );
        assert_eq!(undo_line(&app).0, "Undo Save “untitled.ne5p”");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_save_and_an_undo_pressed_in_one_frame_save_the_edit_and_undo_it_beneath_the_save() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app, id) = filed(&root);
        let before = bytes(&app, id);
        let changed = turn_gain(&ctx, &mut app, id, "40");
        let save = egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };

        input(&ctx, &mut app, vec![save, undo_key(false)]);
        until(&ctx, &mut app, "the save writes the file", |app| {
            idle(app) && root.read("untitled.ne5p") == changed
        });
        assert_eq!(bytes(&app, id), before);
        assert!(app.workspace.get(id).unwrap().is_unsaved());

        input(&ctx, &mut app, vec![undo_key(true)]);
        assert_eq!(bytes(&app, id), changed);
        assert!(!app.workspace.get(id).unwrap().is_unsaved());
    }

    /// A click on the program's “+” and `undo` pressed in one frame, in the order given.
    fn click_and_undo(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        said: &[crate::testing::Word],
        undo_first: bool,
    ) {
        let plus = crate::testing::where_(said, "+").center();
        input(ctx, app, vec![egui::Event::PointerMoved(plus)]);
        let click = [
            crate::testing::button(plus, true),
            crate::testing::button(plus, false),
        ];
        let events = match undo_first {
            true => [vec![undo_key(false)], click.to_vec()].concat(),
            false => [click.to_vec(), vec![undo_key(false)]].concat(),
        };
        input(ctx, app, events);
        input(ctx, app, Vec::new());
    }

    #[test]
    fn a_click_and_an_undo_pressed_in_one_frame_undo_the_click() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let turned = turn_gain(&ctx, &mut app, id, "40");
        let said = input(&ctx, &mut app, Vec::new());

        click_and_undo(&ctx, &mut app, &said, false);

        assert_eq!(bytes(&app, id), turned, "the turn of the gain stands");
        assert_eq!(steps(&app), (1, 1));
        assert_eq!(undo_line(&app).0, "Undo Edit “untitled.ne5p”");
    }

    #[test]
    fn an_undo_pressed_before_a_click_in_one_frame_leaves_the_click_to_be_redone() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let turned = turn_gain(&ctx, &mut app, id, "40");
        let said = input(&ctx, &mut app, Vec::new());

        click_and_undo(&ctx, &mut app, &said, true);
        assert_eq!(bytes(&app, id), turned);
        input(&ctx, &mut app, vec![undo_key(true)]);

        assert_ne!(bytes(&app, id), turned, "Redo makes the click again");
        assert_eq!(steps(&app), (2, 0));
    }

    #[test]
    fn an_undo_and_a_redo_pressed_in_one_frame_run_in_that_order() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        turn_gain(&ctx, &mut app, id, "40");
        let last = turn_gain(&ctx, &mut app, id, "50");

        input(&ctx, &mut app, vec![undo_key(false), undo_key(true)]);

        assert_eq!(bytes(&app, id), last);
        assert_eq!(steps(&app), (2, 0));
    }

    /// Replace what `id` holds as a change from outside drawbar does, which is no step.
    fn replaced_outside(app: &mut DrawbarApp, id: u64) -> Vec<u8> {
        let sets = [("center_panel.gain".into(), "12".into())];
        let outside = crate::fields::apply(&bytes(app, id), &sets).unwrap().1;
        let cause = crate::workspace::Cause::Follow;
        app.workspace
            .replace_bytes(id, outside.clone(), cause, &mut app.log);
        outside
    }

    /// Two programs with their gains turned, the second's turn undone, and the first
    /// replaced from outside since the last frame. Returns the second and what it holds.
    fn redo_over_a_replaced_undo(ctx: &egui::Context, app: &mut DrawbarApp) -> (u64, Vec<u8>) {
        let (first, _) = in_front(ctx, app, crate::workspace::Fresh::Program);
        turn_gain(ctx, app, first, "40");
        let (second, _) = in_front(ctx, app, crate::workspace::Fresh::Program);
        let before = bytes(app, second);
        turn_gain(ctx, app, second, "40");
        input(ctx, app, vec![undo_key(false)]);
        replaced_outside(app, first);
        (second, before)
    }

    #[test]
    fn an_undo_and_a_redo_pressed_as_the_redos_step_goes_redo_what_the_undo_took() {
        let (ctx, mut app) = keyed();
        let (first, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let turned = turn_gain(&ctx, &mut app, first, "40");
        let (second, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        turn_gain(&ctx, &mut app, second, "40");
        input(&ctx, &mut app, vec![undo_key(false)]);
        replaced_outside(&mut app, second);

        input(&ctx, &mut app, vec![undo_key(false), undo_key(true)]);

        assert_eq!(
            bytes(&app, first),
            turned,
            "the first turn is undone and made again"
        );
        assert_eq!(steps(&app), (1, 0));
    }

    #[test]
    fn a_redo_and_an_undo_pressed_as_the_undos_step_goes_undo_what_the_redo_made() {
        let (ctx, mut app) = keyed();
        let (second, before) = redo_over_a_replaced_undo(&ctx, &mut app);

        input(&ctx, &mut app, vec![undo_key(true), undo_key(false)]);

        assert_eq!(
            bytes(&app, second),
            before,
            "the second turn is made and undone again"
        );
        assert_eq!(steps(&app), (0, 1));
    }

    #[test]
    fn a_redo_pressed_after_an_undo_whose_step_went_does_nothing() {
        let (ctx, mut app) = keyed();
        let (second, before) = redo_over_a_replaced_undo(&ctx, &mut app);

        input(&ctx, &mut app, vec![undo_key(false), undo_key(true)]);

        assert_eq!(bytes(&app, second), before, "the second turn stays undone");
        assert_eq!(steps(&app), (0, 1));
    }

    #[test]
    fn a_drag_back_to_where_it_began_and_an_undo_in_one_frame_take_back_nothing() {
        let (ctx, mut app) = keyed();
        let (id, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let turned = turn_gain(&ctx, &mut app, id, "40");
        let on_dial = dial(&input(&ctx, &mut app, Vec::new()), "PROGRAM LEVEL");
        input(&ctx, &mut app, vec![egui::Event::PointerMoved(on_dial)]);
        input(&ctx, &mut app, vec![crate::testing::button(on_dial, true)]);
        let away = on_dial - egui::vec2(0.0, 40.0);
        input(&ctx, &mut app, vec![egui::Event::PointerMoved(away)]);
        assert_ne!(bytes(&app, id), turned, "the drag moved the level");

        let back = egui::Event::PointerMoved(on_dial);
        input(&ctx, &mut app, vec![back, undo_key(false)]);
        input(&ctx, &mut app, vec![crate::testing::button(on_dial, false)]);
        input(&ctx, &mut app, Vec::new());

        assert_eq!(bytes(&app, id), turned, "the turn of the gain stands");
        assert_eq!(steps(&app), (1, 0), "and the drag is no step");
    }

    #[test]
    fn an_undo_picked_under_a_label_whose_step_has_since_gone_takes_back_nothing() {
        let (ctx, mut app) = keyed();
        let (first, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let turned = turn_gain(&ctx, &mut app, first, "40");
        let (second, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        turn_gain(&ctx, &mut app, second, "40");
        let labeled = app.aim(crate::menu::Command::Undo).expect("Undo aims");
        let outside = replaced_outside(&mut app, second);
        input(&ctx, &mut app, Vec::new());

        app.undoing.push(labeled);
        input(&ctx, &mut app, Vec::new());

        assert_eq!(bytes(&app, first), turned, "the first turn stands");
        assert_eq!(bytes(&app, second), outside);
        assert_eq!(steps(&app), (1, 0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_undo_picked_in_the_frame_after_another_takes_the_step_before_it() {
        let (ctx, mut app) = keyed();
        let (first, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        let made = bytes(&app, first);
        turn_gain(&ctx, &mut app, first, "40");
        let (second, _) = in_front(&ctx, &mut app, crate::workspace::Fresh::Program);
        turn_gain(&ctx, &mut app, second, "40");

        for _ in 0..2 {
            app.undoing.push(app.named.0);
            input(&ctx, &mut app, Vec::new());
        }

        assert_eq!(bytes(&app, first), made, "both turns are taken back");
        assert_eq!(steps(&app), (0, 2));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_undo_line_names_each_step_as_the_guide_does() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app, id) = filed(&root);
        turn_gain(&ctx, &mut app, id, "40");
        assert_eq!(undo_line(&app).0, "Undo Edit “untitled.ne5p”");

        let name = "gospel".to_string();
        act(&ctx, &mut app, vec![browser::Act::RenameLocal { id, name }]);
        until(&ctx, &mut app, "the library renames the file", |app| {
            idle(app) && root.at("gospel.ne5p").exists()
        });
        assert_eq!(undo_line(&app).0, "Undo Rename “untitled.ne5p”");

        turn_gain(&ctx, &mut app, id, "50");
        assert_eq!(undo_line(&app).0, "Undo Edit “gospel.ne5p”");
        act(&ctx, &mut app, vec![browser::Act::SaveDoc(id)]);
        until(&ctx, &mut app, "the save keeps the edit", |app| {
            idle(app) && !app.workspace.get(id).unwrap().is_unsaved()
        });
        assert_eq!(undo_line(&app).0, "Undo Edit “gospel.ne5p”");

        turn_gain(&ctx, &mut app, id, "60");
        act(&ctx, &mut app, vec![browser::Act::Revert(id)]);
        input(&ctx, &mut app, Vec::new());
        assert_eq!(undo_line(&app).0, "Undo Revert “gospel.ne5p”");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn undo_and_redo_wait_while_a_change_to_the_library_is_unanswered() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app, id) = filed(&root);
        let changed = turn_gain(&ctx, &mut app, id, "40");
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::from_secs(10));
        store.fault(crate::store::Fault::Stall);
        app.browser.tags.make("Live").expect("a new tag");
        input(&ctx, &mut app, Vec::new());

        assert_eq!(undo_line(&app), ("Undo".into(), false));
        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), changed, "nothing was undone");
        let store = app.store.as_mut().expect("a library");
        store.patience(std::time::Duration::ZERO);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_edit_of_a_slots_view_undoes_with_no_library_open_and_once_one_opens() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app) = keyed();
        let program = crate::workspace::Fresh::Program.bytes().unwrap();
        let at = drawbar_usb::Location { bank: 0, slot: 0 };
        let class = drawbar_usb::ObjectClass::Program;
        let id = app.workspace.view(
            "Grand.ne5p".into(),
            Origin::Device { class, at },
            program.clone(),
            &mut app.log,
        );
        app.tabs.open(id);
        input(&ctx, &mut app, Vec::new());
        let once = turn_gain(&ctx, &mut app, id, "40");
        turn_gain(&ctx, &mut app, id, "50");
        assert!(app.store.is_none());
        assert_eq!(undo_line(&app), ("Undo Edit “Grand.ne5p”".into(), true));

        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), once);

        app.open_library(&ctx, root.0.clone(), false);
        until_open(&ctx, &mut app);
        until(&ctx, &mut app, "the library is idle", idle);
        input(&ctx, &mut app, vec![undo_key(false)]);
        assert_eq!(bytes(&app, id), program);
    }

    /// End to end through the app's own frames: New makes a file, and the next run finds
    /// the asset where it was left.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn what_is_made_in_one_run_is_a_file_the_next_run_opens() {
        use eframe::App as _;

        let root = crate::testing::Temp::new();
        let (ctx, mut app) = opened_over(&root);
        app.browser.folders.take_ops();
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let bytes = app.workspace.get(id).unwrap().bytes.to_vec();
        frame(&ctx, &mut app);
        app.save(&mut crate::testing::Fake::default());
        app.on_exit(None);
        assert_eq!(root.read("untitled.ne5p"), bytes);

        let (_, again) = opened_over(&root);
        let names: Vec<&str> = again
            .workspace
            .listed()
            .map(|entity| entity.name.as_str())
            .collect();
        assert_eq!(names, ["untitled.ne5p"]);
    }

    /// Run frames until the library just asked for has opened.
    #[cfg(not(target_arch = "wasm32"))]
    fn until_open(ctx: &egui::Context, app: &mut DrawbarApp) {
        let open = |app: &DrawbarApp| {
            let place = app.browser.folders.place.as_ref();
            place.is_some_and(|at| !at.opening)
        };
        until(ctx, app, "the library opens", open);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn opening_another_library_replaces_the_count_of_the_last() {
        let (first, second) = (crate::testing::Temp::new(), crate::testing::Temp::new());
        let program = crate::workspace::Fresh::Program.bytes().unwrap();
        std::fs::write(first.at("Grand.ne5p"), program).unwrap();
        let (ctx, mut app) = opened_over(&first);
        assert_eq!(app.log.status().1, "1 file on this computer.");

        app.open_library(&ctx, second.0.clone(), false);
        until_open(&ctx, &mut app);
        assert_eq!(app.log.status().1, "No files on this computer.");
    }

    /// A library keeps no unsaved edit once another opens in its place, so leaving it
    /// asks first, and only a yes lets the edit go.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn leaving_a_library_asks_before_its_unsaved_edits_are_lost() {
        let (first, second) = (crate::testing::Temp::new(), crate::testing::Temp::new());
        let (ctx, mut app) = opened_over(&first);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let edited = crate::fields::apply(
            &app.workspace.get(id).unwrap().bytes,
            &[("center_panel.gain".into(), "96".into())],
        )
        .unwrap()
        .1;
        app.workspace
            .replace_bytes(id, edited, crate::workspace::Cause::User, &mut app.log);

        app.open_library(&ctx, second.0.clone(), false);
        let (title, answers) = app.browser.asking().expect("a question");
        assert_eq!(title, "Discard what this library cannot keep?");
        assert_eq!(answers, ["Cancel", "Discard"]);
        assert!(app.workspace.get(id).is_some(), "nothing left yet");
        let open = app.store.as_ref().map(|store| store.root().to_path_buf());
        assert_eq!(open, Some(first.0.clone()), "still the library open");

        let acts = app.browser.answer("Discard");
        assert!(app.switch_libraries(&ctx, acts).is_empty());
        until_open(&ctx, &mut app);
        let open = app.store.as_ref().map(|store| store.root().to_path_buf());
        assert_eq!(open, Some(second.0.clone()));
        assert!(app.workspace.get(id).is_none(), "discarded, as agreed");
    }

    /// Opening the library again, as File ▸ Open recent does for one that opened
    /// read-only, asks first as leaving it does, and only a yes lets the edit go.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn reopening_a_library_asks_before_its_unsaved_edits_are_lost() {
        let root = crate::testing::Temp::new();
        let (ctx, mut app) = opened_over(&root);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let edited = crate::fields::apply(
            &app.workspace.get(id).unwrap().bytes,
            &[("center_panel.gain".into(), "96".into())],
        )
        .unwrap()
        .1;
        app.workspace
            .replace_bytes(id, edited, crate::workspace::Cause::User, &mut app.log);
        let unsaved = |app: &DrawbarApp| app.workspace.listed().any(|entity| entity.is_unsaved());

        let reopen = vec![browser::Act::ReopenLibrary];
        assert!(app.switch_libraries(&ctx, reopen).is_empty());
        let (title, answers) = app.browser.asking().expect("a question");
        assert_eq!(title, "Discard what this library cannot keep?");
        assert_eq!(answers, ["Cancel", "Discard"]);
        assert!(unsaved(&app), "nothing left yet");

        let acts = app.browser.answer("Discard");
        assert!(app.switch_libraries(&ctx, acts).is_empty());
        until_open(&ctx, &mut app);
        assert!(!unsaved(&app), "discarded, as agreed");
    }

    /// A library that did not open is opened again from File ▸ Open recent, as
    /// one that opened read-only is.
    #[cfg(unix)]
    #[test]
    fn a_library_that_did_not_open_opens_again_from_the_recent_libraries() {
        use std::os::unix::fs::PermissionsExt;

        let root = crate::testing::Temp::new();
        let mode = |mode| std::fs::set_permissions(&root.0, std::fs::Permissions::from_mode(mode));
        mode(0o000).unwrap();
        let (ctx, mut app) = opened_over(&root);
        mode(0o755).unwrap();
        let note = |app: &DrawbarApp| app.browser.folders.place.as_ref()?.note.clone();
        assert!(note(&app).is_some_and(|note| note.starts_with("not opened")));

        let folders = &app.browser.folders;
        let open = folders.libraries.iter().find(|library| library.open);
        let reopen = browser::recent(folders, open.expect("the open library"));
        assert_eq!(reopen, Some(browser::Act::ReopenLibrary));
        assert!(app
            .switch_libraries(&ctx, reopen.into_iter().collect())
            .is_empty());
        until_open(&ctx, &mut app);
        assert_eq!(note(&app), None, "open");
    }

    fn open(storage: &dyn eframe::Storage) -> DrawbarApp {
        let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        cc.storage = Some(storage);
        DrawbarApp::with_library(&cc, None)
    }

    #[test]
    fn a_linked_documents_load_on_instrument_is_the_trees_act() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = DrawbarApp::with_library(&cc, None);
        let at = drawbar_usb::Location { bank: 6, slot: 3 };
        let fresh = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .expect("a fresh default");
        let bytes = app.workspace.get(fresh).expect("just made").bytes.to_vec();
        let id = app.workspace.ingest(
            "Africa Split.ne5p".into(),
            Origin::Device {
                class: drawbar_usb::ObjectClass::Program,
                at,
            },
            bytes,
            &mut app.log,
        );
        app.device.pretend_scanned(
            drawbar_usb::ObjectClass::Program,
            7,
            &["", "", "", "Africa Split"],
        );
        let print = app.workspace.get(id).unwrap().saved_print().unwrap();
        let class = drawbar_usb::ObjectClass::Program;
        crate::device::link_copy(&app.device.state, &mut app.workspace, id, class, at, print);

        let frame = |app: &mut DrawbarApp, events: Vec<egui::Event>| {
            let mut acts = Vec::new();
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 720.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.open_document(ui, id, &mut acts));
            });
            (output, acts)
        };
        let (output, _) = frame(&mut app, Vec::new());
        let button = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == browser::LOAD_ON_INSTRUMENT => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .expect("the header offers Load on instrument");

        let press = |pressed| egui::Event::PointerButton {
            pos: button,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, vec![egui::Event::PointerMoved(button)]);
        frame(&mut app, vec![press(true)]);
        let (_, acts) = frame(&mut app, vec![press(false)]);
        assert!(
            matches!(
                acts.as_slice(),
                [browser::Act::LoadOnInstrument {
                    class: drawbar_usb::ObjectClass::Program,
                    at: asked,
                }] if *asked == at
            ),
            "one act, the tree's, for Programs 7:4; got {} acts",
            acts.len()
        );
    }

    const SLOT: Location = Location { bank: 6, slot: 0 };

    /// The app with a program slot of the instrument picked, and what the slot holds. What
    /// is asked of the instrument waits where it can be read.
    fn slot_picked() -> (egui::Context, DrawbarApp, Vec<u8>) {
        let (ctx, mut app) = keyed();
        let class = ObjectClass::Program;
        let bytes = crate::workspace::Fresh::Program.bytes().unwrap();
        let crc = crate::workspace::print_of(&bytes).unwrap().crc;
        app.device
            .pretend_bodies(class, 7, &[Some(("Africa Split", crc))]);
        app.browser.check(browser::Item::Slot { class, at: SLOT });
        app.device.state.in_flight = Some(DeviceCmd::ScanClass { class }.words());
        input(&ctx, &mut app, Vec::new());
        (ctx, app, bytes)
    }

    /// The copy of the picked slot arrives, to be taken in by the next frame.
    fn copied(app: &mut DrawbarApp, bytes: &[u8]) {
        let class = ObjectClass::Program;
        app.device.pretend(DeviceEvent::Got {
            info: app
                .device
                .state
                .slot(class, SLOT)
                .flatten()
                .unwrap()
                .clone(),
            origin: Origin::Device { class, at: SLOT },
            bytes: bytes.to_vec(),
            why: Purpose::Copy,
        });
    }

    /// How many copies and how many loads wait for the instrument.
    fn asked_of_slots(app: &DrawbarApp) -> (usize, usize) {
        let queued = app.device.queued();
        let count = |of: fn(&DeviceCmd) -> bool| queued.iter().filter(|cmd| of(cmd)).count();
        (
            count(|cmd| matches!(cmd, DeviceCmd::CopyAll { .. })),
            count(|cmd| matches!(cmd, DeviceCmd::Select { .. })),
        )
    }

    /// Load on instrument discards what was edited on the panel, so a click begun on Copy
    /// to this computer, or made where it was, must not reach it.
    #[test]
    fn a_click_on_copy_that_the_copy_lands_during_loads_nothing() {
        use crate::testing::{button, button_of, click};

        let copy = browser::Bulk::Copy.label();
        for gone in [false, true] {
            for right in [false, true] {
                let (ctx, mut app, bytes) = slot_picked();
                let said = input(&ctx, &mut app, Vec::new());
                let (_, rect) = button_of(&ctx, &said, copy);
                let spot = match right {
                    true => rect.right_center() - egui::vec2(2.0, 0.0),
                    false => rect.left_center() + egui::vec2(2.0, 0.0),
                };
                input(&ctx, &mut app, click(spot));
                input(&ctx, &mut app, vec![button(spot, true)]);
                copied(&mut app, &bytes);
                let mut release = vec![button(spot, false)];
                release.extend(gone.then_some(egui::Event::PointerGone));
                let said = input(&ctx, &mut app, release);
                crate::testing::where_(&said, browser::LOAD_ON_INSTRUMENT);
                input(&ctx, &mut app, click(spot));
                let case = format!("right: {right}, gone: {gone}");
                assert_eq!(asked_of_slots(&app), (1, 0), "{case}");
            }
        }
    }

    #[test]
    fn a_click_in_the_frame_the_copy_lands_in_loads_nothing_and_the_next_on_load_does() {
        use crate::testing::{button_of, click};

        let (ctx, mut app, bytes) = slot_picked();
        let said = input(&ctx, &mut app, Vec::new());
        let (_, copy) = button_of(&ctx, &said, browser::Bulk::Copy.label());
        copied(&mut app, &bytes);
        let said = input(&ctx, &mut app, click(copy.center()));
        assert_eq!(asked_of_slots(&app), (0, 0), "as Load appears");

        let (_, load) = button_of(&ctx, &said, browser::LOAD_ON_INSTRUMENT);
        input(&ctx, &mut app, click(load.center()));
        assert_eq!(asked_of_slots(&app), (0, 1), "the first click meant for it");
    }

    #[test]
    fn enter_and_space_load_only_once_load_is_given_the_focus() {
        use crate::testing::{button_of, key};

        for press in [egui::Key::Enter, egui::Key::Space] {
            let (ctx, mut app, bytes) = slot_picked();
            let said = input(&ctx, &mut app, Vec::new());
            let (copy, _) = button_of(&ctx, &said, browser::Bulk::Copy.label());
            ctx.memory_mut(|memory| memory.request_focus(copy));
            input(&ctx, &mut app, vec![key(press)]);
            assert_eq!(asked_of_slots(&app), (1, 0), "{press:?} on Copy copies");

            copied(&mut app, &bytes);
            let said = input(&ctx, &mut app, vec![key(press)]);
            input(&ctx, &mut app, vec![key(press)]);
            assert_eq!(asked_of_slots(&app), (1, 0), "{press:?} after the swap");

            // The pointer resting on it changes nothing for the keyboard.
            let (load, rect) = button_of(&ctx, &said, browser::LOAD_ON_INSTRUMENT);
            let parked = vec![egui::Event::PointerMoved(rect.center())];
            input(&ctx, &mut app, parked);
            ctx.memory_mut(|memory| memory.request_focus(load));
            input(&ctx, &mut app, vec![key(press)]);
            assert_eq!(asked_of_slots(&app), (1, 1), "{press:?} on Load loads");
        }
    }

    #[test]
    fn a_slot_being_copied_here_is_not_asked_for_again_until_the_copy_ends() {
        let (ctx, mut app, _) = slot_picked();
        let said = input(&ctx, &mut app, Vec::new());
        let copy = crate::testing::where_(&said, browser::Bulk::Copy.label()).center();
        input(&ctx, &mut app, crate::testing::click(copy));
        input(&ctx, &mut app, crate::testing::click(copy));
        assert_eq!(asked_of_slots(&app), (1, 0), "waiting");

        app.device.state.in_flight = None;
        app.device.pump();
        input(&ctx, &mut app, crate::testing::click(copy));
        assert_eq!(asked_of_slots(&app), (0, 0), "running");

        let class = ObjectClass::Program;
        let other = Location { bank: 6, slot: 1 };
        let both = DeviceCmd::CopyAll {
            class,
            slots: vec![SLOT, other],
        };
        app.device.send(both, &mut app.log);
        let asked = app.device.queued().front().map(|cmd| cmd.label());
        let only = DeviceCmd::CopyAll {
            class,
            slots: vec![other],
        };
        assert_eq!(asked, Some(only.label()), "only the slot not being copied");
    }

    #[test]
    fn the_theme_choice_round_trips_and_cycles_home() {
        let mut choice = ThemeChoice::System;
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push(choice.stored());
            assert_eq!(ThemeChoice::read(choice.stored()), choice);
            choice = choice.next();
        }
        assert_eq!(seen, ["system", "light", "dark"]);
        assert_eq!(choice, ThemeChoice::System, "the cycle closes");
        // An unrecognized stored value reads as the unset choice.
        assert_eq!(ThemeChoice::read("moonlight"), ThemeChoice::System);
        assert_eq!(ThemeChoice::read(""), ThemeChoice::System);
    }

    fn luminance(color: egui::Color32) -> f32 {
        let channel = egui::ecolor::linear_f32_from_gamma_u8;
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }

    // Color32 stores premultiplied alpha, so measure the rendered color.
    fn over(fg: egui::Color32, bg: egui::Color32) -> egui::Color32 {
        let rest = 1.0 - fg.a() as f32 / 255.0;
        let mix = |fg: u8, bg: u8| (fg as f32 + bg as f32 * rest).round() as u8;
        egui::Color32::from_rgb(
            mix(fg.r(), bg.r()),
            mix(fg.g(), bg.g()),
            mix(fg.b(), bg.b()),
        )
    }

    fn contrast(fg: egui::Color32, bg: egui::Color32) -> f32 {
        let (a, b) = (luminance(over(fg, bg)), luminance(bg));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn named(visuals: &egui::Visuals) -> &'static str {
        match visuals.dark_mode {
            true => "dark",
            false => "light",
        }
    }

    #[test]
    fn every_accent_carries_against_the_panel_it_is_painted_on() {
        for visuals in [dark(), light()] {
            let (where_, panel) = (named(&visuals), visuals.panel_fill);
            for signal in [good, warn, bad] {
                let ratio = contrast(signal(&visuals), panel);
                assert!(ratio >= 4.5, "{where_}: {ratio:.2}:1");
            }
            let lit = contrast(accent(&visuals), panel);
            assert!(lit >= 3.0, "{where_} accent: {lit:.2}:1");
            // The untraveled track is quieter than a mark but must remain visible.
            let track = contrast(unlit(&visuals), panel);
            assert!(track >= 2.4, "{where_} track: {track:.2}:1");
            // Selection needs legible text and a fill distinct from the panel.
            let selected = visuals.selection.bg_fill;
            let ink = contrast(visuals.selection.stroke.color, selected);
            assert!(ink >= 4.5, "{where_} selected text: {ink:.2}:1");
            // The fill is quiet on purpose: a selected row's ink and weight carry it too.
            let fill = contrast(selected, panel);
            assert!(fill >= 1.25, "{where_} selected fill: {fill:.2}:1");
        }
    }

    #[test]
    fn weak_text_stays_legible_in_both_themes() {
        for visuals in [dark(), light()] {
            let (where_, panel) = (named(&visuals), visuals.panel_fill);
            let weak = contrast(visuals.weak_text_color(), panel);
            assert!(weak >= 3.0, "{where_} weak: {weak:.2}:1");
            let body = contrast(visuals.text_color(), panel);
            assert!(body >= 4.5, "{where_} body: {body:.2}:1");
        }
    }

    #[test]
    fn a_name_that_is_gone_is_plainly_dimmer_than_one_that_is_here_and_still_legible() {
        for visuals in [dark(), light()] {
            let (where_, panel) = (named(&visuals), visuals.panel_fill);
            let dimmed = contrast(gone(&visuals), panel);
            assert!(dimmed >= 4.5, "{where_} gone: {dimmed:.2}:1");
            let here = contrast(visuals.text_color(), panel);
            assert!(here >= 2.0 * dimmed, "{where_}: {here:.2}:1, {dimmed:.2}:1");
        }
    }

    /// A mid gray is too faint on the light panel.
    #[test]
    fn the_light_theme_uses_near_black_text() {
        let light = light();
        let panel = light.panel_fill;
        let body = contrast(light.text_color(), panel);
        assert!(body >= 12.0, "light body: {body:.2}:1");
        let heading = contrast(caption(&light), panel);
        assert!(heading >= 12.0, "light caption: {heading:.2}:1");
        // Weak text carries whole sentences in the inspector, so it needs body-text
        // contrast, not the 3.0 a large mark could get by with.
        let weak = contrast(light.weak_text_color(), panel);
        assert!(weak >= 4.5, "light weak: {weak:.2}:1");
    }

    #[test]
    fn a_caption_is_quieter_than_the_body_under_it_in_both_themes() {
        for visuals in [dark(), light()] {
            let (where_, panel) = (named(&visuals), visuals.panel_fill);
            let heading = contrast(caption(&visuals), panel);
            let body = contrast(visuals.text_color(), panel);
            assert!(heading >= 4.5, "{where_} caption: {heading:.2}:1");
            assert!(heading < body, "{where_}: {heading:.2}:1 vs {body:.2}:1");
        }
    }

    #[test]
    fn every_character_in_drawbar_text_has_a_glyph_in_every_family() {
        let faces = egui::epaint::text::Fonts::new(1.0, 2048, Default::default(), fonts());
        let written = written();
        assert!(written.contains_key(&'→'), "{written:?}");
        for (char, at) in written {
            for font in [
                egui::FontId::proportional(12.0),
                egui::FontId::new(12.0, bold()),
                egui::FontId::monospace(12.0),
            ] {
                assert!(
                    faces.has_glyph(&font, char),
                    "{char:?} (U+{:04X}), written at {at}, draws as an empty box in {:?}",
                    u32::from(char),
                    font.family
                );
            }
        }
    }

    /// Every non-ASCII character of a string or character literal drawbar compiles outside
    /// its tests, with the first `file:line` that writes it. Attributes, doc comments
    /// among them, are not drawn, so they are left out.
    fn written() -> std::collections::BTreeMap<char, String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = std::collections::BTreeMap::new();
        let mut files = vec![root.join("src/lib.rs"), root.join("src/main.rs")];
        while let Some(path) = files.pop() {
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let tokens = source
                .parse()
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let file = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            let mut modules = Vec::new();
            literals(tokens, &file, &mut found, &mut modules);
            let owner = match path.file_name().and_then(|name| name.to_str()) {
                Some("lib.rs" | "main.rs" | "mod.rs") => path.with_file_name(""),
                _ => path.with_extension(""),
            };
            files.extend(modules.into_iter().map(|name| {
                let flat = owner.join(format!("{name}.rs"));
                match flat.exists() {
                    true => flat,
                    false => owner.join(name).join("mod.rs"),
                }
            }));
        }
        found
    }

    /// Record the literals in `tokens` into `found`, and the names of the modules they
    /// declare in their own files into `modules`, skipping items built only for tests.
    fn literals(
        tokens: proc_macro2::TokenStream,
        file: &str,
        found: &mut std::collections::BTreeMap<char, String>,
        modules: &mut Vec<String>,
    ) {
        use proc_macro2::{Delimiter, TokenTree};
        let ends_item = |token: &TokenTree| match token {
            TokenTree::Group(group) => group.delimiter() == Delimiter::Brace,
            token => is_punct(Some(token), ';'),
        };
        let mut tokens = tokens.into_iter().peekable();
        while let Some(token) = tokens.next() {
            match token {
                TokenTree::Punct(hash) if hash.as_char() == '#' => {
                    let attribute = tokens.by_ref().find_map(|token| match token {
                        TokenTree::Group(group) => Some(group.stream().to_string()),
                        _ => None,
                    });
                    // ⚠️ The gated item runs to its first `;` or `{}` block, as every item
                    // drawbar builds only for tests does.
                    if attribute.as_deref().is_some_and(tests_only) {
                        tokens.by_ref().find(ends_item);
                    }
                }
                TokenTree::Ident(word) if word == "mod" => {
                    if let Some(TokenTree::Ident(name)) = tokens.next() {
                        if is_punct(tokens.peek(), ';') {
                            modules.push(name.to_string());
                        }
                    }
                }
                TokenTree::Group(group) => literals(group.stream(), file, found, modules),
                TokenTree::Literal(literal) => {
                    let line = literal.span().start().line;
                    let text = match syn::Lit::new(literal) {
                        syn::Lit::Str(text) => text.value(),
                        syn::Lit::Char(char) => char.value().to_string(),
                        _ => continue,
                    };
                    for char in text.chars().filter(|char| !char.is_ascii()) {
                        found
                            .entry(char)
                            .or_insert_with(|| format!("{file}:{line}"));
                    }
                }
                _ => {}
            }
        }
    }

    fn is_punct(token: Option<&proc_macro2::TokenTree>, char: char) -> bool {
        matches!(token, Some(proc_macro2::TokenTree::Punct(punct)) if punct.as_char() == char)
    }

    /// Whether an attribute builds its item only for tests.
    fn tests_only(attribute: &str) -> bool {
        let attribute = attribute.replace(' ', "");
        attribute == "cfg(test)" || attribute.starts_with("cfg(all(test,")
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_save_refused_in_a_read_only_library_is_said_once_for_save_and_for_export() {
        let refused = "“Marimba.nsmp” was not saved, because the library is read-only. The edit \
                       is kept and still unsaved.";
        for (press, carry) in [
            ("Save", browser::Act::SaveDoc as fn(u64) -> browser::Act),
            ("Export", browser::Act::Export),
        ] {
            let (root, _) = crate::store::tests::newer_drawbar_wrote();
            let (ctx, mut app, id) = edited_sample(&root);
            act(&ctx, &mut app, vec![carry(id)]);
            until(&ctx, &mut app, "the save is answered", |app| {
                !app.document.awaits_save(id, &app.workspace)
            });
            input(&ctx, &mut app, Vec::new());

            let said = app.log.iter().filter(|entry| entry.text == refused).count();
            assert_eq!(said, 1, "{press} is answered once");
        }
    }
}
