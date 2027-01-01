//! The center: one tab per open document, plus the library and the keyboard.
//!
//! A document tab shows an asset on this computer. Opening something from the instrument
//! copies it here first, so a tab always holds a working copy: editing it changes nothing
//! on the instrument until it is sent back. The library and the keyboard show what is
//! already there, so they hold nothing.

use drawbar_usb::ObjectClass;
use eframe::egui;

use crate::browser::{renamed, settled, Act, Kind};
use crate::folders::Folders;
use crate::icon::{painted, Glyph};
use crate::sessions::Sessions;
use crate::shell::new_button;
use crate::workspace::Workspace;

/// ⚠️ The strip's scroll id. The strip and the document body are drawn into the same
/// `Ui`, and egui salts an unsalted `ScrollArea` with only that `Ui`, so two of them
/// there would share one state and a wheel over the body would scroll the strip.
pub const SCROLL: &str = "tab_strip";

/// How tall the row of tabs is, on the canvas above the document card.
pub const HEIGHT: f32 = 36.0;

/// A tab: its height, its narrowest and widest, and the padding at each end.
const TAB: f32 = 30.0;
const TAB_LEAST: f32 = 104.0;
const TAB_MOST: f32 = 184.0;
const TAB_PAD: f32 = 10.0;

/// A tab's glyph, the gap after it, and the close button at its end.
const GLYPH: f32 = 13.0;
const GAP: f32 = 7.0;
const CLOSE: f32 = 18.0;

/// Which of the center's views a tab shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Spot {
    Document(u64),
    /// A folder of WAVs that is a session: its overview over the take editor of the WAV
    /// `picked`, both by id.
    Session {
        folder: u64,
        picked: u64,
    },
    Library,
    Keyboard,
}

impl Spot {
    /// The document it shows, if any: a session's picked WAV.
    fn document(self) -> Option<u64> {
        match self {
            Spot::Document(id) | Spot::Session { picked: id, .. } => Some(id),
            Spot::Library | Spot::Keyboard => None,
        }
    }
}

pub struct Tabs {
    /// ⚠️ [`Spot::Library`] is first and stays there: the center falls back to it, so
    /// nothing closes or moves it.
    open: Vec<Spot>,
    active: Spot,
    /// The class the keyboard tab shows, as the tree last set it. There is one keyboard
    /// tab, so the class is its state, not a separate tab.
    keyboard: Option<ObjectClass>,
    /// The tab last scrolled into view, so a tab that comes forward is scrolled to once.
    seen: Option<Spot>,
    /// The folder of a session tab the user is closing, while the app asks what becomes of
    /// its WAVs' unsaved edits.
    pub closing: Option<u64>,
    /// A WAV clicked open before it was read: it opens once it is, in its session's tab
    /// where it states one. See [`crate::sessions::opening`].
    pub waiting: Option<u64>,
    /// A session folder double-clicked open before its WAVs were read: it opens once
    /// they are. See [`crate::sessions::open_folder`].
    pub waiting_folder: Option<u64>,
    /// The document tab whose name is being typed in place.
    naming: Option<Naming>,
    /// The tab whose name the last click in the strip landed on.
    clicked: Option<Spot>,
}

/// A document tab's name being typed in place, waiting on Enter or Escape.
struct Naming {
    id: u64,
    text: String,
    /// True on the first frame, when the field takes focus and selects its text.
    fresh: bool,
}

impl Default for Tabs {
    fn default() -> Tabs {
        Tabs {
            open: vec![Spot::Library],
            active: Spot::Library,
            keyboard: None,
            seen: None,
            closing: None,
            waiting: None,
            waiting_folder: None,
            naming: None,
            clicked: None,
        }
    }
}

impl Tabs {
    /// Open a document, or bring a tab showing it forward: the one in front, else its own,
    /// else that of a session on it.
    pub fn open(&mut self, id: u64) {
        if self.active() == Some(id) {
            return;
        }
        let own = Spot::Document(id);
        let session = (self.open.iter().copied()).find(|spot| spot.document() == Some(id));
        self.active = match session {
            Some(session) if !self.open.contains(&own) => session,
            Some(_) => own,
            None => {
                self.open.push(own);
                own
            }
        };
    }

    /// Open the session in `folder` on its WAV `picked`, or bring its tab forward on it.
    pub fn open_session(&mut self, folder: u64, picked: u64) {
        let spot = Spot::Session { folder, picked };
        let held = self
            .open
            .iter_mut()
            .find(|held| matches!(held, Spot::Session { folder: f, .. } if *f == folder));
        match held {
            Some(held) => *held = spot,
            None => self.open.push(spot),
        }
        self.active = spot;
    }

    /// Bring a tab forward, opening the keyboard if needed.
    ///
    /// ⚠️ There is one keyboard, so showing it opens it. The library is always open, and
    /// only [`Tabs::open`] makes a document tab.
    pub fn show(&mut self, spot: Spot) {
        let held = self.open.contains(&spot);
        match (held, spot) {
            (true, _) => {}
            (false, Spot::Keyboard) => self.open.push(Spot::Keyboard),
            (false, Spot::Library | Spot::Document(_) | Spot::Session { .. }) => return,
        }
        self.active = spot;
    }

