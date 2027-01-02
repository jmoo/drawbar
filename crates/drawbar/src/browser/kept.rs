//! Kept apart: the changes the library shows beside it unmerged, one card per run, each
//! change taken or the run dismissed.

use eframe::egui;

use super::{Act, Ask, Browser, Item, Verb};
use crate::folders::Kept;
use crate::sheet;
use crate::store::KeptKind;

/// The widest Kept apart is.
const WIDTH: f32 = 560.0;

/// The most changes a card lists. Take all takes the rest too.
const ROWS: usize = 100;

/// What a card offers: whether each change can be taken, and whether the whole run can
/// be dismissed.
pub(crate) fn offers(kept: &Kept) -> (bool, bool) {
    (true, kept.dismissible)
}

impl Browser {
    /// Draw Kept apart while it shows and no question does.
    pub(super) fn kept_sheet(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        if self.folders.kept().is_empty() {
            self.show_kept = false;
        }
        if !self.show_kept {
            return;
        }
        let mut done = false;
        let mut dismiss = None;
        egui::Modal::new(egui::Id::new("browser_kept"))
            .frame(sheet::frame(&ctx.style().visuals))
            .show(ctx, |ui| {
                ui.set_width(sheet::width(ui.ctx(), WIDTH));
                ui.add_space(sheet::GAP * 4.0);
                sheet::section(ui, |ui| {
                    sheet::heading(ui, "Kept apart", None);
                    ui.add_space(sheet::GAP * 3.0);
                    egui::ScrollArea::vertical()
                        .id_salt("browser_kept_cards")
                        .max_height(sheet::middle(ui.ctx(), 240.0, 120.0))
                        .show(ui, |ui| {
                            for kept in self.folders.kept() {
                                card(ui, kept, acts, &mut dismiss, &mut done);
                                ui.add_space(sheet::GAP * 3.0);
                            }
                        });
                });
                sheet::foot(
                    ui,
                    |_| {},
                    |ui| {
                        if sheet::primary(ui, None, "Done").clicked() {
                            done = true;
                        }
                    },
                );
                if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                    done = true;
                }
            });
        if let Some(run) = dismiss {
            self.ask_dismiss_kept(run);
        }
        if done {
            self.show_kept = false;
        }
    }

    /// Ask before dismissing a run kept apart, which cannot be undone.
    pub(crate) fn ask_dismiss_kept(&mut self, run: toshokan::log::Run) {
        self.raise(Ask::new(
            "Dismiss these changes?".to_string(),
            Some("This cannot be undone, on any computer.".to_string()),
            Verb::Dismiss,
            vec![Act::DismissKept(Box::new(run))],
        ));
    }
}

