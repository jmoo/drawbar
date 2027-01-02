//! One registry body as a document: its sections, the cell each field is drawn as, and
//! the morph lens over all of them. Each [`ControlKind`] has one cell renderer, so a
//! field the library adds is drawn without a table naming it. Nothing here clamps: a
//! moved control returns the spelling `set_field` takes, and a refused value leaves the
//! file untouched with the library's message on screen.

use std::collections::{HashMap, HashSet};

use drawbar_format::fields::{ControlKind, Field, PackedOrder, Unit};
use drawbar_format::panel::{Panel, Section as Placed, Selection};
use eframe::egui;

use super::controls::{self, Ctx, Sets};
use super::keys::RADIUS;
use super::panel::{PianoLookup, PIANO_MODEL};
use crate::app;
use crate::icon::{icon, Glyph};
use crate::workspace::LocalEntity;
use crate::{drawbar_widget, knob, led, strings};

/// The two halves of the Electro 5 transpose control. See [`transpose`].
const TRANSPOSE_ENABLED: &str = "center_panel.transpose_enabled";
const TRANSPOSE: &str = "center_panel.transpose";

/// The name over a control, the edited dot beside it, and the morph dots below.
const LABEL: f32 = 9.5;
const DOT: f32 = 6.0;

/// A nested group's title, and the chip a nav row is made of.
const CARD_TITLE: f32 = 11.5;
const CHIP: f32 = 20.0;
const CHIP_TEXT: f32 = 11.0;
const COUNT_TEXT: f32 = 9.5;

/// The stepped counter for a signed offset: its square buttons, the width of the number
/// between them, and their text size.
const NUDGE: f32 = 17.0;
const COUNTER: f32 = 22.0;
const COUNTER_TEXT: f32 = 11.0;

/// The text size of the reading beside a knob, or of the caption shown in its place.
const READING: f32 = 10.0;

/// The longest legal-value list drawn as a menu for an unclassified field. A longer
/// contiguous run is drawn as a knob.
const MENU_MAX: usize = 12;

/// The performance controls a morph slot may belong to: the suffix the declaration binds
/// on, the word for it, and the letter under a control.
///
/// ⚠️ The order is the lens order and the dot order; both are read as `W · AT · P`.
const SLOTS: [(&str, &str, &str); 3] = [
    ("_wheel", "Wheel", "W"),
    ("_aftertouch", "Aftertouch", "AT"),
    ("_ctrl_pedal", "Control pedal", "P"),
];

/// What the field document keeps that is not an edit: the morph lens, the section in
/// view, the saved decode, and the paths the working copy changes.
///
/// ⚠️ An edit is never kept here. Every set lands on the working copy in the frame it is
/// made, so leaving the tab drops this state and keeps every edit.
#[derive(Default)]
pub struct State {
    /// The morph slot every morphed control is showing, or the panel's own values.
    lens: Option<usize>,
    /// How many parameters store a target under each performance control, while the
    /// Basic face last drew a body with morph slots. The Morph card reads it.
    stored: Option<[usize; SLOTS.len()]>,
    /// The section in view, and the one a nav chip asked to scroll to.
    active: Option<String>,
    jump: Option<String>,
    /// Where each section's top was painted, and the top of the region they scroll in.
    /// Read a frame later, which lets the active chip follow the scroll.
    tops: Vec<(String, f32)>,
    view_top: f32,
    /// The decode of the bytes this document was last saved as, and the paths whose
    /// value the working copy spells differently. See [`crate::fields::changed`].
    settled: Vec<Field>,
    pending: Vec<String>,
    /// The bytes `settled` and `pending` were read from.
    read: Option<(u64, u64, Option<u32>)>,
}

impl State {
    /// Decode the saved and working bytes again if either changed since the last call.
    ///
    /// ⚠️ Both decodes walk the whole body, so they run when the bytes change and not per
    /// frame. A Stage 4 body declares hundreds of fields.
    pub fn follow(&mut self, entity: &LocalEntity) {
        let read = (entity.id, entity.stamp, entity.saved.crc32());
        if self.read == Some(read) {
            return;
        }
        self.read = Some(read);
        self.settled = crate::fields::decoded(entity.saved.bytes()).unwrap_or_default();
        self.pending = crate::fields::changed(entity.saved.bytes(), &entity.bytes);
    }

    /// The paths the working copy spells differently from the saved bytes.
    pub fn pending(&self) -> &[String] {
        &self.pending
    }

    /// The saved bytes' fields, which the Advanced table reads its raw values from.
    pub fn settled(&self) -> &[Field] {
        &self.settled
    }

    /// Record what the Morph card shows: `doc` is the body the Basic face is drawing, or
    /// `None` while no Basic face draws one. True when that differs from what it showed.
    pub fn publish(&mut self, doc: Option<&Doc<'_>>) -> bool {
        let stored = doc
            .filter(|doc| doc.slots > 0)
            .map(|doc| std::array::from_fn(|slot| stored_targets(doc, slot)));
        std::mem::replace(&mut self.stored, stored) != stored
    }

    /// Whether the Basic face last drew a body with morph slots.
    pub fn morphed(&self) -> bool {
        self.stored.is_some()
    }

    /// Turn the lens on as the Morph card would, for a test that cannot click it.
    #[cfg(test)]
    pub(super) fn pretend_lens(&mut self, slot: usize) {
        self.lens = Some(slot);
    }
}

/// Where a body's sections come from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    /// The library's own layout for this body.
    Authored { exhaustive: bool },
    /// The app's menu order, for the settings body, which the library has no layout for.
    Menus,
    /// The registry's path prefixes, for a body with no layout.
    Flat,
}

/// One registry body, divided the way it will be drawn.
pub struct Doc<'a> {
    sections: Vec<Sect<'a>>,
    /// How many registered fields no group places. Only the Advanced table lists them.
    unplaced: usize,
    shape: Shape,
    /// Every field a section draws, so the Advanced table can flag the rest.
    shown: HashSet<&'a str>,
    /// The selectors that pick between stored alternatives. Each heads the cards it
    /// picks between, so none is also drawn as a cell.
    picks: HashSet<&'a str>,
    /// Each parameter's morph slots, by the parameter's path.
    morphs: HashMap<&'a str, [Option<&'a Field>; SLOTS.len()]>,
    fields: usize,
    slots: usize,
}

/// One section of the document, and the cards under it.
struct Sect<'a> {
    /// The id a nav chip scrolls to, unique even when two sections share a title.
    key: String,
    title: String,
    fields: Vec<&'a Field>,
    cards: Vec<Card<'a>>,
    count: usize,
}

impl<'a> Sect<'a> {
    /// Every field the section draws, its cards included.
    fn every(&self) -> impl Iterator<Item = &'a Field> + '_ {
        self.fields
            .iter()
            .chain(self.cards.iter().flat_map(|card| &card.fields))
            .copied()
    }
}

/// A group under a section.
struct Card<'a> {
    title: String,
    fields: Vec<&'a Field>,
    /// The selection that makes this stored alternative the one that plays.
    pick: Option<&'a Selection>,
    selected: bool,
}

/// A parameter and the performance controls that morph it.
struct Part<'a> {
    field: &'a Field,
    morphs: [Option<&'a Field>; SLOTS.len()],
}

/// What one cell of a section shows.
enum Cell<'a> {
    One(Part<'a>),
    /// Nine single-bar drawbar fields, ranked 1..=9 under one prefix, as one register.
    Register(Vec<Part<'a>>),
    /// The Electro 5 transpose lamp and amount, which make sense only together.
    Transpose,
}

/// The document a decoded body is drawn as.
pub fn of<'a>(decoded: &drawbar_format::Entity, fields: &'a [Field]) -> Doc<'a> {
    let (mut sections, unplaced, shape) = match drawbar_format::panel::of(decoded) {
        Some(layout) => authored(layout, fields),
        None if crate::fields::is_electro5_settings(decoded) => (menus(fields), 0, Shape::Menus),
        None => (flat(fields), 0, Shape::Flat),
    };
    let morphs = slots_of(fields);
    for section in &mut sections {
        section.count = count(section, &morphs);
    }
    let mut shown: HashSet<&str> = sections
        .iter()
        .flat_map(Sect::every)
        .map(|field| field.path.as_str())
        .collect();
    let lensed = lensed(&morphs, &shown);
    shown.extend(lensed);
    let picks = sections
        .iter()
        .flat_map(|section| &section.cards)
        .filter_map(|card| card.pick.map(|selection| selection.field))
        .collect();
    Doc {
        sections,
        unplaced,
        shape,
        shown,
        picks,
        morphs,
        fields: fields.len(),
        slots: fields
            .iter()
            .filter(|field| matches!(field.spec.control, ControlKind::Morph { .. }))
            .count(),
    }
}

impl Doc<'_> {
    /// Whether the Basic face draws this path, counting the morph slots a lens shows
    /// under their parameter's control.
    pub fn shows(&self, path: &str) -> bool {
        self.shown.contains(path)
    }
}

/// Each parameter's three morph slots. A slot's parameter comes from its declaration,
/// not from its name.
///
/// ⚠️ Built through an index instead of a search per slot: a Stage body declares
/// hundreds of slots, and this runs every frame.
fn slots_of(fields: &[Field]) -> HashMap<&str, [Option<&Field>; SLOTS.len()]> {
    let at: HashMap<&str, &Field> = fields
        .iter()
        .map(|field| (field.path.as_str(), field))
        .collect();
    let mut out: HashMap<&str, [Option<&Field>; SLOTS.len()]> = HashMap::new();
    for slot in fields {
        let Some(parent) = slot.spec.morph_parent() else {
            continue;
        };
        let Some(parent) = at.get(parent.as_str()) else {
            continue;
        };
        let Some(which) = which_slot(&slot.path) else {
            continue;
        };
        out.entry(parent.path.as_str()).or_default()[which] = Some(slot);
    }
    out
}

/// Which performance control a slot belongs to, from the suffix the declaration binds on.
fn which_slot(path: &str) -> Option<usize> {
    let leaf = path.rsplit('.').next().unwrap_or(path);
    SLOTS
        .iter()
        .position(|(suffix, _, _)| leaf.ends_with(suffix))
}

/// The sections of a body the library lays out, how many fields no group placed, and
/// the shape. A group the instrument is not using is folded away.
fn authored<'a>(layout: &'a Panel, fields: &'a [Field]) -> (Vec<Sect<'a>>, usize, Shape) {
    let resolved = layout.resolve(fields);
    let mut sections = Vec::new();
    for (nth, placed) in resolved.sections.iter().enumerate() {
        if !placed.relevant {
            continue;
        }
        let mut cards = Vec::new();
        hoist(&placed.groups, None, fields, &mut cards);
        sections.push(Sect {
            key: format!("s{nth}"),
            title: placed.group.title.to_string(),
            fields: placed.fields.clone(),
            cards,
            count: 0,
        });
    }
    (
        sections,
        resolved.leftovers.len(),
        Shape::Authored {
            exhaustive: layout.exhaustive,
        },
    )
}

/// The groups under a section, with the third level flattened onto the second.
///
/// Nesting has no depth limit, and a card three levels deep reads as mere indentation,
/// so a grandchild becomes a sibling titled `Parent · Child`.
fn hoist<'a>(
    groups: &[Placed<'a>],
    under: Option<&str>,
    fields: &'a [Field],
    into: &mut Vec<Card<'a>>,
) {
    for group in groups {
        if !group.relevant {
            continue;
        }
        let title = match under {
            Some(parent) => format!("{parent} · {}", group.group.title),
            None => group.group.title.to_string(),
        };
        let pick = group.group.selected_by.as_ref();
        into.push(Card {
            title: title.clone(),
            fields: group.fields.clone(),
            pick,
            selected: pick.is_some_and(|selection| selection.selected(fields)),
        });
        hoist(&group.groups, Some(&title), fields, into);
    }
}

/// The settings body, in the order of the instrument's menus. A field no menu names is
/// left to the Advanced table.
///
/// ⚠️ The library has no layout for the settings body, so the sections come from this
/// app's table in `strings::FIELDS`.
fn menus(fields: &[Field]) -> Vec<Sect<'_>> {
    strings::SETTINGS_SECTIONS
        .iter()
        .enumerate()
        .filter_map(|(nth, section)| {
            let rows: Vec<&Field> = fields
                .iter()
                .filter(|field| strings::section(&field.path) == Some(*section))
                .collect();
            (!rows.is_empty()).then(|| plain_sect(format!("m{nth}"), section.title(), rows))
        })
        .collect()
}

