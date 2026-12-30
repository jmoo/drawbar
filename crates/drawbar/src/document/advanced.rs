//! The Advanced face: the field table and the record beside it.
//!
//! The table is the only control here. The record lists what the container says and, for
//! something read from the instrument, what the instrument says about the slot it came
//! from.

use drawbar_format::fields::{accepted, Field};
use drawbar_usb::{Location, ObjectClass};
use eframe::egui;

use super::controls::{self, Sets};
use super::field;
use crate::app;
use crate::device::{Device, DeviceCmd};
use crate::icon::{icon, Glyph};
use crate::strings;
use crate::workspace::LocalEntity;

/// A read the Advanced face asked the instrument for.
pub struct SlotDetails {
    pub class: ObjectClass,
    pub at: Location,
}

/// The table's columns, left to right, each wide enough for its longest value in an ne5
/// body. The widths are fixed so that a column lines up down hundreds of rows.
const COLUMNS: [(&str, f32); 6] = [
    ("Path", 250.0),
    ("Bits", 74.0),
    ("Control", 110.0),
    ("Raw", 150.0),
    ("Writes · editable", 140.0),
    ("", 20.0),
];

const ROW: f32 = 22.0;
/// The label column of a record block.
const LABEL: f32 = 110.0;
/// The page's left margin.
const PAD: f32 = 12.0;
const MONO: f32 = 10.5;
const HEAD: f32 = 9.0;
const HEAD_ROW: f32 = 14.0;

/// The horizontal inset a `TextEdit` gives its text.
const BOX_PAD: f32 = 4.0;

/// A cell being typed into, and what the library said about it last.
#[derive(Default)]
struct Cell {
    path: String,
    text: String,
    /// The first frame the cell is open, so focus is taken once.
    fresh: bool,
    /// The library's refusal. While it is set the cell stays in edit.
    error: Option<String>,
}

#[derive(Default)]
pub struct Advanced {
    /// Narrows the table by path or label.
    filter: String,
    cell: Cell,
}

impl Advanced {
    /// What the file says about itself: the facts the document was built from, read here
    /// and written back unchanged.
    pub fn about(ui: &mut egui::Ui, rows: &[(&'static str, String, String)]) {
        controls::heading(
            ui,
            "About this file",
            "what the file says about itself, read here and written back unchanged",
            None,
        );
        facts(ui, rows);
    }

    /// The whole body as a table: every field the library declares, engineering-only
    /// ones included, each value editable by the spelling `set_field` takes.
    ///
    /// Nothing is hidden or prettified: an unrecognized value is spelled `unknown (9)` and
    /// that spelling is accepted back, and a field the Basic face does not draw is an
    /// ordinary row with a flag.
    pub fn table(&mut self, ui: &mut egui::Ui, table: &Table<'_>, sets: &mut Sets) {
        let quiet = app::caption(ui.visuals());
        let rows: Vec<&Field> = table
            .fields
            .iter()
            .filter(|field| self.matches(field))
            .collect();
        controls::heading(
            ui,
            "Every field",
            "registry order · Raw is the value as last saved; type in Writes to change it. A \
             value is taken as spelled and refused if the field cannot hold it",
            Some((&table.count(&rows), quiet)),
        );
        ui.horizontal(|ui| {
            ui.add_space(PAD);
            ui.label(egui::RichText::new("Filter").small().color(quiet));
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .desired_width(200.0)
                    .hint_text("path or name"),
            );
        });
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.add_space(PAD);
            ui.spacing_mut().item_spacing.x = 10.0;
            for (head, width) in COLUMNS {
                cell(
                    ui,
                    &head.to_uppercase(),
                    egui::vec2(width, HEAD_ROW),
                    egui::FontId::proportional(HEAD),
                    quiet,
                );
            }
        });
        ui.separator();

