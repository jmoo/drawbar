//! The shell: the top bar, the status line, and the cards between them.
//!
//! The browser, the document, and the inspector are rounded cards on the window,
//! [`GUTTER`] apart and [`GUTTER`] in from its edges. Each side card resizes by dragging
//! its edge facing the center, leaving the center at least `CENTER_WIDE` wide. The top
//! bar is the one place the platforms differ; see [`crate::platform`].

use eframe::egui;

use crate::app::{accent, bold, canvas, good, tint, ui as ui_text, warn, DrawbarApp, ThemeChoice};
use crate::browser::Act;
use crate::device::NO_USB;
use crate::filter::Filter;
use crate::icon::{painted, sized, Glyph};
use crate::log::Level;
use crate::menu::{key_text, new_menu, search_key, Command};
use crate::panel::{flat, CARD_RADIUS, GUTTER};
use crate::platform::{Frame, Platform};
use crate::sheet;
use crate::tabs::Spot;
use crate::zoom::{Step, Zoom};

/// The status line at the bottom of the window.
pub const STATUS: f32 = 30.0;

/// The side cards' default widths, and the minimum width of either.
pub const BROWSER: f32 = 244.0;
pub const INSPECTOR: f32 = 268.0;
pub(crate) const SIDE_LEAST: f32 = 180.0;

/// The room the center keeps however far a side card is dragged. A card's maximum width
/// is whatever leaves this much, so it is computed from the room left each frame and not
/// stored.
const CENTER_WIDE: f32 = 300.0;
const CENTER_TALL: f32 = 280.0;

/// The smallest screen the shell lays out in: both side cards at their minimum widths,
/// around a center that still keeps `CENTER_WIDE` by `CENTER_TALL` under its tabs.
///
/// A browser tab, or a native window at a large zoom, may be smaller, and then shows
/// [`too_small_notice`].
pub const LEAST: egui::Vec2 = egui::vec2(
    SIDE_LEAST + CENTER_WIDE + SIDE_LEAST + 4.0 * GUTTER,
    Platform::Web.top_bar() + STATUS + crate::tabs::HEIGHT + CENTER_TALL + GUTTER,
);

/// What that notice says, and what `index.html` says before the module has loaded.
const TOO_SMALL: &str = "drawbar needs a larger screen";
const TOO_SMALL_WHY: &str = "Make this window larger.";

/// The search box: its height, its narrowest and widest, and the space between it and
/// the bar's sides.
const SEARCH_TALL: f32 = 32.0;
const SEARCH_LEAST: f32 = 64.0;
const SEARCH_MOST: f32 = 420.0;
const SIDES_GAP: f32 = 16.0;

/// The search box's fixed widget id.
///
/// ⚠️ The controls before it come and go with the instrument. An id derived from its
/// position would change when one attaches, and the box would lose focus and the cursor
/// mid-word.
const SEARCH: &str = "omnibox";

/// What the empty search box says.
const SEARCH_HINT: &str = "Search";

/// The height of a chip or a button in the top bar, and the size of its glyph.
const CHIP: f32 = 30.0;
const BAR_GLYPH: f32 = 16.0;

/// How long, in seconds, a change to the library runs unanswered before the window shows
/// what it is doing.
const CHANGING_SHOWN: f64 = 2.0;

/// The widest the dialog of a change running grows, as the window allows.
const CHANGING_WIDTH: f32 = 420.0;

/// The room the Mac's traffic lights take at the left of the bar, at 100%.
const LIGHTS: f32 = 78.0;

/// The bar's padding at each end, where nothing of the platform's sits.
const BAR_PAD: f32 = 10.0;

/// The status line's padding at each end.
const STATUS_PAD: f32 = 16.0;

/// The zoom chip's height and glyph.
const ZOOM_CHIP: f32 = 20.0;
const ZOOM_GLYPH: f32 = 12.0;

/// The zoom popover's width, its − and + buttons, and its reset row.
const ZOOM_POPOVER: f32 = 168.0;
const ZOOM_BUTTON: f32 = 26.0;
const ZOOM_ROW: f32 = 24.0;

/// The height of the row of file tools at the top of the browser card on Windows.
const TOOLS_ROW: f32 = 40.0;

/// Which side panel a toggle is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dock {
    Browser,
    Inspector,
}

/// What is open, and what the search box holds.
pub struct Shell {
    pub browser_open: bool,
    pub inspector_open: bool,
    /// The inspector's Room and Info cards, each collapsed separately.
    pub room_open: bool,
    pub info_open: bool,
    /// The Selection and Tags cards, each collapsed separately while a document's cards
    /// stand above them.
    pub(crate) selection_open: bool,
    pub(crate) tags_open: bool,
    /// Each side panel's last dragged width, its gutter included.
    pub browser_width: f32,
    pub inspector_width: f32,
    /// The text in the search box, which filters the library's table by name.
    pub omnibox: String,
    /// The library's other filters, set by the tree's kind, tag, and place rows.
    pub filter: Filter,
    /// The activity popover over the status line, and whether it shows only problems.
    pub log_open: bool,
    pub log_problems: bool,
    /// Where the status line was last drawn: a click there toggles the popover, so the
    /// popover does not count it as a click outside itself.
    pub status_rect: egui::Rect,
    /// The zoom popover, and where its chip was last drawn, which toggles it.
    pub zoom_open: bool,
    pub zoom_chip: egui::Rect,
    /// What the inspector's selection cards show, until what they describe changes.
    pub(crate) picked: crate::inspector::Picked,
    /// The document in front when the browser last changed its selection itself. Over
    /// it the selection's cards describe that selection, until the center is pressed,
    /// another tab comes to front, or the selection is emptied.
    pub(crate) browsing: Option<u64>,
    /// When the library's oldest unanswered change was first seen, as
    /// [`egui::InputState::time`] counts.
    pub(crate) changing: Option<f64>,
}

impl Default for Shell {
    fn default() -> Shell {
        Shell {
            browser_open: true,
            inspector_open: true,
            room_open: true,
            info_open: false,
            selection_open: false,
            tags_open: false,
            browser_width: BROWSER + GUTTER,
            inspector_width: INSPECTOR + GUTTER,
            omnibox: String::new(),
            filter: Filter::default(),
            log_open: false,
            log_problems: false,
            status_rect: egui::Rect::NOTHING,
            zoom_open: false,
            zoom_chip: egui::Rect::NOTHING,
            picked: Default::default(),
            browsing: None,
            changing: None,
        }
    }
}

impl Shell {
    /// Where the layout is kept between sessions, beside the browser's own keys.
    pub const KEY: &'static str = "drawbar.docks";

    const VERSION: &'static str = "drawbar docks 6";

    pub fn open(&self, dock: Dock) -> bool {
        match dock {
            Dock::Browser => self.browser_open,
            Dock::Inspector => self.inspector_open,
        }
    }

    pub fn toggle(&mut self, dock: Dock) {
        match dock {
            Dock::Browser => self.browser_open = !self.browser_open,
            Dock::Inspector => self.inspector_open = !self.inspector_open,
        }
    }

    /// Restore the panels as they were left.
    ///
    /// ⚠️ An unknown version is refused, not guessed at: half a layout is a window nobody
    /// arranged.
    pub fn restore(&mut self, storage: &dyn eframe::Storage) {
        let Some(text) = storage.get_string(Shell::KEY) else {
            return;
        };
        let mut lines = text.lines();
        if lines.next() != Some(Shell::VERSION) {
            return;
        }
        let mut held = Shell::default();
        for line in lines {
            let mut parts = line.split('\t');
            match (parts.next(), parts.next()) {
                (Some("browser"), Some(open)) => held.browser_open = open == "1",
                (Some("inspector"), Some(open)) => held.inspector_open = open == "1",
                (Some("room"), Some(open)) => held.room_open = open == "1",
                (Some("info"), Some(open)) => held.info_open = open == "1",
                (Some("browser_width"), Some(text)) => {
                    held.browser_width = size(text, SIDE_LEAST, BROWSER + GUTTER)
                }
                (Some("inspector_width"), Some(text)) => {
                    held.inspector_width = size(text, SIDE_LEAST, INSPECTOR + GUTTER)
                }
                _ => {}
            }
        }
        *self = Shell {
            omnibox: std::mem::take(&mut self.omnibox),
            filter: std::mem::take(&mut self.filter),
            ..held
        };
    }

    pub fn keep(&self, storage: &mut dyn eframe::Storage) {
        let bit = |open: bool| match open {
            true => "1",
            false => "0",
        };
        storage.set_string(
            Shell::KEY,
            format!(
                "{}\nbrowser\t{}\ninspector\t{}\nroom\t{}\ninfo\t{}\n\
                 browser_width\t{}\ninspector_width\t{}\n",
                Shell::VERSION,
                bit(self.browser_open),
                bit(self.inspector_open),
                bit(self.room_open),
                bit(self.info_open),
                self.browser_width,
                self.inspector_width,
            ),
        );
    }
}

/// A size the last session left. A value this build would not have laid out (below the
/// panel's minimum, or not a number) is ignored and the default stands. egui clamps the
/// maximum to the screen every frame.
fn size(text: &str, least: f32, default: f32) -> f32 {
    match text.parse::<f32>() {
        Ok(size) if size.is_finite() && size >= least => size,
        _ => default,
    }
}

/// The user guide, published beside the browser build.
///
/// Relative in a browser tab, so the guide comes from whichever host serves the app. A
/// native window has no page to be relative to and uses the published guide.
#[cfg(target_arch = "wasm32")]
pub(crate) const GUIDE: &str = "docs/";
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const GUIDE: &str = "https://drawbar.app/docs/";

/// A rounded card on the canvas: `rect` filled with the panel color, and a child `Ui`
/// clipped to it for its contents.
pub(crate) fn card(ui: &mut egui::Ui, rect: egui::Rect) -> egui::Ui {
    ui.painter()
        .rect_filled(rect, CARD_RADIUS, ui.visuals().panel_fill);
    let mut inside = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    inside.set_clip_rect(rect.intersect(ui.clip_rect()));
    inside
}

/// Round off whatever a card's contents painted into its corners, by painting the canvas
/// back over them. Call after the contents, with the card's own `rect`.
///
/// ⚠️ A clip rect is square, so a header or a selected row that fills its card's width
/// would otherwise show square corners on a round card.
pub(crate) fn round_off(ui: &egui::Ui, rect: egui::Rect) {
    let reach = f32::from(CARD_RADIUS);
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_stroke(
        rect.expand(reach / 2.0),
        CARD_RADIUS + CARD_RADIUS / 2,
        egui::Stroke::new(reach, canvas(ui.visuals())),
        egui::StrokeKind::Middle,
    );
}

/// A glyph button in a bar: no fill until the pointer is on it.
fn glyph_button(
    ui: &mut egui::Ui,
    glyph: Glyph,
    size: f32,
    box_: f32,
    hint: &str,
) -> egui::Response {
    ui.scope(|ui| {
        flat(ui);
        let ink = crate::app::caption(ui.visuals());
        ui.add(
            egui::Button::image(sized(glyph, size, ink))
                .image_tint_follows_text_color(false)
                .corner_radius(7.0)
                .min_size(egui::Vec2::splat(box_)),
        )
    })
    .inner
    .on_hover_text(hint)
}

/// The New menu behind a glyph button. The top bar and the tab row share this button,
/// so New offers one list from both places.
pub(crate) fn new_button(
    ui: &mut egui::Ui,
    glyph: Glyph,
    size: f32,
    box_: f32,
    acts: &mut Vec<Act>,
) {
    ui.scope(|ui| {
        flat(ui);
        let ink = crate::app::caption(ui.visuals());
        let button = egui::Button::image(sized(glyph, size, ink))
            .image_tint_follows_text_color(false)
            .corner_radius(7.0)
            .min_size(egui::Vec2::splat(box_));
        egui::containers::menu::MenuButton::from_button(button)
            .ui(ui, |ui| new_menu(ui, acts))
            .0
            .on_hover_text("New");
    });
}

/// The width of a pill's right end that its lamp takes, its padding included.
const LAMP_ROOM: f32 = 25.0;

/// A pill in the top bar: a glyph, an optional label, and an optional lamp, on `fill`
/// with an optional `border`. The response senses clicks.
struct Pill<'a> {
    glyph: Glyph,
    mark: egui::Color32,
    label: Option<&'a str>,
    /// What a screen reader calls it, labeled or not.
    name: &'a str,
    ink: egui::Color32,
    fill: egui::Color32,
    border: Option<egui::Stroke>,
    dashed: bool,
    lamp: Option<egui::Color32>,
    radius: f32,
}

impl Pill<'_> {
    fn show(self, ui: &mut egui::Ui) -> egui::Response {
        let font = egui::FontId::proportional(12.5);
        let galley = self.label.map(|label| {
            ui.painter()
                .layout_no_wrap(label.to_owned(), font, self.ink)
        });
        let pad = 10.0;
        let mut width = pad + BAR_GLYPH + pad;
        if let Some(galley) = &galley {
            width += 7.0 + galley.size().x;
        }
        if self.lamp.is_some() {
            width += LAMP_ROOM - pad;
        }
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, CHIP), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), self.name)
        });
        let painter = ui.painter();
        let fill = match response.hovered() {
            true => ui.visuals().widgets.hovered.weak_bg_fill,
            false => self.fill,
        };
        painter.rect_filled(rect, self.radius, fill);
        match (self.border, self.dashed) {
            (Some(stroke), false) => {
                painter.rect_stroke(rect, self.radius, stroke, egui::StrokeKind::Inside);
            }
            (Some(stroke), true) => crate::panel::dashed_rect(painter, rect.shrink(0.5), stroke),
            (None, _) => {}
        }
        let mut x = rect.left() + pad;
        painted(
            ui,
            self.glyph,
            egui::Rect::from_min_size(
                egui::pos2(x, rect.center().y - BAR_GLYPH / 2.0),
                egui::Vec2::splat(BAR_GLYPH),
            ),
            self.mark,
        );
        x += BAR_GLYPH;
        if let Some(galley) = galley {
            x += 7.0;
            let size = galley.size();
            ui.painter().galley(
                egui::pos2(x, rect.center().y - size.y / 2.0),
                galley,
                self.ink,
            );
            x += size.x;
        }
        if let Some(lamp) = self.lamp {
            let center = egui::pos2(x + 8.0 + 3.5, rect.center().y);
            ui.painter()
                .circle_filled(center, 3.5 + 3.0, tint(lamp, 0.22));
            ui.painter().circle_filled(center, 3.5, lamp);
        }
        response
    }
}

/// What the status line says while the library is being read, if it is: how many files
/// are still to be decoded.
fn reading(unread: usize) -> Option<String> {
    let said = match unread {
        0 => return None,
        1 => "1 file to go".to_string(),
        unread => format!("{unread} files to go"),
    };
    Some(format!("Reading the library… {said}"))
}

/// Where the search box sits across a bar of `width`, given the room its two sides take:
/// centered on the bar while both sides fit beside it, and otherwise between them, never
/// narrower than [`SEARCH_LEAST`].
fn search_span(width: f32, left: f32, right: f32) -> std::ops::Range<f32> {
    let side = left.max(right);
    let centered = width - 2.0 * (side + SIDES_GAP);
    if centered >= SEARCH_LEAST {
        let wide = centered.min(SEARCH_MOST);
        let start = (width - wide) / 2.0;
        return start..start + wide;
    }
    let start = left + SIDES_GAP;
    let wide = (width - right - SIDES_GAP - start).clamp(SEARCH_LEAST, SEARCH_MOST);
    start..start + wide
}

impl DrawbarApp {
    /// Whether an instrument is answering.
    ///
    /// ⚠️ The single gate on everything that needs an attached instrument: Send, the send
    /// queue, the inspector's Room and Info, and the menu items for them. A control for an
    /// absent instrument could only fail.
    pub(crate) fn attached(&self) -> bool {
        self.device.state.connected()
    }

    /// Apply the theme, and store it for the next session.
    pub(crate) fn pick_theme(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        theme: ThemeChoice,
    ) {
        self.theme = theme;
        ctx.set_theme(theme.preference());
        // Written now; eframe's own persistence otherwise waits for another frame.
        if let Some(storage) = frame.storage_mut() {
            storage.set_string(ThemeChoice::KEY, theme.stored().to_string());
        }
    }

    /// Draw the window at `zoom`, and store it for the next session.
    pub(crate) fn pick_zoom(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame, zoom: Zoom) {
        self.zoom = zoom;
        ctx.set_zoom_factor(zoom.factor());
        if let Some(storage) = frame.storage_mut() {
            storage.set_string(Zoom::KEY, zoom.percent().to_string());
            // ⚠️ A native store otherwise reaches its file only on quit, or on an autosave
            // that waits for a frame to be drawn.
            storage.flush();
        }
    }

    /// The canvas the cards sit on, under everything else.
    pub(crate) fn backdrop(&self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        ctx.layer_painter(egui::LayerId::background()).rect_filled(
            screen,
            0.0,
            canvas(&ctx.style().visuals),
        );
        if self.chrome.undecorated() {
            crate::platform::edges(ctx);
        }
    }

    /// The window's frame alone, where the shell has no room: the edges that resize the
    /// window, a bar that moves it, and its buttons. A browser tab has none.
    pub(crate) fn frame_alone(&self, ctx: &egui::Context) {
        if !self.platform.windowed() {
            return;
        }
        if self.chrome.undecorated() {
            crate::platform::edges(ctx);
        }
        bar_panel(self.platform, ctx)
            .frame(egui::Frame::new().fill(ctx.style().visuals.panel_fill))
            .show(ctx, |ui| {
                self.moves_the_window(ui);
                if let Frame::HeaderBar(layout) = &self.chrome {
                    let mut left = bar_end(ui, egui::Layout::left_to_right(egui::Align::Center));
                    round_left(&mut left, &layout.left);
                }
                let mut right = bar_end(ui, egui::Layout::right_to_left(egui::Align::Center));
                self.right_frame(&mut right);
            });
    }