/// One run's card: who and when, each change with what can be done with it, and what
/// can be done with the whole run.
fn card(
    ui: &mut egui::Ui,
    kept: &Kept,
    acts: &mut Vec<Act>,
    dismiss: &mut Option<toshokan::log::Run>,
    done: &mut bool,
) {
    let (each, whole) = offers(kept);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(egui::RichText::new(&kept.title).strong()).wrap());
        if kept.kind == KeptKind::Gap {
            ui.add(
                egui::Label::new(
                    egui::RichText::new("Waiting for the rest of these changes to sync.").weak(),
                )
                .wrap(),
            );
        }
        if kept.rows.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new("Nothing left to review.").weak()).wrap());
        }
        for row in kept.rows.iter().take(ROWS) {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(&row.said).wrap());
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| match (each && row.takes, row.id) {
                        (true, _) => {
                            if sheet::secondary(ui, None, "Take").clicked() {
                                acts.push(Act::TakeKept {
                                    run: Box::new(kept.run),
                                    changes: vec![row.key.clone()],
                                });
                            }
                        }
                        (false, Some(id)) if !row.takes => {
                            if sheet::secondary(ui, None, "Show file").clicked() {
                                acts.push(Act::Reveal(Item::Local(id)));
                                *done = true;
                            }
                        }
                        (false, _) => {}
                    },
                );
            });
        }
        let more = kept.rows.len().saturating_sub(ROWS);
        if more > 0 {
            let more = crate::strings::counted(more, "more change", "more changes");
            ui.add(egui::Label::new(egui::RichText::new(format!("and {more}")).weak()).wrap());
        }
        let takes = each && kept.rows.iter().filter(|row| row.takes).count() > 1;
        if takes || whole {
            ui.horizontal(|ui| {
                if takes && sheet::primary(ui, None, "Take all").clicked() {
                    acts.push(Act::TakeKept {
                        run: Box::new(kept.run),
                        changes: Vec::new(),
                    });
                }
                // Only a take settles a forgotten row, so a dismissal of nothing else does
                // nothing.
                let settles = kept.rows.is_empty() || kept.rows.iter().any(|row| !row.forgotten);
                ui.add_enabled_ui(settles, |ui| {
                    if whole && sheet::secondary(ui, None, "Dismiss…").clicked() {
                        *dismiss = Some(kept.run);
                    }
                });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a card of `rows` takeable changes says.
    fn words(rows: usize) -> Vec<String> {
        let (output, _) = drawn(&kept(&vec![false; rows]), Vec::new());
        crate::testing::words(&output)
    }

    /// A card of one takeable change per item of `forgotten`, and whether each is.
    fn kept(forgotten: &[bool]) -> Kept {
        let row = |(n, forgotten): (usize, &bool)| crate::folders::KeptRow {
            key: (
                toshokan::EntityId::from_u128(n as u128),
                toshokan::report::What::File,
                None,
            ),
            id: None,
            said: format!("change {n}"),
            takes: true,
            forgotten: *forgotten,
        };
        Kept {
            kind: KeptKind::Run,
            run: toshokan::log::Run {
                writer: toshokan::WriterId::from_u128(7),
                from: 1,
                first: None,
                last: toshokan::log::Own {
                    n: 1,
                    hash: toshokan::EntryHash::from_u128(1),
                },
                tip: None,
            },
            title: "A branch".into(),
            rows: forgotten.iter().enumerate().map(row).collect(),
            dismissible: true,
        }
    }

    /// The last of a few frames of `kept`'s card, with a click on the word `click` in it,
    /// and the run that asks to be dismissed.
    fn drawn(kept: &Kept, click: Vec<&str>) -> (egui::FullOutput, Option<toshokan::log::Run>) {
        let ctx = crate::testing::context();
        let mut dismiss = None;
        let mut frame = |events| {
            let input = crate::testing::screen(egui::vec2(800.0, 4000.0), events);
            crate::testing::run(&ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    card(ui, kept, &mut Vec::new(), &mut dismiss, &mut false);
                });
            })
        };
        let mut output = frame(Vec::new());
        for word in click {
            let at = crate::testing::where_(&crate::testing::painted(&output), word).center();
            output = frame(crate::testing::click(at));
        }
        (output, dismiss)
    }

    /// A dismissal settles every row but a forgotten one, so Dismiss answers a click only
    /// on a card with another.
    #[test]
    fn dismiss_answers_only_where_it_settles_a_change() {
        for (forgotten, answers) in [
            (&[true, true][..], false),
            (&[true, false][..], true),
            (&[false][..], true),
        ] {
            let (_, dismissed) = drawn(&kept(forgotten), vec!["Dismiss…"]);
            assert_eq!(dismissed.is_some(), answers, "{forgotten:?}");
        }
    }

    #[test]
    fn a_card_with_more_changes_than_it_lists_counts_the_rest_and_offers_take_all() {
        let words = words(ROWS + 2);
        let listed = |n: usize| words.contains(&format!("change {n}"));
        assert!(listed(ROWS - 1), "{words:?}");
        assert!(!listed(ROWS), "{words:?}");
        assert!(
            words.contains(&"and 2 more changes".to_string()),
            "{words:?}"
        );
        assert!(words.contains(&"Take all".to_string()), "{words:?}");
    }

    #[test]
    fn a_card_with_one_change_offers_take_and_not_take_all() {
        let words = words(1);
        assert!(words.contains(&"Take".to_string()), "{words:?}");
        assert!(!words.contains(&"Take all".to_string()), "{words:?}");
    }
}
