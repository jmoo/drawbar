//! What a format holds, as the Advanced face states it: one row per capability the
//! instrument editors know, each in the state this format puts it in.
//!
//! A field the format lacks is absent from the Basic face. This table records the absence,
//! so the reader can tell a missing knob from a bug.

use eframe::egui;

use super::controls;
use crate::app;
use crate::icon::{painted, Glyph};
use crate::panel::cut;

/// How one capability stands in one format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Editable,
    ReadOnly,
    /// The format has no such field.
    Absent,
    /// The bytes can only be made by encoding audio, which this page cannot do yet.
    NeedsEncode,
    /// A round trip the test suite proves byte for byte.
    Verified,
}

impl State {
    fn glyph(self) -> Glyph {
        match self {
            State::Editable => Glyph::Check,
            State::ReadOnly => Glyph::Eye,
            State::Absent => Glyph::Minus,
            State::NeedsEncode => Glyph::CircleAlert,
            State::Verified => Glyph::CircleCheck,
        }
    }

    fn ink(self, visuals: &egui::Visuals) -> egui::Color32 {
        match self {
            State::Editable | State::Verified => app::good(visuals),
            State::ReadOnly | State::Absent => app::caption(visuals),
            State::NeedsEncode => app::warn(visuals),
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            State::Editable => "editable",
            State::ReadOnly => "read-only",
            State::Absent => "not in this format",
            State::NeedsEncode => "needs an encode",
            State::Verified => "verified",
        }
    }
}

/// The capabilities of the instrument editor, in the order every format's table lists
/// them.
pub const NAMES: [&str; 18] = [
    "name",
    "category / sub",
    "key zones: root / top / low",
    "velocity layers",
    "per-zone gain / detune",
    "per-key table",
    "instrument gain",
    "loop points / crossfade",
    "loop decay / detune",
    "release samples",
    "pedal resonance samples",
    "sound parameters",
    "stereo / channels",
    "replace / add a stroke",
    "cut / move / drop strokes",
    "size trim",
    "write to the instrument",
    "byte-exact round trip",
];

/// How one format stands on each of [`NAMES`], in the same order, with the format's own
/// note.
pub type Stands = [(State, &'static str); 18];

/// Each of [`NAMES`] with how `stands` has it.
pub fn rows(stands: &Stands) -> impl Iterator<Item = Row> + '_ {
    NAMES.iter().zip(stands).map(|(name, (state, note))| Row {
        name,
        state: *state,
        note,
    })
}

/// One capability as one format holds it. `note` is the format's own detail (an offset,
/// a limit, a bank) and may be empty.
pub struct Row {
    pub name: &'static str,
    pub state: State,
    pub note: &'static str,
}

/// Where an edited field lands in the file: the offset, what is there, and a note.
pub struct Offset {
    pub at: String,
    pub holds: String,
    pub note: &'static str,
}

/// One thing the file says about itself: what it is called, what it reads, and a note.
pub struct Fact {
    pub key: &'static str,
    pub value: String,
    pub note: &'static str,
}

const ROW_H: f32 = 22.0;
const PAD: f32 = 12.0;
const COLUMN_MIN: f32 = 280.0;
const GLYPH: f32 = 12.0;
const NAME: f32 = 11.0;
const NOTE: f32 = 10.0;
const GAP: f32 = 7.0;

/// The capability table under its heading: `live · read · absent` at the right, the
/// absent ones named in the note, the rows in as many columns as the width allows.
pub fn table(ui: &mut egui::Ui, stands: &Stands) {
    let rows: Vec<Row> = rows(stands).collect();
    let count = |state: State| rows.iter().filter(|row| row.state == state).count();
    let live = count(State::Editable) + count(State::Verified);
    let absent: Vec<&str> = rows
        .iter()
        .filter(|row| row.state == State::Absent)
        .map(|row| row.name)
        .collect();
    let badge = format!(
        "{live} live · {} read · {} absent",
        count(State::ReadOnly),
        absent.len()
    );
    let note = match absent.len() {
        0 => "every capability this editor knows is live on this format".to_string(),
        n => format!(
            "not in this format: {}{}",
            absent
                .iter()
                .take(3)
                .copied()
                .collect::<Vec<_>>()
                .join(", "),
            match n > 3 {
                true => format!(" +{}", n - 3),
                false => String::new(),
            }
        ),
    };
    let quiet = app::caption(ui.visuals());
    controls::heading(ui, "What this format holds", &note, Some((&badge, quiet)));

    let width = (ui.available_width() - PAD * 2.0).max(1.0);
    let columns = ((width / COLUMN_MIN).floor() as usize).max(1);
    let per_column = rows.len().div_ceil(columns).max(1);
    let column_w = width / columns as f32;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), per_column as f32 * ROW_H),
        egui::Sense::hover(),
    );
    for (index, row) in rows.iter().enumerate() {
        let column = index / per_column;
        let line = index % per_column;
        let cell = egui::Rect::from_min_size(
            egui::pos2(
                rect.left() + PAD + column as f32 * column_w,
                rect.top() + line as f32 * ROW_H,
            ),
            egui::vec2(column_w - PAD, ROW_H),
        );
        capability(ui, cell, row);
    }
    ui.add_space(6.0);
}