        // Declaration order, which is the order the body is laid out in.
        for field in rows {
            self.row(ui, field, table, sets);
        }
    }

    fn row(&mut self, ui: &mut egui::Ui, field: &Field, table: &Table<'_>, sets: &mut Sets) {
        let visuals = ui.visuals().clone();
        let changed = table.changed.contains(&field.path);
        let hidden = !table.shows(&field.path);
        let labeled = strings::known(&field.path);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
        if changed {
            ui.painter()
                .rect_filled(rect, 0.0, visuals.selection.bg_fill);
        }
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 10.0;
        row.add_space(PAD);
        let ink = match hidden {
            true => app::caption(&visuals),
            false => visuals.weak_text_color(),
        };
        let mono = egui::FontId::monospace(MONO);
        let kind = field::kind_word(field);
        let cells = [
            (field.path.as_str(), mono.clone(), ink),
            (field.spec.placement, mono.clone(), app::caption(&visuals)),
            (
                kind.as_str(),
                egui::FontId::proportional(MONO),
                app::caption(&visuals),
            ),
            (table.raw(&field.path), mono, ink),
        ];
        for ((text, font, ink), (_, width)) in cells.into_iter().zip(COLUMNS) {
            cell(&mut row, text, egui::vec2(width, ROW), font, ink);
        }
        let text = self.writes(&mut row, field, sets);
        if let Some((glyph, tint)) = flag(changed, hidden, labeled, &visuals) {
            icon(&mut row, glyph, 11.0, tint);
        }

        // ⚠️ Asked only of the row under the pointer. Enumerating a field walks every
        // bit pattern it can hold, and a body has hundreds of fields in one table.
        for under in [Some(response), text].into_iter().flatten() {
            if under.hovered() {
                under.on_hover_text(hover(field, table, hidden, labeled));
            }
        }
    }

    /// The editable column. Clicking a value opens a box, which commits when it loses
    /// focus and stays open with the typed text while the library refuses it. A read-only
    /// value is plain text.
    ///
    /// Returns the read-only text, which covers the row under it and so needs the row's
    /// hover text for itself.
    fn writes(
        &mut self,
        ui: &mut egui::Ui,
        field: &Field,
        sets: &mut Sets,
    ) -> Option<egui::Response> {
        let width = COLUMNS[4].1;
        if field.spec.read_only.is_some() {
            let font = egui::FontId::monospace(MONO);
            let ink = app::caption(ui.visuals());
            let size = egui::vec2(width, ROW);
            return Some(cell(ui, &field.value, size, font, ink));
        }
        if self.cell.path != field.path {
            let drawn = held(ui, &field.value, width);
            if drawn.on_hover_text("click to type a value").clicked() {
                self.cell = Cell {
                    path: field.path.clone(),
                    text: field.value.clone(),
                    fresh: true,
                    error: None,
                };
            }
            return None;
        }

        let response = ui.add_sized(
            [width, ROW - 4.0],
            egui::TextEdit::singleline(&mut self.cell.text).font(egui::FontId::monospace(MONO)),
        );
        // ⚠️ Taken once: asking for focus every frame would keep the cell from ever losing
        // it.
        if self.cell.fresh {
            self.cell.fresh = false;
            response.request_focus();
            // Select all, so typing replaces the value.
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(self.cell.text.chars().count()),
            );
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), response.id);
            }
        }
        if let Some(why) = &self.cell.error {
            ui.label(
                egui::RichText::new(why)
                    .small()
                    .color(crate::app::bad(ui.visuals())),
            );
        }
        // ⚠️ Keys are read only when this cell loses focus. Read from the window, an Enter
        // pressed anywhere would resubmit every open cell, a refused one included.
        if !response.lost_focus() {
            return None;
        }
        let (escaped, entered) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Enter),
            )
        });
        if escaped {
            self.cell = Cell::default();
            return None;
        }
        // Losing focus while a refusal shows keeps the cell open, since the typed value is
        // the only copy of what the operator meant. Enter tries again.
        if self.cell.error.is_some() && !entered {
            return None;
        }
        let typed = self.cell.text.trim().to_string();
        if typed == field.value {
            self.cell = Cell::default();
            return None;
        }
        sets.push((field.path.clone(), typed));
        None
    }

    fn matches(&self, field: &Field) -> bool {
        let wanted = self.filter.trim().to_ascii_lowercase();
        if wanted.is_empty() {
            return true;
        }
        field.path.to_ascii_lowercase().contains(&wanted)
            || strings::label(&field.path)
                .to_ascii_lowercase()
                .contains(&wanted)
    }

    /// Forget the cell being typed into.
    ///
    /// ⚠️ One table serves every tab, and a cell is remembered by its path, which two
    /// documents of the same format share. Left open, a half-typed value would follow the
    /// operator into the next document and land there on Enter.
    pub(super) fn leave(&mut self) {
        self.cell = Cell::default();
    }

    /// The path of the cell being typed into, if any.
    #[cfg(test)]
    pub(super) fn editing(&self) -> Option<&str> {
        (!self.cell.path.is_empty()).then_some(self.cell.path.as_str())
    }

    /// Open a cell as a click would, for a test that cannot click.
    #[cfg(test)]
    pub(super) fn pretend_editing(&mut self, path: &str, typed: &str) {
        self.cell = Cell {
            path: path.to_string(),
            text: typed.to_string(),
            fresh: true,
            error: None,
        };
    }

    /// Report what the library said about the last cell edit.
    ///
    /// `Ok` closes the cell; a refusal leaves it open with the message beside it.
    pub fn settled(&mut self, outcome: Result<(), String>) {
        match outcome {
            Ok(()) => self.cell = Cell::default(),
            Err(why) => {
                self.cell.error = Some(why);
                // Refocus the cell so the operator can correct what was typed.
                self.cell.fresh = true;
            }
        }
    }

    /// The record, block by block: what the container states and what the instrument says
    /// about the slot it stands for. Each block is laid out like [`Advanced::about`].
    pub fn meta(ui: &mut egui::Ui, entity: &LocalEntity, device: &Device) -> Option<SlotDetails> {
        controls::heading(
            ui,
            "Container",
            "what the header states — read, checked and written back unchanged",
            None,
        );
        verify(ui, entity);
        facts(ui, &container(entity));

        let mut asked = None;
        if crate::device::slot_of(&device.state, entity).is_some() {
            controls::heading(ui, "On the instrument", "what its slot reports", None);
            asked = slot(ui, entity, device);
        }
        asked
    }
}