/// Any other registry-backed body, sectioned by path prefix. Nothing here knows how that
/// instrument's panel is divided, but the registry groups fields that belong together.
fn flat(fields: &[Field]) -> Vec<Sect<'_>> {
    prefixes(fields)
        .into_iter()
        .enumerate()
        .map(|(nth, group)| plain_sect(format!("f{nth}"), &group.title, group.rows))
        .collect()
}

fn plain_sect<'a>(key: String, title: &str, rows: Vec<&'a Field>) -> Sect<'a> {
    Sect {
        key,
        title: title.to_string(),
        fields: rows,
        cards: Vec::new(),
        count: 0,
    }
}

/// One titled run of a field list.
struct Group<'a> {
    /// The path prefix these fields share, which identifies the group; titles can repeat.
    key: String,
    title: String,
    rows: Vec<&'a Field>,
}

/// The sections a field list falls into.
///
/// A nested body's fields share a dotted prefix, which is the registry's own division.
/// The enclosing body's fields can sit on both sides of a nested body, so a prefix that
/// recurs later joins the group it started. A prefix with too many fields to read in
/// one run is divided again on the leading word of each field's name, where the Stage
/// bodies spell their sections (`slot_a.piano_volume`). A word that recurs later joins
/// the group it started in the same way.
fn prefixes(fields: &[Field]) -> Vec<Group<'_>> {
    let mut out: Vec<Group> = Vec::new();
    for field in fields {
        let prefix = field.path.rsplit_once('.').map_or("", |(head, _)| head);
        match out.iter_mut().find(|group| group.key == prefix) {
            Some(group) => group.rows.push(field),
            None => out.push(Group {
                key: prefix.to_string(),
                title: match prefix.is_empty() {
                    true => strings::UNPREFIXED.to_string(),
                    false => strings::title(prefix),
                },
                rows: vec![field],
            }),
        }
    }
    out.into_iter().flat_map(divide).collect()
}

/// How many fields a section may hold before it is divided again on each field's leading
/// word.
const SPLIT_ABOVE: usize = 128;

fn divide(group: Group<'_>) -> Vec<Group<'_>> {
    if group.rows.len() <= SPLIT_ABOVE {
        return vec![group];
    }
    let mut out: Vec<Group> = Vec::new();
    for field in group.rows {
        let leaf = field.path.rsplit('.').next().unwrap_or(&field.path);
        let word = leaf.split('_').next().unwrap_or(leaf);
        let key = format!("{}.{word}", group.key);
        match out.iter().position(|part| part.key == key) {
            Some(at) => out[at].rows.push(field),
            None => out.push(Group {
                title: match group.key.is_empty() {
                    true => strings::title(word),
                    false => format!("{} — {word}", group.title),
                },
                key,
                rows: vec![field],
            }),
        }
    }
    out
}

/// How many registry fields a section covers: the fields it draws and their morph slots.
fn count(section: &Sect<'_>, morphs: &HashMap<&str, [Option<&Field>; SLOTS.len()]>) -> usize {
    section
        .every()
        .map(|field| {
            1 + morphs
                .get(field.path.as_str())
                .map_or(0, |slots| slots.iter().flatten().count())
        })
        .sum()
}

/// The morph slots of the drawn parameters.
///
/// ⚠️ No section lists a slot as its own field; the library's layout leaves it to the
/// parameter it moves. The face that draws a parameter therefore draws its slots, under
/// the lens.
fn lensed<'a>(
    morphs: &HashMap<&'a str, [Option<&'a Field>; SLOTS.len()]>,
    shown: &HashSet<&'a str>,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    for (parent, slots) in morphs {
        if shown.contains(parent) {
            out.extend(
                slots
                    .iter()
                    .copied()
                    .flatten()
                    .map(|slot| slot.path.as_str()),
            );
        }
    }
    out
}

/// The row above the scroll region: one chip per section.
pub fn nav(ui: &mut egui::Ui, state: &mut State, doc: &Doc<'_>) {
    if doc.sections.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
        for section in &doc.sections {
            let active = state.active.as_deref() == Some(section.key.as_str());
            if chip(ui, &section.title, &section.count.to_string(), active).clicked() {
                state.jump = Some(section.key.clone());
            }
        }
    });
}

/// The Morph card's chips: the panel's own values, then each performance control with how
/// many parameters store a target under it.
pub fn lens(ui: &mut egui::Ui, state: &mut State) {
    let Some(stored) = state.stored else { return };
    let lenses = std::iter::once((None, "Panel", String::new())).chain(
        SLOTS
            .iter()
            .zip(stored)
            .enumerate()
            .map(|(nth, ((_, word, _), count))| (Some(nth), *word, count.to_string())),
    );
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
        for (lens, word, count) in lenses {
            if chip(ui, word, &count, state.lens == lens).clicked() {
                state.lens = lens;
            }
        }
    });
}

/// How many parameters have a target stored under one performance control.
fn stored_targets(doc: &Doc<'_>, slot: usize) -> usize {
    doc.morphs
        .values()
        .filter(|slots| slots[slot].is_some_and(|field| !is_neutral(field)))
        .count()
}

/// A nav or lens chip: its title, then a count when there is one.
fn chip(ui: &mut egui::Ui, title: &str, count: &str, active: bool) -> egui::Response {
    let visuals = ui.visuals();
    let ink = match active {
        true => visuals.text_color(),
        false => visuals.weak_text_color(),
    };
    let word = ui.painter().layout_no_wrap(
        title.to_string(),
        egui::FontId::proportional(CHIP_TEXT),
        ink,
    );
    let tail = (!count.is_empty()).then(|| {
        ui.painter().layout_no_wrap(
            count.to_string(),
            egui::FontId::monospace(COUNT_TEXT),
            match active {
                true => app::accent(visuals),
                false => app::caption(visuals),
            },
        )
    });
    let width = 16.0 + word.size().x + tail.as_ref().map_or(0.0, |laid| 5.0 + laid.size().x);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, CHIP), egui::Sense::click());
    let visuals = ui.visuals();
    let painter = ui.painter();
    if active || response.hovered() {
        let fill = match active {
            true => visuals.widgets.active.weak_bg_fill,
            false => visuals.widgets.hovered.weak_bg_fill,
        };
        painter.rect_filled(rect, RADIUS, fill);
    }
    let x = rect.left() + 8.0;
    let tail_x = x + word.size().x + 5.0;
    painter.galley(
        egui::pos2(x, rect.center().y - word.size().y / 2.0),
        word,
        ink,
    );
    if let Some(tail) = tail {
        painter.galley(
            egui::pos2(tail_x, rect.center().y - tail.size().y / 2.0),
            tail,
            ink,
        );
    }
    response
}

/// Draw the whole document.
pub fn body(
    ui: &mut egui::Ui,
    ctx: &Ctx,
    state: &mut State,
    doc: &Doc<'_>,
    piano: &mut PianoLookup,
    sets: &mut Sets,
) {
    state.view_top = ui.clip_rect().top();
    let mut tops = Vec::with_capacity(doc.sections.len());
    if state.lens.is_some() {
        banner(ui, state);
    }
    for section in &doc.sections {
        let top = ui.cursor().top();
        if state.jump.as_deref() == Some(section.key.as_str()) {
            ui.scroll_to_rect(
                egui::Rect::from_min_size(ui.cursor().min, egui::vec2(1.0, 1.0)),
                Some(egui::Align::TOP),
            );
        }
        tops.push((section.key.clone(), top));
        drew(ui, ctx, state, doc, section, piano, sets);
        ui.add_space(6.0);
        ui.separator();
    }
    state.jump = None;
    state.tops = tops;
    state.active = active(state);
}

/// The last section whose top is above the scroll region's top.
fn active(state: &State) -> Option<String> {
    state
        .tops
        .iter()
        .rfind(|(_, top)| *top <= state.view_top + 1.0)
        .or_else(|| state.tops.first())
        .map(|(key, _)| key.clone())
}

/// The banner that says the screen shows morph targets instead of panel values.
fn banner(ui: &mut egui::Ui, state: &mut State) {
    let Some(slot) = state.lens else { return };
    let visuals = ui.visuals().clone();
    let drawn = egui::Frame::new()
        .fill(visuals.window_fill)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                icon(ui, Glyph::ScanEye, 13.0, app::accent(&visuals));
                ui.label(
                    egui::RichText::new(format!(
                        "Showing {} targets. A lit outline marks a control with a morph \
                         stored, a gray one is neutral, and editing here writes the morph \
                         slot, not the panel value.",
                        SLOTS[slot].1.to_lowercase()
                    ))
                    .font(egui::FontId::proportional(CHIP_TEXT))
                    .color(visuals.text_color()),
                );
                if ui
                    .small_button("Back to the panel")
                    .on_hover_text("the values the instrument holds with nothing moving")
                    .clicked()
                {
                    state.lens = None;
                }
            });
        });
    let rule = egui::Stroke::new(1.0_f32, app::accent(&visuals));
    let rect = drawn.response.rect;
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, rule);
}

/// One section: its controls, the cards under it, and the stored alternatives side by
/// side.
fn drew(
    ui: &mut egui::Ui,
    ctx: &Ctx,
    state: &State,
    doc: &Doc<'_>,
    section: &Sect<'_>,
    piano: &mut PianoLookup,
    sets: &mut Sets,
) {
    controls::heading(ui, &section.title, "", None);
    if section.fields.iter().any(|field| field.path == PIANO_MODEL) {
        piano.ui(ui);
    }
    cells(ui, ctx, state, doc, &section.fields, piano, sets);

    let alternatives: Vec<(&Card, &Selection)> = section
        .cards
        .iter()
        .filter_map(|card| Some((card, card.pick?)))
        .collect();
    for card in section.cards.iter().filter(|card| card.pick.is_none()) {
        egui::Frame::new()
            .fill(ui.visuals().window_fill)
            .stroke(egui::Stroke::new(
                1.0_f32,
                ui.visuals().widgets.noninteractive.bg_stroke.color,
            ))
            .corner_radius(RADIUS)
            .inner_margin(egui::Margin::same(8))
            .outer_margin(egui::Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 24.0);
                card_title(ui, &card.title, None);
                cells(ui, ctx, state, doc, &card.fields, piano, sets);
            });
    }
    if !alternatives.is_empty() {
        side_by_side(ui, ctx, state, doc, &alternatives, piano, sets);
    }
}

/// The stored alternatives, side by side: one is playing and the others are kept.
///
/// ⚠️ All stay on screen. The selector that picks between them heads each card, so
/// drawing only the one in use would hide the switch to the others.
fn side_by_side(
    ui: &mut egui::Ui,
    ctx: &Ctx,
    state: &State,
    doc: &Doc<'_>,
    alternatives: &[(&Card<'_>, &Selection)],
    piano: &mut PianoLookup,
    sets: &mut Sets,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
        for (alternative, selection) in alternatives {
            let stroke = match alternative.selected {
                true => app::accent(ui.visuals()),
                false => ui.visuals().widgets.noninteractive.bg_stroke.color,
            };
            let mut picked = false;
            let card = egui::Frame::new()
                .fill(ui.visuals().window_fill)
                .stroke(egui::Stroke::new(1.0_f32, stroke))
                .corner_radius(RADIUS)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    // The cards sit side by side, so each stacks its heading over its
                    // controls instead of inheriting the row's layout.
                    ui.vertical(|ui| {
                        picked |= card_title(ui, &alternative.title, Some(alternative.selected));
                        if !alternative.selected {
                            ui.set_opacity(0.45);
                        }
                        cells(ui, ctx, state, doc, &alternative.fields, piano, sets);
                    });
                });
            picked |= clicked_in(ui, card.response.rect);
            if picked && !alternative.selected {
                sets.push((selection.field.to_string(), selection.value.to_string()));
            }
        }
    });
}

/// Whether a click landed anywhere in `card`, whichever of its controls took it.
///
/// ⚠️ The click is read from the pointer, not claimed by a widget: a card-sized widget
/// over the controls would swallow every drawbar click, and one under them would see only
/// the clicks that missed. Pulling a drawbar of the stored registration counts as a click
/// on its card, and selects it.
fn clicked_in(ui: &egui::Ui, card: egui::Rect) -> bool {
    ui.rect_contains_pointer(card) && ui.input(|input| input.pointer.primary_clicked())
}

