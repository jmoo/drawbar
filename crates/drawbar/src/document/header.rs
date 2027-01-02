//! The header strip at the top of every document. Left to right: what the document is,
//! its name, where it lives, how big it is, its state, which face is showing, and the one
//! action this kind of document is for. A kind with nothing for one of those parts leaves
//! the part out.

use drawbar_format::accept::Family;
use drawbar_usb::{Location, ObjectClass};
use eframe::egui;

use super::controls::{self, Sets};
use super::{piano, project, sample, setlist, text, wav, Shape};
use crate::app::{accent, caption, good, tint, warn};
use crate::bring::Rows;
use crate::browser::{Kind, Qualifier, LOAD, LOAD_ON_INSTRUMENT, SYNC};
use crate::device::{loadable, place_of, read_only, standing_of, DeviceState};
use crate::icon::{icon, painted, Glyph};
use crate::library::{keyboard_mark, mark_ink, mark_sign, Mark, UNSAVED};
use crate::link::Standing;
use crate::panel::caps;
use crate::queue::Queue;
use crate::room;
use crate::strings::{counted, display_name, folder, kind_word, place, tagged};
use crate::workspace::{LocalEntity, Origin};

/// The strip's minimum height, its padding at each end, and the gap between two of its
/// parts.
const HEIGHT: f32 = 38.0;
const PAD: i8 = 12;
const GAP: f32 = 10.0;

/// The height of every control on the strip, and its corner radius.
const CONTROL: f32 = 20.0;
const RADIUS: f32 = crate::app::CONTROL_RADIUS as f32;

/// The glyph sizes: the kind, a face or a quiet action, the loud action.
const KIND: f32 = 15.0;
const SMALL: f32 = 11.0;
const LOUD: f32 = 12.0;

/// The state dot's box, which holds a 6 px dot (see [`claim`]).
const DOT: f32 = 8.0;

/// The space between a glyph and the word after it.
const INSET: f32 = 5.0;

/// The text size of a control's label, and of the mono badge, place, and size.
const WORD: f32 = 10.5;
const MONO: f32 = 10.5;

/// The text size of a read-only value on the identity row.
const READ: f32 = 11.5;

/// The widths of the name box, the piano's shorter name box, and the variant box.
const NAME: f32 = 190.0;
const PIANO_NAME: f32 = 150.0;
const VARIANT: f32 = 84.0;

/// The text size of a name the instrument owns, which is drawn as text with no box.
const FIXED: f32 = 12.5;

/// The identity row's indent, measured from the strip's outer edge.
const INDENT: f32 = 37.0;

/// Which face of a document is showing.
///
/// Basic is the sound. Advanced is what the file says about itself and the engineering
/// under it. `faces` decides which faces a document has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Face {
    /// The panel, in the instrument's own words. Happy-path edits.
    #[default]
    Basic,
    /// What the file says about itself, the whole body as a table, and the record the
    /// container keeps.
    Advanced,
}

impl Face {
    pub fn label(self) -> &'static str {
        match self {
            Face::Basic => "Basic",
            Face::Advanced => "Advanced",
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Face::Basic => Glyph::Pencil,
            Face::Advanced => Glyph::Wrench,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Face::Basic => "the fields that change the sound",
            Face::Advanced => "engineering detail: the record, the offsets, the raw values",
        }
    }
}

/// How much of the header fits, measured on the header's own width.
///
/// The collapse order, widest first: the quiet actions lose their words, then the faces
/// lose theirs, then the loud action keeps only its number. The left group wraps only
/// at the last stage, and the identity row after all three.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Full,
    Quiet,
    Faces,
    Narrow,
}

/// The passes one frame may take, so that a header settles in the frame its left group
/// changes: the first pass, one to start again from [`Stage::Full`], and one for each
/// stage it then steps down.
pub(crate) const PASSES: std::num::NonZeroUsize = std::num::NonZeroUsize::new(5).unwrap();

/// The least widths of [`Stage::Full`], [`Stage::Quiet`] and [`Stage::Faces`].
const BREAKPOINTS: [f32; 3] = [1000.0, 860.0, 720.0];

/// The widest stage whose least width in `least` is `width` or under.
fn staged(width: f32, least: &[f32; 3]) -> Stage {
    [Stage::Full, Stage::Quiet, Stage::Faces]
        .into_iter()
        .zip(least)
        .find(|(_, least)| width >= **least)
        .map_or(Stage::Narrow, |(stage, _)| stage)
}

/// The least widths a header has learned, and a fingerprint of the left group they
/// were learned for.
///
/// Whether the left group wraps depends on what it holds, which differs by kind, by
/// document and over time, so each header learns its own and starts again from
/// [`BREAKPOINTS`] whenever the left group changes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Learned {
    shows: u64,
    least: [f32; 3],
}

impl Default for Learned {
    fn default() -> Learned {
        Learned {
            shows: 0,
            least: BREAKPOINTS,
        }
    }
}

impl Learned {
    /// Take in a frame drawn at `stage` and `width`, whose left group `shows` this
    /// fingerprint and did or did not wrap. Returns whether `width` now gets another
    /// stage, so the frame is worth drawing again.
    fn frame(&mut self, shows: u64, stage: Stage, width: f32, wrapped: bool) -> bool {
        if self.shows != shows {
            *self = Learned {
                shows,
                ..Learned::default()
            };
        }
        let index = match stage {
            Stage::Full => Some(0),
            Stage::Quiet => Some(1),
            Stage::Faces => Some(2),
            Stage::Narrow => None,
        };
        if let (true, Some(index)) = (wrapped, index) {
            self.least[index] = self.least[index].max(width + 1.0);
        }
        staged(width, &self.least) != stage
    }
}

/// The ink a header phrase or stroke may use.
///
/// ⚠️ There is no `bad` ink. A phrase never shows red; on the strip only the place
/// badge's `!` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Good,
    Warn,
    /// The caption ink, for a figure that makes no claim.
    Quiet,
}

impl Ink {
    pub(super) fn color(self, visuals: &egui::Visuals) -> egui::Color32 {
        match self {
            Ink::Good => good(visuals),
            Ink::Warn => warn(visuals),
            Ink::Quiet => caption(visuals),
        }
    }
}

/// The size line: what it reads, whether it is a warning, and the sentence behind it.
pub struct SizeLine {
    pub text: String,
    pub warn: bool,
    pub hint: String,
}

/// The dot and the phrase beside it: one claim about this document.
#[derive(Clone)]
pub struct StateLine {
    pub words: String,
    pub ink: Ink,
    pub hint: String,
}

/// How the loud action is dressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// It can happen.
    Ready,
    /// It cannot yet, and the label carries the reason.
    Blocked,
    /// There is nothing to do it to.
    Idle,
}

/// The one loud action a document has, in one of its three states.
pub struct Loud {
    pub label: String,
    /// What it is called where there is no room for the whole label.
    pub short: String,
    pub glyph: Glyph,
    pub tone: Tone,
    pub hint: String,
    pub click: Click,
}

/// What a click on the loud action asks for.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Click {
    Nothing,
    /// Queue a write of this document to a free slot.
    Pick,
    /// Save the edits, as ⌘S does.
    Save,
    /// Build this project into the instrument it describes.
    Build,
    /// Read the keyboard and show the Sync sheet on this document's row.
    Sync,
    /// Mark this take's samples.
    Detect,
}

/// What an editor adds to the header that the asset alone does not say.
///
/// Each field that is set replaces what the strip would work out for itself: the
/// piano's `188 of 194 MB`, its `trimmed`, and its refusal to queue a library that does
/// not fit.
#[derive(Default)]
pub struct Extras {
    pub size: Option<SizeLine>,
    /// The state an unsaved document shows where the editor has something more specific
    /// than `edited`, such as the field document's `N pending`. It keeps its own ink.
    pub edited: Option<StateLine>,
    /// The state a saved document shows in place of the strip's own, such as a set list
    /// naming programs the instrument does not have where the list says.
    pub state: Option<StateLine>,
    pub loud: Option<Loud>,
    /// The too-quiet limit Detect uses, in dB, beside the loud action of a take.
    pub limit: Option<f64>,
}

/// One cell of the identity row: a MICRO-caps label and the value the file states.
///
/// No cell is editable because no header-level field of any format has a setter: the
/// sample's category and sub name are stated by the file and only read here.
pub struct Cell {
    pub label: &'static str,
    pub value: String,
    pub hint: &'static str,
}

/// Everything the strip draws from besides the asset itself.
pub(super) struct Facts<'a> {
    pub faces: &'a [Face],
    pub showing: Face,
    pub device: &'a DeviceState,
    pub queue: &'a Queue,
    pub sync: &'a Rows,
    /// Whether this is a view of the instrument's own copy, not an asset held here.
    pub view: bool,
    /// The name and variant a piano library's plan will save, from
    /// [`piano::State::renaming`], so the boxes hold what a save writes.
    pub renaming: (Option<String>, Option<String>),
    /// What the document is, which decides where its name is kept.
    pub shape: Shape,
    /// The take a WAV holds over its bytes, which its identity row states.
    pub take: Option<&'a wav::Take>,
    pub extras: Extras,
}

/// What the header's controls asked for this frame.
#[derive(Default)]
pub(super) struct Clicked {
    pub export: bool,
    /// Whether the document is to be sent to a slot the user picks.
    pub pick: bool,
    pub save: bool,
    pub build: bool,
    pub sync: bool,
    pub detect: bool,
    /// The too-quiet limit, where it was changed.
    pub limit: Option<f64>,
    /// The slot the panel is to play, where Load on instrument was clicked.
    pub load: Option<(ObjectClass, Location)>,
    /// The face picked, where one was.
    pub face: Option<Face>,
    /// The asset's new name, where a rename settled. Applied once nothing is borrowing
    /// the asset.
    pub rename: Option<String>,
    /// Whether Escape put back a name box's stored name over another.
    pub cancelled: bool,
}