/// What the Advanced table reads besides the working fields: the decode of the bytes
/// this document was last saved as, the paths the two spell differently, and which
/// fields the Basic face draws at all.
pub struct Table<'a> {
    pub fields: &'a [Field],
    pub saved: &'a [Field],
    pub changed: &'a [String],
    pub doc: Option<&'a field::Doc<'a>>,
}

impl Table<'_> {
    /// The value this path held in the bytes the document was last saved as. A field the
    /// saved decode does not carry shows its current value.
    fn raw(&self, path: &str) -> &str {
        self.saved
            .iter()
            .chain(self.fields)
            .find(|field| field.path == path)
            .map_or("", |field| field.value.as_str())
    }

    fn shows(&self, path: &str) -> bool {
        self.doc.is_none_or(|doc| doc.shows(path))
    }

    /// The count beside the heading, over the rows the filter keeps.
    fn count(&self, rows: &[&Field]) -> String {
        let hidden = rows.iter().filter(|field| !self.shows(&field.path)).count();
        let changed = rows
            .iter()
            .filter(|field| self.changed.contains(&field.path))
            .count();
        let count = format!(
            "{} of {} rows · {hidden} hidden from Basic",
            rows.len(),
            self.fields.len()
        );
        match changed {
            0 => count,
            n => format!("{count} · {n} changed"),
        }
    }
}

/// What a row says under the pointer: what the field is, the value it was saved as when
/// Writes holds another, and what Writes accepts or why it takes nothing.
fn hover(field: &Field, table: &Table<'_>, hidden: bool, labeled: bool) -> String {
    let what = match labeled {
        true => strings::label(&field.path),
        false => "no label in this app's table yet".to_string(),
    };
    let hidden = match (hidden, field.spec.read_only) {
        (true, None) => {
            " · hidden from Basic: unused in this file's state, or placed nowhere; stored, \
                 valid and writable"
        }
        (true, Some(_)) => {
            " · hidden from Basic: unused in this file's state, or placed nowhere; stored \
                 and valid"
        }
        (false, _) => "",
    };
    let saved = match table.changed.contains(&field.path) {
        true => format!(" · changed, saved as {}", table.raw(&field.path)),
        false => String::new(),
    };
    if let Some(why) = field.spec.read_only {
        return format!("{what}{hidden}{saved} · read only: {why}");
    }
    let accepts = match (field.spec.legal)() {
        legal if legal.is_empty() => "its stored bits, as spelled".to_string(),
        legal => accepted(&legal),
    };
    format!("{what}{hidden}{saved} · accepts {accepts}")
}