/// A card's heading. With `playing` it is also the selector; returns whether it was
/// clicked.
fn card_title(ui: &mut egui::Ui, title: &str, playing: Option<bool>) -> bool {
    let visuals = ui.visuals().clone();
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(playing) = playing {
            let lit = match playing {
                true => app::accent(&visuals),
                false => app::unlit(&visuals),
            };
            clicked |= app::dot(ui, lit, 8.0).clicked();
        }
        clicked |= ui
            .add(
                egui::Label::new(
                    egui::RichText::new(title)
                        .font(egui::FontId::new(CARD_TITLE, app::bold()))
                        .color(visuals.text_color()),
                )
                .sense(match playing.is_some() {
                    true => egui::Sense::click(),
                    false => egui::Sense::hover(),
                }),
            )
            .clicked();
        match playing {
            Some(true) => {
                ui.label(
                    egui::RichText::new("playing")
                        .font(egui::FontId::proportional(READING))
                        .color(app::good(&visuals)),
                );
            }
            Some(false) => {
                clicked |= ui
                    .add(
                        egui::Label::new(
                            egui::RichText::new("select")
                                .font(egui::FontId::proportional(READING))
                                .color(app::caption(&visuals)),
                        )
                        .sense(egui::Sense::click()),
                    )
                    .on_hover_text("the other stays stored; it is just not playing")
                    .clicked();
            }
            None => {}
        }
    });
    ui.add_space(4.0);
    clicked
}

/// A run of fields as cells, wrapping where the window is narrow.
fn cells(
    ui: &mut egui::Ui,
    ctx: &Ctx,
    state: &State,
    doc: &Doc<'_>,
    rows: &[&Field],
    piano: &mut PianoLookup,
    sets: &mut Sets,
) {
    let built = clustered(rows, doc);
    if built.is_empty() {
        return;
    }
    let row = egui::Layout::left_to_right(egui::Align::TOP).with_main_wrap(true);
    ui.with_layout(row, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(14.0, 10.0);
        for cell in &built {
            match cell {
                Cell::One(part) => one(ui, ctx, state, part, rows, piano, sets),
                Cell::Register(bars) => register(ui, ctx, state, bars, sets),
                Cell::Transpose => transpose(ui, ctx, state, rows, sets),
            }
        }
    });
}

/// The cells a run of fields becomes: morph slots folded onto the parameters they move,
/// drawbar runs merged into registers, and the transpose pair as one control.
fn clustered<'a>(rows: &[&'a Field], doc: &Doc<'a>) -> Vec<Cell<'a>> {
    let mut parts: Vec<Part<'a>> = Vec::new();
    let mut transposed = false;
    for field in rows {
        // ⚠️ The selector that picks one of several stored alternatives heads each
        // alternative's card. Drawn here too, it would be two controls for one switch.
        if doc.picks.contains(field.path.as_str()) {
            continue;
        }
        if field.path == TRANSPOSE_ENABLED || field.path == TRANSPOSE {
            transposed = true;
            continue;
        }
        // A slot whose parameter is in this body is drawn with that parameter. A slot
        // with no parameter here gets its own cell so it does not disappear.
        if field
            .spec
            .morph_parent()
            .is_some_and(|parent| doc.morphs.contains_key(parent.as_str()))
        {
            continue;
        }
        parts.push(Part {
            field,
            morphs: doc
                .morphs
                .get(field.path.as_str())
                .copied()
                .unwrap_or_default(),
        });
    }
    let mut out = merged(parts);
    if transposed {
        out.push(Cell::Transpose);
    }
    out
}

/// Nine single-bar drawbar fields under one prefix, ranked 1..=9 in order, as one
/// register.
///
/// ⚠️ Branch on the kind's bar count, never on the width: the Electro 5 packs a whole
/// registration into one field and the Stage bodies give each bar its own.
fn merged(parts: Vec<Part<'_>>) -> Vec<Cell<'_>> {
    let mut out: Vec<Cell> = Vec::new();
    let mut run: Vec<Part> = Vec::new();
    for part in parts {
        if !fitting(&run, part.field) {
            out.extend(run.drain(..).map(Cell::One));
        }
        match fitting(&run, part.field) {
            true => run.push(part),
            false => out.push(Cell::One(part)),
        }
        if run.len() == drawbar_widget::BARS {
            out.push(Cell::Register(std::mem::take(&mut run)));
        }
    }
    out.extend(run.into_iter().map(Cell::One));
    out
}

/// Whether a bar continues the register the run started.
fn fitting(run: &[Part<'_>], field: &Field) -> bool {
    let Some((stem, rank)) = ranked(field) else {
        return false;
    };
    usize::from(rank) == run.len() + 1
        && run
            .first()
            .and_then(|first| ranked(first.field))
            .is_none_or(|(opened, _)| opened == stem)
}

/// A single-bar drawbar's register prefix and its one-based place in it, or `None` for
/// anything the widget cannot place.
fn ranked(field: &Field) -> Option<(&str, u8)> {
    let ControlKind::Drawbar {
        bars: 1,
        rank: Some(rank),
        ..
    } = field.spec.control
    else {
        return None;
    };
    if !(1..=drawbar_widget::BARS as u8).contains(&rank) {
        return None;
    }
    let (stem, _) = field.path.rsplit_once('_')?;
    Some((stem, rank))
}

/// The morph slot a lens shows under a parameter's control, or `None` when the lens is
/// off or the parameter has no slot for it.
///
/// ⚠️ The cell writes this field as well as reading it: an edit made under a lens goes
/// to the morph slot, never to the panel value.
fn shown<'a>(part: &Part<'a>, lens: Option<usize>) -> Option<&'a Field> {
    lens.and_then(|slot| part.morphs[slot])
}

/// One parameter as a cell: its name, the control under it, and the morph handles under
/// that.
fn one(
    ui: &mut egui::Ui,
    ctx: &Ctx,
    state: &State,
    part: &Part<'_>,
    rows: &[&Field],
    piano: &mut PianoLookup,
    sets: &mut Sets,
) {
    let lensed = shown(part, state.lens);
    let drawn = lensed.unwrap_or(part.field);
    let dim = state.lens.is_some() && lensed.is_none();
    let legal = ctx.legal(drawn);

    if lensed.is_none() && part.field.path == PIANO_MODEL && piano.model_cell(ui, part.field, sets)
    {
        return;
    }
    let named = piano.names(drawn);

    let span = width(drawn, &legal);
    let drawn_at = ui
        .allocate_ui(egui::vec2(span, 0.0), |ui| {
            if dim {
                ui.set_opacity(0.45);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                // The name is the parameter's; the dot is the slot the cell writes.
                caption(ui, part.field, state.pending.contains(&drawn.path));
                if let Some(value) = control(ui, drawn, &legal, rows, named) {
                    sets.push((drawn.path.clone(), value));
                }
                if state.lens.is_none() {
                    dots(ui, &part.morphs);
                }
            });
        })
        .response;
    if let Some(slot) = lensed {
        outline(ui, drawn_at.rect, is_neutral(slot));
    }
}

/// The lit or gray ring around a control the lens shows a target for.
fn outline(ui: &egui::Ui, rect: egui::Rect, neutral: bool) {
    let ink = match neutral {
        true => app::unlit(ui.visuals()),
        false => app::accent(ui.visuals()),
    };
    ui.painter().rect_stroke(
        rect.expand(2.0),
        RADIUS,
        egui::Stroke::new(1.0_f32, ink),
        egui::StrokeKind::Inside,
    );
}

/// The name over a control, with its path under the pointer.
fn caption(ui: &mut egui::Ui, field: &Field, edited: bool) {
    named_caption(ui, &field.path, edited, note(field));
}

/// The same caption for a bare path, used by the register that draws nine fields.
fn named_caption(ui: &mut egui::Ui, path: &str, edited: bool, note: &str) {
    let quiet = app::caption(ui.visuals());
    let response = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add(egui::Label::new(
                egui::RichText::new(strings::label(path).to_uppercase())
                    .font(egui::FontId::proportional(LABEL))
                    .color(quiet),
            ));
            // The dot keeps its place while it is not lit, so an edit moves no cell.
            let ink = match edited {
                true => app::warn(ui.visuals()),
                false => egui::Color32::TRANSPARENT,
            };
            app::dot(ui, ink, DOT);
        })
        .response;
    let hint = match note {
        "" => path.to_string(),
        note => format!("{path} · {note}"),
    };
    response.on_hover_text(hint);
}

/// A note on the encoding for a control's tooltip, or an empty string.
///
/// Each note is a fact about the encoding, not a description of the widget.
fn note(field: &Field) -> &'static str {
    match field.spec.control {
        // A slot that stores its sign has an exact center.
        ControlKind::Bipolar(_)
            if (field.spec.legal)()
                .iter()
                .any(|value| value.starts_with('-')) =>
        {
            ""
        }
        // Inferred from specimens; not confirmed on hardware.
        ControlKind::Bipolar(_) => "center is inferred: accurate at the ends, approximate between",
        // Inferred from specimens; not confirmed on hardware.
        ControlKind::Pattern { .. } => "step order inferred",
        ControlKind::Drawbar { .. } => "rank is a position, not a pitch",
        // Inferred from specimens; not confirmed on hardware.
        ControlKind::Morph { .. } => "a morph slot with no parameter beside it",
        _ => "",
    }
}

/// The three performance controls under a morphed parameter.
fn dots(ui: &mut egui::Ui, morphs: &[Option<&Field>; SLOTS.len()]) {
    if morphs.iter().all(Option::is_none) {
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (nth, (_, word, short)) in SLOTS.iter().enumerate() {
            let Some(slot) = morphs[nth] else { continue };
            let lit = !is_neutral(slot);
            let ink = match lit {
                true => app::accent(ui.visuals()),
                false => app::unlit(ui.visuals()),
            };
            let hint = match lit {
                true => format!("{word} → {}", slot.value),
                false => format!("{word} — neutral"),
            };
            app::dot(ui, ink, DOT).on_hover_text(hint.clone());
            ui.label(
                egui::RichText::new(*short)
                    .font(egui::FontId::proportional(COUNT_TEXT))
                    .color(app::caption(ui.visuals())),
            )
            .on_hover_text(hint);
            ui.add_space(2.0);
        }
    });
}

/// Whether a morph slot leaves its parameter alone.
fn is_neutral(slot: &Field) -> bool {
    crate::fields::number(&slot.value) == slot.spec.resting
}

/// The width of a cell, set by the control it holds.
fn width(field: &Field, legal: &[String]) -> f32 {
    const PICKER: f32 = 156.0;
    match field.spec.control {
        ControlKind::Toggle => 84.0,
        ControlKind::Selector => PICKER,
        ControlKind::Drawbar { bars: 1, .. } => 44.0,
        ControlKind::Drawbar { .. } => 220.0,
        ControlKind::Pattern { steps, .. } => (f32::from(steps) * 13.0).max(110.0),
        ControlKind::Reference(_) => 176.0,
        _ if legal.is_empty() => 168.0,
        _ if dialed(field, legal).is_none() => PICKER,
        ControlKind::Shift(_) => 100.0,
        ControlKind::Knob(_) | ControlKind::Bipolar(_) => 78.0,
        ControlKind::Morph { .. } | ControlKind::Number => match legal.len() <= MENU_MAX {
            true => PICKER,
            false => 78.0,
        },
    }
}

/// The control alone, without its name. Returns the spelling `set_field` takes when it
/// has been moved.
///
/// ⚠️ Exhaustive over [`ControlKind`], so a kind the library adds fails to compile here
/// until it has a widget.
fn control(
    ui: &mut egui::Ui,
    field: &Field,
    legal: &[String],
    rows: &[&Field],
    named: Option<&str>,
) -> Option<String> {
    match field.spec.control {
        ControlKind::Reference(library) => reference(ui, field, library, named),
        _ if field.spec.read_only.is_some() => stated(ui, field),
        ControlKind::Drawbar { bars: 1, rank, .. } => bar(ui, field, rank),
        ControlKind::Drawbar { order, .. } => packed(ui, field, order),
        ControlKind::Pattern {
            steps,
            bits_per_step,
            order,
        } => pattern(ui, field, steps, bits_per_step, order),
        // A field too wide to enumerate lists no legal values, so its stored bits are the
        // only spelling.
        _ if legal.is_empty() => wide(ui, field),
        ControlKind::Toggle => toggle(ui, field, legal),
        ControlKind::Selector => selector(ui, field, legal),
        ControlKind::Knob(unit) => turned(ui, field, legal, unit, None, rows),
        ControlKind::Bipolar(unit) => turned(ui, field, legal, unit, center(field, legal), rows),
        ControlKind::Shift(unit) => shift(ui, field, legal, unit),
        ControlKind::Morph { .. } | ControlKind::Number => plain(ui, field, legal),
    }
}

/// The value of a field that takes none, beside the eye that marks it read-only.
fn stated(ui: &mut egui::Ui, field: &Field) -> Option<String> {
    let drawn = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        icon(ui, Glyph::Eye, 11.0, app::caption(ui.visuals()));
        ui.label(egui::RichText::new(&field.value).font(egui::FontId::monospace(11.0)));
    });
    if let Some(why) = field.spec.read_only {
        drawn.response.on_hover_text(format!("read only: {why}"));
    }
    None
}