    /// Let the bar's empty parts move the window, as a title bar does. Called first, so
    /// every control drawn after it takes the pointer over it.
    fn moves_the_window(&self, ui: &egui::Ui) {
        let bar = ui.max_rect();
        let empty = ui.interact(bar, ui.id().with("bar"), egui::Sense::click_and_drag());
        if self.platform.windowed() {
            crate::platform::title_bar(ui.ctx(), &empty);
        }
    }

    /// The top bar, as this platform arranges it.
    pub(crate) fn top_bar(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        acts: &mut Vec<Act>,
    ) {
        bar_panel(self.platform, ctx)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let bar = ui.max_rect();
                self.moves_the_window(ui);
                self.focus_search(ui.ctx());

                let mut left = bar_end(ui, egui::Layout::left_to_right(egui::Align::Center));
                left.spacing_mut().item_spacing.x = 4.0;
                self.left_edge(&mut left, frame, acts);
                let mut right = bar_end(ui, egui::Layout::right_to_left(egui::Align::Center));
                right.spacing_mut().item_spacing.x = 6.0;
                self.right_edge(&mut right, frame, acts);

                let span = search_span(
                    bar.width(),
                    left.min_rect().right() - bar.left(),
                    bar.right() - right.min_rect().left(),
                );
                let field = egui::Rect::from_min_size(
                    egui::pos2(bar.left() + span.start, bar.center().y - SEARCH_TALL / 2.0),
                    egui::vec2(span.end - span.start, SEARCH_TALL),
                );
                self.search(ui, field, acts);
            });
    }

    /// The bar's left end: what the platform puts there, then the file tools.
    fn left_edge(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame, acts: &mut Vec<Act>) {
        match (&self.chrome, self.platform) {
            (_, Platform::Mac) => ui.add_space(LIGHTS / ui.ctx().zoom_factor()),
            (_, Platform::Windows) => {
                ui.add_space(BAR_PAD);
                logo(ui);
                ui.add_space(4.0);
                self.menu_bar(ui, frame, acts);
            }
            (Frame::HeaderBar(layout), Platform::Linux) if !layout.left.is_empty() => {
                round_left(ui, &layout.left);
            }
            (_, Platform::Linux) => ui.add_space(BAR_PAD),
            (_, Platform::Web) => {
                ui.add_space(BAR_PAD);
                logo(ui);
                ui.label(
                    egui::RichText::new("drawbar")
                        .font(egui::FontId::new(13.0, bold()))
                        .color(ui.visuals().widgets.active.fg_stroke.color),
                );
                ui.add_space(6.0);
            }
        }
        if self.platform != Platform::Windows {
            self.file_tools(ui, acts);
        }
    }

    fn file_tools(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let mac = crate::platform::mac_keyboard(ui.ctx());
        let hint = |label: &str, command| match key_text(command, self.platform, mac) {
            Some(keys) => format!("{label}  {keys}"),
            None => label.to_string(),
        };
        if glyph_button(
            ui,
            Glyph::FolderOpen,
            BAR_GLYPH,
            CHIP,
            &hint(crate::menu::IMPORT, Command::Import),
        )
        .clicked()
        {
            acts.push(Act::OpenFiles);
        }
        new_button(ui, Glyph::FilePlus2, BAR_GLYPH, CHIP, acts);
        let open = self.tabs.active();
        if glyph_button(
            ui,
            Glyph::Save,
            BAR_GLYPH,
            CHIP,
            &hint("Save the open document", Command::Save),
        )
        .clicked()
        {
            acts.extend(open.map(Act::SaveDoc));
        }
    }

    /// What the window's frame puts at the bar's right edge.
    fn right_frame(&self, ui: &mut egui::Ui) {
        match &self.chrome {
            Frame::Captions => {
                let left = crate::platform::captions(ui, ui.max_rect());
                ui.add_space(ui.max_rect().right() - left + 4.0);
            }
            Frame::HeaderBar(layout) if !layout.right.is_empty() => {
                ui.add_space(BAR_PAD);
                let width = crate::platform::round_width(&layout.right);
                let left = ui.cursor().right() - width;
                let middle = ui.max_rect().center().y;
                crate::platform::round_buttons(ui, &layout.right, left, middle);
                ui.add_space(width + 8.0);
            }
            Frame::System | Frame::HeaderBar(_) => ui.add_space(BAR_PAD),
        }
    }

    /// The bar's right end, laid out from the edge inward: what the platform puts at the
    /// edge, the menu where the menus are one button, the theme, the instrument, and Send.
    fn right_edge(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame, acts: &mut Vec<Act>) {
        self.right_frame(ui);
        if self.platform.one_menu() {
            self.menu_button(ui, frame, acts);
        }
        let narrow = ui.ctx().screen_rect().width() < self.platform.narrow();
        self.theme_button(ui, frame);
        self.instrument_pill(ui, frame, narrow, acts);
        self.sync_button(ui, narrow, acts);
    }

    /// The theme, as one glyph that cycles auto → light → dark.
    fn theme_button(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let glyph = match self.theme {
            ThemeChoice::System => Glyph::SunMoon,
            ThemeChoice::Light => Glyph::Sun,
            ThemeChoice::Dark => Glyph::Moon,
        };
        let hint = format!("Theme: {}", self.theme.name());
        if glyph_button(ui, glyph, BAR_GLYPH, CHIP, &hint).clicked() {
            self.pick_theme(ui.ctx(), frame, self.theme.next());
        }
    }

    /// The instrument as a pill with a lamp that opens the Instrument menu, or, with none
    /// attached, a dashed pill that connects one.
    fn instrument_pill(
        &mut self,
        ui: &mut egui::Ui,
        frame: &mut eframe::Frame,
        narrow: bool,
        acts: &mut Vec<Act>,
    ) {
        let visuals = ui.visuals().clone();
        let ink = visuals.widgets.inactive.fg_stroke.color;
        match self.device.state.product() {
            Some(product) => {
                let pill = Pill {
                    glyph: Glyph::Keyboard,
                    mark: good(&visuals),
                    label: (!narrow).then_some(product),
                    name: product,
                    ink,
                    fill: visuals.panel_fill,
                    border: None,
                    dashed: false,
                    lamp: Some(good(&visuals)),
                    radius: CHIP / 2.0,
                }
                .show(ui);
                let pill = match narrow {
                    true => pill.on_hover_text(product),
                    false => pill,
                };
                self.instrument_menu(&pill, frame, acts);
            }
            None => {
                let looking = matches!(
                    self.device.state.connection,
                    crate::device::Connection::Connecting
                );
                // Labeled however narrow, if briefly: with nothing attached, it is the only
                // way in.
                let label = match (looking, narrow) {
                    (true, false) => "Looking for an instrument…",
                    (true, true) => "Looking…",
                    (false, false) => "Connect instrument…",
                    (false, true) => "Connect…",
                };
                let pill = Pill {
                    glyph: Glyph::Plug,
                    mark: ink,
                    label: Some(label),
                    name: label,
                    ink,
                    fill: egui::Color32::TRANSPARENT,
                    border: Some(egui::Stroke::new(
                        1.0_f32,
                        visuals.widgets.hovered.bg_stroke.color,
                    )),
                    dashed: true,
                    lamp: None,
                    radius: CHIP / 2.0,
                };
                let connect = ui
                    .add_enabled_ui(self.device.usb(), |ui| pill.show(ui))
                    .inner
                    .on_hover_text("Close Nord Sound Manager first")
                    .on_disabled_hover_text(NO_USB);
                // ⚠️ The click reaches `requestDevice()` in the frame it landed in, which
                // keeps the browser's transient user activation alive.
                if connect.clicked() && !looking {
                    acts.push(Act::Connect);
                }
            }
        }
    }

    /// Sync, which reads the keyboard and opens the sheet, counting the rows the sheet
    /// would list, with a warn dot while something waiting cannot go as it is. Not drawn
    /// without an instrument.
    fn sync_button(&mut self, ui: &mut egui::Ui, narrow: bool, acts: &mut Vec<Act>) {
        if !self.attached() {
            return;
        }
        let visuals = ui.visuals().clone();
        let lit = accent(&visuals);
        let synced = self
            .library
            .synced(&self.workspace, &self.device, &self.queue);
        let rows = synced.list.len();
        let label = match rows {
            0 => "Sync".to_string(),
            n => format!("Sync {n}"),
        };
        let mut waiting = self.queue.entries().iter();
        let troubled = waiting.find(|held| held.failure.is_some());
        let troubled = troubled.map(|held| held.id);
        let mac = crate::platform::mac_keyboard(ui.ctx());
        let keys = key_text(Command::Sync, self.platform, mac).unwrap_or_default();
        let (fill, border) = match rows {
            0 => (visuals.widgets.inactive.weak_bg_fill, None),
            _ => (
                tint(lit, 0.16),
                Some(egui::Stroke::new(1.0_f32, tint(lit, 0.55))),
            ),
        };
        let sync = Pill {
            glyph: Glyph::RefreshCw,
            mark: lit,
            label: (!narrow || rows > 0).then_some(label.as_str()),
            name: &label,
            ink: visuals.widgets.active.fg_stroke.color,
            fill,
            border,
            dashed: false,
            lamp: troubled.map(|_| warn(&visuals)),
            radius: 8.0,
        }
        .show(ui)
        .on_hover_text(format!("Sync  {keys}"));
        if sync.clicked() {
            let lamp = egui::Rect::everything_right_of(sync.rect.right() - LAMP_ROOM);
            let at = sync.interact_pointer_pos();
            let on_lamp = at.is_some_and(|at| lamp.contains(at));
            acts.push(Act::Sync(troubled.filter(|_| on_lamp)));
        }
    }

    /// Put the cursor in the search box when its key is pressed, unless a modal covers it.
    fn focus_search(&self, ctx: &egui::Context) {
        if !crate::menu::covered(ctx)
            && ctx.input_mut(|input| input.consume_shortcut(&search_key()))
        {
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new(SEARCH)));
        }
    }

    /// The name search that filters the library's table, in `field`.
    fn search(&mut self, ui: &mut egui::Ui, field: egui::Rect, acts: &mut Vec<Act>) {
        let visuals = ui.visuals().clone();
        let hovered = ui.rect_contains_pointer(field);
        let border = match hovered {
            true => visuals.widgets.hovered.bg_stroke.color,
            false => visuals.widgets.noninteractive.bg_stroke.color,
        };
        ui.painter().rect(
            field,
            9.0,
            visuals.panel_fill,
            egui::Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        let quiet = crate::app::caption(&visuals);
        let glyph = egui::Rect::from_center_size(
            egui::pos2(field.left() + 12.0 + 7.0, field.center().y),
            egui::Vec2::splat(14.0),
        );
        painted(ui, Glyph::Search, glyph, quiet);

        let mac = crate::platform::mac_keyboard(ui.ctx());
        let keys = crate::platform::written(search_key(), mac);
        let galley = ui
            .painter()
            .layout_no_wrap(keys, egui::FontId::monospace(10.5), quiet);
        let badge = egui::Rect::from_min_size(
            egui::pos2(
                field.right() - 8.0 - galley.size().x - 10.0,
                field.center().y - 9.0,
            ),
            egui::vec2(galley.size().x + 10.0, 18.0),
        );
        let fits = badge.left() > glyph.right() + 60.0;
        if fits {
            ui.painter()
                .rect_filled(badge, 5.0, visuals.widgets.inactive.weak_bg_fill);
            ui.painter()
                .galley(badge.center() - galley.size() / 2.0, galley, quiet);
        }
        let text_right = match fits {
            true => badge.left() - 6.0,
            false => field.right() - 8.0,
        };
        let text = egui::Rect::from_min_max(
            egui::pos2(glyph.right() + 8.0, field.top()),
            egui::pos2(text_right, field.bottom()),
        );
        let before = self.shell.omnibox.clone();
        ui.put(
            text,
            egui::TextEdit::singleline(&mut self.shell.omnibox)
                .id(egui::Id::new(SEARCH))
                .frame(false)
                .vertical_align(egui::Align::Center)
                .font(ui_text())
                .hint_text(egui::RichText::new(SEARCH_HINT).text_style(ui_text())),
        );
        // The box filters only the library's table, so any change to the text, the first
        // keystroke included, brings the library forward.
        if before != self.shell.omnibox {
            acts.push(Act::ShowTab(Spot::Library));
        }
    }

    /// The status line: what just happened and whether anything went wrong, either of which
    /// opens the activity popover, and the zoom at the right end.
    pub(crate) fn status_line(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        egui::TopBottomPanel::bottom("status")
            .resizable(false)
            .exact_height(STATUS)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                self.shell.status_rect = ui.max_rect();
                let line = ui.max_rect().shrink2(egui::vec2(STATUS_PAD - 6.0, 0.0));
                let mut zoom = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(line)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                self.zoom_chip(&mut zoom);
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(line.with_max_x(zoom.min_rect().left() - 6.0))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                row.spacing_mut().item_spacing.x = 6.0;
                self.said(&mut row, acts);
            });
    }

    /// Over the window, what the library is doing for a change that has run
    /// [`CHANGING_SHOWN`] without an answer, until it has one. A question the browser asks
    /// meanwhile shows instead.
    pub(crate) fn changing(&mut self, ctx: &egui::Context) {
        let Some(doing) = self.store.as_ref().and_then(crate::store::Store::doing) else {
            self.shell.changing = None;
            return;
        };
        let now = ctx.input(|input| input.time);
        let shown = *self.shell.changing.get_or_insert(now) + CHANGING_SHOWN;
        if now < shown {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(shown - now));
            return;
        }
        if self.browser.asks() {
            return;
        }
        egui::Modal::new(egui::Id::new("changing"))
            .frame(sheet::frame(&ctx.style().visuals))
            .show(ctx, |ui| {
                ui.set_max_width(sheet::width(ui.ctx(), CHANGING_WIDTH));
                ui.add_space(sheet::GAP * 4.0);
                sheet::section(ui, |ui| {
                    ui.horizontal(|ui| {
                        let size = egui::Vec2::splat(BAR_GLYPH);
                        let (mark, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        turning(ui, mark);
                        ui.add(egui::Label::new(doing).wrap());
                    });
                });
                ui.add_space(sheet::GAP * 4.0);
            });
    }

    /// The zoom: a bare magnifier at 100%, and the percent beside it anywhere else, on a
    /// fill that says it is not the size the shell is drawn for. A click toggles the zoom
    /// popover.
    fn zoom_chip(&mut self, ui: &mut egui::Ui) {
        let visuals = ui.visuals().clone();
        let widgets = &visuals.widgets;
        let away = !self.zoom.is_default();
        let value = away.then(|| {
            ui.painter().layout_no_wrap(
                format!("{}%", self.zoom.percent()),
                egui::FontId::monospace(11.0),
                egui::Color32::PLACEHOLDER,
            )
        });
        let width = 6.0
            + ZOOM_GLYPH
            + value
                .as_ref()
                .map_or(4.0, |galley| 5.0 + galley.size().x + 7.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, ZOOM_CHIP), egui::Sense::hover());
        let response = ui.interact(rect, zoom_id("chip"), egui::Sense::click());
        self.shell.zoom_chip = rect;
        let fill = match (self.shell.zoom_open, response.hovered(), away) {
            (true, _, _) => widgets.active.weak_bg_fill,
            (false, true, _) => widgets.hovered.weak_bg_fill,
            (false, false, true) => widgets.inactive.weak_bg_fill,
            (false, false, false) => egui::Color32::TRANSPARENT,
        };
        let ink = match (response.hovered(), away) {
            (true, _) => widgets.hovered.fg_stroke.color,
            (false, true) => visuals.strong_text_color(),
            (false, false) => widgets.inactive.fg_stroke.color,
        };
        let painter = ui.painter();
        painter.rect_filled(rect, ZOOM_CHIP / 2.0, fill);
        let glyph = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 6.0 + ZOOM_GLYPH / 2.0, rect.center().y),
            egui::Vec2::splat(ZOOM_GLYPH),
        );
        crate::icon::painted(ui, Glyph::ZoomIn, glyph, ink);
        if let Some(galley) = value {
            let at = egui::pos2(glyph.right() + 5.0, rect.center().y - galley.size().y / 2.0);
            painter.galley(at, galley, ink);
        }
        let named = match away {
            true => format!("Zoom {}%", self.zoom.percent()),
            false => "Zoom".to_string(),
        };
        let hint = self.with_zoom_keys(ui.ctx(), named, &[Step::In, Step::Out, Step::Reset]);
        if response.on_hover_text(hint).clicked() {
            self.shell.zoom_open = !self.shell.zoom_open;
            self.shell.log_open &= !self.shell.zoom_open;
        }
    }

    /// `text`, then the keys for `steps` as this platform writes them. A browser binds
    /// none.
    fn with_zoom_keys(&self, ctx: &egui::Context, text: String, steps: &[Step]) -> String {
        let mac = crate::platform::mac_keyboard(ctx);
        let keys: Vec<String> = steps
            .iter()
            .filter_map(|&step| key_text(Command::Zoom(step), self.platform, mac))
            .collect();
        match keys.is_empty() {
            true => text,
            false => format!("{text}   {}", keys.join("  ")),
        }
    }

    /// The zoom popover over its chip: the way back to 100% while the zoom is elsewhere,
    /// then a step down, the zoom, and a step up. Returns whether it stays open: Escape or
    /// a click anywhere outside it and its chip closes it.
    ///
    /// ⚠️ The stepper is the row nearest the chip. The popover grows from the window's
    /// corner as it zooms, and the reset row comes and goes at 100%, so a stepper above
    /// them would move out from under a pointer clicking it again.
    pub(crate) fn zoom_popover(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) -> bool {
        let chip = self.shell.zoom_chip;
        let away = !self.zoom.is_default();
        // Placed from its own size rather than by a pivot, which waits a frame to learn
        // a size that changes whenever the reset row comes or goes.
        let tall = 16.0 + ZOOM_BUTTON + if away { ZOOM_ROW + 13.0 } else { 0.0 };
        let at = chip.right_top() - egui::vec2(ZOOM_POPOVER, 8.0 + tall);
        let mut picked = None;
        let shown = egui::Area::new(zoom_id("popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .show(ctx, |ui| {
                let visuals = ui.visuals().clone();
                egui::Frame::new()
                    .fill(visuals.window_fill)
                    .stroke(visuals.widgets.noninteractive.bg_stroke)
                    .corner_radius(10)
                    .inner_margin(8)
                    .shadow(visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(ZOOM_POPOVER - 16.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if away {
                            picked = self.reset_row(ui).or(picked);
                            ui.add_space(6.0);
                            let (rule, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 1.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                rule,
                                0.0,
                                visuals.widgets.noninteractive.bg_stroke.color,
                            );
                            ui.add_space(6.0);
                        }
                        picked = self.stepper(ui).or(picked);
                    });
            });
        if let Some(zoom) = picked {
            self.pick_zoom(ctx, frame, zoom);
        }
        let (escape, outside) = ctx.input(|input| {
            let outside = input.pointer.any_pressed()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|at| !shown.response.rect.contains(at) && !chip.contains(at));
            (input.key_pressed(egui::Key::Escape), outside)
        });
        !escape && !outside
    }

    /// The row that puts the zoom back to 100%, and where a click on it leads.
    fn reset_row(&self, ui: &mut egui::Ui) -> Option<Zoom> {
        let visuals = ui.visuals().clone();
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ZOOM_ROW),
            egui::Sense::hover(),
        );
        let response = ui.interact(rect, zoom_id("reset"), egui::Sense::click());
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, 6.0, visuals.widgets.hovered.weak_bg_fill);
        }
        let ink = visuals.widgets.inactive.fg_stroke.color;
        let glyph = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 6.0 + ZOOM_GLYPH / 2.0, rect.center().y),
            egui::Vec2::splat(ZOOM_GLYPH),
        );
        crate::icon::painted(ui, Glyph::RotateCcw, glyph, ink);
        let painter = ui.painter();
        painter.text(
            egui::pos2(glyph.right() + 6.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("Reset to {}%", Zoom::default().percent()),
            egui::FontId::proportional(12.0),
            ink,
        );
        let mac = crate::platform::mac_keyboard(ui.ctx());
        if let Some(keys) = key_text(Command::Zoom(Step::Reset), self.platform, mac) {
            painter.text(
                egui::pos2(rect.right() - 6.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                keys,
                egui::FontId::monospace(10.5),
                visuals.weak_text_color(),
            );
        }
        response
            .clicked()
            .then(|| self.zoom.after(Step::Reset, self.room).ok())
            .flatten()
    }

    /// A step down, the zoom, and a step up, and where a click on either button leads.
    fn stepper(&self, ui: &mut egui::Ui) -> Option<Zoom> {
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ZOOM_BUTTON),
            egui::Sense::hover(),
        );
        let button = egui::Vec2::splat(ZOOM_BUTTON);
        let out = egui::Rect::from_min_size(row.min, button);
        let into =
            egui::Rect::from_min_size(row.right_top() - egui::vec2(ZOOM_BUTTON, 0.0), button);
        ui.painter().text(
            row.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}%", self.zoom.percent()),
            egui::FontId::monospace(13.0),
            ui.visuals().strong_text_color(),
        );
        let smaller = self.zoom_button(ui, out, Step::Out);
        let larger = self.zoom_button(ui, into, Step::In);
        smaller.or(larger)
    }

    /// The popover's − or + button at `rect`. Disabled, it says why it leads nowhere.
    fn zoom_button(&self, ui: &egui::Ui, rect: egui::Rect, step: Step) -> Option<Zoom> {
        let visuals = ui.visuals();
        let to = self.zoom.after(step, self.room);
        let sense = match to {
            Ok(_) => egui::Sense::click(),
            Err(_) => egui::Sense::hover(),
        };
        let (name, glyph) = match step {
            Step::Out => ("out", Glyph::Minus),
            Step::In | Step::Reset => ("in", Glyph::Plus),
        };
        let response = ui.interact(rect, zoom_id(name), sense);
        let fill = match to.is_ok() && response.hovered() {
            true => visuals.widgets.hovered.weak_bg_fill,
            false => visuals.widgets.inactive.weak_bg_fill,
        };
        let ink = match to {
            Ok(_) => crate::app::caption(visuals),
            Err(_) => crate::app::unlit(visuals),
        };
        ui.painter().rect_filled(rect, 7.0, fill);
        crate::icon::painted(
            ui,
            glyph,
            egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(13.0)),
            ink,
        );
        let hint = match (to, step) {
            (Ok(zoom), Step::Out) => self.with_zoom_keys(
                ui.ctx(),
                format!("Zoom out to {}%", zoom.percent()),
                &[step],
            ),
            (Ok(zoom), _) => {
                self.with_zoom_keys(ui.ctx(), format!("Zoom in to {}%", zoom.percent()), &[step])
            }
            (Err(_), Step::Out) => "Smallest zoom".to_string(),
            (Err(_), _) => "Largest zoom".to_string(),
        };
        let response = response.on_hover_text(hint);
        to.ok().filter(|_| response.clicked())
    }

    /// The newest sentence, or what the instrument is doing, then the count of problems.
    fn said(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let visuals = ui.visuals().clone();
        let reading = reading(self.workspace.reading());
        let (glyph, tint_, text) = match (&self.device.state.in_flight, reading) {
            (Some(words), _) => (None, visuals.text_color(), words.doing.clone()),
            (None, Some(reading)) => (None, visuals.text_color(), reading),
            (None, None) => {
                let (level, text) = self.log.status();
                let glyph = match level {
                    Level::Detail | Level::Info => Glyph::CircleCheck,
                    Level::Warn | Level::Error => Glyph::CircleAlert,
                };
                (Some(glyph), level.color(&visuals), text.to_string())
            }
        };
        let galley = ui
            .painter()
            .layout_no_wrap(text, egui::FontId::proportional(12.0), tint_);
        let width = (galley.size().x + 6.0 + 14.0 + 14.0).min(ui.available_width() * 0.7);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, 5.0, visuals.widgets.hovered.weak_bg_fill);
        }
        let mark = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 6.0 + 6.5, rect.center().y),
            egui::Vec2::splat(13.0),
        );
        match glyph {
            Some(glyph) => painted(ui, glyph, mark, tint_),
            None => turning(ui, mark),
        }
        crate::panel::cut(
            ui.painter(),
            mark.right() + 6.0,
            rect.center().y,
            rect.right() - 6.0 - mark.right() - 6.0,
            galley.text(),
            egui::TextFormat::simple(egui::FontId::proportional(12.0), tint_),
        );
        if response.on_hover_text("Activity log").clicked() {
            acts.push(Act::ToggleLog);
        }
        let problems = self.log.problems();
        if problems == 0 {
            return;
        }
        let ink = warn(&visuals);
        let label = match problems {
            1 => "1 problem".to_string(),
            n => format!("{n} problems"),
        };
        let galley = ui
            .painter()
            .layout_no_wrap(label, egui::FontId::proportional(11.5), ink);
        let size = egui::vec2(8.0 + 11.0 + 5.0 + galley.size().x + 9.0, 20.0);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let alpha = match response.hovered() {
            true => 0.26,
            false => 0.16,
        };
        ui.painter().rect_filled(rect, 10.0, tint(ink, alpha));
        let mark = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 8.0 + 5.5, rect.center().y),
            egui::Vec2::splat(11.0),
        );
        painted(ui, Glyph::ScrollText, mark, ink);
        ui.painter().galley(
            egui::pos2(mark.right() + 5.0, rect.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
        if response.clicked() {
            acts.push(Act::ShowProblems);
        }
    }

    /// The browser card: this computer and the instrument. Not drawn at all while hidden.
    pub(crate) fn browser_card(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let browser = &mut self.browser;
        if (browser.sessions).refresh(&browser.folders, &self.workspace) {
            ctx.request_repaint();
        }
        (self.shell.filter).keep_kinds(&browser.kinds(&self.workspace, &self.device.state));
        // ⚠️ Set while the browser is hidden too: the library's table and the keyboard
        // click through the same selection.
        self.browser.followed = self.described().is_none() || self.picks_front();
        if !self.shell.browser_open {
            return;
        }
        let most =
            (ctx.available_rect().width() - self.inspector_room() - CENTER_WIDE).max(SIDE_LEAST);
        egui::SidePanel::left("browser")
            .resizable(true)
            .show_separator_line(false)
            .default_width(self.shell.browser_width)
            .width_range(SIDE_LEAST..=most)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                claim(ui);
                let mut rect = ui.max_rect();
                rect.min.x += GUTTER;
                rect.max.y -= GUTTER;
                let mut inside = card(ui, rect);
                let revision = self.browser.picked().revision();
                inside.add_space(GUTTER);
                if self.platform == Platform::Windows {
                    self.tools_row(&mut inside, acts);
                }
                acts.extend(self.browser.ui(
                    &mut inside,
                    &self.workspace,
                    &self.device,
                    &self.queue,
                    &self.shell.filter,
                ));
                if self.browser.picked().revision() != revision {
                    self.shell.browsing = self.tabs.active();
                    // ⚠️ The browser's rows were drawn before this change, so they show
                    // it only in a frame of their own.
                    ui.ctx().request_repaint();
                }
                round_off(ui, rect);
            });
        if let Some(rect) = laid_out(ctx, "browser") {
            self.shell.browser_width = rect.width();
        }
    }

    /// Windows' file tools, at the top of the browser card rather than in the bar its
    /// menus fill.
    fn tools_row(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let row = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), TOOLS_ROW - GUTTER),
        );
        let mut tools = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row.shrink2(egui::vec2(6.0, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        tools.spacing_mut().item_spacing.x = 4.0;
        self.file_tools(&mut tools, acts);
        ui.advance_cursor_after_rect(row);
    }

    /// The document the selection's cards describe: the one in front, unless the browser's
    /// selection changed over it and holds something else.
    pub(crate) fn described(&self) -> Option<u64> {
        let front = self.tabs.active();
        let elsewhere = self.browser.picked().items().next().is_some() && !self.picks_front();
        front.filter(|_| self.shell.browsing != front || !elsewhere)
    }

    /// Whether the browser's selection is the document in front alone, which the inspector
    /// follows either way.
    fn picks_front(&self) -> bool {
        let front = self.tabs.active().map(crate::browser::Item::Local);
        front.is_some() && self.browser.picked().sole() == front
    }

    /// The width the inspector will take. The browser's maximum is computed before the
    /// inspector is added, so it must be asked for here.
    fn inspector_room(&self) -> f32 {
        match self.shell.inspector_open {
            true => self.shell.inspector_width,
            false => GUTTER,
        }
    }

    /// The inspector's column of cards on the canvas, level with the browser's card. Not
    /// drawn at all while hidden.
    pub(crate) fn inspector_cards(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        if !self.shell.inspector_open {
            return self.device.read_needs(None);
        }
        let described = self.described();
        let most = (ctx.available_rect().width() - CENTER_WIDE).max(SIDE_LEAST);
        egui::SidePanel::right("inspector")
            .resizable(true)
            .show_separator_line(false)
            .default_width(self.shell.inspector_width)
            .width_range(SIDE_LEAST..=most)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                claim(ui);
                let mut rect = ui.max_rect();
                rect.max.x -= GUTTER;
                rect.max.y -= GUTTER;
                let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                let document = &mut self.document;
                let cards = |ui: &mut egui::Ui| described.is_some_and(|id| document.cards(ui, id));
                acts.extend(crate::inspector::ui(
                    &mut inside,
                    described,
                    cards,
                    &mut self.shell,
                    &mut self.browser,
                    &self.workspace,
                    &self.device,
                    &self.queue,
                ));
            });
        let shown = crate::inspector::picked_slot(described, &self.browser);
        self.device.read_needs(shown);
        if let Some(rect) = laid_out(ctx, "inspector") {
            self.shell.inspector_width = rect.width();
        }
    }

    /// The toggle at one end of the tab row, beside the edge of the panel it shows or
    /// hides. It stays where it is either way.
    pub(crate) fn panel_toggle(&self, ui: &mut egui::Ui, dock: Dock, acts: &mut Vec<Act>) {
        let open = self.shell.open(dock);
        let (glyph, name, command) = match (dock, open) {
            (Dock::Browser, true) => (Glyph::PanelLeftClose, "Hide the browser", Command::Browser),
            (Dock::Browser, false) => (Glyph::PanelLeftOpen, "Show the browser", Command::Browser),
            (Dock::Inspector, true) => (
                Glyph::PanelRightClose,
                "Hide the inspector",
                Command::Inspector,
            ),
            (Dock::Inspector, false) => (
                Glyph::PanelRightOpen,
                "Show the inspector",
                Command::Inspector,
            ),
        };
        let mac = crate::platform::mac_keyboard(ui.ctx());
        let hint = match key_text(command, self.platform, mac) {
            Some(keys) => format!("{name}  {keys}"),
            None => name.to_string(),
        };
        if glyph_button(ui, glyph, BAR_GLYPH, 28.0, &hint).clicked() {
            acts.push(Act::ToggleDock(dock));
        }
    }
}