/// One cell, drawn at its column's width and left-aligned under its heading. Returns the
/// text's own response.
fn cell(
    ui: &mut egui::Ui,
    text: &str,
    size: egui::Vec2,
    font: egui::FontId,
    ink: egui::Color32,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut cell = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    cell.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(ink))
            .truncate()
            .halign(egui::Align::LEFT),
    )
}

/// A record block: one row per fact, the label in its own column and the value with the
/// note after it.
pub fn facts(ui: &mut egui::Ui, rows: &[(&str, String, String)]) {
    let ink = ui.visuals().text_color();
    for (label, value, note) in rows {
        fact(ui, label, value, note, ink);
    }
}

/// One row of a record block, with the value in `ink`.
fn fact(ui: &mut egui::Ui, label: &str, value: &str, note: &str, ink: egui::Color32) {
    let quiet = app::caption(ui.visuals());
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        ui.spacing_mut().item_spacing.x = 10.0;
        cell(
            ui,
            label,
            egui::vec2(LABEL, ROW),
            egui::FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
        ui.label(
            egui::RichText::new(value)
                .font(egui::FontId::monospace(11.0))
                .color(ink),
        );
        if !note.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(note)
                        .font(egui::FontId::proportional(10.0))
                        .color(quiet),
                )
                .truncate(),
            );
        }
    });
}

/// The Writes column before a click opens its box: the value, drawn where the box will
/// show it.
fn held(ui: &mut egui::Ui, value: &str, width: f32) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, ROW - 4.0), egui::Sense::click());
    let visuals = ui.visuals();
    ui.painter().rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink2(egui::vec2(BOX_PAD, 0.0));
    crate::panel::cut(
        ui.painter(),
        inner.left(),
        rect.center().y,
        inner.width(),
        value,
        egui::TextFormat::simple(egui::FontId::monospace(MONO), visuals.text_color()),
    );
    response
}

/// The mark at the end of a row, by precedence: changed by the operator, then not drawn
/// on the Basic face, then unnamed in this app.
fn flag(
    changed: bool,
    hidden: bool,
    labeled: bool,
    visuals: &egui::Visuals,
) -> Option<(Glyph, egui::Color32)> {
    match (changed, hidden, labeled) {
        (true, _, _) => Some((Glyph::Pencil, app::warn(visuals))),
        (false, true, _) => Some((Glyph::EyeOff, app::caption(visuals))),
        (false, false, false) => Some((Glyph::Tag, app::caption(visuals))),
        (false, false, true) => None,
    }
}

/// Whether the bytes this app would write are the bytes it read. This is the only row
/// of the record that is a claim; the others report what was read.
fn verify(ui: &mut egui::Ui, entity: &LocalEntity) {
    let ink = entity.verify().color(ui.visuals());
    fact(
        ui,
        "Verify",
        entity.verify().badge(),
        &entity.verify().detail(),
        ink,
    );
    if let Some(e) = &entity.parse_error {
        ui.label(egui::RichText::new(e).color(crate::app::bad(ui.visuals())));
    }
}

/// What the container states about these bytes.
fn container(entity: &LocalEntity) -> Vec<(&str, String, String)> {
    let Some(container) = &entity.container else {
        return vec![(
            "Container",
            "none".to_string(),
            "these bytes carry no CBIN header, so there is nothing to read".to_string(),
        )];
    };
    vec![
        (
            "Generation",
            format!("{:?}", container.header.generation),
            String::new(),
        ),
        ("Format", container.tag(), String::new()),
        (
            "Version",
            container.header.version.to_string(),
            String::new(),
        ),
        (
            "Stored slot",
            stored_slot(container.header.slot()),
            String::new(),
        ),
        (
            "Body",
            format!("{} bytes", container.body_len()),
            String::new(),
        ),
        ("File", format!("{} bytes", entity.size()), String::new()),
        (
            container.checksum_label.trim_end_matches(':'),
            container.checksum.clone(),
            match container.checksum_ok {
                true => "matches the bytes".to_string(),
                false => "does not match the bytes".to_string(),
            },
        ),
    ]
}