fn capability(ui: &mut egui::Ui, cell: egui::Rect, row: &Row) {
    let visuals = ui.visuals().clone();
    let painter = ui.painter().clone();
    let glyph = egui::Rect::from_center_size(
        egui::pos2(cell.left() + GLYPH / 2.0, cell.center().y),
        egui::Vec2::splat(GLYPH),
    );
    painted(ui, row.state.glyph(), glyph, row.state.ink(&visuals));
    let ink = match row.state {
        State::Absent => app::caption(&visuals),
        _ => visuals.weak_text_color(),
    };
    let name = painter.layout_no_wrap(row.name.to_string(), egui::FontId::proportional(NAME), ink);
    let left = glyph.right() + GAP;
    painter.galley(
        egui::pos2(left, cell.center().y - name.size().y / 2.0),
        name.clone(),
        ink,
    );
    let after = left + name.size().x + GAP;
    let detail = match row.note.is_empty() {
        true => row.state.word(),
        false => row.note,
    };
    cut(
        &painter,
        after,
        cell.center().y,
        cell.right() - after,
        detail,
        egui::TextFormat::simple(egui::FontId::proportional(NOTE), app::caption(&visuals)),
    );
    let hint = match row.note.is_empty() {
        true => row.state.word().to_string(),
        false => format!("{} — {}", row.state.word(), row.note),
    };
    ui.interact(
        cell,
        ui.id().with(("capability", row.name)),
        egui::Sense::hover(),
    )
    .on_hover_text(hint);
}

/// The offsets under their heading: three columns, mono for the two that are figures.
pub fn offsets(ui: &mut egui::Ui, rows: &[Offset]) {
    controls::heading(
        ui,
        "Offsets",
        "where each edited field lands in the file",
        None,
    );
    for row in rows {
        three(ui, (&row.at, true), &row.holds, row.note);
    }
}

/// What the file says about itself, under its heading.
pub fn about(ui: &mut egui::Ui, rows: &[Fact]) {
    controls::heading(
        ui,
        "About this file",
        "what the file says about itself, read here and written back unchanged",
        None,
    );
    facts(ui, rows);
}

/// What the file says about itself: the same three columns, with the key in proportional
/// type.
pub fn facts(ui: &mut egui::Ui, rows: &[Fact]) {
    for row in rows {
        three(ui, (row.key, false), &row.value, row.note);
    }
}