/// A lamp and the word for its state.
///
/// The two states may have names other than `true` and `false`; the value written back
/// is whichever of the two the field lists.
fn toggle(ui: &mut egui::Ui, field: &Field, legal: &[String]) -> Option<String> {
    let named = match legal {
        [off, on] if off != "false" || on != "true" => Some((off.as_str(), on.as_str())),
        _ => None,
    };
    let (off, on) = named.unwrap_or(("off", "on"));
    let lit = match named {
        Some((_, on)) => field.value == on,
        None => field.value == "true",
    };
    let word = match lit {
        true => on,
        false => off,
    };
    let want = led::ui(ui, lit, word)?;
    Some(match named {
        Some((off, on)) => match want {
            true => on.to_string(),
            false => off.to_string(),
        },
        None => want.to_string(),
    })
}

/// A named-value picker over every position the field lists.
///
/// ⚠️ A position the library could not name is offered as `unknown (n)` and flagged, not
/// hidden: real files hold them, and that spelling is the only way to put one back.
fn selector(ui: &mut egui::Ui, field: &Field, legal: &[String]) -> Option<String> {
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if strings::unrecognized(&field.value).is_some() {
            icon(ui, Glyph::CircleHelp, 11.0, app::warn(ui.visuals()))
                .on_hover_text("drawbar has no name for this stored value");
        }
        egui::ComboBox::from_id_salt(&field.path)
            .selected_text(
                egui::RichText::new(strings::value_label(&field.path, &field.value))
                    .text_style(egui::TextStyle::Small),
            )
            .width(ui.available_width().min(128.0))
            .show_ui(ui, |ui| {
                for value in offered(&field.path, legal, &field.value) {
                    let word = strings::value_label(&field.path, &value);
                    if ui.selectable_label(value == field.value, word).clicked() {
                        picked = Some(value);
                    }
                }
            });
    });
    picked.filter(|value| *value != field.value)
}

/// The values a picker offers.
fn offered(path: &str, legal: &[String], current: &str) -> Vec<String> {
    let mut out: Vec<String> = legal
        .iter()
        .filter(|value| offerable(path, value))
        .cloned()
        .collect();
    if !out.iter().any(|value| value == current) {
        out.push(current.to_string());
    }
    out
}

/// Whether a value is one a player would pick.
///
/// `Routing::Unknown` is a named variant, not an unrecognized position, but older
/// firmware used it for off and it presents as off. Two entries that both mean off are
/// not offered together.
/// Confirmed on hardware.
fn offerable(path: &str, value: &str) -> bool {
    !(value == "Unknown"
        && matches!(
            path,
            "effects_panel.fx1" | "effects_panel.fx2" | "effects_panel.fx3" | "effects_panel.fx4"
        ))
}

/// A knob, and beside it whatever reading the unit supports.
///
/// ⚠️ A unit is a label, not a promise of conversion. Where the panel's curve is not
/// published, the knob prints the stored byte and the caption names the scale.
fn turned(
    ui: &mut egui::Ui,
    field: &Field,
    legal: &[String],
    unit: Unit,
    center: Option<i64>,
    rows: &[&Field],
) -> Option<String> {
    let Some((value, min, max)) = dialed(field, legal) else {
        return plain(ui, field, legal);
    };
    let mut moved = None;
    // The panel reading goes beside the dial and the stored number under it: the first
    // is what the user sets, the second what the file holds.
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let dial = ui
            .scope(|ui| moved = knob::ui(ui, &field.path, value, min, max))
            .response;
        if let Some(center) = center {
            knob::mark(ui, dial.rect, knob::fraction(center, min, max));
        }
        // What was typed may not be a number, and the field refuses it later; until
        // then the reading shows the value the file holds.
        let shown = moved
            .as_deref()
            .and_then(|spelled| spelled.parse().ok())
            .unwrap_or(value);
        match reading(unit, center, shown, min, max) {
            Some(text) => {
                ui.label(
                    egui::RichText::new(text)
                        .font(egui::FontId::monospace(READING))
                        .color(ui.visuals().text_color()),
                );
            }
            None => {
                if let Some(word) = scale(unit) {
                    let hint = clocked(field, rows);
                    let drawn = ui.label(
                        egui::RichText::new(word)
                            .font(egui::FontId::proportional(READING))
                            .color(app::warn(ui.visuals())),
                    );
                    match hint {
                        Some(sibling) => drawn.on_hover_text(sibling),
                        None => drawn.on_hover_text(
                            "the panel's curve for this unit is not published, so the stored \
                             value is shown",
                        ),
                    };
                }
            }
        }
    });
    moved
}

/// The number a centered field holds at its center, or `None` for any other field.
fn center(field: &Field, legal: &[String]) -> Option<i64> {
    let ControlKind::Bipolar(_) = field.spec.control else {
        return None;
    };
    // `legal` is in stored order, and a field that stores its sign spells another number.
    let resting = usize::try_from(field.spec.resting?).ok()?;
    legal.get(resting)?.parse().ok()
}

/// The panel reading beside a knob, where the unit supports one.
fn reading(unit: Unit, center: Option<i64>, value: i64, min: i64, max: i64) -> Option<String> {
    if let Some(center) = center {
        return Some(format!("{:+}", value - center));
    }
    match (unit.describes_a_known_transform(), unit) {
        (true, Unit::Panel10) if max > min => Some(format!(
            "{:.1}",
            (value - min) as f64 / (max - min) as f64 * 10.0
        )),
        _ => None,
    }
}

/// What a knob's axis is called where its curve is unpublished.
fn scale(unit: Unit) -> Option<&'static str> {
    match unit {
        Unit::Hertz => Some("Hz scale"),
        Unit::Milliseconds => Some("ms scale"),
        Unit::Bpm => Some("BPM scale"),
        Unit::ClockDivision => Some("division"),
        Unit::Pan => Some("stored"),
        _ => None,
    }
}

/// The sibling flag that decides how a clocked rate reads, where the body declares one.
///
/// ⚠️ Neither field is a reading on its own: the same slot reads in hertz or as a
/// subdivision depending on the flag beside it.
/// Inferred from specimens; not confirmed on hardware.
fn clocked(field: &Field, rows: &[&Field]) -> Option<String> {
    if !matches!(field.spec.control, ControlKind::Knob(Unit::ClockDivision)) {
        return None;
    }
    let stem = field.path.rsplit_once('_').map(|(head, _)| head)?;
    let sibling = rows
        .iter()
        .find(|other| other.path.starts_with(stem) && other.path.ends_with("_clock"))?;
    Some(format!(
        "reads as a clock division or a rate depending on {}",
        sibling.path
    ))
}

/// A signed offset, stepped by one and stopped at the ends of its range.
fn shift(ui: &mut egui::Ui, field: &Field, legal: &[String], unit: Unit) -> Option<String> {
    let Some((value, min, max)) = dialed(field, legal) else {
        return plain(ui, field, legal);
    };
    let word = match unit {
        Unit::Semitones => "st",
        Unit::Octaves => "oct",
        _ => "",
    };
    let mut moved = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        if nudge(ui, "−", value > min) {
            moved = Some(value - 1);
        }
        counted(ui, value, word);
        if nudge(ui, "+", value < max) {
            moved = Some(value + 1);
        }
    });
    moved.map(|moved| moved.to_string())
}

/// One end of a counter: a square button, the same size whichever way it steps.
fn nudge(ui: &mut egui::Ui, sign: &str, within: bool) -> bool {
    ui.add_enabled(
        within,
        egui::Button::new(egui::RichText::new(sign).font(egui::FontId::proportional(COUNTER_TEXT)))
            .min_size(egui::Vec2::splat(NUDGE)),
    )
    .clicked()
}

/// A counter's value: an inset box with the unit beside the number.
///
/// The number has a fixed width, so stepping it does not shift the buttons on either
/// side.
fn counted(ui: &mut egui::Ui, value: i64, unit: &str) {
    let spelled = match value {
        0 => "0".to_string(),
        _ => format!("{value:+}"),
    };
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(RADIUS)
        .inner_margin(egui::Margin::symmetric(5, 2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            ui.add_sized(
                egui::vec2(COUNTER, NUDGE),
                egui::Label::new(
                    egui::RichText::new(spelled)
                        .font(egui::FontId::monospace(COUNTER_TEXT))
                        .color(ui.visuals().text_color()),
                ),
            );
            if !unit.is_empty() {
                ui.label(
                    egui::RichText::new(unit)
                        .font(egui::FontId::proportional(LABEL))
                        .color(app::caption(ui.visuals())),
                );
            }
        });
}

/// One drawbar, for the bodies that give each bar its own field.
fn bar(ui: &mut egui::Ui, field: &Field, rank: Option<u8>) -> Option<String> {
    let position = field.value.trim().parse().ok()?;
    let rank = rank
        .and_then(|rank| usize::from(rank).checked_sub(1))
        .filter(|rank| *rank < drawbar_widget::BARS);
    drawbar_widget::ui_one(ui, rank, position).map(|moved| moved.to_string())
}

/// A whole register in one field.
fn packed(ui: &mut egui::Ui, field: &Field, order: PackedOrder) -> Option<String> {
    let bits = crate::fields::number(&field.value)?;
    let mut moved = bars(ui, drawbar_widget::register(bits, order))?;
    if order == PackedOrder::LowFirst {
        moved.reverse();
    }
    Some(drawbar_widget::spell(drawbar_widget::written(bits, moved)?))
}

/// The drawbars themselves, plus the digits under them. No hex: the digits are the
/// readout.
fn bars(
    ui: &mut egui::Ui,
    positions: [u8; drawbar_widget::BARS],
) -> Option<[u8; drawbar_widget::BARS]> {
    let mut moved = None;
    ui.vertical(|ui| {
        moved = drawbar_widget::ui_ranks(ui, positions);
        ui.label(
            egui::RichText::new(drawbar_widget::digits(&moved.unwrap_or(positions)))
                .font(egui::FontId::monospace(READING))
                .color(ui.visuals().weak_text_color()),
        );
    });
    moved
}

/// Nine ranked single-bar fields as one register: each bar writes its own field, and
/// only the bars that moved are written.
fn register(ui: &mut egui::Ui, ctx: &Ctx, state: &State, run: &[Part<'_>], sets: &mut Sets) {
    if let Some(slot) = state.lens {
        // The targets keep the register's order, so the bars stay side by side under
        // every lens, even where a slot is wider than the bar it morphs and cannot be
        // drawn as a drawbar.
        for (nth, part) in run.iter().enumerate() {
            let Some(target) = part.morphs[slot] else {
                continue;
            };
            let legal = ctx.legal(target);
            let at = ui
                .allocate_ui(egui::vec2(64.0, 0.0), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(
                                egui::RichText::new(format!("BAR {}", nth + 1))
                                    .font(egui::FontId::proportional(LABEL))
                                    .color(app::caption(ui.visuals())),
                            );
                            if state.pending.contains(&target.path) {
                                app::dot(ui, app::warn(ui.visuals()), DOT);
                            }
                        });
                        if let Some(value) = plain(ui, target, &legal) {
                            sets.push((target.path.clone(), value));
                        }
                    });
                })
                .response;
            outline(ui, at.rect, is_neutral(target));
        }
        return;
    }

    let positions: [u8; drawbar_widget::BARS] = std::array::from_fn(|n| {
        run.get(n)
            .and_then(|part| part.field.value.trim().parse().ok())
            .unwrap_or(0)
    });
    let edited = run
        .iter()
        .any(|part| state.pending.contains(&part.field.path));
    ui.allocate_ui(egui::vec2(220.0, 0.0), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let stem = ranked(run[0].field).map_or(run[0].field.path.as_str(), |(stem, _)| stem);
            named_caption(ui, stem, edited, "rank is a position, not a pitch");
            if let Some(moved) = bars(ui, positions) {
                sets.extend(bar_sets(run, &positions, &moved));
            }
            let any: [Option<&Field>; SLOTS.len()] = std::array::from_fn(|slot| {
                run.iter()
                    .find_map(|part| part.morphs[slot].filter(|slot| !is_neutral(slot)))
                    .or_else(|| run.iter().find_map(|part| part.morphs[slot]))
            });
            dots(ui, &any);
        });
    });
}