/// Draw the strip, and the identity row under it where the kind has one.
pub(super) fn ui(
    ui: &mut egui::Ui,
    entity: &LocalEntity,
    facts: &Facts<'_>,
    boxes: (&mut String, &mut String),
    sets: &mut Sets,
) -> Clicked {
    let width = ui.available_width();
    let key = ui.id().with(("least widths", entity.id));
    let mut learned: Learned = ui.data(|data| data.get_temp(key)).unwrap_or_default();
    let stage = staged(width, &learned.least);
    let cells = identity(entity, facts.take);
    let visuals = ui.visuals().clone();
    let mut act = Clicked::default();

    let mut restage = false;
    let mut held = ui.new_child(egui::UiBuilder::new().max_rect(ui.available_rect_before_wrap()));
    let drawn = egui::Frame::new()
        .fill(visuals.window_fill)
        .inner_margin(egui::Margin {
            left: PAD,
            right: PAD,
            top: 4,
            bottom: match cells.is_empty() {
                true => 4,
                false => 8,
            },
        })
        .show(&mut held, |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            ui.spacing_mut().interact_size.y = CONTROL;
            let mut shows = 0;
            let wrapped = strip(
                ui,
                &mut act,
                |rhs, act| right(rhs, entity, facts, stage, act),
                |lhs, act| shows = left(lhs, entity, facts, stage, boxes, sets, act),
            );
            restage = learned.frame(shows, stage, width, wrapped);
            ui.data_mut(|data| data.insert_temp(key, learned));
            if restage {
                ui.ctx().request_discard("header restaged");
            }
            // A frame out of passes shows this one, and the next goes on from it.
            if restage && !ui.ctx().will_discard() {
                ui.ctx().request_repaint();
            }
            // A take's Detect and its limit: a row of their own at the left, so the
            // top row keeps its name, size and state on one line.
            if facts.extras.limit.is_some() {
                let line = egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), HEIGHT - 8.0),
                );
                let mut under = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(line)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                under.spacing_mut().item_spacing.x = GAP;
                take_row(&mut under, entity, facts, stage, &mut act);
                ui.advance_cursor_after_rect(under.min_rect().union(line));
            }
            if !cells.is_empty() {
                row(ui, &cells, stage);
            }
        });

    // ⚠️ A pass about to be drawn again takes the height the header last settled at. A
    // taller one would move the page under a held pointer, and a control that reads the
    // pointer's place would write a value nobody dragged to.
    let mut rect = drawn.response.rect;
    let settled = ui.id().with(("settled height", entity.id));
    match (restage, ui.data(|data| data.get_temp::<f32>(settled))) {
        (true, Some(height)) => rect.set_height(height),
        (true, None) => {}
        (false, _) => ui.data_mut(|data| data.insert_temp(settled, rect.height())),
    }
    ui.advance_cursor_after_rect(rect);

    let hairline = egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color);
    ui.painter()
        .hline(ui.max_rect().x_range(), rect.bottom() - 0.5, hairline);
    act
}

/// One row of the strip. The right-hand group takes the width it needs at the right
/// edge. The left-hand group gets the rest and wraps onto a second line when it runs
/// out of room, so it never runs under the controls. Whether it wrapped is returned.
///
/// The right group is laid out first because its width decides the left group's room.
fn strip<T>(
    ui: &mut egui::Ui,
    state: &mut T,
    right: impl FnOnce(&mut egui::Ui, &mut T),
    left: impl FnOnce(&mut egui::Ui, &mut T),
) -> bool {
    let row = egui::Rect::from_min_size(
        ui.cursor().min,
        egui::vec2(ui.available_width(), HEIGHT - 8.0),
    );
    let mut rhs = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    rhs.spacing_mut().item_spacing.x = GAP;
    right(&mut rhs, state);
    let taken = rhs.min_rect();
    let room = egui::Rect::from_min_max(row.min, egui::pos2(taken.left() - GAP, row.max.y));
    let mut lhs = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(room)
            .layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true)),
    );
    lhs.spacing_mut().item_spacing = egui::vec2(GAP, 4.0);
    left(&mut lhs, state);
    ui.advance_cursor_after_rect(lhs.min_rect().union(taken).union(row));
    lhs.min_rect().bottom() > row.bottom()
}

/// The kind, the name, the format, the place, the size and the state, and a
/// fingerprint of the words among them, which decide how wide they are.
fn left(
    ui: &mut egui::Ui,
    entity: &LocalEntity,
    facts: &Facts<'_>,
    stage: Stage,
    boxes: (&mut String, &mut String),
    sets: &mut Sets,
    act: &mut Clicked,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut shows = std::hash::DefaultHasher::new();
    let visuals = ui.visuals().clone();
    let quiet = caption(&visuals);
    let glyph = Kind::of(entity).glyph();
    let slot = loads(entity, facts.device);
    slot.is_some().hash(&mut shows);
    icon(ui, glyph, KIND, accent(&visuals));

    let (held, stored) = named(entity, facts.shape, facts.view, facts.renaming.clone());
    name(ui, entity, &held, &stored, boxes, sets, act);
    (&stored, &facts.renaming).hash(&mut shows);
    // ⚠️ Load discards what was edited on the panel, so its place is its own whatever the
    // asset's standing. A narrow strip has no such place, and leaves Load to the Selection
    // card.
    if stage != Stage::Narrow {
        load(ui, slot, stage, act);
    }

    let (badge, hint) = badge(entity);
    badge.hash(&mut shows);
    let drawn = pill(
        ui,
        Pill {
            glyph: None,
            label: Some(&badge),
            ink: visuals
                .widgets
                .inactive
                .fg_stroke
                .color
                .gamma_multiply(0.85),
            mono: true,
            stroke: visuals.widgets.noninteractive.bg_stroke.color,
            dashed: false,
            pad: 6.0,
            height: CONTROL,
            click: None,
        },
    );
    if !hint.is_empty() {
        drawn.on_hover_text(hint);
    }

    let place = lives(entity, facts.device, facts.sync);
    let shown = place.shown();
    shown.hash(&mut shows);
    let (ink, stroke) = match place.mark {
        Some(mark) => {
            let ink = mark_ink(mark, &visuals);
            (ink, tint(ink, 0.45))
        }
        None => (
            visuals
                .widgets
                .inactive
                .fg_stroke
                .color
                .gamma_multiply(0.85),
            visuals.widgets.noninteractive.bg_stroke.color,
        ),
    };
    let ink = match place.faint {
        true => ink.gamma_multiply(0.5),
        false => ink,
    };
    let drawn = pill(
        ui,
        Pill {
            glyph: None,
            label: Some(&shown),
            ink,
            mono: true,
            stroke,
            dashed: false,
            pad: 6.0,
            height: CONTROL,
            click: None,
        },
    );
    match place.mark {
        Some(_) => drawn.on_hover_text(crate::bring::said_as_hover(&place.said)),
        None => drawn.on_hover_text(entity.origin.label()),
    };

    let own = sized(entity);
    if let Some(size) = facts.extras.size.as_ref().or(own.as_ref()) {
        rule(ui);
        let ink = match size.warn {
            true => warn(&visuals),
            false => quiet,
        };
        let drawn = mono(ui, &size.text, ink);
        if !size.hint.is_empty() {
            drawn.on_hover_text(&size.hint);
        }
        size.text.hash(&mut shows);
    }

    if let Some(state) = state(entity, facts) {
        let ink = state.ink.color(&visuals);
        claim(ui, &state.words, ink).on_hover_text(&state.hint);
        state.words.hash(&mut shows);
    }
    shows.finish()
}

/// Load on instrument, where the instrument holds something in the document's `slot`.
fn load(ui: &mut egui::Ui, slot: Option<(ObjectClass, Location)>, stage: Stage, act: &mut Clicked) {
    let Some((class, at)) = slot else {
        return;
    };
    let words = stage == Stage::Full;
    let quiet = caption(ui.visuals());
    let drawn = pill(
        ui,
        Pill {
            glyph: Some((Glyph::Keyboard, SMALL, quiet)),
            label: Some(if words { LOAD_ON_INSTRUMENT } else { LOAD }),
            ink: quiet,
            mono: false,
            stroke: ui.visuals().widgets.noninteractive.bg_stroke.color,
            dashed: false,
            pad: 7.0,
            height: CONTROL,
            click: Some(egui::Id::new(("header load", class, at.bank, at.slot))),
        },
    );
    if drawn.on_hover_text(load_hint(class, at, words)).clicked() {
        act.load = slot;
    }
}

/// What Load on instrument says on hover, wherever it is offered, naming it where the
/// control shows less than its `words`.
pub(crate) fn load_hint(class: ObjectClass, at: Location, words: bool) -> String {
    let why = format!(
        "the panel plays {} as the instrument holds it; nothing here is sent",
        place(class, at)
    );
    hint(LOAD_ON_INSTRUMENT, &why, words)
}