    /// Switch the keyboard tab to a class. [`Tabs::show`] brings the tab forward; this
    /// sets what it shows.
    pub fn keyboard_on(&mut self, class: ObjectClass) {
        self.keyboard = Some(class);
    }

    /// The class the keyboard tab is switched to, if one has been set.
    pub fn keyboard_class(&self) -> Option<ObjectClass> {
        self.keyboard
    }

    /// Move the tab at `from` to position `to`, shifting the rest to close the gap. An
    /// index out of range moves nothing.
    ///
    /// The keyboard moves like any other tab. ⚠️ The library is the first tab and stays
    /// there: it never moves, and a tab dropped on it lands after it.
    pub fn reorder(&mut self, from: usize, to: usize) {
        let to = to.max(1);
        if from == 0 || from == to || from >= self.open.len() || to >= self.open.len() {
            return;
        }
        let tab = self.open.remove(from);
        self.open.insert(to, tab);
    }

    /// Close a tab as the user asks: a session's waits in [`Tabs::closing`] for the app to
    /// ask what becomes of its WAVs' unsaved edits.
    pub fn ask_close(&mut self, spot: Spot) {
        match spot {
            Spot::Session { folder, .. } => self.closing = Some(folder),
            Spot::Document(_) | Spot::Library | Spot::Keyboard => self.close(spot),
        }
    }

    /// Close a tab, falling back to the last tab in the strip.
    ///
    /// ⚠️ The library is the final fallback, so closing it does nothing.
    pub fn close(&mut self, spot: Spot) {
        if spot == Spot::Library {
            return;
        }
        self.open.retain(|held| *held != spot);
        if self.active == spot {
            self.active = self.fallback();
        }
    }

    /// What the center is drawing.
    pub fn showing(&self) -> Spot {
        self.active
    }

    /// Whether a tab's name is being typed in place.
    pub fn naming(&self) -> bool {
        self.naming.is_some()
    }

    /// The last tab in the strip, which is the library when nothing else is open.
    fn fallback(&self) -> Spot {
        self.open.last().copied().unwrap_or(Spot::Library)
    }

    /// The document the center shows, if any: a session's picked WAV.
    pub fn active(&self) -> Option<u64> {
        self.active.document()
    }

    /// The tab in front where it shows a document, or else the last tab in the strip that
    /// does: a session's among them.
    pub fn last_document(&self) -> Option<Spot> {
        std::iter::once(self.active)
            .chain(self.open.iter().rev().copied())
            .find(|spot| spot.document().is_some())
    }

    /// Close the tab of the session in `folder`.
    pub fn close_session(&mut self, folder: u64) {
        let held = (self.open.iter().copied())
            .find(|spot| matches!(spot, Spot::Session { folder: f, .. } if *f == folder));
        if let Some(spot) = held {
            self.close(spot);
        }
    }