/// What a moved register writes: only the bars whose position changed. An untouched
/// bar's field must not be written.
fn bar_sets(
    run: &[Part<'_>],
    was: &[u8; drawbar_widget::BARS],
    now: &[u8; drawbar_widget::BARS],
) -> Sets {
    run.iter()
        .zip(was)
        .zip(now)
        .filter(|((_, was), now)| was != now)
        .map(|((part, _), now)| (part.field.path.clone(), now.to_string()))
        .collect()
}

/// The bits one step of a pattern owns: their shift within the stored word, and their
/// mask. `None` for a step the declared width cannot address.
///
/// ⚠️ [`PackedOrder::HighFirst`] numbers the steps down from the top of the word, so step
/// 0 is the highest bits.
fn step_bits(step: usize, steps: u8, bits_per_step: u8, order: PackedOrder) -> Option<(u32, u64)> {
    let last = usize::from(steps).checked_sub(1)?;
    if step > last {
        return None;
    }
    let nth = match order {
        PackedOrder::LowFirst => step,
        PackedOrder::HighFirst => last - step,
    };
    let width = u32::from(bits_per_step);
    let shift = width.checked_mul(u32::try_from(nth).ok()?)?;
    let mask = u64::MAX.checked_shr(u64::BITS.checked_sub(width)?)?;
    (shift.checked_add(width)? <= u64::BITS).then_some((shift, mask))
}

/// The stored word after a click on one step: that step's bits advance to the next value,
/// wrapping at the top, and no other bit changes.
fn stepped(
    stored: u64,
    step: usize,
    steps: u8,
    bits_per_step: u8,
    order: PackedOrder,
) -> Option<u64> {
    let (shift, mask) = step_bits(step, steps, bits_per_step, order)?;
    let next = ((stored >> shift) & mask).wrapping_add(1) & mask;
    Some((stored & !(mask << shift)) | (next << shift))
}

/// A per-step grid. A click advances one step to its next value.
fn pattern(
    ui: &mut egui::Ui,
    field: &Field,
    steps: u8,
    bits_per_step: u8,
    order: PackedOrder,
) -> Option<String> {
    let stored = crate::fields::number(&field.value)?;
    let mut moved = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
        for step in 0..usize::from(steps) {
            let Some((shift, mask)) = step_bits(step, steps, bits_per_step, order) else {
                continue;
            };
            let held = (stored >> shift) & mask;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(11.0, 14.0), egui::Sense::click());
            let ink = match held {
                0 => app::unlit(ui.visuals()),
                _ => app::accent(ui.visuals()),
            };
            ui.painter().rect_filled(rect, RADIUS, ink);
            if response
                .on_hover_text(format!("step {} — {held} · step order inferred", step + 1))
                .clicked()
            {
                moved = stepped(stored, step, steps, bits_per_step, order);
            }
        }
    });
    moved.map(|bits| format!("{bits:#x}"))
}

/// An id into a library the file does not contain.
fn reference(
    ui: &mut egui::Ui,
    field: &Field,
    library: drawbar_format::fields::Library,
    named: Option<&str>,
) -> Option<String> {
    let quiet = app::caption(ui.visuals());
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let (text, ink, under) = match named {
            Some(name) => (
                name.to_string(),
                ui.visuals().text_color(),
                format!("{} {}", library.label(), field.value),
            ),
            None => (
                field.value.clone(),
                app::warn(ui.visuals()),
                format!("{} — not in the library", library.label()),
            ),
        };
        ui.label(
            egui::RichText::new(text)
                .font(egui::FontId::monospace(11.5))
                .color(ink),
        )
        .on_hover_text("the file stores the id, which is worked out from the name");
        ui.label(
            egui::RichText::new(under)
                .font(egui::FontId::proportional(LABEL))
                .color(quiet),
        );
    });
    None
}

/// The unclassified default: a menu over a short list, a knob over a long run.
///
/// A long list that is no range is a menu of the values with a meaning, and of the one the
/// field holds.
fn plain(ui: &mut egui::Ui, field: &Field, legal: &[String]) -> Option<String> {
    if legal.len() <= MENU_MAX && !legal.is_empty() {
        return selector(ui, field, legal);
    }
    let Some((value, min, max)) = dialed(field, legal) else {
        return selector(ui, field, &named(legal));
    };
    knob::ui(ui, &field.path, value, min, max)
}

/// A field too wide to enumerate: its stored bits, typed as they are spelled.
fn wide(ui: &mut egui::Ui, field: &Field) -> Option<String> {
    // ⚠️ A half-typed value is not one the format would take, so the box commits when
    // editing ends, not per keystroke.
    let id = ui.id().with(("wide", field.path.as_str()));
    let held: Option<String> = ui.data(|data| data.get_temp(id));
    let mut text = held.clone().unwrap_or_else(|| field.value.clone());
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(id)
            .desired_width(150.0)
            .font(egui::FontId::monospace(11.0)),
    );
    // ⚠️ Escape removes focus in the frame it is pressed, so it is checked before the
    // focus test: an unfocused box counts as left, and leaving commits.
    if response.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.data_mut(|data| data.remove::<String>(id));
        return None;
    }
    let entered = response.ctx.input(|i| i.key_pressed(egui::Key::Enter));
    if response.has_focus() && !entered {
        ui.data_mut(|data| data.insert_temp(id, text));
        return None;
    }
    held.as_ref()?;
    ui.data_mut(|data| data.remove::<String>(id));
    (text.trim() != field.value).then(|| text.trim().to_string())
}

/// The Electro 5 transpose control: a lamp and a number, written together as the panel's
/// button writes them.
///
/// ⚠️ Neither field makes sense alone. `transpose_enabled` is sticky: the instrument sets
/// it the first time transposition is touched and never clears it. An untouched program
/// stores `+1` as the amount, not `0`. The instrument ignores the amount while the lamp
/// is dark, and moving the amount lights it.
/// Confirmed on hardware.
fn transpose(ui: &mut egui::Ui, ctx: &Ctx, state: &State, rows: &[&Field], sets: &mut Sets) {
    let held = |path: &str| rows.iter().find(|field| field.path == path);
    let (Some(lamp), Some(amount)) = (held(TRANSPOSE_ENABLED), held(TRANSPOSE)) else {
        return;
    };
    let Some((least, most)) = contiguous(&ctx.legal(amount)) else {
        return;
    };
    let on = lamp.value == "true";
    let Some(semitones) = amount.value.trim_start_matches('+').parse::<i64>().ok() else {
        return;
    };
    let edited = state.pending.contains(&lamp.path) || state.pending.contains(&amount.path);

    let mut switched = None;
    let mut moved = None;
    ui.allocate_ui(egui::vec2(120.0, 0.0), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            caption(ui, lamp, edited);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                switched = led::ui(ui, on, "");
                moved = knob::ui(ui, TRANSPOSE, semitones, least, most);
            });
        });
    })
    .response
    .on_hover_text("two fields, one control: the lamp and the semitones move together");

    // Moving the semitones turns the lamp on, as the panel does.
    let (on, semitones) = match (switched, moved) {
        (_, Some(want)) => (true, want),
        (Some(want_on), None) => (want_on, semitones.to_string()),
        (None, None) => return,
    };
    sets.push((TRANSPOSE_ENABLED.to_string(), on.to_string()));
    sets.push((TRANSPOSE.to_string(), semitones));
}

/// The rows of the Advanced face's "About this file": a label, a value, and a note.
pub fn about(doc: &Doc<'_>, entity: &LocalEntity) -> Vec<(&'static str, String, String)> {
    let (badge, format) = super::header::badge(entity);
    let layout = match doc.shape {
        Shape::Authored { exhaustive: true } => (
            "authored — exhaustive".to_string(),
            "every field the body declares is placed".to_string(),
        ),
        Shape::Authored { exhaustive: false } => (
            "authored".to_string(),
            format!(
                "{} fields no group places; only Every field lists them",
                doc.unplaced
            ),
        ),
        Shape::Menus => (
            "menus".to_string(),
            "this app's own table, in the order the instrument's menus run".to_string(),
        ),
        Shape::Flat => (
            "flat, registry order".to_string(),
            "no layout says how this panel is divided".to_string(),
        ),
    };
    vec![
        ("Format", badge, format),
        (
            "Fields",
            doc.fields.to_string(),
            match doc.slots {
                0 => "no morph slots in this body".to_string(),
                n => format!("{n} of them morph slots"),
            },
        ),
        ("Layout", layout.0, layout.1),
        ("Stored at", super::header::stored(entity), String::new()),
        (
            "Instrument",
            drawbar_format::accept::Family::of_tag(&entity.tag())
                .map(|family| family.label().to_string())
                .unwrap_or_else(|| "unknown".to_string()),
            String::new(),
        ),
    ]
}

/// The name of a field's kind in the Advanced table's Control column.
///
/// ⚠️ Exhaustive over [`ControlKind`], so a kind the library adds fails to compile here
/// until it is named.
pub fn kind_word(field: &Field) -> String {
    match field.spec.control {
        ControlKind::Toggle => "toggle".to_string(),
        ControlKind::Selector => "selector".to_string(),
        ControlKind::Knob(unit) => format!("knob {}", unit_word(unit)),
        ControlKind::Bipolar(unit) => format!("bipolar {}", unit_word(unit)),
        ControlKind::Shift(unit) => format!("shift {}", unit_word(unit)),
        ControlKind::Drawbar { bars: 1, rank, .. } => match rank {
            Some(rank) => format!("drawbar {rank}"),
            None => "drawbar".to_string(),
        },
        ControlKind::Drawbar { bars, .. } => format!("{bars} drawbars"),
        ControlKind::Pattern { steps, .. } => format!("{steps} steps"),
        ControlKind::Reference(library) => format!("{} id", library.label()),
        ControlKind::Morph { .. } => "morph".to_string(),
        ControlKind::Number => "number".to_string(),
    }
}

fn unit_word(unit: Unit) -> &'static str {
    match unit {
        Unit::Panel10 => "0-10",
        Unit::Decibels => "dB",
        Unit::Milliseconds => "ms",
        Unit::Hertz => "Hz",
        Unit::Bpm => "BPM",
        Unit::ClockDivision => "division",
        Unit::Semitones => "st",
        Unit::Octaves => "oct",
        Unit::Pan => "pan",
        Unit::None => "",
    }
}

/// The values of a list that have a meaning, without the `unknown (n)` spellings.
fn named(legal: &[String]) -> Vec<String> {
    legal
        .iter()
        .filter(|value| strings::unrecognized(value).is_none())
        .cloned()
        .collect()
}

/// The range a legal-value list covers, when every value with a meaning is an integer and
/// none is missing.
///
/// ⚠️ A set with gaps cannot be a knob's range: the knob would stop on values the field
/// refuses.
fn contiguous(legal: &[String]) -> Option<(i64, i64)> {
    let mut values = Vec::with_capacity(legal.len());
    for value in named(legal) {
        values.push(value.trim_start_matches('+').parse::<i64>().ok()?);
    }
    let min = *values.iter().min()?;
    let max = *values.iter().max()?;
    (max.checked_sub(min)? + 1 == values.len() as i64 && min < max).then_some((min, max))
}