/// The state dot and its phrase as one widget, so a wrapping row keeps them on the same
/// line.
fn claim(ui: &mut egui::Ui, words: &str, ink: egui::Color32) -> egui::Response {
    let galley =
        ui.painter()
            .layout_no_wrap(words.to_owned(), egui::FontId::proportional(WORD), ink);
    let size = egui::vec2(DOT + INSET + galley.size().x, CONTROL);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(
        egui::pos2(rect.left() + DOT / 2.0, rect.center().y),
        DOT / 2.0 - 1.0,
        ink,
    );
    painter.galley(
        egui::pos2(
            rect.left() + DOT + INSET,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        ink,
    );
    response
}

/// The faces where there is more than one, the quiet actions, and the loud action, left
/// to right. The layout runs right to left, so they are drawn in reverse.
fn right(
    ui: &mut egui::Ui,
    entity: &LocalEntity,
    facts: &Facts<'_>,
    stage: Stage,
    act: &mut Clicked,
) {
    let visuals = ui.visuals().clone();
    let quiet = caption(&visuals);
    // A take's Detect and its limit have a row of their own, under this one.
    if facts.extras.limit.is_none() {
        loud(ui, entity, facts, stage, act);
    }

    let words = stage == Stage::Full;
    let export = pill(
        ui,
        Pill {
            glyph: Some((Glyph::ArrowDownToLine, SMALL, quiet)),
            label: words.then_some("Export…"),
            ink: quiet,
            mono: false,
            stroke: visuals.widgets.noninteractive.bg_stroke.color,
            dashed: false,
            pad: match words {
                true => 7.0,
                false => 5.0,
            },
            height: CONTROL,
            click: Some(egui::Id::new(("header export", entity.id))),
        },
    );
    act.export = export
        .on_hover_text(hint(
            "Export…",
            "a copy on this computer, under a name you pick",
            words,
        ))
        .clicked();

    if facts.faces.len() > 1 {
        rule(ui);
        act.face = segments(ui, facts, stage);
    }
}

/// What the too-quiet limit beside Detect says on hover.
pub const SKIP_HINT: &str = "Detect skips a hit whose level is no more than this over the \
                             take's noise: the build raises every layer to one level, and a \
                             quiet hit's hiss rises with it";

/// "Skip hits [54 dB] or less over noise", the limit a hit must stand over the noise to be
/// kept by Detect; and the response of its value.
pub(crate) fn skip_hits(ui: &mut egui::Ui, limit: &mut f64) -> egui::Response {
    let quiet = caption(ui.visuals());
    ui.label(egui::RichText::new("Skip hits").color(quiet))
        .on_hover_text(SKIP_HINT);
    let value = ui
        .add(
            egui::DragValue::new(limit)
                .range(0.0..=90.0)
                .speed(0.5)
                .fixed_decimals(0)
                .suffix(" dB"),
        )
        .on_hover_text(SKIP_HINT);
    ui.label(egui::RichText::new("or less over noise").color(quiet))
        .on_hover_text(SKIP_HINT);
    value
}

/// A take's row under the strip, left to right: Detect, and "Skip hits [54 dB] or less
/// over noise".
fn take_row(
    ui: &mut egui::Ui,
    entity: &LocalEntity,
    facts: &Facts<'_>,
    stage: Stage,
    act: &mut Clicked,
) {
    loud(ui, entity, facts, stage, act);
    if let Some(limit) = facts.extras.limit {
        let mut held = limit;
        if skip_hits(ui, &mut held).changed() {
            act.limit = Some(held);
        }
    }
}

/// The loud action, where the document has one.
fn loud(
    ui: &mut egui::Ui,
    entity: &LocalEntity,
    facts: &Facts<'_>,
    stage: Stage,
    act: &mut Clicked,
) {
    let visuals = ui.visuals().clone();
    let quiet = caption(&visuals);
    let own = action(entity, facts.device);
    let Some(loud) = facts.extras.loud.as_ref().or(own.as_ref()) else {
        return;
    };
    let label = match stage {
        Stage::Narrow => &loud.short,
        _ => &loud.label,
    };
    let (stroke, mark, ink) = match loud.tone {
        Tone::Ready => (accent(&visuals), accent(&visuals), visuals.text_color()),
        Tone::Blocked => (warn(&visuals), warn(&visuals), visuals.text_color()),
        Tone::Idle => (visuals.widgets.noninteractive.bg_stroke.color, quiet, quiet),
    };
    let drawn = pill(
        ui,
        Pill {
            glyph: Some((loud.glyph, LOUD, mark)),
            label: Some(label),
            ink,
            mono: false,
            stroke,
            dashed: loud.tone == Tone::Idle,
            pad: 8.0,
            height: CONTROL,
            click: (loud.tone == Tone::Ready)
                .then(|| egui::Id::new(("header action", entity.id, loud.click))),
        },
    );
    let clicked = drawn.clicked();
    if !loud.hint.is_empty() {
        drawn.on_hover_text(&loud.hint);
    }
    match (clicked, loud.click) {
        (true, Click::Pick) => act.pick = true,
        (true, Click::Save) => act.save = true,
        (true, Click::Build) => act.build = true,
        (true, Click::Sync) => act.sync = true,
        (true, Click::Detect) => act.detect = true,
        (false, _) | (true, Click::Nothing) => {}
    }
}

/// A hover that explains the control, and also names it once the stage has hidden its
/// label.
fn hint(label: &str, why: &str, words: bool) -> String {
    match words {
        true => why.to_string(),
        false => format!("{why} ({label})"),
    }
}

/// The faces as one control: one stroke around the group, a rule between segments, and
/// the showing face filled. It holds only the faces this document has.
fn segments(ui: &mut egui::Ui, facts: &Facts<'_>, stage: Stage) -> Option<Face> {
    let visuals = ui.visuals().clone();
    let painter = ui.painter().clone();
    let words = matches!(stage, Stage::Full | Stage::Quiet);
    let pad = match words {
        true => 8.0,
        false => 6.0,
    };
    let ink = |face: Face| match face == facts.showing {
        true => visuals.text_color(),
        false => caption(&visuals),
    };
    let laid: Vec<(Face, Option<std::sync::Arc<egui::Galley>>, f32)> = facts
        .faces
        .iter()
        .map(|face| {
            let word = words.then(|| {
                painter.layout_no_wrap(
                    face.label().to_string(),
                    egui::FontId::proportional(WORD),
                    ink(*face),
                )
            });
            let width = pad * 2.0 + SMALL + word.as_ref().map_or(0.0, |laid| INSET + laid.size().x);
            (*face, word, width)
        })
        .collect();

    let total: f32 = laid.iter().map(|(_, _, width)| width).sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, CONTROL), egui::Sense::hover());
    let border = egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color);
    let mut picked = None;
    let mut x = rect.left();
    let last = laid.len().saturating_sub(1);
    for (nth, (face, word, width)) in laid.into_iter().enumerate() {
        let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(width, CONTROL));
        let response = ui.interact(
            cell,
            ui.id().with(("face", face.label())),
            egui::Sense::click(),
        );
        let fill = match (face == facts.showing, response.hovered()) {
            (true, _) => Some(visuals.widgets.active.weak_bg_fill),
            (false, true) => Some(visuals.widgets.hovered.weak_bg_fill),
            (false, false) => None,
        };
        if let Some(fill) = fill {
            painter.rect_filled(cell, 0.0, fill);
        }
        if nth < last {
            painter.vline(cell.right() - 0.5, cell.y_range(), border);
        }
        painted(
            ui,
            face.glyph(),
            egui::Rect::from_center_size(
                egui::pos2(cell.left() + pad + SMALL / 2.0, cell.center().y),
                egui::Vec2::splat(SMALL),
            ),
            ink(face),
        );
        if let Some(word) = word {
            let at = egui::pos2(
                cell.left() + pad + SMALL + INSET,
                cell.center().y - word.size().y / 2.0,
            );
            painter.galley(at, word, ink(face));
        }
        if response.clicked() {
            picked = Some(face);
        }
        response.on_hover_text(hint(face.label(), face.hint(), words));
        x = cell.right();
    }
    painter.rect_stroke(rect, RADIUS, border, egui::StrokeKind::Inside);
    picked
}

/// The identity row under the name: one cell after another, each a MICRO-caps label and
/// its value.
fn row(ui: &mut egui::Ui, cells: &[Cell], stage: Stage) {
    let indent = INDENT - f32::from(PAD);
    let draw = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing = egui::vec2(18.0, 4.0);
        ui.add_space(indent);
        for cell in cells {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.label(caps(cell.label).color(caption(ui.visuals())));
                read(ui, &cell.value);
            })
            .response
            .on_hover_text(cell.hint);
        }
    };
    match stage {
        Stage::Narrow => ui.horizontal_wrapped(draw),
        _ => ui.horizontal(draw),
    };
}

/// A value the file states: an eye glyph marking it read-only, and the value in mono.
fn read(ui: &mut egui::Ui, value: &str) {
    ui.spacing_mut().item_spacing.x = INSET;
    icon(ui, Glyph::Eye, SMALL, caption(ui.visuals()));
    ui.label(
        egui::RichText::new(value)
            .font(egui::FontId::monospace(READ))
            .color(ui.visuals().weak_text_color()),
    );
}

/// What one button on the strip is made of.
struct Pill<'a> {
    /// The glyph, its box and its ink. The badge carries none.
    glyph: Option<(Glyph, f32, egui::Color32)>,
    /// The word beside the glyph, or `None` where the stage has hidden it.
    label: Option<&'a str>,
    ink: egui::Color32,
    mono: bool,
    stroke: egui::Color32,
    dashed: bool,
    pad: f32,
    height: f32,
    /// Its id, where it highlights on hover and responds to a click.
    click: Option<egui::Id>,
}

fn pill(ui: &mut egui::Ui, held: Pill<'_>) -> egui::Response {
    let visuals = ui.visuals().clone();
    let painter = ui.painter().clone();
    let font = match held.mono {
        true => egui::FontId::monospace(MONO),
        false => egui::FontId::proportional(WORD),
    };
    let word = held
        .label
        .map(|label| painter.layout_no_wrap(label.to_string(), font, held.ink));
    let marked = held.glyph.map_or(0.0, |(_, size, _)| size);
    let gap = match (held.glyph.is_some(), word.is_some()) {
        (true, true) => INSET,
        _ => 0.0,
    };
    let width = held.pad * 2.0 + marked + gap + word.as_ref().map_or(0.0, |laid| laid.size().x);
    let size = egui::vec2(width, held.height);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::hover());
    if let Some(id) = held.click {
        response = ui.interact(rect, id, egui::Sense::click());
    }

    if held.click.is_some() && response.hovered() {
        painter.rect_filled(rect, RADIUS, visuals.widgets.hovered.weak_bg_fill);
    }
    let stroke = egui::Stroke::new(1.0_f32, held.stroke);
    match held.dashed {
        true => crate::panel::dashed_rect(&painter, rect.shrink(0.5), stroke),
        false => {
            painter.rect_stroke(rect, RADIUS, stroke, egui::StrokeKind::Inside);
        }
    }
    let mut x = rect.left() + held.pad;
    if let Some((glyph, size, mark)) = held.glyph {
        painted(
            ui,
            glyph,
            egui::Rect::from_center_size(
                egui::pos2(x + size / 2.0, rect.center().y),
                egui::Vec2::splat(size),
            ),
            mark,
        );
        x += size + gap;
    }
    if let Some(word) = word {
        let at = egui::pos2(x, rect.center().y - word.size().y / 2.0);
        painter.galley(at, word, held.ink);
    }
    response
}