/// The value a stored half holds when it names no position.
const NO_SLOT: u16 = 0xffff;

/// The stored slot, one-indexed as `BANK:SLOT`.
///
/// Library files hold `0xffff:0xffff` where slot files hold a bank and slot, because a
/// library object has no slot until an instrument gives it one.
fn stored_slot(slot: (u16, u16)) -> String {
    match slot {
        (NO_SLOT, NO_SLOT) => "none (a library file, not a slot save)".into(),
        (bank, slot) => format!("{}:{}", counted(bank), counted(slot)),
    }
}

/// One half of a stored slot, counted from one, or `none` for the none marker.
fn counted(half: u16) -> String {
    match half {
        NO_SLOT => "none".to_string(),
        half => (u32::from(half) + 1).to_string(),
    }
}

/// What the instrument says about the slot this stands for.
fn slot(ui: &mut egui::Ui, entity: &LocalEntity, device: &Device) -> Option<SlotDetails> {
    let (class, at) = crate::device::slot_of(&device.state, entity)?;
    let mut asked = None;
    facts(ui, &[("Slot", strings::place(class, at), String::new())]);
    let busy = device.state.in_flight.is_some();
    if ui
        .add_enabled(
            device.state.connected() && !busy,
            egui::Button::new("Read slot details"),
        )
        .on_disabled_hover_text("needs the instrument attached and idle")
        .clicked()
    {
        asked = Some(SlotDetails { class, at });
    }
    if device.state.detail.at != Some((class, at)) {
        return asked;
    }
    match &device.state.detail.info {
        Some(Some(info)) => {
            let (crc, note) = match info.crc32 {
                Some(crc) => (format!("{crc:#010x}"), String::new()),
                None => (
                    "none".to_string(),
                    "not checksummed for this class".to_string(),
                ),
            };
            facts(
                ui,
                &[
                    ("Name", format!("{:?}", info.name), String::new()),
                    ("Format", info.format.clone(), String::new()),
                    ("Version", info.version.to_string(), String::new()),
                    ("Body", format!("{} bytes", info.body_len), String::new()),
                    ("crc32", crc, note),
                ],
            );
        }
        Some(None) => {
            ui.label(egui::RichText::new("the slot is empty").weak());
        }
        None => {}
    }
    if let Some(deps) = &device.state.detail.deps {
        ui.separator();
        if deps.is_empty() {
            ui.label(egui::RichText::new("no dependencies").weak());
        }
        egui::Grid::new("deps").num_columns(3).show(ui, |ui| {
            for dep in deps {
                ui.label(egui::RichText::new(dep.class.label()).small().weak());
                ui.label(egui::RichText::new(format!("{:08x}", dep.id)).monospace());
                // The names come from the device; a file stores ids only.
                ui.label(dep.name.trim());
                ui.end_row();
            }
        });
    }
    asked
}