/// The number a field holds and the range it turns through: value, least, most.
///
/// `None` for a list that is not a range, and for a field holding a position outside its
/// range, which no dial can point at.
fn dialed(field: &Field, legal: &[String]) -> Option<(i64, i64, i64)> {
    let (min, max) = contiguous(legal)?;
    let value = field.value.trim_start_matches('+').parse().ok()?;
    Some((value, min, max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::apply;
    use crate::testing;
    use crate::workspace::Fresh;
    use drawbar_format::fields::Registry;
    use drawbar_format::formats::{ne5, ns2, ns3};
    use drawbar_format::{Entity, Program};

    fn electro5() -> (Vec<u8>, Vec<Field>) {
        let entity = Entity::Program(Program::Electro5(ne5::program::new(
            (0, 0).try_into().unwrap(),
        )));
        let bytes = drawbar_format::to_bytes(&entity).unwrap();
        let fields = apply(&bytes, &[]).unwrap().0;
        (bytes, fields)
    }

    #[test]
    fn only_a_gapless_run_of_integers_is_a_range() {
        let full: Vec<String> = (0..128).map(|n| n.to_string()).collect();
        assert_eq!(contiguous(&full), Some((0, 127)));
        assert_eq!(contiguous(&["0".into(), "1".into(), "9".into()]), None);
        assert_eq!(contiguous(&["Organ".into(), "Piano".into()]), None);
        // A run of one value is not a range.
        assert_eq!(contiguous(&["3".into()]), None);
        let spare = ["0", "1", "unknown (2)", "-1"].map(String::from);
        assert_eq!(contiguous(&spare), Some((-1, 1)));
    }

    /// A Panel10 knob reads on the panel's `0..10` scale; a unit whose curve is not
    /// published has no reading and names its scale instead.
    #[test]
    fn a_reading_appears_only_where_the_unit_supports_one() {
        assert_eq!(
            reading(Unit::Panel10, None, 96, 0, 127),
            Some("7.6".to_string())
        );
        assert_eq!(reading(Unit::Hertz, None, 71, 0, 127), None);
        assert_eq!(reading(Unit::Milliseconds, None, 12, 0, 127), None);
        // A centered field reads either side of its own center, whatever the unit.
        assert_eq!(
            reading(Unit::Decibels, Some(64), 70, 0, 127),
            Some("+6".to_string())
        );
        assert_eq!(scale(Unit::Hertz), Some("Hz scale"));
        assert_eq!(scale(Unit::Panel10), None);
    }

    /// A band is flat at a different stored value on each model, and the reading beside its
    /// knob counts from there.
    #[test]
    fn an_equalizer_band_reads_zero_where_its_own_model_is_flat() {
        fn painted(field: &Field) -> Vec<String> {
            let legal = (field.spec.legal)();
            let output = testing::run(&testing::context(), headless(Vec::new()), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    control(ui, field, &legal, &[], None);
                });
            });
            testing::words(&output)
        }
        let electro5 = ne5::program::new((0, 0).try_into().unwrap());
        for (mut body, path, readings) in [
            (
                Box::new(ns2::program::new()) as Box<dyn Registry>,
                "slot_a.eq_treble",
                [("0", "-64"), ("64", "+0"), ("127", "+63")],
            ),
            (
                Box::new(ns3::program::new()),
                "panel_a.amp_sim_eq_treble",
                [("0", "-60"), ("60", "+0"), ("120", "+60")],
            ),
            (
                Box::new(electro5),
                "effects_panel.equalizer_bass",
                [("0", "-64"), ("64", "+0"), ("127", "+63")],
            ),
        ] {
            let band = |body: &dyn Registry| {
                let mut fields = body.fields().into_iter();
                fields.find(|field| field.path == path).expect(path)
            };
            let new = painted(&band(&*body));
            assert!(new.contains(&"+0".to_string()), "a new {path}: {new:?}");
            for (stored, reading) in readings {
                body.set_field(path, stored).unwrap();
                let words = painted(&band(&*body));
                assert!(
                    words.contains(&reading.to_string()),
                    "{path} holding {stored} reads {words:?}, not {reading}"
                );
            }
        }
    }

    /// The Stage 4 stores an equalizer band's sign, so its dial reads the stored number and
    /// its center needs no caveat. The Electro 5's center is inferred.
    #[test]
    fn a_band_that_stores_its_sign_is_a_dial_centered_on_zero() {
        let (stage4, _) = apply(
            &Fresh::Stage4Program.bytes().unwrap(),
            &[("organ_fx.amp_sim_eq_mid".to_string(), "-60".to_string())],
        )
        .unwrap();
        let drawn = |fields: &[Field], path: &str| {
            let field = band(fields, path);
            let legal = (field.spec.legal)();
            (dialed(field, &legal), width(field, &legal))
        };
        assert_eq!(drawn(&stage4, "synth_a_pan"), (Some((0, -30, 30)), 78.0));
        let set = [("synth_a_pan".to_string(), "unknown (31)".to_string())];
        let (past, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &set).unwrap();
        assert_eq!(drawn(&past, "synth_a_pan"), (None, 156.0));

        let bank = "synth_a_performance.extern_bank_msb";
        assert_eq!(drawn(&stage4, bank), (None, 156.0));
        let legal = named(&(band(&stage4, bank).spec.legal)());
        assert_eq!(legal.len(), 129, "none, then 0 to 127");
        assert_eq!((legal[0].as_str(), legal[128].as_str()), ("none", "127"));

        fn band<'a>(fields: &'a [Field], path: &str) -> &'a Field {
            fields.iter().find(|field| field.path == path).unwrap()
        }
        let cut = band(&stage4, "organ_fx.amp_sim_eq_mid");
        assert!(matches!(cut.spec.control, ControlKind::Bipolar(_)));
        let (min, max) = contiguous(&(cut.spec.legal)()).unwrap();
        let value = cut.value.parse().unwrap();
        assert_eq!(
            reading(
                Unit::None,
                center(cut, &(cut.spec.legal)()),
                value,
                min,
                max
            )
            .as_deref(),
            Some("-60")
        );
        assert_eq!(note(cut), "");

        let (_, electro5) = electro5();
        assert_ne!(note(band(&electro5, "effects_panel.equalizer_bass")), "");
    }

    /// The stored value that leaves a parameter alone differs by model, so a slot is lit
    /// against its own field's resting value.
    #[test]
    fn a_morph_slot_is_lit_once_it_leaves_its_own_models_resting_value() {
        for (mut body, path, resting) in [
            (
                Box::new(ns2::program::new()) as Box<dyn Registry>,
                "slot_a.organ_volume_wheel",
                "0",
            ),
            (
                Box::new(ns3::program::new()),
                "panel_a.organ_volume_wheel",
                "127",
            ),
        ] {
            let slot = |body: &dyn Registry| {
                let mut fields = body.fields().into_iter();
                fields.find(|field| field.path == path).expect(path)
            };
            assert_eq!(slot(&*body).value, resting);
            assert!(is_neutral(&slot(&*body)), "{path} is lit at rest");
            body.set_field(path, "5").unwrap();
            assert!(!is_neutral(&slot(&*body)), "{path} is unlit at 5");
        }
    }

    /// The Electro 5 packs a whole registration into one field, and the Stage 4 gives
    /// each bar its own nibble. Both share one kind.
    #[test]
    fn a_drawbar_kinds_bar_count_separates_a_register_from_a_single_bar() {
        let (_, electro5) = electro5();
        let packed = electro5
            .iter()
            .find(|field| field.path == "organ_panel.vox_preset1_drawbars")
            .expect("the Vox register");
        assert!(matches!(
            packed.spec.control,
            ControlKind::Drawbar { bars: 9, .. }
        ));
        assert!(ranked(packed).is_none());

        let (stage4, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let bar = stage4
            .iter()
            .find(|field| field.path == "organ_a.drawbar_1")
            .expect("the first bar");
        assert_eq!(ranked(bar).map(|(_, rank)| rank), Some(1));
    }

    /// Nine ranked bars under one prefix are one register; fewer than nine stay
    /// separate cells.
    #[test]
    fn nine_ranked_bars_merge_into_one_register() {
        let (fields, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let doc = Doc {
            sections: Vec::new(),
            unplaced: 0,
            shape: Shape::Flat,
            shown: HashSet::new(),
            picks: HashSet::new(),
            morphs: slots_of(&fields),
            fields: 0,
            slots: 0,
        };
        let rows: Vec<&Field> = fields
            .iter()
            .filter(|field| ranked(field).is_some() && field.path.starts_with("organ_a."))
            .take(drawbar_widget::BARS)
            .collect();
        assert_eq!(rows.len(), drawbar_widget::BARS);
        let built = clustered(&rows, &doc);
        assert_eq!(built.len(), 1);
        assert!(matches!(built.first(), Some(Cell::Register(run)) if run.len() == 9));

        let short = clustered(&rows[..4], &doc);
        assert_eq!(short.len(), 4);
        assert!(short.iter().all(|cell| matches!(cell, Cell::One(_))));
    }

    /// A morph target is the value its parameter is driven to, so it is drawn with that
    /// parameter and never as a cell of its own.
    #[test]
    fn a_morph_slot_is_drawn_on_the_parameter_it_moves() {
        let (fields, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let morphs = slots_of(&fields);
        let slots = morphs
            .get("organ_a_volume")
            .expect("the volume knob is morphed");
        let named: Vec<&str> = slots
            .iter()
            .filter_map(|slot| slot.map(|field| field.path.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                "organ_a_volume_wheel",
                "organ_a_volume_aftertouch",
                "organ_a_volume_ctrl_pedal",
            ]
        );
        assert!(!morphs.contains_key("organ_a_volume_wheel"));
    }

    /// A slot whose parameter the body does not declare gets its own cell so it does not
    /// disappear.
    #[test]
    fn a_slot_with_no_parameter_beside_it_still_gets_a_cell() {
        let (fields, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let mut morphs = slots_of(&fields);
        morphs.remove("organ_a_volume");
        let doc = Doc {
            sections: Vec::new(),
            unplaced: 0,
            shape: Shape::Flat,
            shown: HashSet::new(),
            picks: HashSet::new(),
            morphs,
            fields: 0,
            slots: 0,
        };
        let rows: Vec<&Field> = fields
            .iter()
            .filter(|field| field.path == "organ_a_volume_wheel")
            .collect();
        let built = clustered(&rows, &doc);
        assert_eq!(built.len(), 1);
    }

    /// An unrecognized position is offered, because the file holds it and that spelling
    /// is the only way to put it back. Two spellings of off are not offered together.
    #[test]
    fn a_picker_offers_every_position_but_a_second_spelling_of_off() {
        let legal: Vec<String> = ["B3", "B3Bass", "Pipe", "unknown (6)"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        assert_eq!(
            offered("center_panel.organ_type", &legal, "B3"),
            ["B3", "B3Bass", "Pipe", "unknown (6)"]
        );

        let routing: Vec<String> = ["Off", "Unknown", "Lower", "Upper"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        assert_eq!(
            offered("effects_panel.fx1", &routing, "Off"),
            ["Off", "Lower", "Upper"]
        );
        // A file holding it keeps it reachable.
        assert_eq!(
            offered("effects_panel.fx1", &routing, "Unknown"),
            ["Off", "Lower", "Upper", "Unknown"]
        );
        assert!(offerable("some_other_field", "Unknown"));
    }

    /// A new Electro 7 program with `sets` applied, as a file reads it.
    fn electro7(sets: &[(&str, &str)]) -> (drawbar_format::Entity, Vec<Field>) {
        use drawbar_format::cbin::{Cbin, Header};
        use drawbar_format::formats::ne7::program;

        let entity = Entity::Program(Program::Electro7(Cbin {
            header: Header::new(program::FORMAT, (0, 0), program::KNOWN_VERSIONS[0]),
            body: program::Program::default(),
        }));
        let bytes = drawbar_format::to_bytes(&entity).unwrap();
        let sets: Vec<(String, String)> = sets
            .iter()
            .map(|(path, value)| ((*path).to_string(), (*value).to_string()))
            .collect();
        let (fields, edited) = apply(&bytes, &sets).expect("the sets are legal");
        let decoded =
            drawbar_format::from_stream(&mut std::io::Cursor::new(&edited)).expect("it decodes");
        (decoded, fields)
    }

    #[test]
    fn an_electro7_bend_range_is_picked_in_semitones() {
        let (_, fields) = electro7(&[("synth.enabled", "true")]);
        let range = fields
            .iter()
            .find(|field| field.path == "synth.pitch_bend_range")
            .unwrap();
        assert_eq!(strings::value_label(&range.path, &range.value), "2");
        assert_eq!(strings::label(&range.path), "Pitch bend range (semitones)");
    }

    /// The Electro 7 view is the library's layout: a section folds away while its switch
    /// is off, and each drawbar set draws as one register.
    #[test]
    fn an_electro7_program_draws_its_panel_with_each_drawbar_set_as_a_register() {
        let (decoded, fields) = electro7(&[]);
        let doc = of(&decoded, &fields);
        assert_eq!(doc.shape, Shape::Authored { exhaustive: false });
        let titles: Vec<&str> = doc.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Sections", "Split", "Effects", "Reverb", "Rotary speaker"]
        );

        let (decoded, fields) = electro7(&[("organ.enabled", "true")]);
        let doc = of(&decoded, &fields);
        let organ = doc
            .sections
            .iter()
            .find(|section| section.title == "Organ")
            .expect("the organ section is drawn");
        for set in ["Drawbar set 1", "Drawbar set 2"] {
            let card = organ
                .cards
                .iter()
                .find(|card| card.title == set)
                .unwrap_or_else(|| panic!("no {set} card"));
            let registers = clustered(&card.fields, &doc)
                .iter()
                .filter(|cell| matches!(cell, Cell::Register(_)))
                .count();
            assert_eq!(registers, 1, "{set}");
        }
    }

    /// The sample's position is drawn as text where a field that takes a value draws a
    /// knob, and dragging across it sets nothing.
    #[test]
    fn a_read_only_number_is_text_a_drag_does_not_move() {
        let (_, fields) = electro7(&[]);
        let drag = |path: &str| {
            let field = fields.iter().find(|field| field.path == path).unwrap();
            let ctx = testing::context();
            let mut moved = None;
            let mut frame = |events: Vec<egui::Event>| {
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                testing::run(&ctx, input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let legal = (field.spec.legal)();
                        moved = control(ui, field, &legal, &[], None).or(moved.take());
                    });
                });
            };
            let at = egui::pos2(26.0, 26.0);
            frame(vec![]);
            frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            frame(vec![egui::Event::PointerMoved(at - egui::vec2(0.0, 40.0))]);
            frame(vec![egui::Event::PointerMoved(at - egui::vec2(0.0, 80.0))]);
            moved
        };
        assert!(drag("synth_data.vibrato_amount").is_some(), "a knob turns");
        assert_eq!(drag("synth_data.sample_number"), None);
    }

    /// New Electro 7 settings with `path` set to `value`, as a file reads them.
    fn electro7_setting(path: &str, value: &str) -> Field {
        let bytes = Fresh::Electro7Settings.bytes().unwrap();
        let sets = [(path.to_string(), value.to_string())];
        let (fields, _) = apply(&bytes, &sets).expect("the set is legal");
        fields.into_iter().find(|field| field.path == path).unwrap()
    }

    /// What `field`'s control painted, and what it set, after a click on `word`.
    fn clicked(field: &Field, word: &str) -> (Vec<String>, Option<String>) {
        let ctx = testing::context();
        let legal = (field.spec.legal)();
        let mut set = None;
        let mut frame = |events| {
            testing::run(&ctx, headless(events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    set = control(ui, field, &legal, &[], None).or(set.take());
                });
            })
        };
        let at = testing::where_(&testing::painted(&frame(vec![])), word).center();
        frame(testing::click(at));
        frame(vec![]);
        let words = testing::words(&frame(vec![]));
        (words, set)
    }

    #[test]
    fn an_electro7_setting_steps_to_the_panels_end_and_no_further() {
        for (path, near, end) in [
            ("global_transpose", "5", "6"),
            ("fine_tune", "49", "50"),
            ("piano_string_resonance", "5", "6"),
        ] {
            let (_, set) = clicked(&electro7_setting(path, near), "+");
            assert_eq!(set.as_deref(), Some(end), "{path}");
            let (_, set) = clicked(&electro7_setting(path, end), "+");
            assert_eq!(set, None, "{path}");

            let (near, end) = (format!("-{near}"), format!("-{end}"));
            let (_, set) = clicked(&electro7_setting(path, &near), "−");
            assert_eq!(set.as_ref(), Some(&end), "{path}");
            let (_, set) = clicked(&electro7_setting(path, &end), "−");
            assert_eq!(set, None, "{path}");
        }
        for path in ["global_channel", "aux_kb_channel"] {
            let field = electro7_setting(path, "16");
            let legal = (field.spec.legal)();
            assert_eq!(dialed(&field, &legal), Some((16, 0, 16)), "{path}");
        }
    }

    /// The menu lists values in stored order, where 7, 8 and 9 lie between +6 and -6.
    #[test]
    fn an_electro7_setting_stored_past_the_range_is_offered_the_range_and_itself() {
        let field = electro7_setting("global_transpose", "unknown (7)");
        let stored = strings::value_label(&field.path, &field.value);
        let (menu, _) = clicked(&field, &stored);
        assert!(menu.windows(2).any(|pair| pair == ["6", "-6"]), "{menu:?}");

        let legal = named(&(field.spec.legal)());
        let offered = offered(&field.path, &legal, &field.value);
        assert_eq!(offered.len(), 14, "{offered:?}");
        assert_eq!(offered.last(), Some(&field.value));
    }

    /// Every control the Electro 5 view offers comes from the library's layout, and a
    /// group the instrument is not using is left out.
    #[test]
    fn the_electro5_document_is_the_librarys_layout() {
        let (bytes, fields) = electro5();
        let decoded =
            drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).expect("it decodes");
        let doc = of(&decoded, &fields);
        assert_eq!(doc.shape, Shape::Authored { exhaustive: false });
        let titles: Vec<&str> = doc
            .sections
            .iter()
            .map(|section| section.title.as_str())
            .collect();
        assert!(titles.contains(&"Keyboard & split"), "{titles:?}");
        assert!(titles.contains(&"Organ"), "{titles:?}");
        // A fresh program plays organ on both parts, so the Piano group is folded away.
        assert!(!titles.contains(&"Piano"), "{titles:?}");
        assert!(doc.unplaced > 0);
    }

    /// Basic draws what a panel group places or a settings menu names, and nothing else.
    #[test]
    fn basic_draws_no_field_the_layout_or_the_menus_leave_out() {
        let (bytes, fields) = electro5();
        let decoded =
            drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).expect("it decodes");
        let doc = of(&decoded, &fields);
        let unplaced = ne5::program::PANEL.resolve(&fields).leftovers;
        assert!(
            unplaced
                .iter()
                .any(|field| field.path == "center_panel.unknown_boolean1"),
            "the layout places no group around the unnamed bit"
        );
        for field in unplaced {
            assert!(!doc.shows(&field.path), "{} is drawn", field.path);
        }

        let bytes = Fresh::Settings.bytes().expect("a fresh settings file");
        let decoded =
            drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).expect("it decodes");
        let (fields, _) = apply(&bytes, &[]).expect("it reads");
        let doc = of(&decoded, &fields);
        assert_eq!(doc.shape, Shape::Menus);
        for field in &fields {
            assert_eq!(
                doc.shows(&field.path),
                strings::section(&field.path).is_some(),
                "{}",
                field.path
            );
        }
    }

    /// The transpose pair is one control, so the layout must put both halves in the same
    /// group.
    #[test]
    fn the_transpose_pair_stays_in_one_group() {
        let (_, fields) = electro5();
        let resolved = ne5::program::PANEL.resolve(&fields);
        let keyboard = resolved
            .sections
            .iter()
            .find(|section| section.group.title == "Keyboard & split")
            .expect("the keyboard section");
        let paths: Vec<&str> = keyboard
            .fields
            .iter()
            .map(|field| field.path.as_str())
            .collect();
        assert!(paths.contains(&TRANSPOSE_ENABLED));
        assert!(paths.contains(&TRANSPOSE));
    }

    /// ⚠️ A user who pulls a drawbar in a stored alternative has chosen that
    /// registration. A card that answered only its title would take the pull and keep
    /// playing the other one.
    #[test]
    fn a_click_anywhere_in_a_stored_alternative_picks_it() {
        /// The outlined card of the alternative that is not playing.
        fn kept_card(output: &egui::FullOutput, stroke: egui::Color32) -> Option<egui::Rect> {
            testing::rects(output)
                .into_iter()
                .filter(|drawn| drawn.stroke.color == stroke)
                .map(|drawn| drawn.rect)
                .find(|rect| rect.width() > 120.0 && rect.height() > 120.0)
        }

        let (bytes, fields) = electro5();
        let decoded =
            drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).expect("it decodes");
        let doc = of(&decoded, &fields);
        let alternatives: Vec<(&Card, &Selection)> = doc
            .sections
            .iter()
            .flat_map(|section| &section.cards)
            .filter_map(|card| Some((card, card.pick?)))
            .collect();
        let (_, wanted) = alternatives
            .iter()
            .find(|(kept, _)| !kept.selected)
            .expect("the Electro 5 stores a preset it is not playing");

        let ctx = testing::context();
        let quiet = ctx.style().visuals.widgets.noninteractive.bg_stroke.color;
        let read = Ctx::default();
        let state = State::default();
        let mut sets = Sets::new();
        let mut body = egui::Rect::NOTHING;
        // The first pass lays out the cards; the second clicks the middle of the kept
        // card, which lands on one of its controls, not on its title.
        for pass in 0..2 {
            let mut piano = lookup();
            sets.clear();
            let events = match pass {
                0 => Vec::new(),
                _ => testing::click(body.center()),
            };
            let input = testing::screen(egui::vec2(1600.0, 1200.0), events);
            let output = testing::run(&ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    side_by_side(
                        ui,
                        &read,
                        &state,
                        &doc,
                        &alternatives,
                        &mut piano,
                        &mut sets,
                    );
                });
            });
            if pass == 0 {
                body = kept_card(&output, quiet).expect("an outlined kept card");
            }
        }
        assert!(
            sets.contains(&(wanted.field.to_string(), wanted.value.to_string())),
            "a click at {:?} left {sets:?}",
            body.center(),
        );
    }

    /// A name for each control kind, so the sweep can check that every kind was drawn.
    fn kind_key(field: &Field) -> &'static str {
        match field.spec.control {
            ControlKind::Toggle => "toggle",
            ControlKind::Selector => "selector",
            ControlKind::Knob(_) => "knob",
            ControlKind::Bipolar(_) => "bipolar",
            ControlKind::Shift(_) => "shift",
            ControlKind::Drawbar { bars: 1, .. } => "bar",
            ControlKind::Drawbar { .. } => "register",
            ControlKind::Pattern { .. } => "pattern",
            ControlKind::Reference(_) => "reference",
            ControlKind::Morph { .. } => "morph",
            ControlKind::Number => "number",
        }
    }

    /// One headless frame on the screen the controls are drawn on.
    fn headless(events: Vec<egui::Event>) -> egui::RawInput {
        testing::screen(egui::vec2(900.0, 540.0), events)
    }

    /// How many filled circles of one color a frame painted.
    fn circles(output: &egui::FullOutput, ink: egui::Color32) -> usize {
        testing::shapes(output)
            .iter()
            .filter(|(shape, _)| matches!(shape, egui::Shape::Circle(drawn) if drawn.fill == ink))
            .count()
    }

    /// A lookup that has asked the instrument nothing, for a cell that references no
    /// library.
    fn lookup() -> PianoLookup {
        PianoLookup {
            id: None,
            name: None,
            dialed: None,
            models: Vec::new(),
            scan_disagrees: None,
            sample: None,
        }
    }

    /// One headless frame with a single control in it, and how many shapes it painted.
    fn drawn(field: &Field) -> usize {
        let legal = (field.spec.legal)();
        let output = testing::run(&testing::context(), headless(Vec::new()), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                control(ui, field, &legal, &[], None);
            });
        });
        testing::shapes(&output).len()
    }

    /// ⚠️ A kind that fell through would be a control the user never sees: the field
    /// would still be in the file, and nothing on screen would say so.
    #[test]
    fn every_control_kind_the_registry_declares_paints_a_control() {
        let (_, electro5) = electro5();
        let (stage4, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let (stage2, _) = apply(&Fresh::Stage2Program.bytes().unwrap(), &[]).unwrap();

        let mut seen: Vec<&'static str> = Vec::new();
        for field in stage4.iter().chain(&electro5).chain(&stage2) {
            let kind = kind_key(field);
            if seen.contains(&kind) {
                continue;
            }
            seen.push(kind);
            assert!(drawn(field) > 0, "{kind} ({}) painted nothing", field.path);
        }
        seen.sort_unstable();
        assert_eq!(
            seen,
            [
                "bar",
                "bipolar",
                "knob",
                "morph",
                "number",
                "pattern",
                "reference",
                "register",
                "selector",
                "shift",
                "toggle",
            ],
        );

        // A field too wide to enumerate is drawn as a box its stored bits are typed
        // into.
        let wide = stage2
            .iter()
            .find(|field| {
                (field.spec.legal)().is_empty() && matches!(field.spec.control, ControlKind::Number)
            })
            .expect("the Stage 2 declares a wide unclassified field");
        assert!(wide.spec.width > drawbar_format::fields::ENUMERABLE_BITS);
        assert!(wide.value.starts_with("0x"), "{}", wide.value);
        assert!(drawn(wide) > 0);
    }

    #[test]
    fn an_edit_under_the_lens_writes_the_morph_slot() {
        let (fields, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let morphs = slots_of(&fields);
        let part = Part {
            field: fields
                .iter()
                .find(|field| field.path == "organ_a_volume")
                .expect("the volume knob"),
            morphs: morphs["organ_a_volume"],
        };
        assert!(
            shown(&part, None).is_none(),
            "with no lens, the cell writes the panel value"
        );
        assert_eq!(
            shown(&part, Some(0)).map(|field| field.path.as_str()),
            Some("organ_a_volume_wheel"),
        );
        assert_eq!(
            shown(&part, Some(2)).map(|field| field.path.as_str()),
            Some("organ_a_volume_ctrl_pedal"),
        );

        // A parameter with no morph keeps its own control, dimmed instead of swapped.
        let bare = Part {
            field: fields
                .iter()
                .find(|field| field.path == "split_enabled")
                .expect("the split switch"),
            morphs: Default::default(),
        };
        assert!(shown(&bare, Some(0)).is_none());
    }

    #[test]
    fn a_packed_register_is_read_from_the_end_its_field_names() {
        let bits = 0x8_8880_0000;
        assert_eq!(
            drawbar_widget::register(bits, PackedOrder::HighFirst),
            [8, 8, 8, 8, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            drawbar_widget::register(bits, PackedOrder::LowFirst),
            [0, 0, 0, 0, 0, 8, 8, 8, 8]
        );

        let (_, electro5) = electro5();
        let register = electro5
            .iter()
            .find(|field| field.path == "organ_panel.vox_preset1_drawbars")
            .expect("the Vox register");
        assert!(matches!(
            register.spec.control,
            ControlKind::Drawbar {
                order: PackedOrder::HighFirst,
                ..
            }
        ));
    }

    /// A face that places a parameter draws its slots too, so the Advanced table must not
    /// flag a slot the lens draws as hidden from Basic.
    #[test]
    fn a_slot_is_shown_where_the_parameter_it_moves_is_placed() {
        // The layout draws only the sections the program uses, so the organ must be
        // playing for its parameters and their slots to be placed.
        let playing = [
            ("organ_section_enabled".to_string(), "true".to_string()),
            ("organ_a_layer_enabled".to_string(), "true".to_string()),
        ];
        let (_, bytes) = apply(&Fresh::Stage4Program.bytes().unwrap(), &playing).unwrap();
        let (fields, _) = apply(&bytes, &[]).unwrap();
        let decoded =
            drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).expect("it decodes");
        let doc = of(&decoded, &fields);
        assert!(doc.shows("organ_a_volume"), "the organ layer is placed");
        assert!(doc.shows("organ_a_volume_wheel"));

        let mut ridden = 0;
        for field in &fields {
            let Some(parent) = field.spec.morph_parent() else {
                continue;
            };
            if !doc.shows(&parent) {
                continue;
            }
            ridden += 1;
            assert!(
                doc.shows(&field.path),
                "{} belongs to {parent}, which is drawn",
                field.path,
            );
        }
        assert!(ridden > 20, "{ridden} slots belong to a drawn parameter");
    }

    /// Under a lens the cell writes the morph slot, so the edited dot beside the name
    /// shows the slot's state, whatever the parameter's.
    #[test]
    fn the_edited_dot_follows_the_field_the_cell_writes() {
        let (fields, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let morphs = slots_of(&fields);
        let part = Part {
            field: fields
                .iter()
                .find(|field| field.path == "organ_a_volume")
                .expect("the volume knob"),
            morphs: morphs["organ_a_volume"],
        };

        let dots = |pending: &str, lens: Option<usize>| -> usize {
            let ctx = testing::context();
            let mut state = State {
                pending: vec![pending.to_string()],
                ..Default::default()
            };
            if let Some(slot) = lens {
                state.pretend_lens(slot);
            }
            let read = Ctx::default();
            let mut piano = lookup();
            let mut sets = Sets::new();
            let ink = app::warn(&ctx.style().visuals);
            let output = testing::run(&ctx, headless(Vec::new()), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    one(ui, &read, &state, &part, &[], &mut piano, &mut sets);
                });
            });
            circles(&output, ink)
        };

        assert_eq!(
            dots("organ_a_volume_wheel", Some(0)),
            1,
            "the slot it writes"
        );
        assert_eq!(dots("organ_a_volume", Some(0)), 0, "not the panel value");
        assert_eq!(
            dots("organ_a_volume", None),
            1,
            "with no lens, the parameter's"
        );
    }

    #[test]
    fn a_caption_holds_its_edited_dot_and_is_as_wide_without_it() {
        let drawn = |edited: bool| -> (egui::Rect, Vec<egui::Rect>) {
            let ctx = testing::context();
            let mut caption = egui::Rect::NOTHING;
            let output = testing::run(&ctx, headless(Vec::new()), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let drawn = ui.scope(|ui| named_caption(ui, "organ_a_volume", edited, ""));
                    caption = drawn.response.rect;
                });
            });
            let ink = crate::app::warn(&ctx.style().visuals);
            let lit = testing::shapes(&output)
                .into_iter()
                .filter_map(|(shape, _)| match shape {
                    egui::Shape::Circle(dot) if dot.fill == ink => Some(dot.visual_bounding_rect()),
                    _ => None,
                })
                .collect();
            (caption, lit)
        };
        let (edited, lit) = drawn(true);
        let (unchanged, unlit) = drawn(false);
        assert_eq!(edited.width(), unchanged.width());
        assert_eq!(unlit, []);
        assert!(
            matches!(lit.as_slice(), [dot] if edited.contains_rect(*dot)),
            "{lit:?} in {edited:?}"
        );
    }

    /// Enter and leaving the box both commit; Escape leaves the file as it was.
    #[test]
    fn a_wide_field_commits_on_enter_or_blur_and_drops_what_escape_typed() {
        const TYPED: &str = "0xfeed";

        let (stage2, _) = apply(&Fresh::Stage2Program.bytes().unwrap(), &[]).unwrap();
        let field = stage2
            .iter()
            .find(|field| {
                (field.spec.legal)().is_empty() && matches!(field.spec.control, ControlKind::Number)
            })
            .expect("the Stage 2 declares a wide unclassified field");
        assert_ne!(field.value, TYPED);

        /// What the last frame committed, and whether the typed text is still held.
        fn exit(field: &Field, focused: bool, events: Vec<egui::Event>) -> (Option<String>, bool) {
            let ctx = testing::context();
            let mut got = None;
            let mut held = false;
            // The first frame opens the box; the second sends the key or click that
            // leaves it.
            for events in [Vec::new(), events] {
                testing::run(&ctx, headless(events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let id = ui.id().with(("wide", field.path.as_str()));
                        ui.data_mut(|data| data.insert_temp(id, TYPED.to_string()));
                        if focused {
                            ui.memory_mut(|memory| memory.request_focus(id));
                        }
                        got = wide(ui, field);
                        held = ui.data(|data| data.get_temp::<String>(id).is_some());
                    });
                });
            }
            (got, held)
        }

        let key = |key| vec![testing::key(key)];

        assert_eq!(
            exit(field, true, Vec::new()),
            (None, true),
            "a half-typed value stays in the box",
        );
        assert_eq!(
            exit(field, true, key(egui::Key::Enter)),
            (Some(TYPED.to_string()), false),
        );
        assert_eq!(
            exit(field, true, key(egui::Key::Escape)),
            (None, false),
            "escape drops what was typed",
        );
        assert_eq!(
            exit(field, false, Vec::new()),
            (Some(TYPED.to_string()), false),
            "leaving the box commits it",
        );
    }

    #[test]
    fn a_lamp_writes_the_spelling_its_field_lists() {
        let (stage4, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let field = stage4
            .iter()
            .find(|field| matches!(field.spec.control, ControlKind::Toggle))
            .expect("a stage 4 program has switches");

        let switched = |legal: &[String]| -> Option<String> {
            let ctx = testing::context();
            let mut got = None;
            let mut at = egui::Pos2::ZERO;
            // The first pass lays the lamp out; the second clicks the rect it claimed.
            for pass in 0..2 {
                let events = match pass {
                    0 => Vec::new(),
                    _ => testing::click(at),
                };
                testing::run(&ctx, headless(events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let row = ui.horizontal(|ui| toggle(ui, field, legal));
                        got = row.inner;
                        at = row.response.rect.center();
                    });
                });
            }
            got
        };

        let named: Vec<String> = ["Off", "On"].iter().map(|word| word.to_string()).collect();
        assert_eq!(switched(&named).as_deref(), Some("On"));

        let plain: Vec<String> = ["false", "true"]
            .iter()
            .map(|word| word.to_string())
            .collect();
        let other = (field.value != "true").to_string();
        assert_eq!(switched(&plain), Some(other));
    }

    #[test]
    fn a_click_on_a_step_moves_only_that_steps_bits() {
        for step in 0..8 {
            let moved = stepped(0, step, 8, 2, PackedOrder::LowFirst);
            assert_eq!(moved, Some(1 << (2 * step)), "step {step}");
        }
        // HighFirst numbers the steps down from the top of the word.
        assert_eq!(stepped(0, 0, 8, 2, PackedOrder::HighFirst), Some(1 << 14));
        assert_eq!(stepped(0, 7, 8, 2, PackedOrder::HighFirst), Some(1));
        // A step at the top of its range wraps to zero and leaves its neighbors alone.
        let three = 0b11;
        assert_eq!(
            stepped((three << 2) | three, 1, 8, 2, PackedOrder::LowFirst),
            Some(three),
        );
        // A step outside the pattern, or a width no stored word can hold, addresses no
        // bits, never another step's.
        assert_eq!(stepped(0, 8, 8, 2, PackedOrder::LowFirst), None);
        assert_eq!(stepped(0, 8, 8, 2, PackedOrder::HighFirst), None);
        assert_eq!(stepped(0, 4, 8, 16, PackedOrder::LowFirst), None);
        assert_eq!(stepped(0, 0, 8, 65, PackedOrder::LowFirst), None);
    }

    /// A register is nine fields; moving one bar does not rewrite the other eight.
    #[test]
    fn a_register_writes_only_the_bars_that_moved() {
        let (fields, _) = apply(&Fresh::Stage4Program.bytes().unwrap(), &[]).unwrap();
        let run: Vec<Part> = fields
            .iter()
            .filter(|field| ranked(field).is_some() && field.path.starts_with("organ_a."))
            .take(drawbar_widget::BARS)
            .map(|field| Part {
                field,
                morphs: Default::default(),
            })
            .collect();
        assert_eq!(run.len(), drawbar_widget::BARS);

        let was = [0_u8; drawbar_widget::BARS];
        let mut now = was;
        now[2] = 8;
        assert_eq!(
            bar_sets(&run, &was, &now),
            [(run[2].field.path.clone(), "8".to_string())],
        );
        assert!(bar_sets(&run, &was, &was).is_empty());
    }

    /// Every field lands in exactly one section.
    #[test]
    fn a_body_with_no_layout_falls_into_the_sections_its_paths_name() {
        let titles = |bytes: Vec<u8>| -> Vec<String> {
            let (fields, _) = apply(&bytes, &[]).unwrap();
            let groups = prefixes(&fields);
            assert_eq!(
                fields.len(),
                groups.iter().map(|group| group.rows.len()).sum::<usize>(),
            );
            groups.into_iter().map(|group| group.title).collect()
        };
        let stage4 = titles(Fresh::Stage4Program.bytes().unwrap());
        assert_eq!(stage4.first().map(String::as_str), Some("General"));
        assert!(stage4.contains(&"Organ a".to_string()), "{stage4:?}");

        let stage2 = titles(Fresh::Stage2Program.bytes().unwrap());
        assert!(stage2.contains(&"Slot a — organ".to_string()), "{stage2:?}");
        assert!(
            stage2.contains(&"Slot a organ preset 1".to_string()),
            "{stage2:?}"
        );
        assert_eq!(titles(Fresh::Stage3Synth.bytes().unwrap()), ["General"]);
    }

    /// ⚠️ The nav row is the only way into a section. A chip past the right edge cannot be
    /// clicked, and a chip drawn over another hides both.
    #[test]
    fn every_nav_chip_keeps_its_own_room_at_every_width() {
        let bytes = Fresh::Stage3Program.bytes().unwrap();
        let (fields, _) = apply(&bytes, &[]).unwrap();
        let decoded =
            drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).expect("it decodes");
        let doc = of(&decoded, &fields);
        assert!(doc.sections.len() > 20, "{} sections", doc.sections.len());

        let ctx = testing::context();
        for width in [320.0, 480.0, 660.0, 900.0] {
            let mut state = State::default();
            let mut room = (egui::Rect::NOTHING, egui::Rect::NOTHING);
            let screen = testing::screen(egui::vec2(width, 540.0), Vec::new());
            let output = testing::run(&ctx, screen, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    nav(ui, &mut state, &doc);
                    room = (ui.max_rect(), ui.min_rect());
                });
            });
            let (page, took) = room;
            assert!(
                took.right() <= page.right(),
                "the nav row runs {} past the right edge of a {width} wide page",
                took.right() - page.right(),
            );

            let painted = testing::painted(&output);
            for section in &doc.sections {
                assert!(
                    painted.iter().any(|word| word.text == section.title),
                    "{} is not on a {width} wide nav row",
                    section.title,
                );
            }
            for (nth, word) in painted.iter().enumerate() {
                for other in &painted[nth + 1..] {
                    let shared = word.rect.intersect(other.rect);
                    assert!(
                        shared.width() <= 0.0 || shared.height() <= 0.0,
                        "{} and {} overlap at {width} wide",
                        word.text,
                        other.text,
                    );
                }
            }
        }
    }
}