/// A mono readout for a figure such as the place or the size.
fn mono(ui: &mut egui::Ui, text: &str, ink: egui::Color32) -> egui::Response {
    // A figure that does not fit moves to the next line whole; it never breaks.
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .font(egui::FontId::monospace(MONO))
                .color(ink),
        )
        .wrap_mode(egui::TextWrapMode::Extend),
    )
}

/// The 1 px rule that parts one group of the strip from the next.
fn rule(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 12.0), egui::Sense::hover());
    let color = ui.visuals().widgets.noninteractive.bg_stroke.color;
    ui.painter().rect_filled(rect, 0.0, color);
}

/// Where a document's name is kept, which decides what typing in the box does.
enum Named {
    /// The file stores it, and the editor's `name` field sets it. `variant` is the
    /// piano's second half, which has a box of its own.
    Stored {
        limit: Option<usize>,
        variant: Option<String>,
        width: f32,
    },
    /// The asset's own name on this computer: a rename, not an edit to the file.
    Asset,
    /// The instrument's one settings block, which is not renamed.
    Device,
}

/// The name the file itself stores, where this shape keeps one, and how its box is laid
/// out. `renaming` holds what a piano library's plan will save each half as, where it
/// renames them.
fn stored_name(
    entity: &LocalEntity,
    shape: Shape,
    renaming: (Option<String>, Option<String>),
) -> Option<(Named, String)> {
    let decoded = || entity.entity.as_deref();
    match shape {
        Shape::Sample => {
            let held = sample::named(entity)?.ok()?;
            Some((
                Named::Stored {
                    limit: Some(held.max_name_len?),
                    variant: None,
                    width: NAME,
                },
                renaming.0.unwrap_or(held.name),
            ))
        }
        Shape::Project => {
            let held = project::snapshot(decoded()?)?.ok()?;
            Some((
                Named::Stored {
                    limit: None,
                    variant: None,
                    width: NAME,
                },
                held.name,
            ))
        }
        Shape::Piano => {
            let held = piano::named(entity)?.ok()?;
            let (name, variant) = renaming;
            Some((
                Named::Stored {
                    limit: None,
                    variant: Some(variant.unwrap_or(held.variant)),
                    width: PIANO_NAME,
                },
                name.unwrap_or(held.name),
            ))
        }
        Shape::Fields
        | Shape::SetList
        | Shape::Text
        | Shape::Verbatim
        | Shape::Wav
        | Shape::Undecoded => None,
    }
}

/// What the name box holds, and what typing in it does.
fn named(
    entity: &LocalEntity,
    shape: Shape,
    view: bool,
    renaming: (Option<String>, Option<String>),
) -> (Named, String) {
    if let Some(held) = stored_name(entity, shape, renaming) {
        return held;
    }
    let settings = Kind::of(entity) == Kind::Settings;
    match view && settings {
        true => (Named::Device, display_name(&entity.name).to_string()),
        false => (Named::Asset, display_name(&entity.name).to_string()),
    }
}

/// What the name boxes hold when a document opens.
pub(super) fn boxes(
    entity: &LocalEntity,
    shape: Shape,
    view: bool,
    renaming: (Option<String>, Option<String>),
) -> (String, String) {
    let (held, stored) = named(entity, shape, view, renaming);
    let variant = match held {
        Named::Stored { variant, .. } => variant.unwrap_or_default(),
        Named::Asset | Named::Device => String::new(),
    };
    (stored, variant)
}

/// The name: a text box where this app can change it, and plain text where the
/// instrument owns it. A settled rename of the asset, or a cancelled one, goes in `act`.
fn name(
    ui: &mut egui::Ui,
    entity: &LocalEntity,
    held: &Named,
    stored: &str,
    boxes: (&mut String, &mut String),
    sets: &mut Sets,
    act: &mut Clicked,
) {
    let (typed, variant_box) = boxes;
    match held {
        Named::Device => {
            ui.label(
                egui::RichText::new(stored)
                    .size(FIXED)
                    .strong()
                    .color(ui.visuals().text_color()),
            )
            .on_hover_text("a keyboard has one settings block; it is not renamed");
        }
        Named::Stored {
            limit,
            variant,
            width,
        } => {
            let name = (("name", entity.id), stored);
            let response = settled(ui, name, typed, *width, *limit, false, act);
            if response.lost_focus() && typed != stored {
                sets.push(("name".to_string(), typed.clone()));
            }
            if let Some(stored) = variant {
                ui.label(
                    egui::RichText::new("#")
                        .font(egui::FontId::monospace(12.0))
                        .color(caption(ui.visuals())),
                );
                let variant = (("variant", entity.id), stored.as_str());
                let done = settled(ui, variant, variant_box, VARIANT, None, true, act).lost_focus();
                if done && variant_box != stored {
                    sets.push(("variant".to_string(), variant_box.clone()));
                }
            }
        }
        Named::Asset => {
            let name = (("name", entity.id), stored);
            let response = settled(ui, name, typed, NAME, None, false, act);
            let wanted = tagged(&entity.name, typed);
            let done = response.lost_focus() && !typed.trim().is_empty();
            // A box the keyboard left shows the asset's name, whatever became of a rename.
            // ⚠️ Not `Response::has_focus`, which is false while another application is in front.
            let editing = ui.memory(|memory| memory.has_focus(response.id));
            if !editing && typed != stored {
                *typed = stored.to_string();
            }
            act.rename = (done && wanted != entity.name).then_some(wanted);
        }
    }
}

/// A single-line name box that commits when editing finishes, not per keystroke, because
/// the format would accept a half-typed name.
///
/// ⚠️ Editing finishes when this box loses focus, which a single-line `TextEdit` does on
/// Enter. Reading Enter from the window would settle every name box on screen, and send
/// a value the format had already refused back to it on every Enter the operator pressed.
///
/// `salt` holds the document's id, because egui keeps a box's undo history by its id.
/// Escape puts `stored` back in the box, so its caller finds nothing to commit, and `act`
/// says so where the box held anything else.
fn settled(
    ui: &mut egui::Ui,
    (salt, stored): (impl std::hash::Hash, &str),
    text: &mut String,
    width: f32,
    limit: Option<usize>,
    mono: bool,
    act: &mut Clicked,
) -> egui::Response {
    let mut edit = egui::TextEdit::singleline(text)
        .id_salt(salt)
        .desired_width(width)
        .margin(egui::Margin::symmetric(4, 1));
    if mono {
        edit = edit.font(egui::FontId::monospace(MONO));
    }
    let response = ui.add(edit);
    if let Some(limit) = limit {
        controls::fits(text, limit);
    }
    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        act.cancelled |= text != stored;
        *text = stored.to_string();
    }
    response
}

/// The mono badge over a document, and the sentence behind it.
///
/// ⚠️ Exhaustive over [`Kind`], so a kind the browser learns must get its badge here and
/// never shows a blank one.
pub(super) fn badge(entity: &LocalEntity) -> (String, String) {
    let tag = entity.tag();
    let kind = Kind::of(entity);
    let word = kind_word(kind, Family::of_tag(&tag).map(Qualifier::Family));
    let version = match (&entity.container, entity.indexed()) {
        (Some(held), _) => Some(held.header.version),
        (None, Some(index)) => Some(index.header().version),
        (None, None) => None,
    };
    let sentence = match version {
        Some(version) => format!("{word}, content version {version}"),
        None => word,
    };
    match kind {
        Kind::Sample => {
            let generation = sample::named(entity)
                .and_then(Result::ok)
                .map_or_else(String::new, |held| format!(" {}", held.generation));
            (
                format!("nsmp{generation}"),
                match version {
                    Some(version) => format!("content version {version}"),
                    None => sentence,
                },
            )
        }
        Kind::Piano => match stream_version(entity) {
            Some(stream) => match drawbar_format::formats::npno::Version::from_stream(stream) {
                Some(version) => (
                    format!("npno {version}"),
                    format!("piano format {version}, stream version {stream:#05x}"),
                ),
                None => (
                    format!("npno {stream:#05x}"),
                    format!("stream version {stream:#05x}"),
                ),
            },
            None => (tag, sentence),
        },
        Kind::Project => (
            "project".to_string(),
            "a Nord Sample Editor project, which builds an nsmp".to_string(),
        ),
        Kind::Program => (format!("program v{}", version.unwrap_or(0)), sentence),
        Kind::SetList => ("set list".to_string(), sentence),
        Kind::Settings => ("settings".to_string(), sentence),
        Kind::Wav => (
            wav::EXTENSION.to_string(),
            "audio this app can make an instrument out of".to_string(),
        ),
        Kind::Other => (tag, "these bytes did not decode".to_string()),
        Kind::Live
        | Kind::Text
        | Kind::Synth
        | Kind::OrganPreset
        | Kind::PianoPreset
        | Kind::Performance
        | Kind::LeadBank
        | Kind::SampleLibrary
        | Kind::PipeLibrary
        // A folder, so no file is one.
        | Kind::Session => (tag, sentence),
    }
}

/// The stream version a piano library states, which is separate from the container's.
fn stream_version(entity: &LocalEntity) -> Option<u16> {
    if let Some(crate::ondisk::Index::Piano(index)) = entity.indexed() {
        return Some(index.library().stream_version());
    }
    match entity.entity.as_deref()? {
        drawbar_format::Entity::Piano(piano) => piano.stream_version().ok(),
        _ => None,
    }
}

/// Where a document lives, as its place badge shows it.
pub(super) struct Lives {
    pub text: String,
    pub mark: Option<Mark>,
    /// The words of the mark, from the file's Sync row.
    pub said: String,
    /// Whether the address says nothing yet of what the slot holds.
    pub faint: bool,
}

impl Lives {
    /// The badge's text: the mark's sign, if any, before the place.
    pub fn shown(&self) -> String {
        match self.mark {
            Some(mark) => format!("{} {}", mark_sign(mark), self.text),
            None => self.text.clone(),
        }
    }
}