/// The mark at the left of the bar on Windows and the web: the slider glyph on an
/// accent-tinted tile.
fn logo(ui: &mut egui::Ui) {
    let lit = accent(ui.visuals());
    let (tile, _) = ui.allocate_exact_size(egui::Vec2::splat(24.0), egui::Sense::hover());
    ui.painter().rect_filled(tile, 7.0, tint(lit, 0.18));
    painted(ui, Glyph::SlidersVertical, tile.shrink(5.0), lit);
}

/// Claim the whole panel being drawn.
///
/// ⚠️ egui remembers a resizable panel's size as the size of its contents, so a panel
/// holding less than it shows would shrink to its minimum.
fn claim(ui: &mut egui::Ui) {
    ui.set_min_size(ui.max_rect().size());
}

/// Whether a pointer went down in this frame on `ui` itself, not on a popup over it.
pub(crate) fn pressed_inside(ui: &egui::Ui) -> bool {
    ui.input(|input| input.pointer.any_pressed()) && ui.rect_contains_pointer(ui.max_rect())
}

/// The id of one part of the zoom chip or its popover.
fn zoom_id(part: &str) -> egui::Id {
    egui::Id::new(("zoom", part))
}

/// The top bar's panel, at this platform's height.
fn bar_panel(platform: Platform, ctx: &egui::Context) -> egui::TopBottomPanel {
    egui::TopBottomPanel::top("topbar")
        .resizable(false)
        .exact_height(bar_height(platform, ctx.zoom_factor()))
        .show_separator_line(false)
}

/// One end of the bar, laid out from its edge inward.
fn bar_end(ui: &mut egui::Ui, layout: egui::Layout) -> egui::Ui {
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(ui.max_rect())
            .layout(layout),
    )
}

/// A header bar's window buttons at the bar's left end.
fn round_left(ui: &mut egui::Ui, buttons: &[crate::platform::Button]) {
    ui.add_space(BAR_PAD);
    let left = ui.cursor().left();
    let middle = ui.max_rect().center().y;
    crate::platform::round_buttons(ui, buttons, left, middle);
    ui.add_space(crate::platform::round_width(buttons) + 8.0);
}

/// The top bar's height in points at `zoom`.
///
/// ⚠️ The Mac's bar shares the traffic lights' center line, and the system draws them the
/// same size at every zoom. The bar keeps its height on screen while a chip still fits.
fn bar_height(platform: Platform, zoom: f32) -> f32 {
    match platform {
        Platform::Mac => (platform.top_bar() / zoom).max(CHIP),
        Platform::Windows | Platform::Linux | Platform::Web => platform.top_bar(),
    }
}

/// Where a panel ended up this frame.
fn laid_out(ctx: &egui::Context, id: &str) -> Option<egui::Rect> {
    egui::containers::panel::PanelState::load(ctx, egui::Id::new(id)).map(|state| state.rect)
}

/// Whether a screen this size leaves the shell too little room to lay out in.
pub fn too_small(screen: egui::Vec2) -> bool {
    screen.x < LEAST.x || screen.y < LEAST.y
}

/// What a screen too small for the shell shows instead of it, and the `smaller` zoom if
/// it was asked for.
pub fn too_small_notice(ctx: &egui::Context, smaller: Option<Zoom>) -> Option<Zoom> {
    let mut picked = None;
    let fill = ctx.style().visuals.panel_fill;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(16, 0)),
        )
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() / 3.0);
                ui.label(egui::RichText::new(TOO_SMALL).size(18.0).strong());
                ui.add_space(6.0);
                ui.label(TOO_SMALL_WHY);
                ui.add_space(12.0);
                if let Some(zoom) = smaller {
                    if ui.button("Zoom out").clicked() {
                        picked = Some(zoom);
                    }
                    ui.add_space(6.0);
                }
                crate::sheet::link(ui, "User guide", GUIDE);
            });
        });
    picked
}

/// How often the status line's busy mark turns.
const TURN: std::time::Duration = std::time::Duration::from_millis(125);