/// One row of the three-column record: a key, a mono value, and a note. A value with no
/// note runs on through the note's column.
fn three(ui: &mut egui::Ui, key: (&str, bool), value: &str, note: &str) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_H),
        egui::Sense::hover(),
    );
    let visuals = ui.visuals().clone();
    let painter = ui.painter();
    painter.hline(
        rect.x_range(),
        rect.top() + 0.5,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
    );
    let inner = rect.shrink2(egui::vec2(PAD, 0.0));
    let track = inner.width() / 3.8;
    let (text, mono) = key;
    let value_end = match note.is_empty() {
        true => inner.right(),
        false => inner.left() + track * 2.0 - GAP,
    };
    let cells = [
        (
            text,
            match mono {
                true => egui::FontId::monospace(NAME),
                false => egui::FontId::proportional(NAME),
            },
            visuals.weak_text_color(),
            inner.left()..inner.left() + track - GAP,
        ),
        (
            value,
            egui::FontId::monospace(NAME),
            visuals.text_color(),
            inner.left() + track..value_end,
        ),
        (
            note,
            egui::FontId::proportional(NOTE),
            app::caption(&visuals),
            inner.left() + track * 2.0..inner.right(),
        ),
    ];
    for (text, font, ink, span) in cells {
        cut(
            painter,
            span.start,
            rect.center().y,
            span.end - span.start,
            text,
            egui::TextFormat::simple(font, ink),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, context, words};

    #[test]
    fn the_badge_counts_and_the_note_names_what_is_absent() {
        let mut stands: Stands = [(State::Editable, ""); 18];
        stands[7] = (State::ReadOnly, "baked");
        stands[9] = (State::Absent, "");
        stands[17] = (State::Verified, "");
        let output = testing::run(&context(), egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| table(ui, &stands));
        });
        let painted = words(&output);
        assert!(
            painted.contains(&"16 live · 1 read · 1 absent".to_string()),
            "{painted:?}"
        );
        assert!(
            painted
                .iter()
                .any(|word| word.starts_with("not in this format: release samples")),
            "{painted:?}"
        );
        for row in rows(&stands) {
            assert!(
                painted.contains(&row.name.to_string()),
                "{} not painted",
                row.name
            );
        }
        assert!(
            painted.contains(&"editable".to_string()),
            "an empty note reads as the state's word"
        );
        assert!(painted.contains(&"baked".to_string()));
    }

    /// The words `rows` paint on a narrow page, and the rect the rows are laid out in.
    fn drawn(rows: &[Fact]) -> (Vec<testing::Word>, egui::Rect) {
        let mut page = egui::Rect::NOTHING;
        let output = testing::run(
            &context(),
            testing::screen(egui::vec2(400.0, 200.0), Vec::new()),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    page = ui.max_rect();
                    facts(ui, rows);
                });
            },
        );
        (testing::painted(&output), page)
    }

    #[test]
    fn a_long_key_and_value_are_cut_before_the_next_column() {
        let key = "a key far wider than its column on a narrow page";
        let value = "a value far wider than its column on a narrow page";
        let note = "a note far wider than its column on a narrow page";
        let (said, page) = drawn(&[Fact {
            key,
            value: value.to_string(),
            note,
        }]);
        let [key, value, note] = [key, value, note].map(|text| testing::where_(&said, text));
        assert!(
            key.right() < value.left(),
            "the key at {key:?} runs into the value at {value:?}"
        );
        assert!(
            value.right() < note.left(),
            "the value at {value:?} runs into the note at {note:?}"
        );
        assert!(
            note.right() <= page.right() - PAD,
            "the note at {note:?} runs past the row's end at {}",
            page.right() - PAD
        );
    }

    #[test]
    fn a_value_with_no_note_runs_to_the_end_of_the_row() {
        let noted = "a value with a note, far wider than its column";
        let alone = "a value with no note, far wider than its column";
        let note = "the note";
        let (said, page) = drawn(&[
            Fact {
                key: "Noted",
                value: noted.to_string(),
                note,
            },
            Fact {
                key: "Alone",
                value: alone.to_string(),
                note: "",
            },
        ]);
        let note = testing::where_(&said, note);
        let alone = testing::where_(&said, alone);
        assert!(
            alone.right() > note.left(),
            "the noteless value at {alone:?} stops before the note's column at {}",
            note.left()
        );
        assert!(
            alone.right() <= page.right() - PAD,
            "the noteless value at {alone:?} runs past the row's end at {}",
            page.right() - PAD
        );
    }
}