/// Where the document lives: the slot it is linked to on the attached keyboard, its one
/// link while nothing is attached, or else where it is [`stored`].
pub(super) fn lives(entity: &LocalEntity, device: &DeviceState, sync: &Rows) -> Lives {
    let Some(placed) = place_of(device, entity) else {
        return Lives {
            text: stored(entity),
            mark: None,
            said: String::new(),
            faint: false,
        };
    };
    let marked = keyboard_mark(sync, entity.id);
    Lives {
        text: match placed.at {
            Some(at) => place(placed.class, at),
            None => folder(placed.class).to_string(),
        },
        mark: marked.map(|(mark, _)| mark),
        said: marked.map_or_else(String::new, |(_, said)| said.to_string()),
        faint: placed.faint(),
    }
}

/// Where the document is kept: the slot a view shows, the folder a file was opened from,
/// or this computer.
pub(super) fn stored(entity: &LocalEntity) -> String {
    match &entity.origin {
        Origin::Device { class, at } if !entity.kept => place(*class, *at),
        Origin::File(path) => folder_of(path, home()),
        Origin::Device { .. } | Origin::Rescued { .. } | Origin::Fresh => {
            "This computer".to_string()
        }
    }
}

/// The home directory, where the host has one to compare a path against.
fn home() -> Option<String> {
    std::env::var("HOME").ok().filter(|home| !home.is_empty())
}

/// The folder a path is in, with the home directory written `~`.
///
/// A bare name with no folder, which is what a drop or the file picker hands over, reads
/// as `This computer`.
fn folder_of(path: &str, home: Option<String>) -> String {
    let parent = match path.rsplit_once('/') {
        Some(("", _)) => "/".to_string(),
        Some((parent, _)) => parent.to_string(),
        None => return "This computer".to_string(),
    };
    match home.filter(|home| parent == *home || parent.starts_with(&format!("{home}/"))) {
        Some(home) => format!("~{}", &parent[home.len()..]),
        None => parent,
    }
}

/// How big the document is, in the unit its kind uses: lines for a note, entries for a
/// set list, and bytes for anything else. Settings are one block and show no size.
fn sized(entity: &LocalEntity) -> Option<SizeLine> {
    let kind = Kind::of(entity);
    if kind == Kind::Settings {
        return None;
    }
    if kind == Kind::Text {
        return Some(match text::read(&entity.bytes).map(text::lines) {
            Ok(lines) => SizeLine {
                text: counted(lines, "line", "lines"),
                warn: false,
                hint: format!("{} bytes", entity.bytes.len()),
            },
            Err(why) => SizeLine {
                text: "not text".to_string(),
                warn: true,
                hint: why.to_string(),
            },
        });
    }
    if kind == Kind::SetList {
        let entries = setlist::entries(entity.entity.as_deref()?)?;
        return Some(SizeLine {
            text: counted(entries, "entry", "entries"),
            warn: false,
            hint: "the programs this set list orders".to_string(),
        });
    }
    let bytes = entity.size();
    Some(SizeLine {
        text: room::measure(bytes),
        warn: false,
        hint: format!("{bytes} bytes"),
    })
}

/// The one state the header shows for this document: that it has unsaved edits, what
/// its editor claims, or that a write of it is waiting. How it stands with its slot is
/// the place badge's.
fn state(entity: &LocalEntity, facts: &Facts<'_>) -> Option<StateLine> {
    if entity.is_unsaved() {
        return Some(match &facts.extras.edited {
            Some(line) => line.clone(),
            None => StateLine {
                words: "edited".to_string(),
                ink: Ink::Warn,
                hint: UNSAVED.to_string(),
            },
        });
    }
    if let Some(claim) = &facts.extras.state {
        return Some(claim.clone());
    }
    let held = facts.queue.entry(entity.id)?;
    let said = crate::queue::placed_words(entity.id, facts.queue);
    Some(StateLine {
        words: "to sync".to_string(),
        ink: Ink::Warn,
        hint: crate::bring::said_as_hover(&format!(
            "to {} · {said}",
            crate::strings::shown(held.at)
        )),
    })
}

/// The one loud action: Save while it is edited, else a send to a slot the user picks
/// for a document with no link, or Sync where it and its slot differ. A document its slot
/// holds has none.
///
/// A project's is its build, which [`project::loud`] gives.
///
/// ⚠️ The checks are ordered so the label gives the right reason. A kind with no folder
/// has nothing to send whatever is attached. An unattached instrument cannot be written
/// to whatever the asset is. A class this app does not write into is never a question of
/// room.
pub(crate) fn action(entity: &LocalEntity, device: &DeviceState) -> Option<Loud> {
    let send = |label: String, hint: String, click: Click| Loud {
        short: "Send".to_string(),
        glyph: Glyph::Upload,
        tone: Tone::Ready,
        label,
        hint,
        click,
    };
    let sync = || Loud {
        short: "Sync".to_string(),
        glyph: Glyph::RefreshCw,
        ..send(SYNC.to_string(), String::new(), Click::Sync)
    };
    let idle = |hint: String| Loud {
        tone: Tone::Idle,
        ..send(SEND_TO.to_string(), hint, Click::Nothing)
    };

    if entity.is_unsaved() {
        return Some(Loud {
            short: "Save".to_string(),
            glyph: Glyph::Save,
            ..send("Save".to_string(), String::new(), Click::Save)
        });
    }
    let kind = Kind::of(entity);
    let linked = standing_of(device, entity);
    let Some(class) = linked.map(|linked| linked.class).or(kind.home()) else {
        return Some(idle(format!(
            "no keyboard has a folder for this {}",
            kind.chip()
        )));
    };
    if !device.connected() {
        return Some(idle(
            "no keyboard attached, so there is nothing to send to".to_string(),
        ));
    }
    if read_only(class) {
        return Some(idle(format!(
            "this app does not know what {} holds, so it writes nothing there",
            folder(class)
        )));
    }
    let Some(linked) = linked else {
        return Some(send(SEND_TO.to_string(), PICK.to_string(), Click::Pick));
    };
    match (linked.standing, linked.at) {
        (Standing::Theirs | Standing::Both, _) => Some(sync()),
        (Standing::Same | Standing::Unread, _)
            if !class.loads_live() || loads(entity, device).is_some() =>
        {
            None
        }
        (Standing::Same | Standing::Unread, _) => Some(idle(format!(
            "{} has not been found on the keyboard yet",
            folder(class)
        ))),
        (Standing::Ahead | Standing::Gone, None) => {
            Some(send(SEND_TO.to_string(), PICK.to_string(), Click::Pick))
        }
        (Standing::Ahead | Standing::Gone, Some(at)) => {
            Some(match over(entity, class, at, device) {
                Some((over, free)) => Loud {
                    label: format!("Won't fit · {} over", room::measure(over)),
                    short: format!("{} over", room::measure(over)),
                    glyph: Glyph::CircleAlert,
                    tone: Tone::Blocked,
                    hint: format!(
                        "{} is free for {}, and this is {}",
                        room::measure(free),
                        place(class, at),
                        room::measure(entity.size())
                    ),
                    click: Click::Nothing,
                },
                None => sync(),
            })
        }
    }
}

/// The action that sends a document with no link to a slot the user picks, and its hover.
const SEND_TO: &str = "Send to…";
const PICK: &str = "opens Sync to pick its slot";

/// The slot the panel can be asked to play for this document: the one it is linked to.
///
/// ⚠️ The slot's content, never this document's: a copy edited here loads what the
/// instrument still holds.
pub(crate) fn loads(entity: &LocalEntity, device: &DeviceState) -> Option<(ObjectClass, Location)> {
    crate::device::slot_of(device, entity).filter(|(class, at)| loadable(device, *class, *at))
}

/// How far the document exceeds the room it would have in its slot, and that room.
/// `None` where the slot's room is not a question of bytes or the document fits.
fn over(
    entity: &LocalEntity,
    class: ObjectClass,
    at: Location,
    device: &DeviceState,
) -> Option<(u64, u64)> {
    let room = room::room_for(class, at, device)?;
    entity
        .size()
        .checked_sub(room)
        .filter(|over| *over > 0)
        .map(|over| (over, room))
}