/// The status line's busy mark: an arc that turns an eighth of the way round every
/// [`TURN`].
///
/// ⚠️ Not an [`egui::Spinner`], which asks for the next frame from every frame, so a long
/// read keeps the page drawing flat out. This asks for one frame a turn, and whatever the
/// wait is for wakes the window itself when it lands.
fn turning(ui: &egui::Ui, mark: egui::Rect) {
    const STEPS: u64 = 8;
    const POINTS: usize = 16;
    let turned = (ui.input(|input| input.time) / TURN.as_secs_f64()) as u64 % STEPS;
    let start = turned as f32 / STEPS as f32 * std::f32::consts::TAU;
    let radius = mark.height() / 2.0 - 2.5;
    let arc = (0..=POINTS).map(|at| {
        let angle = start + at as f32 / POINTS as f32 * std::f32::consts::TAU * 0.75;
        mark.center() + radius * egui::vec2(angle.cos(), angle.sin())
    });
    let ink = ui.visuals().strong_text_color();
    ui.painter().add(egui::Shape::line(
        arc.collect(),
        egui::Stroke::new(2.5_f32, ink),
    ));
    ui.ctx().request_repaint_after(TURN);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use crate::testing::Fake;
    use drawbar_usb::ObjectClass;
    use eframe::{App, Storage};

    /// The window size the design is drawn for.
    const SCREEN: egui::Vec2 = egui::vec2(900.0, 540.0);

    /// The regions, in the order they claim space.
    const REGIONS: [&str; 4] = ["topbar", "status", "browser", "inspector"];

    fn app(ctx: &egui::Context, storage: Option<&dyn eframe::Storage>) -> DrawbarApp {
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.storage = storage;
        DrawbarApp::with_library(&cc, None)
    }

    /// While the library reads in the background, the status line's busy mark asks for a
    /// frame each turn and no sooner: the read wakes the window when it lands.
    #[test]
    fn a_read_in_the_background_asks_for_a_frame_only_as_the_mark_turns() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let saved = crate::workspace::Saved {
            id: 1,
            name: "Grand.ne5p".into(),
            path: Some(crate::store::LibPath::root().join("Grand.ne5p")),
            origin: crate::workspace::Origin::Fresh,
            content: crate::workspace::Content::unread(1),
            unsaved: None,
        };
        app.workspace.restore(vec![saved], None, &mut app.log);
        app.workspace.hurry(1);
        assert_eq!(app.workspace.take_wanted(), [1], "asked of the library");
        let mut frame = eframe::Frame::_new_kittest();
        let mut delays = Vec::new();
        for _ in 0..3 {
            let output = testing::run(&ctx, testing::screen(SCREEN, Vec::new()), |ctx| {
                app.update(ctx, &mut frame)
            });
            delays.push(output.viewport_output[&egui::ViewportId::ROOT].repaint_delay);
        }
        assert_eq!(app.workspace.reading(), 1, "the read is still out");
        // egui brings a requested frame forward by the length of one frame.
        let least = TURN - std::time::Duration::from_secs_f64(1.0 / 30.0);
        assert!(
            delays[1..].iter().all(|delay| *delay >= least),
            "{delays:?}"
        );
    }

    #[test]
    fn a_large_selection_asks_for_its_first_assets_once_and_not_every_frame() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let saved = (1..=200)
            .map(|id| crate::workspace::Saved {
                id,
                name: format!("Sound {id:03}.ne5p"),
                path: Some(crate::store::LibPath::root().join(&format!("Sound {id:03}.ne5p"))),
                origin: crate::workspace::Origin::Fresh,
                content: crate::workspace::Content::unread(1),
                unsaved: None,
            })
            .collect();
        app.workspace.restore(saved, None, &mut app.log);
        for id in 1..=200 {
            app.browser.check(crate::browser::Item::Local(id));
        }
        let mut frame = eframe::Frame::_new_kittest();
        for _ in 0..3 {
            testing::run(&ctx, testing::screen(SCREEN, Vec::new()), |ctx| {
                app.update(ctx, &mut frame)
            });
        }
        let many = crate::inspector::MANY as u64;
        assert_eq!(app.workspace.selections.get(), 1, "taken once");
        assert!((1..=many).all(|id| app.workspace.wanted(id)));
        assert!(!(many + 1..=200).any(|id| app.workspace.wanted(id)));

        app.browser.check(crate::browser::Item::Local(1));
        testing::run(&ctx, testing::screen(SCREEN, Vec::new()), |ctx| {
            app.update(ctx, &mut frame)
        });
        assert_eq!(
            app.workspace.selections.get(),
            2,
            "taken again for a new selection"
        );
    }

    /// Attach an instrument, which the full layout needs.
    fn attach(app: &mut DrawbarApp) {
        app.device
            .pretend_scanned(ObjectClass::Program, 1, &["Africa Split"]);
    }

    /// What one frame laid out and painted.
    struct Painted {
        center: egui::Rect,
        panels: Vec<(String, egui::Rect)>,
        /// Every string the frame painted, headers and button labels included.
        words: Vec<testing::Word>,
        rects: Vec<egui::epaint::RectShape>,
    }

    impl Painted {
        fn wrote(&self, word: &str) -> bool {
            self.at(word).is_some()
        }

        fn at(&self, word: &str) -> Option<egui::Rect> {
            self.words
                .iter()
                .find(|said| said.text == word)
                .map(|said| said.rect)
        }

        fn region(&self, want: &str) -> Option<egui::Rect> {
            self.panels
                .iter()
                .find(|(id, _)| id == want)
                .map(|(_, rect)| *rect)
        }
    }

    fn drawn(ctx: &egui::Context, app: &mut DrawbarApp) -> Painted {
        drawn_at(ctx, app, SCREEN)
    }

    fn drawn_at(ctx: &egui::Context, app: &mut DrawbarApp, screen: egui::Vec2) -> Painted {
        frame_of(ctx, app, screen, Vec::new())
    }

    /// One frame with something arriving in it.
    fn frame_of(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> Painted {
        frame_from(ctx, app, testing::screen(screen, events))
    }

    /// One frame on a 2× display, in a window `screen` points across at 100%.
    fn retina_frame(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> Painted {
        let mut input = testing::screen(fixed(ctx, screen), events);
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(2.0);
        frame_from(ctx, app, input)
    }

    /// A window `screen` points across at 100%, in points at the zoom in force.
    ///
    /// ⚠️ egui rescales a frame's screen by the change when a new zoom lands, so this
    /// divides by the zoom before the frame, not the one the app has asked for.
    fn fixed(ctx: &egui::Context, screen: egui::Vec2) -> egui::Vec2 {
        screen / ctx.zoom_factor()
    }

    fn frame_from(ctx: &egui::Context, app: &mut DrawbarApp, input: egui::RawInput) -> Painted {
        let mut frame = eframe::Frame::_new_kittest();
        let mut center = egui::Rect::NOTHING;
        let output = testing::run(ctx, input, |ctx| {
            app.update(ctx, &mut frame);
            // Panels shrink this as they are added; the central panel does not.
            center = ctx.available_rect();
        });
        let panels = REGIONS
            .iter()
            .filter_map(|id| {
                let state = egui::containers::panel::PanelState::load(ctx, egui::Id::new(*id))?;
                Some((id.to_string(), state.rect))
            })
            .collect();
        Painted {
            center,
            panels,
            words: testing::painted(&output),
            rects: testing::rects(&output),
        }
    }

    /// Two frames, the second laid out against the first.
    fn settled(ctx: &egui::Context, app: &mut DrawbarApp, screen: egui::Vec2) -> Painted {
        let _ = drawn_at(ctx, app, screen);
        drawn_at(ctx, app, screen)
    }

    fn pressed(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// The gate depends only on the screen size and the layout metrics: hidden panels and
    /// the kind of device do not make room the shell does not have.
    #[test]
    fn a_screen_short_of_the_least_room_is_gated_in_either_dimension_alone() {
        assert!(
            !too_small(LEAST),
            "the smallest screen the shell lays out in"
        );
        assert!(!too_small(SCREEN), "the window the design is drawn for");
        assert!(
            too_small(LEAST - egui::vec2(1.0, 0.0)),
            "a point too narrow"
        );
        assert!(too_small(LEAST - egui::vec2(0.0, 1.0)), "a point too short");
        assert!(too_small(egui::vec2(390.0, 844.0)));
        assert!(too_small(egui::vec2(844.0, 390.0)));
        assert!(too_small(egui::Vec2::ZERO));
    }

    /// At [`LEAST`] and at the design's own size, every region fits in the window and the
    /// center keeps the room no card may take from it.
    #[test]
    fn every_region_fits_and_the_center_keeps_its_own_room() {
        for screen in [LEAST, SCREEN] {
            let ctx = egui::Context::default();
            let mut app = app(&ctx, None);
            attach(&mut app);
            let painted = settled(&ctx, &mut app, screen);

            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, screen);
            assert_eq!(painted.panels.len(), REGIONS.len(), "every region drew");
            for (id, rect) in &painted.panels {
                assert!(
                    window.contains_rect(*rect),
                    "{id} is outside {screen:?}: {rect:?}"
                );
            }
            let center = painted.center;
            assert!(center.width() >= CENTER_WIDE, "{screen:?}: {center:?}");
            assert!(center.height() >= CENTER_TALL, "{screen:?}: {center:?}");
        }
    }

    /// The bars and cards take the sizes the design gives them, with a gutter of canvas
    /// between the cards and the window's edges.
    #[test]
    fn the_cards_sit_a_gutter_apart_between_the_two_bars() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);
        let painted = settled(&ctx, &mut app, SCREEN);
        let at = |want: &str| painted.region(want).unwrap();

        assert_eq!(at("topbar").height(), app.platform.top_bar());
        assert_eq!(at("status").height(), STATUS);
        assert_eq!(at("browser").width(), BROWSER + GUTTER);
        assert_eq!(at("inspector").width(), INSPECTOR + GUTTER);
        assert_eq!(at("browser").left(), 0.0, "its gutter is inside it");
        assert_eq!(painted.center.left(), at("browser").right());
    }

    /// ⚠️ A hidden panel leaves no rail behind: the center reaches the window's edge but
    /// for its gutter.
    #[test]
    fn a_hidden_panel_takes_no_room_at_all() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.shell.browser_open = false;
        app.shell.inspector_open = false;
        let painted = settled(&ctx, &mut app, SCREEN);

        assert_eq!(painted.region("browser"), None);
        assert_eq!(painted.region("inspector"), None);
        assert_eq!(painted.center.width(), SCREEN.x);
        assert!(painted.wrote("Library"), "the center still draws its tabs");
    }

    /// ⚠️ The page must turn a phone away before the module has loaded, so `index.html`
    /// repeats the threshold and the words. The shell's layout points are CSS pixels.
    #[test]
    fn the_page_gates_where_the_shell_does_and_says_the_same_thing() {
        let page = include_str!("../index.html");
        let gate = format!("@media (width < {}px), (height < {}px)", LEAST.x, LEAST.y);
        assert!(page.contains(&gate), "index.html does not gate at `{gate}`");
        assert!(page.contains(TOO_SMALL), "index.html: {TOO_SMALL:?}");
        assert!(
            page.contains(TOO_SMALL_WHY),
            "index.html: {TOO_SMALL_WHY:?}"
        );
    }

    #[test]
    fn the_favicon_is_the_logo_mark_in_both_accents() {
        let favicon = include_str!("../favicon.svg");
        let mark = include_str!("../assets/icons/sliders-vertical.svg");
        for line in mark.lines().filter(|l| l.trim_start().starts_with("<line")) {
            assert!(
                favicon.contains(line),
                "favicon.svg lacks `{}`",
                line.trim()
            );
        }
        let hex = |visuals: egui::Visuals| {
            let [r, g, b, _] = accent(&visuals).to_array();
            format!("#{r:02x}{g:02x}{b:02x}")
        };
        let light = format!("stroke=\"{}\"", hex(egui::Visuals::light()));
        let dark = format!("stroke: {};", hex(egui::Visuals::dark()));
        assert!(favicon.contains(&light), "favicon.svg lacks `{light}`");
        assert!(favicon.contains(&dark), "favicon.svg lacks `{dark}`");
    }

    /// A gated frame draws only the notice: what is wrong, a smaller zoom where there is
    /// one, and a link to the guide.
    #[test]
    fn the_notice_says_what_is_wrong_and_offers_a_smaller_zoom_and_the_guide() {
        let said = |smaller: Option<Zoom>| {
            let input = testing::screen(egui::vec2(390.0, 844.0), Vec::new());
            let output = testing::run(&testing::context(), input, |ctx| {
                too_small_notice(ctx, smaller);
            });
            testing::words(&output)
        };

        let smallest = said(None);
        for word in [TOO_SMALL, TOO_SMALL_WHY, "User guide"] {
            assert!(
                smallest.iter().any(|said| said == word),
                "{word}: {smallest:?}"
            );
        }
        assert!(
            !smallest.iter().any(|word| word == "Zoom out"),
            "nothing smaller to offer: {smallest:?}"
        );
        let zoomed = said(Zoom::default().after(Step::Out, RETINA).ok());
        assert!(zoomed.iter().any(|word| word == "Zoom out"), "{zoomed:?}");
    }

    fn zoom_key(key: egui::Key) -> egui::Event {
        pressed(key, egui::Modifiers::COMMAND)
    }

    /// A 2× display in a window with room for every step.
    const RETINA: crate::zoom::Room = crate::zoom::Room {
        native: 2.0,
        screen: egui::vec2(4000.0, 3000.0),
    };

    /// A window with room for every step at 200%.
    const LARGE: egui::Vec2 = egui::vec2(1500.0, 900.0);

    /// In a window ⌘+ (or ⌘=) and ⌘− move through the steps one at a time and stop at
    /// either end, and ⌘0 puts back 100%.
    #[test]
    fn the_zoom_keys_step_the_window_and_stop_at_the_ends() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let mut zoomed = |key: egui::Key| {
            let _ = retina_frame(&ctx, &mut app, LARGE, vec![zoom_key(key)]);
            let _ = retina_frame(&ctx, &mut app, LARGE, Vec::new());
            assert_eq!(ctx.zoom_factor(), app.zoom.factor(), "after {key:?}");
            app.zoom.percent()
        };

        assert_eq!(zoomed(egui::Key::Equals), 110);
        assert_eq!(zoomed(egui::Key::Plus), 125);
        assert_eq!(zoomed(egui::Key::Num0), 100);
        let out: Vec<u16> = (0..6).map(|_| zoomed(egui::Key::Minus)).collect();
        assert_eq!(out, [90, 80, 75, 67, 50, 50]);
        let up: Vec<u16> = (0..11).map(|_| zoomed(egui::Key::Plus)).collect();
        assert_eq!(up, [67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 200]);
    }

    /// ⚠️ Below one pixel per point egui smears its rules and blurs small text, so a 1×
    /// display does not zoom out of 100%, and a window does not zoom in past what fits.
    #[test]
    fn the_zoom_keys_stop_short_of_a_blur_and_of_a_window_too_small() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let _ = drawn(&ctx, &mut app);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![zoom_key(egui::Key::Minus)]);
        assert_eq!(app.zoom.percent(), 100, "a 1× display stays sharp");
        assert!(
            !app.offer(Command::Zoom(Step::Out))
                .is_some_and(|offer| offer.enabled),
            "and Zoom out is offered disabled"
        );

        let fits = LEAST * 1.15;
        let _ = drawn_at(&ctx, &mut app, fixed(&ctx, fits));
        let ups: Vec<u16> = (0..2)
            .map(|_| {
                let key = vec![zoom_key(egui::Key::Plus)];
                let _ = frame_of(&ctx, &mut app, fixed(&ctx, fits), key);
                let _ = drawn_at(&ctx, &mut app, fixed(&ctx, fits));
                app.zoom.percent()
            })
            .collect();
        assert_eq!(ups, [110, 110], "125% would not fit");
    }

    /// ⚠️ A window too small at its zoom shows only the notice, and the way out of it is a
    /// smaller zoom, so the zoom keys must still work there.
    #[test]
    fn the_zoom_keys_still_work_while_the_window_is_too_small() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.zoom = Zoom::read("150");
        let small = LEAST - egui::vec2(1.0, 0.0);

        let gated = frame_of(&ctx, &mut app, small, vec![zoom_key(egui::Key::Minus)]);
        assert!(gated.wrote(TOO_SMALL));
        assert_eq!(app.zoom.percent(), 125);
    }

    /// What a window too small asks of the system over `frames`, each a frame's events,
    /// after one frame that lays it out.
    fn asked_while_too_small(
        platform: Platform,
        chrome: Frame,
        frames: Vec<Vec<egui::Event>>,
    ) -> Vec<egui::ViewportCommand> {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.platform = platform;
        app.chrome = chrome;
        let mut frame = eframe::Frame::_new_kittest();
        let mut asked = Vec::new();
        for events in std::iter::once(Vec::new()).chain(frames) {
            let output = testing::run(&ctx, testing::screen(TOO_SMALL_WINDOW, events), |ctx| {
                app.update(ctx, &mut frame)
            });
            assert!(testing::words(&output).iter().any(|word| word == TOO_SMALL));
            let root = &output.viewport_output[&egui::ViewportId::ROOT];
            asked.extend(root.commands.iter().cloned());
        }
        asked
    }

    const TOO_SMALL_WINDOW: egui::Vec2 = egui::vec2(LEAST.x - 1.0, LEAST.y);

    /// A press on the bar's empty middle, then the pointer carried off it.
    fn bar_dragged() -> Vec<Vec<egui::Event>> {
        let at = egui::pos2(TOO_SMALL_WINDOW.x / 2.0, 20.0);
        vec![
            vec![egui::Event::PointerMoved(at), testing::button(at, true)],
            vec![egui::Event::PointerMoved(at + egui::vec2(40.0, 0.0))],
        ]
    }

    /// A press on the window's left edge.
    fn edge_pressed() -> Vec<Vec<egui::Event>> {
        let at = egui::pos2(2.0, TOO_SMALL_WINDOW.y / 2.0);
        vec![vec![
            egui::Event::PointerMoved(at),
            testing::button(at, true),
        ]]
    }

    /// ⚠️ Where drawbar draws the window's frame, the notice must leave it working: a
    /// window too small has no other edge to widen it by, bar to move it by, or button to
    /// close it.
    #[test]
    fn a_window_too_small_can_still_be_resized_moved_and_closed() {
        use crate::platform::{Button, Layout};
        let header_bar = Frame::HeaderBar(Layout {
            left: vec![Button::Close],
            right: vec![Button::Maximize],
        });
        let far = TOO_SMALL_WINDOW.x - BAR_PAD - crate::platform::ROUND / 2.0;
        let near = BAR_PAD + crate::platform::ROUND / 2.0;
        let caption = crate::platform::CAPTION;
        for (platform, chrome, close, maximize) in [
            (
                Platform::Windows,
                Frame::Captions,
                egui::pos2(TOO_SMALL_WINDOW.x - 0.5 * caption, 20.0),
                egui::pos2(TOO_SMALL_WINDOW.x - 1.5 * caption, 20.0),
            ),
            (
                Platform::Linux,
                header_bar,
                egui::pos2(near, Platform::Linux.top_bar() / 2.0),
                egui::pos2(far, Platform::Linux.top_bar() / 2.0),
            ),
        ] {
            let asked = |frames| asked_while_too_small(platform, chrome.clone(), frames);
            assert_eq!(
                asked(edge_pressed()),
                [egui::ViewportCommand::BeginResize(
                    egui::ResizeDirection::West
                )],
                "{platform:?}: its edge resizes it"
            );
            assert_eq!(
                asked(bar_dragged()),
                [egui::ViewportCommand::StartDrag],
                "{platform:?}: its bar moves it"
            );
            assert_eq!(
                asked(vec![testing::click(close)]),
                [egui::ViewportCommand::Close],
                "{platform:?}: its close button"
            );
            assert_eq!(
                asked(vec![testing::click(maximize)]),
                [egui::ViewportCommand::Maximized(true)],
                "{platform:?}: its maximize button"
            );
        }
    }

    #[test]
    fn a_window_too_small_still_quits_from_its_key() {
        let quit = egui::Event::Key {
            key: egui::Key::Q,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::CTRL,
        };
        assert_eq!(
            asked_while_too_small(Platform::Linux, Frame::System, vec![vec![quit]]),
            [egui::ViewportCommand::Close]
        );
    }

    /// The system resizes and closes a window whose frame it draws, and the bar moves it.
    /// A browser tab is not a window to move.
    #[test]
    fn a_window_too_small_is_moved_by_its_bar_where_the_system_draws_its_frame() {
        for (platform, moved) in [
            (Platform::Mac, vec![egui::ViewportCommand::StartDrag]),
            (Platform::Web, Vec::new()),
        ] {
            let asked = |frames| asked_while_too_small(platform, Frame::System, frames);
            assert_eq!(asked(bar_dragged()), moved, "{platform:?}");
            assert_eq!(asked(edge_pressed()), [], "{platform:?}: the edge");
        }
    }

    #[test]
    fn a_zoom_item_is_disabled_where_it_would_change_nothing() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.room = RETINA;
        let enabled = |app: &DrawbarApp, step| {
            app.offer(Command::Zoom(step))
                .is_some_and(|offer| offer.enabled)
        };

        assert!(enabled(&app, Step::In) && enabled(&app, Step::Out));
        assert!(!enabled(&app, Step::Reset), "already 100%");
        app.zoom = Zoom::read("200");
        assert!(!enabled(&app, Step::In), "already the largest");
        assert!(enabled(&app, Step::Out) && enabled(&app, Step::Reset));
        app.zoom = Zoom::read("50");
        assert!(!enabled(&app, Step::Out), "already the smallest");
    }

    /// A zoom acts on the whole window, the modal over it included, so its keys still work
    /// behind one.
    #[test]
    fn the_zoom_keys_still_work_behind_a_modal() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);
        crate::bring::open(&mut app.device, None, &mut app.log);
        let _ = settled(&ctx, &mut app, SCREEN);
        assert!(crate::menu::covered(&ctx), "the sheet is a modal");

        let _ = frame_of(&ctx, &mut app, SCREEN, vec![zoom_key(egui::Key::Plus)]);
        assert!(app.device.asks.sheet.is_some(), "the sheet stays up");
        assert_eq!(app.zoom.percent(), 110);
    }

    /// The zoom picked is the zoom the next session opens at. At 100% the status line
    /// shows a bare magnifier, and anywhere else the percent.
    #[test]
    fn the_zoom_comes_back_as_it_was_left_and_the_status_line_shows_it() {
        let shows_a_percent =
            |painted: &Painted| painted.words.iter().any(|word| word.text.ends_with('%'));
        let mut store = Fake::default();
        {
            let ctx = egui::Context::default();
            let mut before = app(&ctx, None);
            assert!(
                !shows_a_percent(&drawn(&ctx, &mut before)),
                "100% shows no figure"
            );
            assert_eq!(ctx.zoom_factor(), 1.0, "a fresh install");
            before.zoom = Zoom::read("125");
            before.save(&mut store);
        }
        let ctx = egui::Context::default();
        let mut after = app(&ctx, Some(&store));
        assert!(drawn(&ctx, &mut after).wrote("125%"));
        assert_eq!(after.zoom.percent(), 125);
        assert_eq!(ctx.zoom_factor(), 1.25);
    }

    /// The chip opens the popover, which stays open while it is used. Its way back to
    /// 100% is there only away from 100%, and Escape closes it.
    #[test]
    fn the_zoom_popover_stays_open_while_used_and_offers_a_reset_only_away_from_100() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let _ = retina_frame(&ctx, &mut app, LARGE, Vec::new());
        let click = |app: &mut DrawbarApp, part: &str| {
            let rect = ctx
                .read_response(zoom_id(part))
                .unwrap_or_else(|| panic!("the {part} was drawn"))
                .rect;
            let _ = retina_frame(&ctx, app, LARGE, testing::click(rect.center()));
            // `read_response` answers from the frame before the last, and the frame after
            // a click is the first drawn at its zoom.
            let _ = retina_frame(&ctx, app, LARGE, Vec::new());
            let _ = retina_frame(&ctx, app, LARGE, Vec::new());
        };
        let reset = "Reset to 100%";

        click(&mut app, "chip");
        assert!(app.shell.zoom_open, "the chip opens the popover");
        let painted = retina_frame(&ctx, &mut app, LARGE, Vec::new());
        assert!(
            painted.wrote("100%") && !painted.wrote(reset),
            "{:?}",
            painted.words
        );

        click(&mut app, "in");
        click(&mut app, "in");
        assert_eq!(app.zoom.percent(), 125);
        assert!(app.shell.zoom_open, "stepping keeps the popover open");
        assert!(retina_frame(&ctx, &mut app, LARGE, Vec::new()).wrote(reset));

        click(&mut app, "reset");
        assert_eq!(app.zoom.percent(), 100);
        assert!(app.shell.zoom_open, "resetting keeps it open too");
        assert!(!retina_frame(&ctx, &mut app, LARGE, Vec::new()).wrote(reset));

        let _ = retina_frame(&ctx, &mut app, LARGE, vec![testing::key(egui::Key::Escape)]);
        assert!(!app.shell.zoom_open, "Escape closes it");
    }

    /// ⚠️ The Mac's traffic lights do not zoom, so its top bar keeps their height on screen
    /// until a chip would no longer fit.
    #[test]
    fn the_macs_top_bar_keeps_its_height_on_screen_while_a_chip_fits() {
        let mac = Platform::Mac.top_bar();
        for zoom in [0.8, 1.0, 1.5] {
            assert_eq!(bar_height(Platform::Mac, zoom) * zoom, mac, "at {zoom}");
        }
        assert_eq!(bar_height(Platform::Mac, 2.0), CHIP);
        assert_eq!(
            bar_height(Platform::Windows, 2.0),
            Platform::Windows.top_bar()
        );
    }

    /// Switching the theme changes only colors: the metrics live on the style both themes
    /// share, so every region stays in place.
    #[test]
    fn flipping_the_theme_leaves_every_region_where_it_was() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);

        ctx.set_theme(egui::ThemePreference::Dark);
        let dark = settled(&ctx, &mut app, SCREEN);
        ctx.set_theme(egui::ThemePreference::Light);
        let light = settled(&ctx, &mut app, SCREEN);

        assert_eq!(dark.center, light.center);
        assert_eq!(dark.panels, light.panels);
    }

    /// Each platform keeps its menus where its users look for them: the Mac in the
    /// system's menu bar, Windows as titles in the window, and Linux and the web behind
    /// one button.
    #[test]
    fn each_platform_draws_its_menus_where_it_keeps_them() {
        for (platform, chrome, titled) in [
            (Platform::Mac, Frame::System, false),
            (Platform::Windows, Frame::Captions, true),
            (Platform::Linux, Frame::System, false),
            (Platform::Web, Frame::System, false),
        ] {
            let ctx = egui::Context::default();
            let mut app = app(&ctx, None);
            app.platform = platform;
            app.chrome = chrome;
            let painted = settled(&ctx, &mut app, egui::vec2(1440.0, 900.0));
            for title in ["File", "View", "Instrument", "Help"] {
                assert_eq!(painted.wrote(title), titled, "{platform:?}: {title}");
            }
            assert!(
                painted.wrote(SEARCH_HINT),
                "{platform:?}: the search has room"
            );
            let word_mark = painted.wrote("drawbar");
            assert_eq!(
                word_mark,
                platform == Platform::Web,
                "{platform:?}: the word mark"
            );
        }
    }

    /// Connecting is offered once, in the top bar, which says when it is looking and
    /// keeps its label clear of the search box at the least window on every platform.
    #[test]
    fn the_top_bar_alone_offers_to_connect_and_says_when_it_is_looking() {
        // The pill's glyph and the search field's inner padding sit between the two.
        const BETWEEN: f32 = 24.0;
        for (platform, chrome) in [
            (Platform::Mac, Frame::System),
            (Platform::Windows, Frame::Captions),
            (Platform::Linux, Frame::System),
            (Platform::Web, Frame::System),
        ] {
            let ctx = egui::Context::default();
            let mut app = app(&ctx, None);
            app.platform = platform;
            app.chrome = chrome;
            for (connection, label) in [
                (crate::device::Connection::Disconnected, "Connect…"),
                (crate::device::Connection::Connecting, "Looking…"),
            ] {
                app.device.state.connection = connection;
                let _ = settled(&ctx, &mut app, LEAST);
                let mut frame = eframe::Frame::_new_kittest();
                let output = testing::run(&ctx, testing::screen(LEAST, Vec::new()), |ctx| {
                    app.update(ctx, &mut frame)
                });
                let said = testing::painted(&output);
                assert!(
                    !said
                        .iter()
                        .any(|word| word.text == "Connect an instrument…"),
                    "{platform:?}: the tree's row"
                );
                let pill = testing::where_(&said, label);
                let search = ctx.read_response(egui::Id::new(SEARCH)).unwrap().rect;
                assert!(
                    pill.left() - search.right() >= BETWEEN,
                    "{platform:?}: {label} at {pill:?} crowds the search at {search:?}"
                );
            }
        }
    }

    /// One frame of the whole app, with every word it painted and where.
    fn words_at(
        ctx: &egui::Context,
        app: &mut DrawbarApp,
        screen: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> Vec<testing::Word> {
        let mut frame = eframe::Frame::_new_kittest();
        let output = testing::run(ctx, testing::screen(screen, events), |ctx| {
            app.update(ctx, &mut frame)
        });
        testing::painted(&output)
    }

    /// A click on the attached instrument's pill drops the Instrument menu down from it.
    #[test]
    fn the_instrument_pill_opens_the_instrument_menu() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);
        let product = app.device.state.product().unwrap().to_string();
        let screen = egui::vec2(1440.0, 900.0);
        let _ = settled(&ctx, &mut app, screen);
        let said = words_at(&ctx, &mut app, screen, Vec::new());
        assert!(!said.iter().any(|word| word.text == "Disconnect"), "closed");

        let pill = testing::where_(&said, &product).center();
        let _ = words_at(&ctx, &mut app, screen, testing::click(pill));
        let _ = settled(&ctx, &mut app, screen);
        let said = words_at(&ctx, &mut app, screen, Vec::new());
        for item in ["Disconnect", "Sync…"] {
            assert!(
                said.iter().any(|word| word.text == item),
                "{item}: {said:?}"
            );
        }
    }

    /// A submenu's label starts where its neighbors' labels do, past the check column.
    #[test]
    fn a_submenu_lines_up_with_the_items_around_it() {
        let screen = egui::vec2(1440.0, 1400.0);
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.platform = Platform::Web;
        let _ = settled(&ctx, &mut app, screen);
        app.browser.folders.libraries = vec![crate::folders::Library {
            root: "elsewhere".into(),
            name: "Elsewhere".to_string(),
            open: false,
        }];
        let f10 = pressed(egui::Key::F10, egui::Modifiers::NONE);
        let _ = frame_of(&ctx, &mut app, screen, vec![f10]);
        let _ = settled(&ctx, &mut app, screen);
        let said = words_at(&ctx, &mut app, screen, Vec::new());
        for (sub, item) in [
            ("New", "Import…"),
            (crate::menu::RECENT, "Import…"),
            ("Theme", "Browser panel"),
        ] {
            let (sub, item) = (testing::where_(&said, sub), testing::where_(&said, item));
            assert_eq!(sub.left(), item.left(), "{sub:?} against {item:?}");
        }
    }

    /// File ▸ Open recent is left out while the open library is all it would list, and
    /// offered once there is another to switch to or the open one opens again.
    #[test]
    fn open_recent_is_left_out_while_it_would_list_only_the_open_library() {
        let screen = egui::vec2(1440.0, 1400.0);
        let library = |name: &str, open| crate::folders::Library {
            root: name.into(),
            name: name.to_string(),
            open,
        };
        let reopening = crate::folders::Where {
            reopens: true,
            ..Default::default()
        };
        for (libraries, place, offered) in [
            (vec![], None, false),
            (vec![library("This computer", true)], None, false),
            (
                vec![library("This computer", true)],
                Some(reopening.clone()),
                true,
            ),
            (
                vec![library("This computer", true), library("Elsewhere", false)],
                None,
                true,
            ),
        ] {
            let ctx = egui::Context::default();
            let mut app = app(&ctx, None);
            app.platform = Platform::Web;
            let _ = settled(&ctx, &mut app, screen);
            let listed = libraries.len();
            app.browser.folders.libraries = libraries;
            app.browser.folders.place = place;
            let f10 = pressed(egui::Key::F10, egui::Modifiers::NONE);
            let _ = frame_of(&ctx, &mut app, screen, vec![f10]);
            let painted = settled(&ctx, &mut app, screen);
            assert!(painted.wrote("Import…"), "the File menu is open");
            assert_eq!(
                painted.wrote(crate::menu::RECENT),
                offered,
                "{listed} libraries, reopening: {}",
                app.browser.folders.place.is_some()
            );
        }
    }

    /// Edit ▸ Clear selection lets go of the rows picked in the library, shows Escape,
    /// which does the same, and is grayed out while nothing is picked.
    #[test]
    fn clear_selection_lets_go_of_the_picked_rows() {
        use crate::menu::Command;
        use crate::workspace::Fresh;

        let screen = egui::vec2(1440.0, 1400.0);
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.platform = Platform::Web;
        let id = app.workspace.create(Fresh::Program, &mut app.log).unwrap();
        app.workspace.rename(id, "Africa Split.ne5p".into());
        let painted = settled(&ctx, &mut app, screen);
        let enabled = |app: &DrawbarApp| app.offer(Command::ClearSelection).unwrap().enabled;
        assert!(!enabled(&app), "nothing is picked");

        let row = painted.at("Africa Split").expect("the row").center();
        let _ = frame_of(&ctx, &mut app, screen, testing::click(row));
        assert_eq!(app.browser.picked().items().count(), 1, "the row is picked");
        assert!(enabled(&app));

        let f10 = pressed(egui::Key::F10, egui::Modifiers::NONE);
        let _ = frame_of(&ctx, &mut app, screen, vec![f10]);
        let painted = settled(&ctx, &mut app, screen);
        let item = painted.at("Clear selection").expect("in the Edit menu");
        let key = painted.at("Escape").expect("its key");
        assert!(
            item.y_range().intersects(key.y_range()),
            "{item:?} and {key:?}"
        );
        let _ = frame_of(&ctx, &mut app, screen, testing::click(item.center()));
        assert_eq!(app.browser.picked().items().count(), 0, "nothing is picked");
    }

    /// Without WebUSB, the top bar's pill and Instrument ▸ Connect… stay where they are,
    /// grayed out, and say why.
    #[test]
    fn without_usb_connect_is_grayed_out_and_says_why_on_hover() {
        let screen = egui::vec2(1440.0, 900.0);
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.device.pretend_no_usb();
        let pill = settled(&ctx, &mut app, screen)
            .at("Connect instrument…")
            .expect("the top bar offers to connect");

        let _ = frame_of(
            &ctx,
            &mut app,
            screen,
            vec![egui::Event::PointerMoved(pill.center())],
        );
        for _ in 0..60 {
            let _ = drawn_at(&ctx, &mut app, screen);
        }
        let hovered = drawn_at(&ctx, &mut app, screen);
        assert!(hovered.wrote(NO_USB), "{:?}", hovered.words);
        let _ = frame_of(&ctx, &mut app, screen, testing::click(pill.center()));
        assert_ne!(
            app.log.status().1,
            NO_USB,
            "the grayed pill asked to connect"
        );

        let offer = app
            .offer(Command::Connect)
            .expect("the Instrument menu offers to connect");
        assert!(!offer.enabled, "Instrument ▸ Connect… can be picked");
        assert_eq!(offer.hint, Some(NO_USB));
    }

    /// At the window's minimum size and a 13" laptop's 960×600, the library's names stay
    /// whole and the top bar keeps its open, new and save buttons, clear of the search.
    #[test]
    fn the_main_window_keeps_name_and_file_buttons_at_its_minimum_size() {
        const NAME: &str = "Africa Split";
        let gnome = |layout| Frame::HeaderBar(crate::platform::Layout::read(layout));
        for (platform, chrome) in [
            (Platform::Web, Frame::System),
            (Platform::Linux, Frame::System),
            (Platform::Linux, gnome("close,minimize,maximize:")),
            (Platform::Linux, gnome(":minimize,maximize,close")),
            (Platform::Mac, Frame::System),
        ] {
            for screen in [egui::vec2(900.0, 560.0), egui::vec2(960.0, 600.0)] {
                let ctx = egui::Context::default();
                let mut app = app(&ctx, None);
                app.platform = platform;
                app.chrome = chrome.clone();
                attach(&mut app);
                let saved = crate::workspace::Saved {
                    id: 1,
                    name: format!("{NAME}.ne5p"),
                    path: Some(crate::store::LibPath::root().join(&format!("{NAME}.ne5p"))),
                    origin: crate::workspace::Origin::Fresh,
                    content: crate::workspace::Content::Unread {
                        len: 1,
                        failed: None,
                        slot: None,
                    },
                    unsaved: None,
                };
                app.workspace.restore(vec![saved], None, &mut app.log);
                let painted = settled(&ctx, &mut app, screen);
                let at = format!("{platform:?} {chrome:?} at {screen:?}");

                let center = painted.center;
                let whole = |text: &str| {
                    painted.words.iter().any(|word| {
                        word.text == text && !word.galley.elided && center.contains_rect(word.rect)
                    })
                };
                assert!(whole("Name"), "{at}: the Name head");
                assert!(whole(NAME), "{at}: the row's name");
                assert_eq!(painted.wrote("drawbar"), platform == Platform::Web, "{at}");

                let bar = painted.region("topbar").expect("a top bar");
                let search = ctx.read_response(egui::Id::new(SEARCH)).unwrap().rect;
                // Open, New and Save are the square buttons left of the search.
                let tools = ctx.viewport(|viewport| {
                    let widgets = &viewport.prev_pass.widgets;
                    widgets
                        .layer_ids()
                        .flat_map(|layer| widgets.get_layer(layer))
                        .filter(|widget| widget.sense.senses_click())
                        .filter(|widget| bar.contains_rect(widget.rect))
                        .filter(|widget| widget.rect.right() <= search.left())
                        .filter(|widget| widget.rect.height() >= CHIP)
                        .filter(|widget| (widget.rect.width() - widget.rect.height()).abs() < 4.0)
                        .count()
                });
                assert_eq!(tools, 3, "{at}: the file buttons beside {search:?}");
            }
        }
    }

    /// The one-button menu lists every section's items while they fit under it, and
    /// offers each section as a submenu in a window too short for them.
    #[test]
    fn the_menu_button_nests_its_sections_when_the_window_is_short() {
        for (height, flat) in [(1400.0, true), (LEAST.y, false)] {
            let screen = egui::vec2(1440.0, height);
            let ctx = egui::Context::default();
            let mut app = app(&ctx, None);
            app.platform = Platform::Web;
            let _ = settled(&ctx, &mut app, screen);
            let f10 = pressed(egui::Key::F10, egui::Modifiers::NONE);
            let _ = frame_of(&ctx, &mut app, screen, vec![f10]);
            let painted = settled(&ctx, &mut app, screen);
            for title in ["File", "View", "Instrument", "Help"] {
                assert!(painted.wrote(title), "{height}: {title}");
            }
            assert_eq!(painted.wrote("Import…"), flat, "{height}: File's items");
            let widest = ctx.memory(|memory| {
                memory
                    .areas()
                    .visible_layer_ids()
                    .into_iter()
                    .filter(|layer| layer.order == egui::Order::Foreground)
                    .filter_map(|layer| memory.area_rect(layer.id))
                    .map(|rect| rect.width())
                    .fold(0.0_f32, f32::max)
            });
            assert!(
                widest < 400.0,
                "{height}: the menu is {widest} wide, wider than its items"
            );
        }
    }

    /// The bar's search box sits on the window's center line while both sides fit
    /// beside it, and otherwise between the two sides, never narrower than its least.
    #[test]
    fn the_search_stays_centered_until_a_side_needs_its_room() {
        let wide = search_span(1440.0, 300.0, 200.0);
        assert_eq!(wide.end - wide.start, SEARCH_MOST);
        assert_eq!((wide.start + wide.end) / 2.0, 720.0, "on the center line");

        let tight = search_span(900.0, 380.0, 200.0);
        assert_eq!(tight.start, 380.0 + SIDES_GAP, "after the wider side");
        assert!(tight.end <= 900.0 - 200.0 - SIDES_GAP, "{tight:?}");

        let crushed = search_span(700.0, 380.0, 320.0);
        assert_eq!(crushed.end - crushed.start, SEARCH_LEAST);
    }

    /// The toolbar's Sync counts the rows its sheet would list.
    #[test]
    fn the_sync_button_counts_the_rows_the_sheet_would_list() {
        use drawbar_usb::Location;

        let class = ObjectClass::Program;
        let at = Location { bank: 6, slot: 0 };
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);

        let fresh = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let bytes = app.workspace.get(fresh).unwrap().bytes.to_vec();
        app.workspace.remove(fresh, &mut app.log);
        let id = app.workspace.ingest(
            "Africa-Split.ne5p".into(),
            crate::workspace::Origin::Device { class, at },
            bytes.clone(),
            &mut app.log,
        );
        let held = app.workspace.get(id).unwrap().saved.crc32().unwrap();
        app.device
            .pretend_bodies(class, 7, &[Some(("Africa Split", held))]);
        let print = app.workspace.get(id).unwrap().saved_print().unwrap();
        crate::device::link_copy(&app.device.state, &mut app.workspace, id, class, at, print);
        let rows = |app: &DrawbarApp| {
            crate::bring::rows(&app.device.state, &app.workspace, &app.queue).len()
        };
        assert_eq!(rows(&app), 0, "the slot holds what this is saved as");
        let painted = settled(&ctx, &mut app, SCREEN);
        assert!(!painted.wrote("Sync 1"));

        let (_, edited) =
            crate::fields::apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();
        app.workspace
            .replace_bytes(id, edited, crate::workspace::Cause::User, &mut app.log);
        app.workspace.mark_saved(id);
        assert_eq!(rows(&app), 1);
        assert!(settled(&ctx, &mut app, SCREEN).wrote("Sync 1"));
    }

    /// A click on Sync's lamp opens the sheet on the row that cannot go, and one on the
    /// button beside it on no row.
    #[test]
    fn syncs_lamp_picks_the_row_with_the_problem_and_its_body_none() {
        for (on_lamp, body) in [(true, false), (false, true)] {
            let ctx = testing::context();
            let mut app = app(&ctx, None);
            attach(&mut app);
            let id = app
                .workspace
                .create(crate::workspace::Fresh::Program, &mut app.log)
                .unwrap();
            crate::queue::enqueue(
                &app.workspace,
                &mut app.device,
                &mut app.queue,
                &mut app.log,
                id,
                ObjectClass::Program,
                drawbar_usb::Location { bank: 0, slot: 3 },
            );
            app.device.pretend_attached_as("Nord Stage 4");
            crate::queue::refit(
                &app.workspace,
                &app.device.state,
                &mut app.queue,
                &mut app.log,
            );
            let painted = settled(&ctx, &mut app, SCREEN);
            assert!(app.queue.entry(id).unwrap().failure.is_some());
            let label = painted
                .words
                .iter()
                .find(|word| word.text.starts_with("Sync"));
            let label = label.expect("Sync is drawn").rect;
            let at = match body {
                true => label.center(),
                false => label.right_center() + egui::vec2(8.0 + 3.5, 0.0),
            };
            app.device.asks.sheet = None;
            frame_of(&ctx, &mut app, SCREEN, testing::click(at));
            let sheet = app.device.asks.sheet.as_ref().expect("Sync opened");
            assert_eq!(sheet.picked, on_lamp.then_some(id));
        }
    }

    /// The instrument's pill has no label in a narrow window, and keeps its name.
    #[test]
    fn the_instruments_pill_keeps_its_name_without_a_label() {
        for narrow in [false, true] {
            let ctx = testing::context();
            let named = |events| {
                testing::run(&ctx, testing::screen(SCREEN, events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let product = "Nord Electro 5";
                        Pill {
                            glyph: Glyph::Keyboard,
                            mark: egui::Color32::WHITE,
                            label: (!narrow).then_some(product),
                            name: product,
                            ink: egui::Color32::WHITE,
                            fill: egui::Color32::BLACK,
                            border: None,
                            dashed: false,
                            lamp: None,
                            radius: 8.0,
                        }
                        .show(ui);
                    });
                })
            };
            named(Vec::new());
            let output = named(testing::click(egui::pos2(20.0, 20.0)));
            let labels = output.platform_output.events.iter();
            let labels: Vec<_> = labels
                .map(|event| event.widget_info().label.clone())
                .collect();
            assert_eq!(labels, [Some("Nord Electro 5".to_string())]);
        }
    }

    /// ⚠️ With nothing attached there is nothing to send to and no room to report. Every
    /// control that acts on an instrument is hidden, not disabled, and the bar offers to
    /// connect one instead. The selection's card stays either way.
    #[test]
    fn no_instrument_means_no_instrument_controls() {
        const ONLY_WITH_ONE: [&str; 3] = ["Sync", "Room", "Info"];

        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let alone = settled(&ctx, &mut app, egui::vec2(1440.0, 900.0));

        assert!(!app.attached(), "nothing was attached");
        for control in ONLY_WITH_ONE {
            assert!(
                !alone.wrote(control),
                "{control} is painted with none attached"
            );
        }
        assert!(alone.wrote("Connect instrument…"));
        assert!(alone.wrote("Selection"), "the inspector still answers");

        attach(&mut app);
        let answering = settled(&ctx, &mut app, egui::vec2(1440.0, 900.0));
        for control in ONLY_WITH_ONE {
            assert!(
                answering.wrote(control),
                "{control} is missing with one attached"
            );
        }
        assert!(!answering.wrote("Connect instrument…"));
        assert_eq!(answering.region("inspector"), alone.region("inspector"));
    }

    /// ⚠️ The search box filters only the library's table, so typing into it with a
    /// document in front must bring the library forward.
    #[test]
    fn typing_a_search_with_a_document_in_front_brings_the_library_forward() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        app.tabs.open(id);
        let _ = drawn(&ctx, &mut app);
        assert_eq!(app.tabs.showing(), Spot::Document(id));

        let command_k = pressed(egui::Key::K, egui::Modifiers::COMMAND);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![command_k]);
        let _ = frame_of(
            &ctx,
            &mut app,
            SCREEN,
            vec![egui::Event::Text("afr".into())],
        );
        assert_eq!(
            app.shell.omnibox, "afr",
            "its key put the cursor in the box"
        );
        assert_eq!(app.tabs.showing(), Spot::Library);

        // The next frame types nothing and leaves the tab where the user put it.
        app.tabs.show(Spot::Document(id));
        let _ = drawn(&ctx, &mut app);
        assert_eq!(app.tabs.showing(), Spot::Document(id));
    }

    /// A click at the start of the header's name box, which shows `name`.
    fn on_name_box(ctx: &egui::Context, app: &mut DrawbarApp, name: &str) -> Vec<egui::Event> {
        let _ = drawn(ctx, app);
        let shown = drawn(ctx, app);
        // The tab's title is the same word, above the document.
        let name_box = shown
            .words
            .iter()
            .filter(|word| word.text == name && shown.center.contains_rect(word.rect))
            .map(|word| word.rect)
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("the name box");
        testing::click(egui::pos2(name_box.left() + 1.0, name_box.center().y))
    }

    /// ⚠️ A kept asset's name is its file's: a name the box gave the asset alone would be
    /// gone when the library is next opened.
    #[test]
    fn typing_in_an_open_files_name_box_renames_its_file() {
        let ctx = egui::Context::default();
        let (mut app, _, id) = on_a_files_tab(&ctx);
        for events in [
            on_name_box(&ctx, &mut app, "untitled"),
            vec![egui::Event::Text("X".into())],
            vec![testing::key(egui::Key::Enter)],
        ] {
            let _ = frame_of(&ctx, &mut app, SCREEN, events);
        }

        let path = app.workspace.get(id).and_then(|entity| entity.path.clone());
        assert_eq!(
            path,
            Some(crate::store::LibPath::root().join("Xuntitled.ne5p"))
        );
    }

    #[test]
    fn escape_in_an_open_files_name_box_renames_nothing() {
        let ctx = egui::Context::default();
        let (mut app, _, id) = on_a_files_tab(&ctx);
        for events in [
            on_name_box(&ctx, &mut app, "untitled"),
            vec![egui::Event::Text("X".into())],
        ] {
            let _ = frame_of(&ctx, &mut app, SCREEN, events);
        }
        let shows = |app: &mut DrawbarApp, name: &str| {
            let shown = drawn(&ctx, app);
            shown.words.iter().any(|word| word.text == name)
        };
        assert!(shows(&mut app, "Xuntitled"), "the box takes the typing");

        let escape = vec![testing::key(egui::Key::Escape)];
        let _ = frame_of(&ctx, &mut app, SCREEN, escape);

        let path = app.workspace.get(id).and_then(|entity| entity.path.clone());
        assert_eq!(
            path,
            Some(crate::store::LibPath::root().join("untitled.ne5p"))
        );
        assert!(!shows(&mut app, "Xuntitled"), "the box shows the old name");
    }

    #[test]
    fn undo_in_a_name_box_brings_back_no_name_from_another_file() {
        let ctx = egui::Context::default();
        let (mut app, _, first) = on_a_files_tab(&ctx);
        for events in [
            on_name_box(&ctx, &mut app, "untitled"),
            vec![egui::Event::Text("X".into())],
            vec![testing::key(egui::Key::Enter)],
        ] {
            let _ = frame_of(&ctx, &mut app, SCREEN, events);
        }
        let second = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        app.workspace.rename(second, "Gig.ne5p".into());
        app.tabs.open(second);

        for events in [
            on_name_box(&ctx, &mut app, "Gig"),
            vec![pressed(egui::Key::Z, egui::Modifiers::COMMAND)],
            vec![testing::key(egui::Key::Enter)],
        ] {
            let _ = frame_of(&ctx, &mut app, SCREEN, events);
        }

        let name = |id| app.workspace.get(id).map(|entity| entity.name.clone());
        assert_eq!(name(first).as_deref(), Some("Xuntitled.ne5p"));
        assert_eq!(name(second).as_deref(), Some("Gig.ne5p"));
    }

    /// An app with a new program open, the click that lands on its tab's name, and its id.
    fn on_a_files_tab(ctx: &egui::Context) -> (DrawbarApp, Vec<egui::Event>, u64) {
        let mut app = app(ctx, None);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        crate::folders::place_new(&mut app.workspace, &app.browser.folders);
        app.tabs.open(id);
        let _ = drawn(ctx, &mut app);
        let shown = drawn(ctx, &mut app);
        let tab = shown
            .words
            .iter()
            .filter(|word| word.text == "untitled")
            .map(|word| word.rect)
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("the tab");
        (app, testing::click(tab.center()), id)
    }

    #[test]
    fn a_name_typed_in_a_files_tab_renames_its_file() {
        let ctx = egui::Context::default();
        let (mut app, click, id) = on_a_files_tab(&ctx);
        // Both clicks reach a slow frame at once.
        let twice = [click.clone(), click].concat();
        for events in [
            twice,
            Vec::new(),
            vec![egui::Event::Text("Gig".into())],
            vec![testing::key(egui::Key::Enter)],
        ] {
            let _ = frame_of(&ctx, &mut app, SCREEN, events);
        }

        let path = app.workspace.get(id).and_then(|entity| entity.path.clone());
        assert_eq!(path, Some(crate::store::LibPath::root().join("Gig.ne5p")));
    }

    #[test]
    fn escape_in_a_tabs_name_field_keeps_the_selection() {
        let ctx = egui::Context::default();
        let (mut app, click, id) = on_a_files_tab(&ctx);
        app.browser.check(crate::browser::Item::Local(id));
        for events in [click.clone(), click, Vec::new()] {
            let _ = frame_of(&ctx, &mut app, SCREEN, events);
        }
        assert!(app.tabs.naming(), "the field is open");
        let _ = frame_of(
            &ctx,
            &mut app,
            SCREEN,
            vec![testing::key(egui::Key::Escape)],
        );
        assert!(!app.tabs.naming(), "Escape closes the field");
        assert_eq!(app.browser.picked().items().count(), 1);
    }

    /// ⚠️ egui matches a shortcut's modifiers logically, so an extra Shift is ignored and
    /// an unconsumed ⇧⌘S goes on to match ⌘S. Asking to Sync would then
    /// mark the open document saved and lose its revert.
    #[test]
    fn the_sync_shortcut_never_falls_through_to_save() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let bytes = app.workspace.get(id).unwrap().bytes.to_vec();
        let (_, edited) =
            crate::fields::apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();
        app.workspace
            .replace_bytes(id, edited, crate::workspace::Cause::User, &mut app.log);
        app.tabs.open(id);
        assert!(app.workspace.get(id).unwrap().is_unsaved());

        let sync = || {
            pressed(
                egui::Key::S,
                egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
            )
        };
        let _ = drawn(&ctx, &mut app);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![sync()]);
        assert!(!app.attached(), "nothing was attached");
        assert!(
            !app.device.asks.sheet.is_some(),
            "there is no keyboard to sync with"
        );
        assert!(
            app.workspace.get(id).unwrap().is_unsaved(),
            "and no save either"
        );

        attach(&mut app);
        let _ = drawn(&ctx, &mut app);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![sync()]);
        assert!(app.device.asks.sheet.is_some());
        assert!(
            app.workspace.get(id).unwrap().is_unsaved(),
            "opening the sheet is not saving"
        );
    }

    #[test]
    fn a_pressed_sync_that_nothing_holds_takes_choices_again() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let (class, at) = (ObjectClass::Program, drawbar_usb::Location::from_user(1, 1));
        let waiting = (
            &app.workspace,
            &mut app.device,
            &mut app.queue,
            &mut app.log,
        );
        crate::queue::enqueue(waiting.0, waiting.1, waiting.2, waiting.3, id, class, at);
        crate::bring::open(&mut app.device, None, &mut app.log);
        let _ = settled(&ctx, &mut app, SCREEN);
        let sync = crate::bring::Rows::of(&app.device.state, &app.workspace, &app.queue);
        crate::bring::accept(&mut app.device, &sync, &app.workspace);
        let pressed = |app: &DrawbarApp| app.device.asks.sheet.as_ref().map(|it| it.pressed());
        assert_eq!(pressed(&app), Some(Some(1)));

        let painted = settled(&ctx, &mut app, SCREEN);
        assert_eq!(pressed(&app), Some(None), "the sheet stays up");
        assert!(painted.words.iter().any(|word| word.text == "Sync 1"));
    }

    /// A key acts on nothing a modal covers: ⌘S behind the Sync sheet leaves the
    /// open document's revert point where it was, and saves again once the sheet closes.
    #[test]
    fn a_shortcut_behind_a_modal_does_nothing() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let bytes = app.workspace.get(id).unwrap().bytes.clone();
        let (_, edited) =
            crate::fields::apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();
        app.workspace
            .replace_bytes(id, edited, crate::workspace::Cause::User, &mut app.log);
        app.tabs.open(id);
        let save = || pressed(egui::Key::S, egui::Modifiers::COMMAND);
        let other = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let (class, at) = (ObjectClass::Program, drawbar_usb::Location::from_user(1, 1));
        let waiting = (
            &app.workspace,
            &mut app.device,
            &mut app.queue,
            &mut app.log,
        );
        crate::queue::enqueue(waiting.0, waiting.1, waiting.2, waiting.3, other, class, at);

        crate::bring::open(&mut app.device, None, &mut app.log);
        let _ = settled(&ctx, &mut app, SCREEN);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![save()]);
        assert!(app.device.asks.sheet.is_some(), "the sheet stays up");
        assert!(
            app.workspace.get(id).unwrap().is_unsaved(),
            "and the document behind it is not saved"
        );

        app.device.asks.sheet = None;
        let _ = settled(&ctx, &mut app, SCREEN);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![save()]);
        assert!(
            !app.workspace.get(id).unwrap().is_unsaved(),
            "with nothing over it, ⌘S saves"
        );
    }

    /// Sync reads the whole instrument before it compares, so the Instrument menu offers
    /// no read of everything, and ⌘R is left to the browser.
    #[test]
    fn reading_the_whole_instrument_is_left_to_sync() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);
        let product = app.device.state.product().unwrap().to_string();
        let screen = egui::vec2(1440.0, 900.0);
        let _ = settled(&ctx, &mut app, screen);
        let said = words_at(&ctx, &mut app, screen, Vec::new());
        let pill = testing::where_(&said, &product).center();
        let _ = words_at(&ctx, &mut app, screen, testing::click(pill));
        let _ = settled(&ctx, &mut app, screen);
        let said = words_at(&ctx, &mut app, screen, Vec::new());
        let has = |item: &str| said.iter().any(|word| word.text.starts_with(item));
        assert!(has("Sync…"), "the Instrument menu is open: {said:?}");
        assert!(!has("Read everything"), "{said:?}");

        let command_r = pressed(egui::Key::R, egui::Modifiers::COMMAND);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![command_r]);
        let left = ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::R,
                        ..
                    }
                )
            })
        });
        assert!(left, "⌘R was taken by the app");
    }

    /// Where the inspector painted `word`, if it did.
    fn in_inspector(painted: &Painted, word: &str) -> Option<egui::Rect> {
        let inspector = painted.region("inspector").expect("the inspector is open");
        painted
            .words
            .iter()
            .find(|said| said.text == word && inspector.contains_rect(said.rect))
            .map(|said| said.rect)
    }

    /// Open a fresh `kind` in front and let the inspector catch up with it.
    fn front(ctx: &egui::Context, app: &mut DrawbarApp, kind: crate::workspace::Fresh) {
        let id = app.workspace.create(kind, &mut app.log).unwrap();
        app.tabs.open(id);
        let _ = settled(ctx, app, LARGE);
    }

    #[test]
    fn the_morph_card_shows_for_a_program_with_morphs_alone() {
        use crate::workspace::Fresh;
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let morph = |app: &mut DrawbarApp| in_inspector(&settled(&ctx, app, LARGE), "Morph");
        assert!(morph(&mut app).is_none(), "with no document");

        front(&ctx, &mut app, Fresh::Stage4Program);
        let program = settled(&ctx, &mut app, LARGE);
        for chip in ["Morph", "Panel", "Wheel", "Aftertouch", "Control pedal"] {
            assert!(
                in_inspector(&program, chip).is_some(),
                "{chip} is not in the card"
            );
        }

        front(&ctx, &mut app, Fresh::Settings);
        assert!(morph(&mut app).is_none(), "for a body with no morph slots");

        front(&ctx, &mut app, Fresh::Text);
        assert!(morph(&mut app).is_none(), "for a note");

        app.tabs.show(Spot::Library);
        assert!(morph(&mut app).is_none(), "with the library in front");
    }

    #[test]
    fn the_inspectors_cards_stand_on_the_canvas_level_with_the_browsers_card() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let painted = settled(&ctx, &mut app, LARGE);
        let inspector = painted.region("inspector").expect("the inspector is open");
        let browser = painted.region("browser").expect("the browser is open");
        let fill = ctx.style().visuals.panel_fill;
        let top = |region: egui::Rect| {
            painted
                .rects
                .iter()
                .filter(|drawn| drawn.fill == fill && region.contains_rect(drawn.rect))
                .map(|drawn| drawn.rect)
                .min_by(|a, b| a.top().total_cmp(&b.top()))
                .unwrap_or_else(|| panic!("no card in {region:?}"))
        };
        let first = top(inspector);
        assert_eq!(first.top(), top(browser).top());
        assert_eq!(first.right(), inspector.right() - GUTTER);
    }

    /// A double click on a file drawbar cannot read, in the browser's tree with a document
    /// in front or in the library's table, shows it in the Selection card, where Export is.
    #[test]
    fn a_double_click_on_an_unreadable_file_shows_it_in_the_selection_card() {
        let warning = "The checksum in this file does not match its contents.";
        let song = crate::fields::blank::stage3_song();
        let mut flipped = song.clone();
        *flipped.last_mut().unwrap() ^= 0xff;
        for (bytes, warned) in [(song, false), (flipped, true)] {
            for region in ["browser", "center"] {
                let ctx = egui::Context::default();
                let mut app = app(&ctx, None);
                let origin = crate::workspace::Origin::Fresh;
                let id =
                    (app.workspace).ingest("Tune.ns3s".into(), origin, bytes.clone(), &mut app.log);
                if region == "browser" {
                    front(&ctx, &mut app, crate::workspace::Fresh::Stage4Program);
                }
                let before = app.tabs.showing();
                let painted = settled(&ctx, &mut app, LARGE);
                let browser = painted.region("browser").expect("the browser is open");
                let row = painted
                    .words
                    .iter()
                    .find(|said| {
                        let inside = browser.contains_rect(said.rect);
                        said.text == "Tune" && inside == (region == "browser")
                    })
                    .unwrap_or_else(|| panic!("no row in the {region}"));
                let at = row.rect.center();
                for _ in 0..2 {
                    let _ = frame_of(&ctx, &mut app, LARGE, testing::click(at));
                }
                let painted = settled(&ctx, &mut app, LARGE);

                assert!(!app.tabs.holds(id), "{region}");
                assert_eq!(app.tabs.showing(), before, "{region}");
                assert!(in_inspector(&painted, "Tune").is_some(), "{region}");
                assert!(in_inspector(&painted, "Send to…").is_some(), "{region}");
                let said = painted.words.iter().find(|said| said.text == warning);
                let ink = said.map(|said| said.ink);
                let warn = crate::app::warn(&ctx.style().visuals);
                assert_eq!(ink, warned.then_some(warn), "{region}");

                let more = in_inspector(&painted, "…").expect("the more menu");
                let _ = frame_of(&ctx, &mut app, LARGE, testing::click(more.center()));
                assert!(settled(&ctx, &mut app, LARGE).wrote("Export…"), "{region}");
            }
        }
    }

    #[test]
    fn a_documents_cards_stand_above_the_selections_folded_cards_while_it_is_followed() {
        use crate::workspace::Fresh;
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let _ = kept(&mut app, ["Upright"]);
        front(&ctx, &mut app, Fresh::Stage4Program);
        let painted = settled(&ctx, &mut app, LARGE);
        let browser = painted.region("browser").expect("the browser is open");
        let row = |name: &str| {
            let said = painted
                .words
                .iter()
                .find(|said| said.text == name && browser.contains_rect(said.rect));
            said.unwrap_or_else(|| panic!("{name} is not in the browser"))
                .rect
        };
        let own = row("untitled");
        let upright = row("Upright");
        // Each press waits out the double-click, which would open the row.
        let press = |app: &mut DrawbarApp, at: egui::Pos2| {
            let mut input = testing::screen(LARGE, testing::click(at));
            input.time = Some(ctx.input(|input| input.time) + 1.0);
            let _ = frame_from(&ctx, app, input);
            settled(&ctx, app, LARGE)
        };
        let more = "…";

        let morph = in_inspector(&painted, "Morph").expect("the Morph card");
        let selection = in_inspector(&painted, "Selection").expect("the Selection card");
        assert!(
            morph.top() < selection.top(),
            "the document's cards come first"
        );
        assert!(
            in_inspector(&painted, "Tags").is_some(),
            "the Tags card's header"
        );
        for body in [more, "Add tag"] {
            assert!(
                in_inspector(&painted, body).is_none(),
                "{body} is folded away"
            );
        }

        let picked = press(&mut app, own.center());
        assert!(
            in_inspector(&picked, "Morph").is_some() && in_inspector(&picked, more).is_none(),
            "a click on its own row in the browser leaves it followed"
        );

        let opened = press(&mut app, selection.center());
        assert!(in_inspector(&opened, more).is_some(), "a click unfolds it");

        let browsing = press(&mut app, upright.center());
        assert!(
            in_inspector(&browsing, "Upright").is_some(),
            "the browser's selection"
        );
        assert!(
            in_inspector(&browsing, "Morph").is_none(),
            "without the document's cards"
        );
        assert!(
            in_inspector(&browsing, "Add tag").is_some(),
            "and nothing folded"
        );
    }

    /// Without another frame, the card would wait for the next input to catch up with
    /// a program just opened.
    #[test]
    fn the_morph_card_catches_up_with_no_further_input() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let _ = settled(&ctx, &mut app, LARGE);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Stage4Program, &mut app.log)
            .unwrap();
        app.tabs.open(id);
        let mut painted = frame_of(&ctx, &mut app, LARGE, Vec::new());
        for _ in 0..8 {
            if in_inspector(&painted, "Morph").is_some() || !ctx.has_requested_repaint() {
                break;
            }
            painted = frame_of(&ctx, &mut app, LARGE, Vec::new());
        }
        assert!(in_inspector(&painted, "Morph").is_some());
    }

    #[test]
    fn a_morph_source_clicked_in_the_card_turns_the_programs_lens() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        front(&ctx, &mut app, crate::workspace::Fresh::Stage4Program);
        let click = |app: &mut DrawbarApp, chip: &str| {
            let painted = settled(&ctx, app, LARGE);
            let at = in_inspector(&painted, chip).expect("the chip is in the card");
            let _ = frame_of(&ctx, app, LARGE, testing::click(at.center()));
            settled(&ctx, app, LARGE).wrote("Back to the panel")
        };
        assert!(click(&mut app, "Wheel"), "the document shows wheel targets");
        assert!(
            !click(&mut app, "Panel"),
            "and the panel's own values again"
        );
    }

    /// Programs kept on this computer under `names`.
    fn kept<const N: usize>(app: &mut DrawbarApp, names: [&str; N]) -> [u64; N] {
        names.map(|name| {
            let bytes = crate::workspace::Fresh::Program.bytes().unwrap();
            let origin = crate::workspace::Origin::Fresh;
            app.workspace
                .ingest(format!("{name}.ne5p"), origin, bytes, &mut app.log)
        })
    }

    #[test]
    fn the_selection_card_describes_the_document_in_front_and_keeps_the_librarys_selection() {
        use crate::browser::Item;
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let [grand, upright, split] = kept(&mut app, ["Grand", "Upright", "Africa Split"]);
        app.browser.check(Item::Local(grand));
        app.browser.check(Item::Local(upright));
        let picked: Vec<Item> = app.browser.picked().items().collect();
        let two = |app: &mut DrawbarApp| {
            let painted = settled(&ctx, app, LARGE);
            let inspector = painted.region("inspector").expect("the inspector is open");
            painted.words.iter().any(|said| {
                said.text.starts_with("2 selected") && inspector.contains_rect(said.rect)
            })
        };
        assert!(two(&mut app), "the library's two");

        app.tabs.open(split);
        let named = in_inspector(&settled(&ctx, &mut app, LARGE), "Africa Split");
        assert!(named.is_some(), "the document in front");
        assert!(!two(&mut app), "and only it");

        app.tabs.show(Spot::Library);
        assert!(two(&mut app), "the library's two again");
        assert_eq!(app.browser.picked().items().collect::<Vec<_>>(), picked);

        let view = app.workspace.view(
            "Bass Manual.ne5p".into(),
            crate::workspace::Origin::Device {
                class: ObjectClass::Program,
                at: drawbar_usb::Location { bank: 1, slot: 0 },
            },
            crate::workspace::Fresh::Program.bytes().unwrap(),
            &mut app.log,
        );
        app.tabs.open(view);
        let painted = settled(&ctx, &mut app, LARGE);
        assert!(
            in_inspector(&painted, "Nothing is selected.").is_some(),
            "a view of a slot is not on this computer"
        );
    }

    #[test]
    fn the_inspector_follows_a_selection_made_in_the_browser_until_the_document_is_pressed() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let [kept_upright, split] = kept(&mut app, ["Upright", "Africa Split"]);
        app.tabs.open(split);
        let painted = settled(&ctx, &mut app, LARGE);
        let browser = painted.region("browser").expect("the browser is open");
        let in_browser = |painted: &Painted, word: &str| {
            let said = painted
                .words
                .iter()
                .find(|said| said.text == word && browser.contains_rect(said.rect));
            said.unwrap_or_else(|| panic!("{word} is not in the browser"))
                .rect
        };
        let upright = in_browser(&painted, "Upright");
        let shows = |app: &mut DrawbarApp, name: &str| {
            in_inspector(&settled(&ctx, app, LARGE), name).is_some()
        };
        // Each press waits out the double-click, which would open the row.
        let press = |app: &mut DrawbarApp, at: egui::Pos2| {
            let mut input = testing::screen(LARGE, testing::click(at));
            input.time = Some(ctx.input(|input| input.time) + 1.0);
            let _ = frame_from(&ctx, app, input);
        };
        let row_fills = |app: &mut DrawbarApp| -> Vec<egui::Color32> {
            let painted = settled(&ctx, app, LARGE);
            painted
                .rects
                .iter()
                .filter(|drawn| drawn.rect.contains(upright.center()))
                .map(|drawn| drawn.fill)
                .collect()
        };
        let visuals = ctx.style().visuals.clone();
        assert!(shows(&mut app, "Africa Split"), "the document in front");

        press(&mut app, upright.center());
        assert!(shows(&mut app, "Upright"), "a row selected in the browser");
        assert_eq!(app.tabs.active(), Some(split), "under the same document");
        let lit = row_fills(&mut app);
        assert!(lit.contains(&visuals.selection.bg_fill), "{lit:?}");

        press(&mut app, painted.center.center());
        assert!(shows(&mut app, "Africa Split"), "a press on the document");
        let gray = row_fills(&mut app);
        assert!(
            gray.contains(&visuals.widgets.active.weak_bg_fill)
                && !gray.contains(&visuals.selection.bg_fill),
            "the row the inspector no longer follows is gray: {gray:?}"
        );
        press(&mut app, in_browser(&painted, "Tags").center());
        assert!(
            shows(&mut app, "Africa Split"),
            "a press in the browser that selects nothing"
        );

        press(&mut app, upright.center());
        assert!(
            shows(&mut app, "Upright"),
            "a press on the gray row keeps it"
        );
        app.tabs.show(Spot::Library);
        let _ = settled(&ctx, &mut app, LARGE);
        app.tabs.open(split);
        assert!(
            shows(&mut app, "Africa Split"),
            "the document once it comes to front again"
        );

        press(&mut app, upright.center());
        press(&mut app, upright.center());
        assert!(app.browser.picked().items().next().is_none(), "deselected");
        assert!(
            shows(&mut app, "Africa Split"),
            "the document over an empty selection"
        );
        app.browser.check(crate::browser::Item::Local(kept_upright));
        assert!(
            shows(&mut app, "Africa Split"),
            "a selection made outside the browser afterwards"
        );
    }

    #[test]
    fn a_filter_row_keeps_its_color_while_the_inspector_follows_a_document() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let [_, split] = kept(&mut app, ["Upright", "Africa Split"]);
        let sunday = app.browser.tags.make("Sunday").expect("a new tag");
        app.shell.filter.narrow(crate::filter::Narrow::Tag(sunday));
        app.tabs.open(split);
        let painted = settled(&ctx, &mut app, LARGE);
        let browser = painted.region("browser").expect("the browser is open");
        let lit = ctx.style().visuals.selection.bg_fill;
        assert!(
            painted
                .rects
                .iter()
                .any(|drawn| drawn.fill == lit && browser.contains_rect(drawn.rect)),
            "the tag's row is lit"
        );
    }

    #[test]
    fn a_click_in_the_librarys_table_lets_go_of_a_selected_row_while_the_browser_is_hidden() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let [upright, split] = kept(&mut app, ["Upright", "Africa Split"]);
        app.browser.check(crate::browser::Item::Local(upright));
        app.tabs.open(split);
        let _ = settled(&ctx, &mut app, LARGE);
        app.shell.browser_open = false;
        app.tabs.show(Spot::Library);
        let painted = settled(&ctx, &mut app, LARGE);
        let row = painted
            .words
            .iter()
            .find(|said| said.text == "Upright" && painted.center.contains_rect(said.rect))
            .expect("Upright is in the table")
            .rect;
        let mut input = testing::screen(LARGE, testing::click(row.center()));
        input.time = Some(ctx.input(|input| input.time) + 1.0);
        let _ = frame_from(&ctx, &mut app, input);
        assert!(app.browser.picked().items().next().is_none());
    }

    #[test]
    fn the_selection_cards_act_on_the_document_in_front_alone() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.device.pretend_attached_as("Nord Electro 5");
        app.device
            .pretend_scanned(ObjectClass::Program, 1, &["", ""]);
        app.device.pretend_partitions(&crate::device::ELECTRO5);
        let [grand, split] = kept(&mut app, ["Grand", "Africa Split"]);
        app.browser.check(crate::browser::Item::Local(grand));
        let sunday = app.browser.tags.make("Sunday").unwrap();
        for id in [grand, split] {
            app.browser.tags.set(id, sunday, true);
        }
        let _ = app.browser.take_tag_asks();
        app.tabs.open(split);
        let click = |app: &mut DrawbarApp, word: &str| {
            let painted = settled(&ctx, app, LARGE);
            let at = in_inspector(&painted, word).unwrap_or_else(|| panic!("{word} is missing"));
            let _ = frame_of(&ctx, app, LARGE, testing::click(at.center()));
        };

        click(&mut app, "Send to…");
        assert!(app.queue.holds(split), "the document is queued");
        assert!(!app.queue.holds(grand), "the library's selection is not");
        app.device.asks.sheet = None;

        click(&mut app, "Sunday");
        assert_eq!(
            app.browser.take_tag_asks(),
            [crate::tags::Asked::Untag {
                assets: vec![split],
                name: "Sunday".into()
            }],
            "the chip takes the tag off the document alone"
        );
    }

    /// The activity popover opens from the status line and its key, and Escape closes
    /// it. Asking for the problems opens it on the problems alone.
    #[test]
    fn the_activity_popover_opens_from_the_status_line_and_closes_on_escape() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.log.trouble("Could not read the instrument.");
        let painted = settled(&ctx, &mut app, SCREEN);
        assert!(painted.wrote("1 problem"));
        assert!(!painted.wrote("Activity"));

        let activity = pressed(
            egui::Key::L,
            egui::Modifiers::COMMAND.plus(egui::Modifiers::ALT),
        );
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![activity]);
        assert!(app.shell.log_open && !app.shell.log_problems);
        assert!(settled(&ctx, &mut app, SCREEN).wrote("Activity"));

        let escape = pressed(egui::Key::Escape, egui::Modifiers::NONE);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![escape]);
        assert!(!app.shell.log_open);

        crate::browser::apply(
            &mut app.browser,
            &mut app.shell,
            vec![Act::ShowProblems],
            &mut app.workspace,
            &mut app.device,
            &mut app.tabs,
            &mut app.queue,
            &mut app.builds,
            &mut app.log,
        );
        assert!(app.shell.log_open && app.shell.log_problems);
    }

    /// Escape closes the Sync sheet or the activity log and leaves the selection as it was;
    /// with neither open, it lets go of the selection.
    #[test]
    fn escape_closes_an_overlay_without_letting_go_of_the_selection() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        attach(&mut app);
        let id = app
            .workspace
            .create(crate::workspace::Fresh::Program, &mut app.log)
            .unwrap();
        let escape = || pressed(egui::Key::Escape, egui::Modifiers::NONE);
        let picked = |app: &DrawbarApp| app.browser.picked().items().count();
        let _ = settled(&ctx, &mut app, SCREEN);
        app.browser.check(crate::browser::Item::Local(id));
        crate::bring::open(&mut app.device, None, &mut app.log);
        let _ = settled(&ctx, &mut app, SCREEN);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![escape()]);
        assert!(app.device.asks.sheet.is_none(), "Escape closes the sheet");
        assert_eq!(picked(&app), 1, "and keeps the selection");

        app.shell.log_open = true;
        let _ = settled(&ctx, &mut app, SCREEN);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![escape()]);
        assert!(!app.shell.log_open, "Escape closes the activity log");
        assert_eq!(picked(&app), 1, "and keeps the selection");

        app.about = true;
        let _ = settled(&ctx, &mut app, SCREEN);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![escape()]);
        assert!(!app.about, "Escape closes About");
        assert_eq!(picked(&app), 1, "and keeps the selection");

        app.shell.zoom_open = true;
        let _ = settled(&ctx, &mut app, SCREEN);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![escape()]);
        assert!(!app.shell.zoom_open, "Escape closes the zoom popover");
        assert_eq!(picked(&app), 1, "and keeps the selection");

        let _ = settled(&ctx, &mut app, SCREEN);
        let _ = frame_of(&ctx, &mut app, SCREEN, vec![escape()]);
        assert_eq!(picked(&app), 0, "with nothing open, Escape lets go");
    }

    /// Escape in a hit's Note or Layer box cancels only the box, and the selection stays;
    /// with neither box in use, it lets go of the selection.
    #[test]
    fn escape_in_a_hit_s_name_box_keeps_the_selection() {
        use drawbar_format::wav as prep;
        let audio = prep::Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.1; 35_002 * 6],
        };
        let marks = prep::Marks {
            regions: vec![prep::Region {
                start: 0,
                frames: 35_002 * 3,
                label: "060-b0-v22".into(),
            }],
            loops: Vec::new(),
        };
        let raw = prep::write(&audio, prep::Encoding::Int { bits: 16 }).unwrap();
        let bytes = prep::with_marks(&raw, &marks).unwrap();
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let origin = crate::workspace::Origin::File("take.wav".into());
        let id = (app.workspace).ingest("take.wav".into(), origin, bytes, &mut app.log);
        app.tabs.open(id);
        let picked = |app: &DrawbarApp| app.browser.picked().items().count();
        let click = |app: &mut DrawbarApp, word: &str| {
            let at = testing::where_(&settled(&ctx, app, SCREEN).words, word).center();
            let _ = frame_of(&ctx, app, SCREEN, testing::click(at));
        };
        let escape = || vec![pressed(egui::Key::Escape, egui::Modifiers::NONE)];
        click(&mut app, "C4 v22");
        app.browser.check(crate::browser::Item::Local(id));
        for (box_, typed) in [("22", "40"), ("C4", "A3")] {
            click(&mut app, box_);
            let _ = frame_of(
                &ctx,
                &mut app,
                SCREEN,
                vec![egui::Event::Text(typed.into())],
            );
            let _ = frame_of(&ctx, &mut app, SCREEN, escape());
            assert_eq!(picked(&app), 1, "Escape in {box_} keeps the selection");
            let words = settled(&ctx, &mut app, SCREEN).words;
            assert!(words.iter().any(|word| word.text == box_), "{box_} is back");
        }
        let _ = frame_of(&ctx, &mut app, SCREEN, escape());
        assert_eq!(picked(&app), 0, "with neither box in use, Escape lets go");
    }

    /// What was hidden comes back hidden in the next session's window.
    #[test]
    fn the_panels_come_back_where_the_last_session_left_them() {
        let mut store = Fake::default();
        {
            let ctx = egui::Context::default();
            let mut before = app(&ctx, None);
            before.shell.browser_open = false;
            before.save(&mut store);
        }
        let ctx = egui::Context::default();
        let after = app(&ctx, Some(&store));
        assert!(!after.shell.browser_open);
    }

    #[test]
    fn the_layout_comes_back_as_it_was_left() {
        let mut store = Fake::default();
        let before = Shell {
            browser_open: false,
            inspector_open: true,
            room_open: false,
            info_open: true,
            browser_width: 301.0,
            inspector_width: 199.0,
            omnibox: "typed and not kept".into(),
            log_open: true,
            ..Shell::default()
        };
        before.keep(&mut store);

        let mut after = Shell::default();
        after.restore(&store);
        assert!(!after.browser_open);
        assert!(after.inspector_open);
        assert!(
            !after.room_open,
            "a collapsed inspector card comes back collapsed"
        );
        assert!(after.info_open, "and an open one comes back open");
        assert_eq!(after.browser_width, 301.0);
        assert_eq!(after.inspector_width, 199.0);
        assert!(after.omnibox.is_empty(), "a search is not a layout");
        assert!(!after.log_open, "a popover is not a layout");
    }

    /// A stored size this build would never have laid out is ignored, so the panel opens
    /// at its default size, not as a sliver or at a nonsense size.
    #[test]
    fn a_size_outside_what_a_panel_opens_to_comes_back_as_the_default() {
        let mut store = Fake::default();
        store.set_string(
            Shell::KEY,
            format!(
                "{}\nbrowser_width\t12\ninspector_width\twide\n",
                Shell::VERSION
            ),
        );
        let mut shell = Shell::default();
        shell.restore(&store);
        assert_eq!(shell.browser_width, BROWSER + GUTTER, "below its minimum");
        assert_eq!(shell.inspector_width, INSPECTOR + GUTTER, "not a number");
    }

    /// However far a card was dragged last session, the center keeps its room: a card's
    /// maximum is computed from the window every frame.
    #[test]
    fn cards_wider_than_the_window_still_leave_the_center_its_room() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.shell.browser_width = 5_000.0;
        app.shell.inspector_width = 5_000.0;
        attach(&mut app);
        let painted = settled(&ctx, &mut app, SCREEN);

        assert!(
            painted.center.width() >= CENTER_WIDE,
            "{:?}",
            painted.center
        );
        assert!(app.shell.browser_width >= SIDE_LEAST);
    }

    /// A card keeps the width it was left at across frames, so the stored width is what
    /// the window showed, not the design's default.
    #[test]
    fn a_card_drawn_narrower_writes_the_width_it_was_drawn_at() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        app.shell.browser_width = 190.0;
        attach(&mut app);
        let painted = settled(&ctx, &mut app, SCREEN);

        assert_eq!(painted.region("browser").unwrap().width(), 190.0);
        assert_eq!(app.shell.browser_width, 190.0);
    }

    /// An unknown version is not read, so the defaults stand.
    #[test]
    fn an_unknown_version_leaves_the_default_layout() {
        let mut store = Fake::default();
        store.set_string(Shell::KEY, "drawbar docks 99\nbrowser\t0\n".to_string());
        let mut shell = Shell::default();
        shell.restore(&store);
        assert!(shell.browser_open, "the default stands");
    }

    /// A store holding nothing about the panels is not an error, and neither is one
    /// holding lines this build has no field for.
    #[test]
    fn an_empty_or_partial_store_is_a_store() {
        let mut shell = Shell::default();
        shell.restore(&Fake::default());
        assert!(shell.browser_open && shell.inspector_open);

        let mut store = Fake::default();
        store.set_string(
            Shell::KEY,
            format!("{}\ninspector\t0\ndock\t1\n", Shell::VERSION),
        );
        shell.restore(&store);
        assert!(!shell.inspector_open);
        assert!(shell.browser_open, "a field nobody wrote keeps its default");
    }

    /// Tag ▸ New tag… in a row's menu asks to put a new tag on that row and opens the tag's
    /// name for typing where it can be seen, though the tags are below the fold.
    #[test]
    fn a_new_tag_from_a_rows_menu_tags_the_row_and_is_named_in_view() {
        use crate::workspace::Fresh;

        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let ids: Vec<u64> = (0..40)
            .map(|_| app.workspace.create(Fresh::Program, &mut app.log).unwrap())
            .collect();
        let named = ids[0];
        app.workspace.rename(named, "Africa Split.ne5p".into());

        let mut run = |events: Vec<egui::Event>| -> Vec<testing::Word> {
            let mut frame = eframe::Frame::_new_kittest();
            let input = testing::screen(SCREEN, events);
            let output = testing::run(&ctx, input, |ctx| app.update(ctx, &mut frame));
            testing::painted(&output)
                .into_iter()
                .filter(|word| word.clip.intersects(word.rect))
                .collect()
        };
        let at = |seen: &[testing::Word], word: &str| testing::where_(seen, word).center();

        run(Vec::new());
        let seen = run(Vec::new());
        let row = at(&seen, "Africa Split");
        let secondary = |pressed| egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![
            egui::Event::PointerMoved(row),
            secondary(true),
            secondary(false),
        ]);
        let seen = run(Vec::new());
        run(testing::click(at(&seen, "Tag")));
        let seen = run(Vec::new());
        run(testing::click(at(&seen, "New tag…")));
        // The tree scrolls to the editor over a few frames.
        let seen = (0..30).fold(Vec::new(), |_, _| run(Vec::new()));
        at(&seen, "New tag");

        run(vec![egui::Event::Text("Sunday".into())]);
        run(vec![testing::key(egui::Key::Enter)]);
        run(Vec::new());
        let tags = app.browser.tags();
        let [made] = tags.all() else {
            panic!("one tag was made: {:?}", tags.all().len());
        };
        assert_eq!(made.name, "Sunday");
        use crate::tags::Asked;
        let asked = app.browser.take_tag_asks();
        let [Asked::Tag { assets, name, make }] = asked.as_slice() else {
            panic!("the row is tagged and the tag named in one change: {asked:?}");
        };
        assert_eq!(assets, &[named], "the row alone");
        assert_eq!((name.as_str(), make), ("Sunday", &true));
    }

    /// A row's Move to folder, with more folders than the window has room for, stays in
    /// the window and scrolls to its last line.
    #[test]
    fn move_to_folder_scrolls_where_its_folders_would_run_past_the_window() {
        use crate::workspace::Fresh;

        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let id = app.workspace.create(Fresh::Program, &mut app.log).unwrap();
        app.workspace.rename(id, "Africa Split.ne5p".into());
        let shelf = crate::store::LibPath::root().join("Shelf");
        app.browser.folders.add(shelf.clone());
        for n in 0..60 {
            app.browser.folders.add(shelf.join(&format!("Box {n:02}")));
        }

        let mut run = |events: Vec<egui::Event>| -> Vec<testing::Word> {
            let mut frame = eframe::Frame::_new_kittest();
            let output = testing::run(&ctx, testing::screen(SCREEN, events), |ctx| {
                app.update(ctx, &mut frame)
            });
            testing::painted(&output)
                .into_iter()
                .filter(|word| word.clip.intersects(word.rect))
                .collect()
        };
        let shown = |seen: &[testing::Word], text: &str| {
            seen.iter()
                .find(|word| word.text == text)
                .map(|word| word.rect)
        };
        run(Vec::new());
        let seen = run(Vec::new());
        let row = testing::where_(&seen, "Africa Split").center();
        let secondary = |pressed| egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![
            egui::Event::PointerMoved(row),
            secondary(true),
            secondary(false),
        ]);
        let seen = run(Vec::new());
        run(testing::click(
            testing::where_(&seen, "Move to folder").center(),
        ));
        let seen = run(Vec::new());
        let first = shown(&seen, "Shelf/Box 00").expect("the menu is open");
        assert!(shown(&seen, "Out to the top level").is_none(), "all 60 fit");
        for word in seen.iter().filter(|word| word.text.starts_with("Shelf/")) {
            assert!(
                word.rect.bottom() <= SCREEN.y,
                "{word:?} is past the window"
            );
        }

        run(vec![
            egui::Event::PointerMoved(first.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -10_000.0),
                modifiers: egui::Modifiers::default(),
            },
        ]);
        let seen = (0..10).fold(Vec::new(), |_, _| run(Vec::new()));
        let last = shown(&seen, "Out to the top level").expect("scrolled to the last line");
        assert!(last.bottom() <= SCREEN.y, "{last:?} is past the window");
        assert!(
            last.height() <= first.height(),
            "{last:?} takes more than a line"
        );
    }

    /// A question raised outside the browser is asked with the browser hidden.
    #[test]
    fn the_library_asks_before_deleting_with_the_browser_shut() {
        use crate::workspace::Fresh;

        let ctx = egui::Context::default();
        let mut app = app(&ctx, None);
        let id = app.workspace.create(Fresh::Program, &mut app.log).unwrap();
        app.workspace.rename(id, "Africa Split.ne5p".into());
        app.shell.browser_open = false;

        let mut run = |events: Vec<egui::Event>| -> Vec<testing::Word> {
            let mut frame = eframe::Frame::_new_kittest();
            let output = testing::run(&ctx, testing::screen(SCREEN, events), |ctx| {
                app.update(ctx, &mut frame)
            });
            testing::painted(&output)
        };
        run(Vec::new());
        let seen = run(Vec::new());
        run(testing::click(
            testing::where_(&seen, "Africa Split").center(),
        ));
        let seen = run(Vec::new());
        run(testing::click(testing::where_(&seen, "…").center()));
        run(Vec::new());
        let seen = run(Vec::new());
        run(testing::click(testing::where_(&seen, "Delete…").center()));
        // A sheet is laid out unseen on its first frame.
        run(Vec::new());
        let seen = run(Vec::new());
        testing::where_(&seen, "Delete 1 selected item?");
    }
}