    /// The folders a session tab is open on.
    pub fn sessions(&self) -> impl Iterator<Item = u64> + '_ {
        self.open.iter().filter_map(|spot| match spot {
            Spot::Session { folder, .. } => Some(*folder),
            Spot::Document(_) | Spot::Library | Spot::Keyboard => None,
        })
    }

    /// The documents a tab is open on, active or not.
    pub fn documents(&self) -> impl Iterator<Item = u64> + '_ {
        self.open.iter().filter_map(|spot| spot.document())
    }

    /// Whether a tab is open on this document, active or not.
    pub fn holds(&self, id: u64) -> bool {
        self.documents().any(|held| held == id)
    }

    /// Drop tabs whose asset is no longer on this computer, or is one drawbar cannot read
    /// that holds no unsaved edits. A session's tab moves to another WAV of its folder
    /// where its own went, and becomes that WAV's tab where the folder went.
    pub fn prune(&mut self, workspace: &Workspace, folders: &Folders, sessions: &Sessions) {
        let mut active = None;
        for spot in std::mem::take(&mut self.open) {
            let Some(now) = standing(spot, workspace, folders, sessions) else {
                continue;
            };
            if spot == self.active {
                active = Some(now);
            }
            if !self.open.contains(&now) {
                self.open.push(now);
            }
        }
        self.active = active.unwrap_or_else(|| self.fallback());
    }

    /// The row of tabs, in the `Ui` the shell gives it between the two panel toggles.
    ///
    /// The tab in front marks its glyph with the accent while `followed`: while the
    /// inspector describes what it shows.
    ///
    /// ⚠️ The scroll area's salt is [`SCROLL`]: the document body below has its own salt,
    /// and two unsalted areas in one `Ui` would share a state.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        workspace: &Workspace,
        folders: &Folders,
        followed: bool,
        acts: &mut Vec<Act>,
    ) {
        let mut close = None;
        let mut activate = None;
        let mut dropped = None;
        let mut name = None;
        let mut named = false;
        let mut painted: Vec<(usize, egui::Rect)> = Vec::new();
        let came_forward = self.seen != Some(self.active);
        egui::ScrollArea::horizontal()
            .id_salt(SCROLL)
            .max_height(HEIGHT)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                ui.horizontal_centered(|ui| {
                    for (index, spot) in self.open.iter().copied().enumerate() {
                        let Some(face) = face(spot, workspace, folders) else {
                            continue;
                        };
                        if let Some(naming) = self
                            .naming
                            .as_mut()
                            .filter(|naming| spot == Spot::Document(naming.id))
                        {
                            let (rect, entered) = name_field(ui, &face, naming);
                            painted.push((index, rect));
                            if let Some(entered) = entered {
                                let shown = crate::strings::display_name(&face.name);
                                let typed = renamed(shown, &naming.text).filter(|_| entered);
                                if let Some(typed) = typed {
                                    let name = crate::strings::tagged(&face.name, &typed);
                                    acts.push(Act::RenameLocal {
                                        id: naming.id,
                                        name,
                                    });
                                }
                                named = true;
                            }
                            continue;
                        }
                        let active = self.active == spot;
                        let drawn = paint(ui, &face, active, active && followed);
                        painted.push((index, drawn.tab.rect));
                        let mut label = drawn.tab;
                        if active && came_forward {
                            label.scroll_to_me(None);
                        }
                        if label.dragged() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        }
                        if let Some(at) = label
                            .drag_stopped()
                            .then(|| ui.ctx().pointer_interact_pos())
                            .flatten()
                        {
                            dropped = Some((index, at.x));
                        }
                        if let Some(hint) = &face.hint {
                            label = label.on_hover_text(hint);
                        }
                        if label.clicked() {
                            activate = Some(spot);
                            // ⚠️ egui counts a double click by time alone, so its first
                            // click may have landed on another tab.
                            let both = clicks_on(ui, label.rect) > 1;
                            let again = self.clicked.replace(spot) == Some(spot) || both;
                            if let Spot::Document(id) = spot {
                                if again && label.double_clicked() && face.renames {
                                    name = Some(Naming {
                                        id,
                                        text: crate::strings::display_name(&face.name).to_string(),
                                        fresh: true,
                                    });
                                }
                            }
                        }
                        if drawn.close.is_some_and(|shut| shut.clicked()) {
                            self.clicked = None;
                            close = Some(spot);
                        }
                    }
                    new_button(ui, Glyph::Plus, 14.0, 28.0, acts);
                });
            });
        self.seen = Some(self.active);
        if named {
            self.naming = None;
        }
        if let Some(naming) = name {
            self.naming = Some(naming);
        }
        let shown = |naming: &Naming| self.open.contains(&Spot::Document(naming.id));
        if !self.naming.as_ref().is_some_and(shown) {
            self.naming = None;
        }
        if let Some(spot) = activate {
            self.active = spot;
        }
        if let Some(spot) = close {
            self.ask_close(spot);
        }
        if let Some((from, x)) = dropped {
            if let Some(to) = landing(&painted, x) {
                self.reorder(from, to);
            }
        }
    }
}

/// What the tab on `spot` shows now, none where nothing is left of it.
fn standing(
    spot: Spot,
    workspace: &Workspace,
    folders: &Folders,
    sessions: &Sessions,
) -> Option<Spot> {
    let here = |id: u64| workspace.get(id).is_some_and(crate::document::opens);
    match spot {
        Spot::Library | Spot::Keyboard => Some(spot),
        Spot::Document(id) => here(id).then_some(spot),
        Spot::Session { folder, picked } => match folders.path_of(folder) {
            None => here(picked).then_some(Spot::Document(picked)),
            Some(_) if here(picked) => Some(spot),
            Some(dir) => crate::sessions::first_in(dir, workspace, sessions)
                .or_else(|| crate::sessions::wavs_in(dir, workspace).first().copied())
                .map(|picked| Spot::Session { folder, picked }),
        },
    }
}

/// How many times the primary button was let go over `rect` this frame.
fn clicks_on(ui: &egui::Ui, rect: egui::Rect) -> usize {
    let released = |event: &&egui::Event| {
        matches!(event, egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            ..
        } if rect.contains(*pos))
    };
    ui.input(|input| input.events.iter().filter(released).count())
}

/// The tab a drag was dropped on: the one under the pointer, or the tab at whichever end
/// it went past.
fn landing(painted: &[(usize, egui::Rect)], x: f32) -> Option<usize> {
    let (first, left) = painted.first()?;
    let (last, right) = painted.last()?;
    if x < left.left() {
        return Some(*first);
    }
    if x > right.right() {
        return Some(*last);
    }
    painted
        .iter()
        .find(|(_, rect)| rect.x_range().contains(x))
        .map(|(index, _)| *index)
}