/// The reads the Advanced face asks for, in the order the CLI asks them: the slot's
/// info, then its dependencies where the instrument reports them for its class.
pub fn commands(details: SlotDetails) -> Vec<DeviceCmd> {
    let SlotDetails { class, at } = details;
    let deps = class
        .reports_dependencies()
        .then_some(DeviceCmd::Deps { class, at });
    std::iter::once(DeviceCmd::SlotInfo { class, at })
        .chain(deps)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Fresh;

    #[test]
    fn the_advanced_face_asks_dependencies_only_where_the_instrument_reports_them() {
        let at = Location { bank: 0, slot: 0 };
        let asks_deps = |class| {
            commands(SlotDetails { class, at })
                .iter()
                .any(|cmd| matches!(cmd, DeviceCmd::Deps { .. }))
        };
        assert!(asks_deps(ObjectClass::Program));
        assert!(!asks_deps(ObjectClass::Live));
        assert!(!asks_deps(ObjectClass::Settings));
    }

    #[test]
    fn a_changed_row_says_what_it_was_saved_as() {
        let bytes = Fresh::Program.bytes().expect("a fresh program");
        let (saved, _) = crate::fields::apply(&bytes, &[]).expect("a blank body reads");
        let (fields, edited) = crate::fields::apply(
            &bytes,
            &[("center_panel.gain".to_string(), "96".to_string())],
        )
        .expect("the set is legal");
        let changed = crate::fields::changed(&bytes, &edited);
        let table = Table {
            fields: &fields,
            saved: &saved,
            changed: &changed,
            doc: None,
        };
        let field = |path: &str| {
            fields
                .iter()
                .find(|field| field.path == path)
                .unwrap_or_else(|| panic!("{path} is declared"))
        };
        let was = table.raw("center_panel.gain");
        assert_ne!(was, "96", "Raw holds the saved value");

        let gain = hover(field("center_panel.gain"), &table, false, true);
        assert!(gain.contains(&format!("saved as {was}")), "{gain}");
        let split = hover(field("center_panel.split"), &table, false, true);
        assert!(!split.contains("saved as"), "{split}");
    }

    /// A signed field stores its negative half last, and a four-bit table has patterns
    /// without a name. The tooltip gives the range and the names all the same.
    #[test]
    fn a_long_list_of_values_says_its_range_or_its_names() {
        let bytes = Fresh::Stage4Program.bytes().unwrap();
        let (fields, _) = crate::fields::apply(&bytes, &[]).unwrap();
        let table = Table {
            fields: &fields,
            saved: &fields,
            changed: &[],
            doc: None,
        };
        let said = |path: &str| {
            let field = fields.iter().find(|field| field.path == path).unwrap();
            hover(field, &table, false, false)
        };
        let mid = said("organ_fx.amp_sim_eq_mid");
        assert!(mid.ends_with("accepts -60 .. 60"), "{mid}");
        let pan = said("synth_a_pan");
        assert!(pan.ends_with("accepts -30 .. 30"), "{pan}");
        let reverb = said("organ_fx.reverb_type");
        assert!(reverb.contains("Spring, "), "{reverb}");
        assert!(reverb.ends_with("Cathedral Chorale"), "{reverb}");
    }

    #[test]
    fn a_signed_row_says_the_lowest_and_highest_value_it_takes() {
        let bytes = crate::workspace::Fresh::Electro7Program.bytes().unwrap();
        let fields = crate::fields::apply(&bytes, &[]).unwrap().0;
        let table = Table {
            fields: &fields,
            saved: &fields,
            changed: &[],
            doc: None,
        };
        let treble = fields
            .iter()
            .find(|field| field.path == "organ_fx.amp_sim_eq_treb")
            .unwrap();
        let said = hover(treble, &table, false, false);
        assert!(said.ends_with("accepts -60 .. 60"), "{said}");
    }

    #[test]
    fn a_read_only_row_says_why_and_opens_no_box() {
        use crate::testing;
        let bytes = Fresh::Electro7Program.bytes().unwrap();
        let fields = crate::fields::apply(&bytes, &[]).unwrap().0;
        let named = |path: &str| fields.iter().find(|field| field.path == path).unwrap();
        let click = |field: &Field| {
            let ctx = testing::context();
            let mut advanced = Advanced::default();
            let mut sets = Sets::new();
            let mut frame = |events: Vec<egui::Event>| {
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                testing::run(&ctx, input, |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| advanced.writes(ui, field, &mut sets));
                })
            };
            let output = frame(vec![]);
            let at = testing::rects(&output)
                .into_iter()
                .map(|drawn| drawn.rect)
                .find(|rect| (rect.width() - COLUMNS[4].1).abs() < 1.0)
                .map_or(egui::pos2(20.0, 20.0), |rect| rect.center());
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(at), press(true)]);
            frame(vec![press(false)]);
            advanced.editing().map(str::to_string)
        };
        assert_eq!(
            click(named("synth_data.mode")).as_deref(),
            Some("synth_data.mode"),
            "a click opens a field that can be set"
        );
        let table = Table {
            fields: &fields,
            saved: &fields,
            changed: &[],
            doc: None,
        };
        for path in [
            "version_echo",
            "piano.model_id",
            "synth_data.sample_id",
            "synth_data.sample_number",
        ] {
            assert_eq!(click(named(path)), None, "{path}");
            for hidden in [false, true] {
                let said = hover(named(path), &table, hidden, false);
                assert!(said.contains("read only"), "{said}");
                assert!(!said.contains("accepts"), "{said}");
                assert!(!said.contains("writable"), "{said}");
                assert_eq!(said.contains("hidden from Basic"), hidden, "{said}");
            }
        }
        let said = hover(named("synth_data.mode"), &table, true, false);
        assert!(said.contains("stored, valid and writable"), "{said}");
    }

    /// What the pointer reads resting on each column of the row at `path`, at the left of
    /// the cell where its text is, and then on the blank after the last one.
    fn rested(path: &str) -> [String; 6] {
        use crate::testing;
        let bytes = Fresh::Electro7Program.bytes().unwrap();
        let fields = crate::fields::apply(&bytes, &[]).unwrap().0;
        let field = fields.iter().find(|field| field.path == path).unwrap();
        let table = Table {
            fields: &fields,
            saved: &fields,
            changed: &[],
            doc: None,
        };
        std::array::from_fn(|column| {
            let ctx = testing::context();
            ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
            let mut advanced = Advanced::default();
            let mut sets = Sets::new();
            let drawn = std::cell::Cell::new(egui::Rect::NOTHING);
            let mut frame = |events: Vec<egui::Event>| {
                let input = testing::screen(egui::vec2(1400.0, 400.0), events);
                testing::run(&ctx, input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = egui::vec2(ui.available_width(), ROW);
                        drawn.set(egui::Rect::from_min_size(ui.cursor().min, size));
                        advanced.row(ui, field, &table, &mut sets);
                    });
                })
            };
            let before = testing::words(&frame(vec![]));
            let row = drawn.get();
            let left: f32 = COLUMNS[..column.min(5)].iter().map(|(_, w)| w + 10.0).sum();
            let at = egui::pos2(row.left() + PAD + left + 8.0, row.center().y);
            let at = if column == 5 {
                egui::pos2(row.right() - 4.0, at.y)
            } else {
                at
            };
            frame(vec![egui::Event::PointerMoved(at)]);
            for _ in 0..4 {
                frame(vec![]);
            }
            let after = testing::words(&frame(vec![]));
            after[before.len()..].join(" ")
        })
    }

    #[test]
    fn a_read_only_value_says_why_under_the_pointer() {
        const WRITES: usize = 4;
        const BLANK: usize = 5;
        let editable = rested("synth_data.mode");
        assert_eq!(editable[WRITES], "click to type a value");
        assert!(editable[BLANK].contains("accepts"), "{editable:?}");
        for path in [
            "version_echo",
            "piano.model_id",
            "synth_data.sample_id",
            "synth_data.sample_number",
        ] {
            let said = rested(path);
            assert!(said[WRITES].contains("read only: "), "{path}: {said:?}");
            assert_eq!(said[WRITES], said[BLANK], "{path}");
        }
    }

    #[test]
    fn the_table_counts_its_changed_rows_only_when_there_are_some() {
        let bytes = Fresh::Program.bytes().expect("a fresh program");
        let (fields, edited) = crate::fields::apply(
            &bytes,
            &[("center_panel.gain".to_string(), "96".to_string())],
        )
        .expect("the set is legal");
        let changed = crate::fields::changed(&bytes, &edited);
        let rows: Vec<&Field> = fields.iter().collect();
        let table = |changed| Table {
            fields: &fields,
            saved: &fields,
            changed,
            doc: None,
        };

        let edited = table(&changed).count(&rows);
        assert!(edited.ends_with("· 1 changed"), "{edited}");
        let untouched = table(&[]).count(&rows);
        assert!(!untouched.contains("changed"), "{untouched}");
    }

    #[test]
    fn a_stored_slot_counts_from_one_and_names_a_half_that_holds_no_position() {
        assert_eq!(stored_slot((0, 0)), "1:1");
        assert_eq!(stored_slot((6, 3)), "7:4");
        assert_eq!(
            stored_slot((NO_SLOT, NO_SLOT)),
            "none (a library file, not a slot save)"
        );
        assert_eq!(stored_slot((NO_SLOT, 5)), "none:6");
        assert_eq!(stored_slot((5, NO_SLOT)), "6:none");
        assert_eq!(stored_slot((0xfffe, 0xfffe)), "65535:65535");
    }
}