/// The identity cells this kind has: the header-level fields the strip cannot carry.
///
/// ⚠️ An empty cell is left out, and a kind with no cells has no row: an indented empty
/// line under the name reads as a field that failed to draw.
fn identity(entity: &LocalEntity, take: Option<&wav::Take>) -> Vec<Cell> {
    let mut cells = Vec::new();
    cells.extend(sample::stated_of(entity));
    cells.extend(wav::stated(entity, take));
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bring::Rows;
    use crate::log::Log;
    use crate::queue::Queue;
    use crate::testing::{self, sample_bytes, wav_bytes, Bench};
    use crate::workspace::{Fresh, Workspace};

    fn workspace() -> (Workspace, Log) {
        let Bench { workspace, log, .. } = Bench::new();
        (workspace, log)
    }

    /// A workspace holding one file, and its id.
    fn opened(name: &str, bytes: Vec<u8>) -> (Workspace, u64) {
        let (mut workspace, mut log) = workspace();
        let id = workspace.ingest(
            name.to_string(),
            Origin::File(name.to_string()),
            bytes,
            &mut log,
        );
        (workspace, id)
    }

    #[test]
    fn a_name_box_settles_only_on_an_enter_it_has_the_focus_for() {
        let ctx = testing::context();
        let mut text = "Marimba".to_string();
        let enter = || vec![testing::key(egui::Key::Enter)];
        let frame = |events: Vec<egui::Event>, text: &mut String| {
            let mut done = false;
            let input = testing::screen(egui::vec2(400.0, 100.0), events);
            let output = testing::run(&ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let name = ("name", "Marimba");
                    let act = &mut Clicked::default();
                    done = settled(ui, name, text, NAME, None, false, act).lost_focus();
                });
            });
            (done, testing::painted(&output))
        };

        let (done, said) = frame(Vec::new(), &mut text);
        assert!(!done, "nothing has happened");
        assert!(!frame(enter(), &mut text).0, "the box never had the focus");
        let on_box = testing::where_(&said, "Marimba").center();
        frame(vec![testing::button(on_box, true)], &mut text);
        assert!(
            frame(enter(), &mut text).0,
            "an Enter typed in the box settles it"
        );
    }

    /// A header learns the width its left group wrapped at, and forgets it once the left
    /// group changes, so a phrase that was wide for a moment does not keep the controls
    /// short.
    #[test]
    fn a_header_forgets_a_wrap_once_its_left_group_changes() {
        let mut learned = Learned::default();
        assert!(
            learned.frame(1, Stage::Full, 1400.0, true),
            "a wrap redraws"
        );
        assert_eq!(staged(1400.0, &learned.least), Stage::Quiet);
        assert!(
            !learned.frame(1, Stage::Quiet, 1400.0, false),
            "then settles"
        );

        assert!(
            learned.frame(2, Stage::Quiet, 1400.0, false),
            "a change redraws"
        );
        assert_eq!(staged(1400.0, &learned.least), Stage::Full);

        let mut narrow = Learned::default();
        assert!(
            !narrow.frame(1, Stage::Narrow, 600.0, true),
            "the last stage has no stage after it"
        );
    }

    #[test]
    fn each_breakpoint_belongs_to_the_stage_above_it() {
        let stage = |width| staged(width, &BREAKPOINTS);
        assert_eq!(stage(1600.0), Stage::Full);
        assert_eq!(stage(1000.0), Stage::Full);
        assert_eq!(stage(999.0), Stage::Quiet);
        assert_eq!(stage(860.0), Stage::Quiet);
        assert_eq!(stage(859.0), Stage::Faces);
        assert_eq!(stage(720.0), Stage::Faces);
        assert_eq!(stage(719.0), Stage::Narrow);
        assert_eq!(stage(0.0), Stage::Narrow);
    }

    /// The home directory is written `~`.
    #[test]
    fn a_path_reads_as_the_folder_it_is_in() {
        let home = || Some("/Users/x".to_string());
        assert_eq!(
            folder_of("/Users/x/Nord/projects/a.nsmpproj", home()),
            "~/Nord/projects"
        );
        assert_eq!(folder_of("/Users/x/a.nsmp", home()), "~");
        assert_eq!(folder_of("/opt/nord/a.nsmp", home()), "/opt/nord");
        assert_eq!(folder_of("/a.nsmp", home()), "/");
        // A folder that only shares the home directory's prefix is not inside it.
        assert_eq!(folder_of("/Users/xavier/a.nsmp", home()), "/Users/xavier");
        // A drop hands over a bare name, which names no folder.
        assert_eq!(folder_of("a.nsmp", home()), "This computer");
        assert_eq!(folder_of("/opt/a.nsmp", None), "/opt");
    }

    /// Link an asset to a slot of the attached keyboard, agreed on `base`.
    fn link_at(
        workspace: &mut Workspace,
        device: &DeviceState,
        id: u64,
        class: ObjectClass,
        (at, name): (Location, &str),
        base: crate::link::Print,
    ) {
        let keyboard = device.keyboard().cloned().expect("attached");
        let held = crate::link::Held::new(class, at, name, base).unwrap();
        workspace.link(id, &keyboard, held);
    }

    /// What a slot that held `base` before the asset was saved again reports.
    fn older(workspace: &Workspace, id: u64) -> crate::link::Print {
        let print = workspace.get(id).unwrap().saved_print().unwrap();
        crate::link::Print {
            crc: !print.crc,
            len: 121,
        }
    }

    #[test]
    fn the_place_is_the_slot_it_is_linked_to_where_there_is_one() {
        let (mut workspace, mut log) = workspace();
        let mut device = crate::device::Device::new(egui::Context::default());
        device.pretend_attached();
        let fresh = workspace.create(Fresh::Program, &mut log).unwrap();
        assert_eq!(
            lives(
                workspace.get(fresh).unwrap(),
                &device.state,
                &Rows::of(&device.state, &workspace, &Queue::default())
            )
            .shown(),
            "This computer"
        );

        let bytes = workspace.get(fresh).unwrap().bytes.to_vec();
        let at = Location { bank: 6, slot: 3 };
        let origin = Origin::Device {
            class: ObjectClass::Program,
            at,
        };
        let copied = workspace.ingest("Africa.ne5p".to_string(), origin, bytes, &mut log);
        let copy = workspace.get(copied).unwrap();
        assert_eq!(
            lives(
                copy,
                &device.state,
                &Rows::of(&device.state, &workspace, &Queue::default())
            )
            .shown(),
            "This computer",
            "a copy with no link"
        );

        let print = copy.saved_print().unwrap();
        let spot = (at, "");
        link_at(
            &mut workspace,
            &device.state,
            copied,
            ObjectClass::Program,
            spot,
            print,
        );
        let linked = lives(
            workspace.get(copied).unwrap(),
            &device.state,
            &Rows::of(&device.state, &workspace, &Queue::default()),
        );
        assert_eq!(linked.shown(), "Programs 7:4");
        assert!(linked.faint, "its bank is not read yet");

        let unattached = crate::device::Device::new(egui::Context::default());
        let away = lives(
            workspace.get(copied).unwrap(),
            &unattached.state,
            &Rows::of(&unattached.state, &workspace, &Queue::default()),
        );
        assert_eq!((away.shown().as_str(), away.faint), ("Programs 7:4", true));
    }

    /// The badge names the format, and the hover gives the content or stream version.
    #[test]
    fn every_kind_says_what_format_it_is() {
        let (mut workspace, mut log) = workspace();
        let program = workspace.create(Fresh::Program, &mut log).unwrap();
        assert_eq!(
            badge(workspace.get(program).unwrap()),
            (
                "program v4".to_string(),
                "Electro 5 program, content version 4".to_string()
            )
        );

        let settings = workspace.create(Fresh::Settings, &mut log).unwrap();
        assert_eq!(
            badge(workspace.get(settings).unwrap()),
            (
                "settings".to_string(),
                "Electro 5 settings, content version 0".to_string()
            )
        );

        let (held, id) = opened("blank.ne5t", Fresh::SetList.bytes().unwrap());
        assert_eq!(
            badge(held.get(id).unwrap()),
            (
                "set list".to_string(),
                "Electro 5 set list, content version 1".to_string()
            )
        );

        let (held, id) = opened("junk.bin", vec![0x00, 0xff, 0x01, 0xfe]);
        assert_eq!(
            badge(held.get(id).unwrap()),
            ("?".to_string(), "these bytes did not decode".to_string())
        );

        let (held, id) = opened("Set 1.txt", b"Set 1\n".to_vec());
        assert_eq!(
            badge(held.get(id).unwrap()),
            ("txt".to_string(), "note".to_string()),
            "a note has no container, so its bytes decide its badge"
        );

        let (held, id) = opened("Marimba.nsmp", sample_bytes());
        assert_eq!(
            badge(held.get(id).unwrap()),
            ("nsmp v2".to_string(), "content version 200".to_string())
        );

        let (held, id) = opened("clarinet.nsmpproj", project_bytes());
        let (text, hint) = badge(held.get(id).unwrap());
        assert_eq!(text, "project");
        assert!(hint.contains("Sample Editor project"), "{hint}");

        let (held, id) = opened("Marimba hit.wav", wav_bytes());
        assert_eq!(badge(held.get(id).unwrap()).0, "wav");
    }

    /// A set list is measured in entries, settings show no size, and anything else is
    /// measured in bytes.
    #[test]
    fn the_size_is_whatever_this_kind_measures_in() {
        let (mut workspace, mut log) = workspace();
        let settings = workspace.create(Fresh::Settings, &mut log).unwrap();
        assert!(sized(workspace.get(settings).unwrap()).is_none());

        let (held, id) = opened("blank.ne5t", Fresh::SetList.bytes().unwrap());
        assert_eq!(sized(held.get(id).unwrap()).unwrap().text, "4 entries");

        let program = workspace.create(Fresh::Program, &mut log).unwrap();
        let held = workspace.get(program).unwrap();
        assert_eq!(
            sized(held).unwrap().text,
            room::measure(held.bytes.len() as u64)
        );
    }

    /// A typed name keeps the stored name's tag, because the box never shows the tag and
    /// the glyph beside it gives the kind of file.
    #[test]
    fn a_renamed_asset_keeps_the_tag_its_stored_name_carries() {
        assert_eq!(
            tagged("Africa-Split.ne5p", "Kenya Split"),
            "Kenya Split.ne5p"
        );
        assert_eq!(tagged("Africa Split", "Kenya Split"), "Kenya Split");
        assert_eq!(tagged("notes.txt", "list"), "list.txt");
    }

    fn facts<'a>(device: &'a DeviceState, queue: &'a Queue) -> Facts<'a> {
        Facts {
            faces: &[Face::Basic],
            showing: Face::Basic,
            device,
            queue,
            sync: Box::leak(Box::default()),
            view: false,
            renaming: (None, None),
            shape: Shape::Fields,
            take: None,
            extras: Extras::default(),
        }
    }

    /// An editor's own phrase for an unsaved document replaces `edited` and keeps the
    /// editor's ink.
    #[test]
    fn an_editors_own_state_phrase_stands_in_its_own_ink() {
        let queue = Queue::default();
        let device = crate::device::Device::new(egui::Context::default());
        let (mut workspace, mut log) = workspace();
        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let mut edited = workspace.get(id).unwrap().bytes.to_vec();
        *edited.last_mut().expect("a byte to move") ^= 0xff;
        workspace.replace_bytes(id, edited, crate::workspace::Cause::User, &mut log);

        let mut facts = facts(&device.state, &queue);
        let held = state(workspace.get(id).unwrap(), &facts).expect("an unsaved document");
        assert_eq!((held.words.as_str(), held.ink), ("edited", Ink::Warn));

        facts.extras.edited = Some(StateLine {
            words: "applying…".to_string(),
            ink: Ink::Quiet,
            hint: "laying the plan out over the library".to_string(),
        });
        let held = state(workspace.get(id).unwrap(), &facts).expect("an unsaved document");
        assert_eq!(held.words, "applying…");
        assert_eq!(held.hint, "laying the plan out over the library");
        assert_eq!(
            held.ink,
            Ink::Quiet,
            "the editor's ink, not the strip's warn"
        );
    }

    /// The loud action follows the link: a send to a free slot with none, nothing for a
    /// slot that holds the document, a send to one that holds an earlier version, and
    /// nothing while only the user can say which is current.
    #[test]
    fn the_loud_action_follows_how_the_document_stands_with_its_slot() {
        use crate::device::Device;

        let (mut workspace, mut log) = workspace();
        let class = ObjectClass::SetList;
        let at = Location { bank: 6, slot: 3 };
        let bytes = Fresh::SetList.bytes().unwrap();
        let id = workspace.ingest("Blue Room.ne5t".into(), Origin::Fresh, bytes, &mut log);

        let unattached = Device::new(egui::Context::default());
        let held = action(workspace.get(id).unwrap(), &unattached.state).unwrap();
        assert_eq!((held.tone, held.click), (Tone::Idle, Click::Nothing));
        assert!(held.hint.contains("no keyboard attached"), "{}", held.hint);

        let mut device = Device::new(egui::Context::default());
        let print = workspace.get(id).unwrap().saved_print().unwrap();
        let earlier = older(&workspace, id);
        device.pretend_bodies(
            class,
            7,
            &[None, None, None, Some(("Blue Room", print.crc))],
        );
        let held = action(workspace.get(id).unwrap(), &device.state).unwrap();
        assert_eq!((held.label.as_str(), held.click), ("Send to…", Click::Pick));

        link_at(&mut workspace, &device.state, id, class, (at, ""), earlier);
        let entity = workspace.get(id).unwrap();
        assert!(action(entity, &device.state).is_none(), "the slot holds it");
        assert_eq!(loads(entity, &device.state), Some((class, at)));
        let badge = |workspace: &Workspace, device: &Device| {
            lives(
                workspace.get(id).unwrap(),
                &device.state,
                &Rows::of(&device.state, workspace, &Queue::default()),
            )
            .shown()
        };
        assert_eq!(badge(&workspace, &device), "Set lists 7:4");

        device.pretend_bodies(
            class,
            7,
            &[None, None, None, Some(("Blue Room", earlier.crc))],
        );
        let held = action(workspace.get(id).unwrap(), &device.state).unwrap();
        assert_eq!((held.tone, held.click), (Tone::Ready, Click::Sync));
        assert_eq!(held.label, "Sync…");
        assert_eq!(badge(&workspace, &device), "↑ Set lists 7:4");

        device.pretend_bodies(class, 7, &[None, None, None, Some(("Blue Room", 7))]);
        let held = action(workspace.get(id).unwrap(), &device.state).unwrap();
        assert_eq!(
            (held.label.as_str(), held.click),
            ("Sync…", Click::Sync),
            "the keyboard changed it"
        );
        assert_eq!(badge(&workspace, &device), "! Set lists 7:4");

        let mut edited = workspace.get(id).unwrap().bytes.to_vec();
        *edited.last_mut().expect("a byte to move") ^= 0xff;
        workspace.replace_bytes(id, edited, crate::workspace::Cause::User, &mut log);
        let held = action(workspace.get(id).unwrap(), &device.state).unwrap();
        assert_eq!((held.label.as_str(), held.click), ("Save", Click::Save));
    }

    /// The strip says nothing of a saved document's slot: the place badge does.
    #[test]
    fn a_saved_document_states_nothing_of_how_it_stands_with_its_slot() {
        let queue = Queue::default();
        let (mut workspace, mut log) = workspace();
        let class = ObjectClass::SetList;
        let bytes = Fresh::SetList.bytes().unwrap();
        let id = workspace.ingest("Blue Room.ne5t".into(), Origin::Fresh, bytes, &mut log);
        let mut device = crate::device::Device::new(egui::Context::default());
        device.pretend_bodies(class, 7, &[Some(("Blue Room", 7))]);
        let earlier = older(&workspace, id);
        let spot = (Location { bank: 6, slot: 0 }, "");
        link_at(&mut workspace, &device.state, id, class, spot, earlier);
        let entity = workspace.get(id).unwrap();
        assert_eq!(
            lives(
                entity,
                &device.state,
                &Rows::of(&device.state, &workspace, &Queue::default())
            )
            .mark,
            Some(Mark::Attention)
        );
        assert!(state(entity, &facts(&device.state, &queue)).is_none());
    }

    /// A piano ahead of its slot is sent like anything else, unless its partition has no
    /// room for it beyond what the slot's occupant frees.
    #[test]
    fn a_piano_ahead_of_its_slot_is_refused_only_for_room() {
        use crate::device::Device;
        use drawbar_usb::wire::Status;

        let (mut workspace, mut log) = workspace();
        let class = ObjectClass::Piano;
        // Larger than the one block the slot's occupant frees.
        let bytes = crate::testing::piano(100);
        assert!(bytes.len() > 261_632);
        let id = workspace.ingest("Grand.npno".into(), Origin::Fresh, bytes, &mut log);
        let mut device = Device::new(egui::Context::default());
        device.pretend_scanned(class, 1, &["", "", "", "Grand"]);
        let spot = (Location { bank: 0, slot: 3 }, "Grand");
        let earlier = older(&workspace, id);
        link_at(&mut workspace, &device.state, id, class, spot, earlier);
        let held = action(workspace.get(id).unwrap(), &device.state).unwrap();
        assert_eq!(held.tone, Tone::Ready, "{}", held.hint);
        assert_eq!(
            held.click,
            Click::Sync,
            "no free space reported is no refusal"
        );

        device.pretend_partitions(&crate::device::ELECTRO5);
        device.state.inventory.push(Status {
            class,
            count: 1,
            free: 0,
            used: 1,
            dirty: 0,
            spare: 0,
        });
        let held = action(workspace.get(id).unwrap(), &device.state).unwrap();
        assert_eq!(held.tone, Tone::Blocked);
        assert_eq!(
            held.click,
            Click::Nothing,
            "a blocked action queues nothing"
        );
        assert!(held.hint.contains("free for Pianos 1:4"), "{}", held.hint);
    }

    /// Settings is one fixed buffer written in place, so a send to it is never a question
    /// of room.
    #[test]
    fn a_settings_send_is_never_refused_for_room() {
        use crate::device::Device;
        use drawbar_usb::wire::Status;

        let (mut workspace, mut log) = workspace();
        let class = ObjectClass::Settings;
        let at = Location { bank: 0, slot: 0 };
        let mut device = Device::new(egui::Context::default());
        device.pretend_scanned(class, 1, &["Settings"]);
        device.pretend_partitions(&crate::device::ELECTRO5);
        // The counters an Electro 5 reports for Settings. Confirmed on hardware.
        device.state.inventory.push(Status {
            class,
            count: 0,
            free: 34,
            used: 0,
            dirty: 0,
            spare: 0,
        });
        let id = workspace.ingest(
            "Settings.ne5s".into(),
            Origin::Fresh,
            Fresh::Settings.bytes().unwrap(),
            &mut log,
        );
        let earlier = older(&workspace, id);
        link_at(&mut workspace, &device.state, id, class, (at, ""), earlier);
        let held = action(workspace.get(id).unwrap(), &device.state).unwrap();
        assert_eq!(held.tone, Tone::Ready, "{}", held.hint);
        assert_eq!(held.click, Click::Sync);
    }

    /// A Settings file linked to its slot, listed as an Electro 5 lists it: no checksum,
    /// the body's length.
    fn linked_settings() -> (Workspace, crate::device::Device, u64) {
        let (mut workspace, mut log) = workspace();
        let class = ObjectClass::Settings;
        let id = workspace.ingest(
            "Settings.ne5s".into(),
            Origin::Fresh,
            Fresh::Settings.bytes().unwrap(),
            &mut log,
        );
        let print = workspace.get(id).unwrap().saved_print().unwrap();
        let mut device = crate::device::Device::new(egui::Context::default());
        device.pretend_lengths(class, 1, &[Some(("Settings", print.len))]);
        let at = Location { bank: 0, slot: 0 };
        link_at(&mut workspace, &device.state, id, class, (at, ""), print);
        (workspace, device, id)
    }

    #[test]
    fn settings_in_sync_is_not_offered_load_on_instrument() {
        let (workspace, device, id) = linked_settings();
        let entity = workspace.get(id).unwrap();
        let linked = crate::device::standing_of(&device.state, entity).unwrap();
        assert_eq!(linked.standing, Standing::Same);
        assert!(action(entity, &device.state).is_none(), "no loud action");
        assert_eq!(loads(entity, &device.state), None, "no quiet pill");
    }

    #[test]
    fn settings_not_read_yet_is_offered_nothing_and_not_told_the_keyboard_lacks_it() {
        let (mut workspace, device, read) = linked_settings();
        let print = workspace.get(read).unwrap().saved_print().unwrap();
        let listed = crate::workspace::Saved {
            id: 9,
            name: "Listed.ne5s".into(),
            path: Some(crate::store::LibPath::root().join("Listed.ne5s")),
            origin: Origin::Fresh,
            content: crate::workspace::Content::unread(u64::from(print.len)),
            unsaved: None,
        };
        workspace.restore(vec![listed], None, &mut Log::default());
        let at = Location { bank: 0, slot: 0 };
        link_at(
            &mut workspace,
            &device.state,
            9,
            ObjectClass::Settings,
            (at, ""),
            print,
        );

        let entity = workspace.get(9).unwrap();
        let linked = crate::device::standing_of(&device.state, entity).unwrap();
        assert_eq!(linked.standing, Standing::Unread);
        assert_eq!(action(entity, &device.state).map(|loud| loud.hint), None);
        assert_eq!(loads(entity, &device.state), None);
    }

    /// The loud action of `id`, labeled `label`, hovered, and what the next frame painted:
    /// its words, and whether a tooltip was open.
    fn hovered_loud(
        workspace: &Workspace,
        device: &DeviceState,
        id: u64,
        label: &str,
    ) -> (Vec<String>, bool) {
        let ctx = testing::context();
        ctx.style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let queue = Queue::default();
        let facts = facts(device, &queue);
        let entity = workspace.get(id).unwrap();
        let frame = |events: Vec<egui::Event>, time: f64| {
            let input = egui::RawInput {
                time: Some(time),
                ..testing::screen(egui::vec2(600.0, 200.0), events)
            };
            testing::run(&ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    loud(ui, entity, &facts, Stage::Full, &mut Clicked::default());
                });
            })
        };
        let at = testing::where_(&testing::painted(&frame(Vec::new(), 0.0)), label).center();
        frame(vec![egui::Event::PointerMoved(at)], 1.0);
        let output = frame(Vec::new(), 2.0);
        (testing::words(&output), testing::tooltip_open(&ctx))
    }

    #[test]
    fn hovering_save_or_sync_shows_no_tooltip() {
        let (mut workspace, mut log) = workspace();
        let class = ObjectClass::SetList;
        let bytes = Fresh::SetList.bytes().unwrap();
        let id = workspace.ingest("Blue Room.ne5t".into(), Origin::Fresh, bytes, &mut log);
        let mut device = crate::device::Device::new(egui::Context::default());
        let print = workspace.get(id).unwrap().saved_print().unwrap();
        let earlier = older(&workspace, id);
        let at = Location { bank: 6, slot: 3 };
        let holds = |crc| [None, None, None, Some(("Blue Room", crc))];
        device.pretend_bodies(class, 7, &holds(print.crc));
        link_at(&mut workspace, &device.state, id, class, (at, ""), earlier);

        device.pretend_bodies(class, 7, &holds(earlier.crc));
        let (said, tooltip) = hovered_loud(&workspace, &device.state, id, SYNC);
        assert!(!tooltip, "Sync… has no hint, so no tooltip opens: {said:?}");

        let mut edited = workspace.get(id).unwrap().bytes.to_vec();
        *edited.last_mut().expect("a byte to move") ^= 0xff;
        workspace.replace_bytes(id, edited, crate::workspace::Cause::User, &mut log);
        let (said, tooltip) = hovered_loud(&workspace, &device.state, id, "Save");
        assert!(!tooltip, "Save has no hint, so no tooltip opens: {said:?}");
    }

    /// A program in each way its header can stand, and whether it offers Load on instrument.
    fn standings(kind: Fresh, called: &str) -> Vec<(&'static str, Bench, u64, bool)> {
        let (class, tag) = match kind {
            Fresh::SetList => (ObjectClass::SetList, "ne5t"),
            _ => (ObjectClass::Program, "ne5p"),
        };
        let at = Location { bank: 6, slot: 0 };
        let made = |linked: bool, edited: bool, holds: Option<bool>| {
            let mut bench = Bench::new();
            let bytes = kind.bytes().unwrap();
            let name = format!("{called}.{tag}");
            let id = (bench.workspace).ingest(name, Origin::Fresh, bytes.clone(), &mut bench.log);
            let print = bench.workspace.get(id).unwrap().saved_print().unwrap();
            bench.device.pretend_attached();
            if let Some(same) = holds {
                let crc = if same { print.crc } else { !print.crc };
                let held = [Some((called, crc))];
                bench.device.pretend_bodies(class, 7, &held);
            }
            if linked {
                let (workspace, state) = (&mut bench.workspace, &bench.device.state);
                link_at(workspace, state, id, class, (at, ""), print);
            }
            if edited {
                let mut bytes = bytes;
                *bytes.last_mut().unwrap() ^= 0xff;
                let user = crate::workspace::Cause::User;
                (bench.workspace).replace_bytes(id, bytes, user, &mut bench.log);
            }
            (bench, id)
        };
        [
            ("unlinked", false, false, Some(true)),
            ("unread", true, false, None),
            ("edited, unread", true, true, None),
            ("edited", true, true, Some(true)),
            ("same", true, false, Some(true)),
            ("theirs", true, false, Some(false)),
        ]
        .map(|(label, linked, edited, holds)| {
            let (bench, id) = made(linked, edited, holds);
            (label, bench, id, linked && holds.is_some())
        })
        .into()
    }

    /// One frame of the header of `id`, `width` wide.
    fn strip_frame(
        ctx: &egui::Context,
        bench: &Bench,
        id: u64,
        width: f32,
        events: Vec<egui::Event>,
    ) -> (Clicked, Vec<testing::Word>) {
        let entity = bench.workspace.get(id).unwrap();
        let mut facts = facts(&bench.device.state, &bench.queue);
        facts.shape = crate::document::shape(entity);
        if facts.shape == Shape::Fields {
            facts.faces = &[Face::Basic, Face::Advanced];
        }
        let mut act = Clicked::default();
        let input = testing::screen(egui::vec2(width, 300.0), events);
        let output = testing::run(ctx, input, |ctx| {
            let frame = egui::CentralPanel::default().frame(egui::Frame::NONE);
            frame.show(ctx, |ui| {
                let boxes = (&mut String::new(), &mut String::new());
                act = super::ui(ui, entity, &facts, boxes, &mut Vec::new());
            });
        });
        (act, testing::painted(&output))
    }

    #[test]
    fn a_change_of_standing_puts_the_headers_load_over_no_control() {
        const LONG: &str = "Royal Grand 3D Bright Large With Strings Under It For Sunday";
        for (kind, called) in [
            (Fresh::Program, "Africa Split"),
            (Fresh::Program, LONG),
            (Fresh::SetList, "Second Set"),
            (Fresh::SetList, LONG),
        ] {
            let standings = standings(kind, called);
            let ctx = testing::context();
            for width in (300..=1300).step_by(20).map(|width| width as f32) {
                for (was, before, id, _) in &standings {
                    for (is, after, next, offers) in &standings {
                        ctx.data_mut(|data| data.clear());
                        for _ in 0..2 {
                            strip_frame(&ctx, before, *id, width, Vec::new());
                        }
                        let held = testing::controls(&ctx);
                        for _ in 0..2 {
                            let (_, said) = strip_frame(&ctx, after, *next, width, Vec::new());
                            let label = [LOAD_ON_INSTRUMENT, LOAD]
                                .into_iter()
                                .find(|label| said.iter().any(|word| word.text == *label));
                            // A narrow strip offers none, and how wide that is depends on the name.
                            if width >= 1000.0 || !offers {
                                assert_eq!(label.is_some(), *offers, "{called}, {is} at {width}");
                            }
                            let Some(label) = label else { continue };
                            let (load, at) = testing::button_of(&ctx, &said, label);
                            let under = held
                                .iter()
                                .find(|(id, rect)| *id != load && rect.shrink(0.5).intersects(at));
                            assert_eq!(under, None, "{called}, {was} to {is} at {width}: {at:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_press_on_export_that_load_appears_during_exports() {
        let standings = standings(Fresh::Program, "Africa Split");
        let of = |label: &str| standings.iter().find(|held| held.0 == label).unwrap();
        let (_, before, id, _) = of("edited, unread");
        let (_, after, next, _) = of("edited");
        for gone in [false, true] {
            let ctx = testing::context();
            strip_frame(&ctx, before, *id, 1200.0, Vec::new());
            let (_, said) = strip_frame(&ctx, before, *id, 1200.0, Vec::new());
            let spot = testing::where_(&said, "Export…").center();
            let press = vec![egui::Event::PointerMoved(spot), testing::button(spot, true)];
            strip_frame(&ctx, before, *id, 1200.0, press);
            let mut release = vec![testing::button(spot, false)];
            release.extend(gone.then_some(egui::Event::PointerGone));
            let (act, said) = strip_frame(&ctx, after, *next, 1200.0, release);
            testing::where_(&said, LOAD_ON_INSTRUMENT);
            assert_eq!((act.export, act.load), (true, None), "gone: {gone}");
        }
    }

    #[test]
    fn a_note_says_no_instrument_has_a_folder_for_it() {
        let mut device = crate::device::Device::new(egui::Context::default());
        device.pretend_scanned(ObjectClass::Program, 7, &["Africa Split"]);
        let (held, id) = opened("Set 1.txt", b"Set 1\n".to_vec());
        let loud = action(held.get(id).unwrap(), &device.state).unwrap();
        assert_eq!(loud.tone, Tone::Idle);
        assert_eq!(loud.click, Click::Nothing);
        assert_eq!(loud.hint, "no keyboard has a folder for this note");
    }

    #[test]
    fn a_document_offers_to_load_only_the_slot_it_is_linked_to() {
        use crate::device::Device;

        let (mut workspace, mut log) = workspace();
        let at = Location { bank: 6, slot: 3 };
        let fresh = workspace.create(Fresh::Program, &mut log).unwrap();
        let bytes = workspace.get(fresh).unwrap().bytes.to_vec();
        let origin = Origin::Device {
            class: ObjectClass::Program,
            at,
        };
        let copied = workspace.ingest("Africa Split.ne5p".into(), origin, bytes, &mut log);

        let unattached = Device::new(egui::Context::default());
        assert_eq!(
            loads(workspace.get(copied).unwrap(), &unattached.state),
            None,
            "no keyboard attached"
        );

        let mut attached = Device::new(egui::Context::default());
        attached.pretend_scanned(ObjectClass::Program, 7, &["", "", "", "Africa Split"]);
        assert_eq!(
            loads(workspace.get(copied).unwrap(), &attached.state),
            None,
            "a copy with no link"
        );
        let print = workspace.get(copied).unwrap().saved_print().unwrap();
        let spot = (at, "");
        link_at(
            &mut workspace,
            &attached.state,
            copied,
            ObjectClass::Program,
            spot,
            print,
        );
        assert_eq!(
            loads(workspace.get(copied).unwrap(), &attached.state),
            Some((ObjectClass::Program, at))
        );
        assert_eq!(
            loads(workspace.get(fresh).unwrap(), &attached.state),
            None,
            "a program linked to no slot has no slot to load"
        );

        let mut edited = workspace.get(copied).unwrap().bytes.to_vec();
        *edited.last_mut().expect("a byte to move") ^= 0xff;
        workspace.replace_bytes(copied, edited, crate::workspace::Cause::User, &mut log);
        assert_eq!(
            loads(workspace.get(copied).unwrap(), &attached.state),
            Some((ObjectClass::Program, at)),
            "an edit here does not change what the slot holds"
        );
    }

    fn project_bytes() -> Vec<u8> {
        use drawbar_format::formats::nsmpproj::{NewZone, Project};
        let project = Project::new(
            "clarinet",
            &[NewZone {
                path: "low.wav".into(),
                sample_rate: 44100,
                frames: 44100,
                root_key: 48,
            }],
            0,
        )
        .unwrap();
        drawbar_format::to_bytes(&drawbar_format::Entity::SampleProject(project)).unwrap()
    }
}