/// A tab as drawn: its glyph, its name, and whether it is saved.
struct Face {
    glyph: Glyph,
    name: String,
    /// It differs from what was last saved, shown by an italic name with a star, as
    /// everywhere else.
    unsaved: bool,
    /// The hover text: the full name, and anything else to know about this tab.
    hint: Option<String>,
    /// Whether the tab has a × at the end. The library has none: closes fall back to it.
    shut: bool,
    /// Whether a double click opens the name for typing. The keyboard's one settings
    /// block is not renamed.
    renames: bool,
}

fn face(spot: Spot, workspace: &Workspace, folders: &Folders) -> Option<Face> {
    match spot {
        Spot::Session { folder, .. } => {
            let dir = folders.path_of(folder)?;
            let wavs = crate::sessions::wavs_in(dir, workspace);
            let unsaved = (wavs.iter())
                .filter_map(|id| workspace.get(*id))
                .any(|entity| entity.is_unsaved());
            Some(Face {
                glyph: crate::browser::Kind::Session.glyph(),
                name: dir.leaf().to_string(),
                unsaved,
                hint: Some(dir.to_string()),
                shut: true,
                renames: false,
            })
        }
        Spot::Library => Some(Face {
            glyph: Glyph::LibraryBig,
            name: "Library".into(),
            unsaved: false,
            hint: None,
            shut: false,
            renames: false,
        }),
        Spot::Keyboard => Some(Face {
            glyph: Glyph::Keyboard,
            name: "Keyboard".into(),
            unsaved: false,
            hint: None,
            shut: true,
            renames: false,
        }),
        Spot::Document(id) => {
            let entity = workspace.get(id)?;
            Some(Face {
                glyph: Kind::of(entity).glyph(),
                name: entity.name.clone(),
                unsaved: entity.is_unsaved(),
                hint: Some(match workspace.is_view(id) {
                    true => format!("{}: the instrument's copy, viewed in place", entity.name),
                    false => entity.name.clone(),
                }),
                shut: true,
                renames: !(workspace.is_view(id) && Kind::of(entity) == Kind::Settings),
            })
        }
    }
}

/// The responses of a drawn tab.
struct Drawn {
    tab: egui::Response,
    /// The ×, on every tab that has one.
    close: Option<egui::Response>,
}

/// A tab: a rounded pill on the canvas, filled with the card's color while it is in
/// front, so the tab and the document under it read as one piece. Its glyph takes the
/// accent while `lit`.
fn paint(ui: &mut egui::Ui, face: &Face, active: bool, lit: bool) -> Drawn {
    let visuals = ui.visuals().clone();
    let (rect, tab) = ui.allocate_exact_size(
        egui::vec2(width(ui, face), TAB),
        egui::Sense::click_and_drag(),
    );
    let ink = match (active, tab.hovered()) {
        (true, _) => visuals.widgets.active.fg_stroke.color,
        (false, true) => visuals.widgets.hovered.fg_stroke.color,
        (false, false) => crate::app::caption(&visuals),
    };
    let painter = ui.painter().clone();
    if active {
        let shadow = egui::Shadow {
            offset: [0, 1],
            blur: 2,
            spread: 0,
            color: egui::Color32::from_black_alpha(46),
        };
        painter.add(shadow.as_shape(rect, 8));
        painter.rect_filled(rect, 8.0, visuals.panel_fill);
    }
    let mark = match lit {
        true => crate::app::accent(&visuals),
        false => ink,
    };
    let left = rect.left() + TAB_PAD;
    painted(
        ui,
        face.glyph,
        egui::Rect::from_min_size(
            egui::pos2(left, rect.center().y - GLYPH / 2.0),
            egui::Vec2::splat(GLYPH),
        ),
        mark,
    );
    let name_at = left + GLYPH + GAP;
    let name_end = match face.shut {
        true => rect.right() - 5.0 - CLOSE - 4.0,
        false => rect.right() - TAB_PAD,
    };
    let mut format = egui::TextFormat::simple(egui::FontId::proportional(12.5), ink);
    format.italics = face.unsaved;
    crate::panel::cut(
        &painter,
        name_at,
        rect.center().y,
        name_end - name_at,
        &crate::browser::starred(&face.name, face.unsaved),
        format,
    );
    let close = face.shut.then(|| {
        let shut = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 5.0 - CLOSE, rect.center().y - CLOSE / 2.0),
            egui::Vec2::splat(CLOSE),
        );
        let response = ui.interact(shut, tab.id.with("close"), egui::Sense::click());
        let alpha = match response.hovered() {
            true => {
                painter.rect_filled(shut, 5.0, visuals.widgets.hovered.weak_bg_fill);
                1.0
            }
            false => 0.6,
        };
        painted(ui, Glyph::X, shut.shrink(3.5), ink.gamma_multiply(alpha));
        response
    });
    Drawn { tab, close }
}

/// A tab whose name is being typed in place: its glyph, and a field over its name.
/// Returns the tab's rect, and what [`settled`] made of the field.
fn name_field(ui: &mut egui::Ui, face: &Face, naming: &mut Naming) -> (egui::Rect, Option<bool>) {
    let visuals = ui.visuals().clone();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(TAB_MOST, TAB), egui::Sense::hover());
    ui.painter().rect_filled(rect, 8.0, visuals.panel_fill);
    let left = rect.left() + TAB_PAD;
    painted(
        ui,
        face.glyph,
        egui::Rect::from_min_size(
            egui::pos2(left, rect.center().y - GLYPH / 2.0),
            egui::Vec2::splat(GLYPH),
        ),
        visuals.widgets.active.fg_stroke.color,
    );
    let room = egui::Rect::from_min_max(
        egui::pos2(left + GLYPH + GAP - 4.0, rect.top()),
        egui::pos2(rect.right() - 5.0, rect.bottom()),
    );
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(layout));
    let field = egui::TextEdit::singleline(&mut naming.text)
        .id_salt("tab name")
        .font(egui::FontId::proportional(12.5))
        .desired_width(room.width())
        .margin(egui::Margin::symmetric(4, 1))
        .show(&mut inside);
    let entered = settled(ui, &field, &naming.text, &mut naming.fresh);
    (rect, entered)
}

/// How wide a tab is: room for its glyph, its whole name, and its close button, between
/// [`TAB_LEAST`] and [`TAB_MOST`].
fn width(ui: &egui::Ui, face: &Face) -> f32 {
    let name = ui
        .painter()
        .layout_no_wrap(
            crate::browser::starred(&face.name, face.unsaved),
            egui::FontId::proportional(12.5),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let close = match face.shut {
        true => 4.0 + CLOSE + 5.0,
        false => TAB_PAD,
    };
    (TAB_PAD + GLYPH + GAP + name + close).clamp(TAB_LEAST, TAB_MOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session's tab wears the glyph the library marks sessions with.
    #[test]
    fn a_sessions_tab_wears_the_session_glyph() {
        let workspace = Workspace::new(crate::testing::context());
        let mut folders = Folders::default();
        let root = crate::store::LibPath::root();
        folders.named_or_made(&root, "Ivy", &workspace).unwrap();
        let ivy = folders.id_of(&root.join("Ivy")).unwrap();
        let spot = Spot::Session {
            folder: ivy,
            picked: 1,
        };
        let face = face(spot, &workspace, &folders).unwrap();
        assert_eq!(face.glyph, crate::browser::Kind::Session.glyph());
    }

    /// A session has one tab, which moves to the WAV picked, and the center's document is
    /// that WAV.
    #[test]
    fn a_session_opens_once_and_follows_its_pick() {
        let mut tabs = Tabs::default();
        tabs.open_session(9, 1);
        tabs.open(4);
        tabs.open_session(9, 2);
        assert_eq!(
            tabs.showing(),
            Spot::Session {
                folder: 9,
                picked: 2
            }
        );
        assert_eq!(tabs.active(), Some(2));
        assert_eq!(
            tabs.sessions().collect::<Vec<_>>(),
            [9],
            "one tab for the session"
        );
        assert!(tabs.holds(2) && !tabs.holds(1));
        tabs.close_session(9);
        assert_eq!(tabs.sessions().count(), 0, "closed by its folder");
        assert_eq!(tabs.showing(), Spot::Document(4));
    }
    use crate::testing::{self, Bench};

    fn workspace() -> Workspace {
        Workspace::new(egui::Context::default())
    }

    #[test]
    fn opening_an_asset_that_is_already_open_just_activates_it() {
        let mut tabs = Tabs::default();
        tabs.open(1);
        tabs.open(2);
        tabs.open(1);
        assert_eq!(tabs.open.len(), 3, "the library, and the two documents");
        assert_eq!(tabs.active(), Some(1));
    }

    #[test]
    fn opening_the_wav_a_session_shows_brings_the_sessions_tab_forward() {
        let mut tabs = Tabs::default();
        tabs.open_session(9, 1);
        tabs.open(4);
        tabs.open(1);
        let session = Spot::Session {
            folder: 9,
            picked: 1,
        };
        assert_eq!(tabs.showing(), session);
        assert_eq!(tabs.open, [Spot::Library, session, Spot::Document(4)]);
    }

    /// Closing the last document falls back to the library.
    #[test]
    fn closing_the_active_tab_falls_back_to_another() {
        let mut tabs = Tabs::default();
        tabs.open(1);
        tabs.open(2);
        tabs.close(Spot::Document(2));
        assert_eq!(tabs.active(), Some(1));
        tabs.close(Spot::Document(1));
        assert_eq!(tabs.active(), None);
        assert_eq!(tabs.showing(), Spot::Library);
    }

    /// The strip is never empty.
    #[test]
    fn closing_the_library_does_nothing_and_leaves_the_strip_standing() {
        let mut tabs = Tabs::default();
        tabs.open(1);
        tabs.show(Spot::Keyboard);
        for spot in [
            Spot::Library,
            Spot::Document(1),
            Spot::Keyboard,
            Spot::Library,
        ] {
            tabs.close(spot);
        }
        assert_eq!(tabs.open, vec![Spot::Library]);
        assert_eq!(tabs.showing(), Spot::Library);
    }

    #[test]
    fn closing_a_background_tab_leaves_the_front_one_showing() {
        let mut tabs = Tabs::default();
        tabs.open(1);
        tabs.open(2);
        tabs.close(Spot::Document(1));
        assert_eq!(tabs.active(), Some(2));
    }

    /// Whether a tab is open does not depend on the workspace: a tab over a missing
    /// asset is still open.
    #[test]
    fn a_tab_says_whether_it_is_open_whatever_it_holds() {
        let mut tabs = Tabs::default();
        assert!(!tabs.holds(1));
        // No asset has this id.
        tabs.open(1);
        tabs.open(2);
        assert!(tabs.holds(1) && tabs.holds(2), "both are open");
        assert!(!tabs.holds(3));

        // A background tab still counts.
        tabs.close(Spot::Document(2));
        assert!(tabs.holds(1) && !tabs.holds(2));
        tabs.close(Spot::Document(1));
        assert!(!tabs.holds(1));
    }

    /// An unsaved document's name takes a star, as in the tree and the table.
    #[test]
    fn a_tab_over_an_unsaved_document_wears_a_star() {
        let Bench {
            ctx,
            workspace: mut ws,
            mut tabs,
            mut log,
            ..
        } = Bench::new();
        let id = ws
            .create(crate::workspace::Fresh::Program, &mut log)
            .unwrap();
        ws.rename(id, "Africa Split".into());
        tabs.open(id);

        let words = |tabs: &mut Tabs, ws: &Workspace| {
            let input = testing::screen(egui::vec2(600.0, 300.0), Vec::new());
            testing::words(&strip(&ctx, input, tabs, ws))
        };

        let said = words(&mut tabs, &ws);
        assert!(said.contains(&"Africa Split".to_string()), "{said:?}");

        let bytes = ws.get(id).unwrap().bytes.to_vec();
        let (_, edited) =
            crate::fields::apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();
        ws.replace_bytes(id, edited, crate::workspace::Cause::User, &mut log);

        let said = words(&mut tabs, &ws);
        assert!(said.contains(&"Africa Split*".to_string()), "{said:?}");
    }

    #[test]
    fn the_library_and_the_keyboard_are_each_one_tab() {
        let mut tabs = Tabs::default();
        tabs.open(1);
        tabs.show(Spot::Keyboard);
        tabs.show(Spot::Library);
        assert_eq!(tabs.open.len(), 3);
        assert_eq!(tabs.showing(), Spot::Library);
        // The center shows the library, so no document is active.
        assert_eq!(tabs.active(), None);
        assert_eq!(tabs.last_document(), Some(Spot::Document(1)));
    }

    /// Only `open` makes a document tab; `show` leaves the front tab unchanged.
    #[test]
    fn showing_a_document_that_no_tab_holds_changes_nothing() {
        let mut tabs = Tabs::default();
        tabs.show(Spot::Library);
        tabs.show(Spot::Document(7));
        assert_eq!(tabs.showing(), Spot::Library);
        assert!(!tabs.holds(7));
    }

    /// ⚠️ The library stays first: it can be neither end of a move.
    #[test]
    fn reordering_moves_one_tab_and_closes_the_strip_up_behind_it() {
        let mut tabs = Tabs::default();
        tabs.open(1);
        tabs.open(2);
        tabs.show(Spot::Keyboard);
        let order = |tabs: &Tabs| tabs.open.clone();

        tabs.reorder(1, 3);
        assert_eq!(
            order(&tabs),
            vec![
                Spot::Library,
                Spot::Document(2),
                Spot::Keyboard,
                Spot::Document(1)
            ]
        );
        tabs.reorder(3, 1);
        assert_eq!(
            order(&tabs),
            vec![
                Spot::Library,
                Spot::Document(1),
                Spot::Document(2),
                Spot::Keyboard
            ]
        );
        tabs.reorder(0, 2);
        assert_eq!(
            order(&tabs),
            vec![
                Spot::Library,
                Spot::Document(1),
                Spot::Document(2),
                Spot::Keyboard
            ],
            "the library itself never moves"
        );
        tabs.reorder(2, 0);
        assert_eq!(
            order(&tabs),
            vec![
                Spot::Library,
                Spot::Document(2),
                Spot::Document(1),
                Spot::Keyboard
            ],
            "a tab dropped on the library lands after it"
        );
        assert_eq!(tabs.showing(), Spot::Keyboard, "moving is not showing");
    }

    /// An out-of-range index moves nothing and does not panic.
    #[test]
    fn reordering_past_the_end_of_the_strip_moves_nothing() {
        let mut tabs = Tabs::default();
        tabs.open(1);
        tabs.open(2);
        let before = tabs.open.clone();
        for (from, to) in [(0, 0), (0, 2), (5, 1), (9, 9)] {
            tabs.reorder(from, to);
        }
        assert_eq!(tabs.open, before);
    }

    #[test]
    fn a_drop_lands_on_the_tab_under_it_or_on_the_end_it_passed() {
        let box_ = |left: f32, right: f32| {
            egui::Rect::from_min_max(egui::pos2(left, 0.0), egui::pos2(right, HEIGHT))
        };
        let painted = [(0, box_(0.0, 60.0)), (1, box_(60.0, 130.0))];
        assert_eq!(landing(&painted, 30.0), Some(0));
        assert_eq!(landing(&painted, 100.0), Some(1));
        assert_eq!(landing(&painted, -40.0), Some(0), "carried off the left");
        assert_eq!(landing(&painted, 900.0), Some(1), "carried off the right");
        assert_eq!(landing(&[], 30.0), None, "an empty strip takes no drop");
    }

    /// A release after a drag is a drop, not a click, so nothing is activated.
    #[test]
    fn dragging_a_tab_across_its_neighbor_swaps_them() {
        let Bench {
            ctx,
            workspace: mut ws,
            mut tabs,
            mut log,
            ..
        } = Bench::new();
        let first = ws
            .create(crate::workspace::Fresh::Program, &mut log)
            .unwrap();
        let second = ws.create(crate::workspace::Fresh::Live, &mut log).unwrap();
        // Long enough that the tab extends well past the library's tab, which a drag may
        // not start on.
        let long = "Africa Split, the one with the long tail";
        ws.rename(first, long.to_string());
        tabs.open(first);
        tabs.open(second);

        let size = egui::vec2(600.0, 300.0);
        let painted = strip(&ctx, testing::screen(size, Vec::new()), &mut tabs, &ws);
        // On the first document's name, and far past the right of the last tab.
        let from = testing::where_(&testing::painted(&painted), long).center();
        let to = egui::pos2(4_000.0, from.y);
        let frames: [Vec<egui::Event>; 5] = [
            vec![egui::Event::PointerMoved(from)],
            vec![testing::button(from, true)],
            vec![egui::Event::PointerMoved(to)],
            vec![testing::button(to, false)],
            Vec::new(),
        ];
        for events in frames {
            strip(&ctx, testing::screen(size, events), &mut tabs, &ws);
        }

        assert_eq!(
            tabs.open,
            vec![Spot::Library, Spot::Document(second), Spot::Document(first)],
            "the dragged tab landed past its neighbor"
        );
        assert_eq!(
            tabs.showing(),
            Spot::Document(second),
            "a drop is not a click, so what was in front stayed in front"
        );
    }

    /// Double-click the tab painted as `shown`, then run one frame per entry of `typed`,
    /// returning every act the strip asked for and what its last frame painted.
    fn name_in_tab(
        tabs: &mut Tabs,
        ws: &Workspace,
        shown: &str,
        typed: Vec<Vec<egui::Event>>,
    ) -> (Vec<Act>, Vec<String>) {
        let ctx = testing::context();
        let size = egui::vec2(600.0, 300.0);
        let mut acts = Vec::new();
        let frame = |tabs: &mut Tabs, events, acts: &mut Vec<Act>| {
            testing::run(&ctx, testing::screen(size, events), |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ctx, |ui| tabs.ui(ui, ws, &Default::default(), true, acts));
            })
        };
        let first = frame(tabs, Vec::new(), &mut acts);
        let at = testing::where_(&testing::painted(&first), shown).center();
        for _ in 0..2 {
            frame(tabs, testing::click(at), &mut acts);
        }
        frame(tabs, Vec::new(), &mut acts);
        for events in typed {
            frame(tabs, events, &mut acts);
        }
        frame(tabs, Vec::new(), &mut acts);
        let said = testing::words(&frame(tabs, Vec::new(), &mut acts));
        (acts, said)
    }

    fn renamed_to(acts: &[Act]) -> Vec<String> {
        acts.iter()
            .filter_map(|act| match act {
                Act::RenameLocal { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    /// A double click on a document tab's name opens a field over it, and Enter sends
    /// the tree's rename with the extension the field does not show.
    #[test]
    fn typing_a_name_in_a_tab_and_pressing_enter_renames_its_file() {
        let (mut tabs, mut ws) = (Tabs::default(), workspace());
        let mut log = crate::log::Log::default();
        let id = ws
            .create(crate::workspace::Fresh::Program, &mut log)
            .unwrap();
        ws.rename(id, "Africa Split.ne5p".into());
        tabs.open(id);

        let (acts, said) = name_in_tab(
            &mut tabs,
            &ws,
            "Africa Split",
            vec![
                vec![egui::Event::Text("LA Grand".into())],
                vec![testing::key(egui::Key::Enter)],
            ],
        );

        assert_eq!(renamed_to(&acts), ["LA Grand.ne5p"]);
        assert!(tabs.naming.is_none(), "the field closes: {said:?}");
    }

    /// Escape leaves the name as it was and sends nothing.
    #[test]
    fn escape_in_a_tabs_name_field_renames_nothing() {
        let (mut tabs, mut ws) = (Tabs::default(), workspace());
        let mut log = crate::log::Log::default();
        let id = ws
            .create(crate::workspace::Fresh::Program, &mut log)
            .unwrap();
        ws.rename(id, "Africa Split.ne5p".into());
        tabs.open(id);

        let (acts, said) = name_in_tab(
            &mut tabs,
            &ws,
            "Africa Split",
            vec![
                vec![egui::Event::Text("LA Grand".into())],
                vec![testing::key(egui::Key::Escape)],
            ],
        );

        assert!(renamed_to(&acts).is_empty(), "{acts:?}");
        assert!(tabs.naming.is_none(), "the field closes");
        assert!(said.contains(&"Africa Split".to_string()), "{said:?}");
    }

    /// The library and the keyboard name places, not files, so a double click on either
    /// opens no field.
    #[test]
    fn the_library_and_keyboard_tabs_are_not_renamed() {
        let (mut tabs, ws) = (Tabs::default(), workspace());
        tabs.show(Spot::Keyboard);
        for shown in ["Library", "Keyboard"] {
            let (acts, _) = name_in_tab(
                &mut tabs,
                &ws,
                shown,
                vec![vec![egui::Event::Text("X".into())]],
            );
            assert!(tabs.naming.is_none(), "{shown} opened a field");
            assert!(acts.is_empty(), "{shown}: {acts:?}");
        }
    }

    /// The document says the same of its name box.
    #[test]
    fn the_tab_of_the_keyboards_settings_is_not_renamed() {
        let (mut tabs, mut ws) = (Tabs::default(), workspace());
        let mut log = crate::log::Log::default();
        let origin = crate::workspace::Origin::Device {
            class: ObjectClass::Settings,
            at: drawbar_usb::Location { bank: 0, slot: 0 },
        };
        let bytes = crate::workspace::Fresh::Settings.bytes().unwrap();
        let id = ws.view("Settings".into(), origin, bytes, &mut log);
        tabs.open(id);
        let typed = vec![vec![egui::Event::Text("X".into())]];
        let (acts, _) = name_in_tab(&mut tabs, &ws, "Settings", typed);
        assert!(!tabs.naming(), "it opened a field");
        assert!(acts.is_empty(), "{acts:?}");
    }

    #[test]
    fn a_click_on_each_of_two_tabs_opens_no_name_field() {
        let (mut tabs, mut ws) = (Tabs::default(), workspace());
        let mut log = crate::log::Log::default();
        for name in ["Africa Split.ne5p", "LA Grand.ne5p"] {
            let id = ws
                .create(crate::workspace::Fresh::Program, &mut log)
                .unwrap();
            ws.rename(id, name.into());
            tabs.open(id);
        }
        let ctx = testing::context();
        let size = egui::vec2(600.0, 300.0);
        let mut frame = |events| {
            testing::run(&ctx, testing::screen(size, events), |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ctx, |ui| {
                        tabs.ui(ui, &ws, &Default::default(), true, &mut Vec::new())
                    });
            })
        };
        let painted = testing::painted(&frame(Vec::new()));
        for name in ["Africa Split", "LA Grand"] {
            let at = testing::where_(&painted, name).center();
            frame(testing::click(at));
        }
        assert!(!tabs.naming());
    }

    /// One frame of the strip across the top of a screen.
    fn strip(
        ctx: &egui::Context,
        input: egui::RawInput,
        tabs: &mut Tabs,
        ws: &Workspace,
    ) -> egui::FullOutput {
        testing::run(ctx, input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::new())
                .show(ctx, |ui| {
                    tabs.ui(ui, ws, &Folders::default(), true, &mut Vec::new());
                });
        })
    }

    #[test]
    fn the_tab_in_front_marks_its_glyph_with_the_accent_only_while_followed() {
        let (mut tabs, ws) = (Tabs::default(), workspace());
        let ctx = testing::context();
        crate::icon::install(&ctx);
        let mut accented = |followed: bool| {
            let mut output = None;
            for _ in 0..3 {
                output = Some(testing::run(
                    &ctx,
                    testing::screen(egui::vec2(600.0, 40.0), Vec::new()),
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            tabs.ui(ui, &ws, &Folders::default(), followed, &mut Vec::new());
                        });
                    },
                ));
            }
            let accent = crate::app::accent(&ctx.style().visuals);
            let output = output.expect("three frames ran");
            testing::rects(&output)
                .iter()
                .any(|drawn| drawn.fill == accent)
        };
        assert!(accented(true));
        assert!(!accented(false));
    }

    /// The library and keyboard tabs show no single asset, so pruning never removes them.
    #[test]
    fn pruning_takes_documents_and_leaves_the_singletons() {
        let (mut tabs, mut ws) = (Tabs::default(), workspace());
        let mut log = crate::log::Log::default();
        let id = ws
            .create(crate::workspace::Fresh::Program, &mut log)
            .unwrap();
        tabs.open(id);
        ws.remove(id, &mut log);
        let folders = Folders::default();
        tabs.prune(&ws, &folders, &Sessions::default());
        assert!(!tabs.holds(id));
        assert_eq!(tabs.showing(), Spot::Library);
    }
}
