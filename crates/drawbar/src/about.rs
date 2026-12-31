//! About drawbar: what it is, where the project lives, the licenses of everything
//! compiled into it, and the trademark disclaimer.
//!
//! The box is the same on every target. The license texts are compiled in, so every copy
//! of the binary carries the terms it is distributed under.

use std::collections::BTreeSet;

use eframe::egui;

use crate::icon::{sized, Glyph};
use crate::sheet::{self, GAP};
use crate::shell::GUIDE;

mod crates;

const REPO: &str = "https://github.com/jmoo/drawbar";
pub(crate) const RELEASES: &str = "https://github.com/jmoo/drawbar/releases";

/// What one license covers in the app, and its terms.
struct Notice {
    covers: &'static str,
    /// The copyright line, as the license text or the font's own name table gives it.
    holder: &'static str,
    /// Where the project lives.
    page: &'static str,
    /// Where bundled material came from; `None` for drawbar itself.
    source: Option<&'static str>,
    license: &'static str,
    text: &'static str,
}

/// The Rust crates under one license: its text once, and who holds copyright in what.
struct Group {
    license: &'static str,
    /// The license, from `crates/drawbar/licenses/<id>.txt`.
    text: &'static str,
    holders: &'static [Holder],
    /// Crates, as `name version`, whose license file names no copyright holder.
    unattributed: &'static [&'static str],
    /// Crates whose license file says more than [`Group::text`] does.
    variants: &'static [Text],
}

impl Group {
    /// The crates under the license, as `name version`.
    fn crates(&self) -> impl Iterator<Item = &'static str> {
        let held = self.holders.iter().flat_map(|holder| holder.crates);
        let varied = self.variants.iter().flat_map(|text| text.crates);
        held.chain(self.unattributed).chain(varied).copied()
    }

    /// How many crates are under the license.
    fn count(&self) -> usize {
        self.crates().count()
    }

    fn held(&self) -> String {
        crate::strings::counted(self.count(), "dependency", "dependencies")
    }
}

/// One copyright notice and the crates, as `name version`, whose license file carries it.
struct Holder {
    notice: &'static str,
    crates: &'static [&'static str],
}

/// One license text and the crates, as `name version`, that carry it.
struct Text {
    crates: &'static [&'static str],
    text: &'static str,
}

/// drawbar first, then the published field maps its Stage decoding is derived from, then
/// the bundled material, alphabetically by what it covers.
const NOTICES: &[Notice] = &[
    Notice {
        covers: "drawbar",
        holder: "Copyright (c) 2023-2026, John Moore",
        page: REPO,
        source: None,
        license: "BSD 3-Clause",
        // A copy of `crates/LICENSE`, because a packaged crate cannot reach outside its
        // own root. A test keeps the two identical.
        text: include_str!("../assets/LICENSE"),
    },
    Notice {
        covers: "Stage 2 and 3 field maps",
        holder: "Copyright (c) 2020, Christian Florentz",
        page: "https://github.com/Chris55/nord-documentation",
        source: Some("nord-documentation by Christian Florentz"),
        license: "BSD 3-Clause",
        text: include_str!("../licenses/nord-documentation.txt"),
    },
    Notice {
        covers: "Stage 4 field tables",
        holder: "Copyright (c) 2024 Randy",
        page: "https://ns4decode.netlify.app",
        source: Some("ns4decode by Randy"),
        license: "MIT",
        text: include_str!("../licenses/ns4decode.txt"),
    },
    Notice {
        covers: "Hack Regular",
        holder: "Copyright (c) 2018 Source Foundry Authors",
        page: "https://github.com/source-foundry/Hack",
        source: Some("egui's epaint_default_fonts 0.32.3"),
        license: "MIT and Bitstream Vera",
        text: include_str!("../assets/fonts/egui/Hack-Regular.txt"),
    },
    Notice {
        covers: "Lucide icons",
        holder: "Copyright (c) 2022 Lucide Contributors, 2013-2022 Cole Bemis",
        page: "https://github.com/lucide-icons/lucide",
        source: Some("Lucide 0.469.0"),
        license: "ISC",
        text: include_str!("../assets/icons/LICENSE"),
    },
    Notice {
        covers: "Ubuntu derivative drawbar Regular and Bold",
        holder: "Copyright 2011 Canonical Ltd.",
        page: "https://design.ubuntu.com/font",
        source: Some("Ubuntu font family 0.83"),
        license: "Ubuntu Font Licence 1.0",
        text: include_str!("../assets/fonts/LICENCE.txt"),
    },
];

/// The caption over crates whose license file names no copyright holder.
const UNATTRIBUTED: &str = "no copyright line in the license file";

/// The widest the sheet is drawn.
const WIDE: f32 = 760.0;

/// The height the sheet needs around its scrolling middle (masthead, links and foot), so
/// an open license scrolls inside the middle and Close stays on screen.
const AROUND: f32 = 300.0;

/// The shortest the scrolling middle gets, however short the window.
const FEWEST: f32 = 140.0;

/// The space above the masthead. Every other edge is [`sheet::PAD`] or the foot's own.
const TOP: f32 = 18.0;

/// 10 px fits the widest hard-wrapped text, 78 columns, in [`WIDE`] without wrapping it a
/// second time. Texts with longer lines wrap to the sheet.
const MONO: f32 = 10.0;

/// The width the foot reserves for Close, right of the disclaimer.
const CLOSE: f32 = 90.0;

/// The height of a license row, and the size of the chevron that opens it.
const ROW: f32 = 26.0;
const CHEVRON: f32 = 12.0;

/// The release page of a version.
pub fn release_page(version: &str) -> String {
    format!("{RELEASES}/tag/drawbar-v{version}")
}

/// How the reader left the box.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Left {
    Closed,
    Reporting,
}

/// Draw the box while it is open, and close it once the reader is done. Returns whether
/// they left it to report a problem.
pub fn dialog(ctx: &egui::Context, open: &mut bool) -> bool {
    if !*open {
        return false;
    }
    let left = egui::Modal::new(egui::Id::new("about"))
        .frame(sheet::frame(&ctx.style().visuals))
        .show(ctx, body)
        .inner;
    *open = left.is_none();
    left == Some(Left::Reporting)
}

/// Returns how the reader left, once they have.
fn body(ui: &mut egui::Ui) -> Option<Left> {
    ui.set_width(sheet::width(ui.ctx(), WIDE));
    ui.add_space(TOP);
    let mut reporting = false;
    sheet::section(ui, |ui| {
        sheet::masthead(ui);
        ui.add_space(GAP * 2.0);
        reporting = links(ui);
    });
    egui::ScrollArea::vertical()
        .id_salt("about")
        .max_height(sheet::middle(ui.ctx(), AROUND, FEWEST))
        .show(ui, |ui| {
            // The scrollbar floats over the content; keep the rows out from under it.
            let scroll = ui.spacing().scroll;
            ui.set_width(ui.available_width() - scroll.bar_width - scroll.bar_outer_margin);
            sheet::section(ui, |ui| {
                sheet::heading(ui, "Licenses", Some(&inventory()));
                licenses(ui);
            });
        });
    let escaped = ui.input(|input| input.key_pressed(egui::Key::Escape));
    let mut closed = false;
    sheet::foot(
        ui,
        |ui| sheet::disclaimer(ui, CLOSE),
        |ui| closed = sheet::secondary(ui, None, "Close").clicked(),
    );
    match (reporting, closed || escaped) {
        (true, _) => Some(Left::Reporting),
        (false, true) => Some(Left::Closed),
        (false, false) => None,
    }
}

/// Where the rest of the project is, and the way to report a problem. Returns whether
/// that was clicked.
fn links(ui: &mut egui::Ui) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = GAP * 3.5;
        sheet::glyph_link(ui, Glyph::Github, "Source on GitHub", REPO);
        sheet::glyph_link(ui, Glyph::BookOpen, "User guide", GUIDE);
        sheet::glyph_link(ui, Glyph::Tag, "Releases", RELEASES);
        sheet::glyph_action(ui, Glyph::MessageSquareWarning, "Report a problem").clicked()
    })
    .inner
}

/// The count beside the Licenses heading: notices and crates.
fn inventory() -> String {
    let crates = distinct(crates::GROUPS);
    format!("{} entries · {crates} crates", NOTICES.len())
}

/// How many crates `groups` hold, counting one listed under two licenses once.
fn distinct(groups: &[Group]) -> usize {
    let crates: BTreeSet<_> = groups.iter().flat_map(Group::crates).collect();
    crates.len()
}

/// Every license whose terms require its notice to travel with a copy of the app: the
/// [`NOTICES`], then the Rust crates by license.
fn licenses(ui: &mut egui::Ui) {
    for notice in NOTICES {
        row(ui, notice.covers, notice.holder, notice.license, |ui| {
            page(ui, notice.page);
            terms(ui, notice.source, notice.text);
        });
    }
    for group in crates::GROUPS {
        row(ui, "Rust crates", &group.held(), group.license, |ui| {
            for holder in group.holders {
                credit(ui, holder.notice, holder.crates);
            }
            if !group.unattributed.is_empty() {
                credit(ui, UNATTRIBUTED, group.unattributed);
            }
            terms(ui, None, group.text);
            for variant in group.variants {
                ui.add_space(GAP);
                packages(ui, variant.crates);
                terms(ui, None, variant.text);
            }
        });
    }
}

/// A link to a project's page, labeled with its address.
fn page(ui: &mut egui::Ui, url: &str) {
    let shown = url.strip_prefix("https://").unwrap_or(url);
    sheet::glyph_link(ui, Glyph::ArrowUpRight, shown, url);
    ui.add_space(GAP);
}

/// A copyright notice and the crates whose license file carries it.
fn credit(ui: &mut egui::Ui, notice: &str, crates: &[&str]) {
    ui.label(
        egui::RichText::new(notice)
            .font(egui::FontId::monospace(MONO))
            .weak(),
    );
    packages(ui, crates);
    ui.add_space(GAP);
}

/// The crates.io page of a `name version`.
fn crate_url(package: &str) -> String {
    match package.split_once(' ') {
        Some((name, version)) => format!("https://crates.io/crates/{name}/{version}"),
        None => format!("https://crates.io/crates/{package}"),
    }
}

/// Crates as `name version`, each a link to that version on crates.io.
fn packages(ui: &mut egui::Ui, crates: &[&str]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = GAP * 2.0;
        for package in crates {
            sheet::link(ui, package, &crate_url(package));
        }
    });
}

/// A license row. Collapsed, it shows what the license covers, the holder and the license
/// name; open, it adds the terms in a box.
fn row(
    ui: &mut egui::Ui,
    covers: &str,
    held: &str,
    license: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    let id = ui.make_persistent_id((covers, license));
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    if header(ui, covers, held, license, state.is_open()).clicked() {
        state.toggle(ui);
    }
    state.show_body_unindented(ui, |ui| {
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .inner_margin(egui::Margin::symmetric(9, 7))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                body(ui);
            });
        ui.add_space(GAP);
    });
}

/// The clickable row: a chevron showing whether it is open, what the license covers, the
/// holder, and the license name at the right.
fn header(
    ui: &mut egui::Ui,
    covers: &str,
    held: &str,
    license: &str,
    open: bool,
) -> egui::Response {
    let laid = ui.scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
        let backdrop = ui.painter().add(egui::Shape::Noop);
        let ink = ui.visuals().text_color();
        ui.horizontal(|ui| {
            ui.set_min_height(ROW);
            ui.spacing_mut().item_spacing.x = 8.0;
            let chevron = match open {
                true => Glyph::ChevronDown,
                false => Glyph::ChevronRight,
            };
            ui.add(sized(chevron, CHEVRON, ui.visuals().weak_text_color()));
            ui.add(egui::Label::new(
                egui::RichText::new(covers).size(11.5).strong(),
            ));
            // The license name is never truncated; the holder gets the width left over.
            let named = egui::FontId::monospace(10.5);
            let width = ui
                .fonts(|fonts| fonts.layout_no_wrap(license.to_string(), named.clone(), ink))
                .size()
                .x;
            let room = egui::vec2((ui.available_width() - width - 8.0).max(0.0), ROW);
            ui.allocate_ui_with_layout(room, *ui.layout(), |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(held)
                            .font(egui::FontId::monospace(9.5))
                            .weak(),
                    )
                    .truncate(),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(license).font(named).color(ink));
            });
        });
        backdrop
    });
    let response = laid.response;
    if response.hovered() {
        let fill = ui.visuals().widgets.hovered.weak_bg_fill;
        ui.painter()
            .set(laid.inner, egui::Shape::rect_filled(response.rect, 2, fill));
    }
    let hairline = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter()
        .hline(response.rect.x_range(), response.rect.bottom(), hairline);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A license text, under a caption saying what it applies to, when there is one.
fn terms(ui: &mut egui::Ui, applies_to: Option<&str>, text: &str) {
    if let Some(applies_to) = applies_to {
        ui.label(egui::RichText::new(applies_to).small().weak());
        ui.add_space(GAP);
    }
    ui.label(
        egui::RichText::new(text)
            .font(egui::FontId::monospace(MONO))
            .weak(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_release_page_names_the_tag_a_version_was_cut_from() {
        assert_eq!(
            release_page("0.5.0"),
            "https://github.com/jmoo/drawbar/releases/tag/drawbar-v0.5.0"
        );
    }

    fn headless() -> egui::Context {
        let ctx = crate::testing::context();
        crate::icon::install(&ctx);
        ctx
    }

    /// Draw the sheet in a window of `size`, and return the rect it took.
    fn drawn_at(ctx: &egui::Context, size: egui::Vec2) -> egui::Rect {
        let mut rect = egui::Rect::ZERO;
        // Twice, because a scroll area sizes itself from the previous frame's content.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                rect = egui::Modal::new(egui::Id::new("about"))
                    .frame(sheet::frame(&ctx.style().visuals))
                    .show(ctx, body)
                    .response
                    .rect;
            });
        }
        rect
    }

    /// Click `label` in the open box. Returns whether the box asked for the report form,
    /// and whether it is still open.
    fn clicking(label: &str) -> (bool, bool) {
        let ctx = headless();
        let size = egui::vec2(1200.0, 900.0);
        let mut open = true;
        let mut frame = |events| {
            let mut reporting = false;
            let output = crate::testing::run(&ctx, crate::testing::screen(size, events), |ctx| {
                reporting = dialog(ctx, &mut open);
            });
            (output, reporting)
        };
        // Twice, because a modal paints nothing on its first frame.
        frame(Vec::new());
        let (output, _) = frame(Vec::new());
        let at = crate::testing::where_(&crate::testing::painted(&output), label).center();
        let (_, reporting) = frame(crate::testing::click(at));
        (reporting, open)
    }

    #[test]
    fn report_a_problem_leaves_the_box_for_the_report_form() {
        assert_eq!(clicking("Report a problem"), (true, false));
        assert_eq!(clicking("Close"), (false, false));
    }

    #[test]
    fn the_sheet_fits_the_smallest_window_the_shell_allows() {
        let least = crate::shell::LEAST;
        let took = drawn_at(&headless(), least);
        assert!(
            took.height() <= least.y && took.width() <= least.x,
            "the sheet took {} x {} in a window of {} x {}",
            took.width(),
            took.height(),
            least.x,
            least.y
        );
    }

    #[test]
    fn every_notice_names_a_copyright_holder_its_license_agrees_with() {
        for notice in NOTICES {
            assert!(
                notice.holder.starts_with("Copyright"),
                "{}: {:?} is not a copyright line",
                notice.covers,
                notice.holder
            );
            if !notice.text.contains("Copyright (c)") {
                continue;
            }
            let names = notice
                .holder
                .split(|c: char| !c.is_alphabetic())
                .filter(|word| word.len() > 3 && *word != "Copyright");
            for name in names {
                assert!(
                    notice.text.contains(name),
                    "{}: the license text never names {name:?}",
                    notice.covers
                );
            }
        }
    }

    /// `include_str!` accepts whatever file it is pointed at, license or not.
    #[test]
    fn every_notice_carries_the_text_of_the_license_it_names() {
        let titles: &[(&str, &[&str])] = &[
            ("BSD 3-Clause", &["BSD 3-Clause License"]),
            ("ISC", &["ISC License"]),
            ("MIT", &["MIT License", "Permission is hereby granted"]),
            (
                "MIT and Bitstream Vera",
                &[
                    "MIT License",
                    "Permission is hereby granted",
                    "BITSTREAM VERA LICENSE",
                ],
            ),
            (
                "Ubuntu Font Licence 1.0",
                &["UBUNTU FONT LICENCE Version 1.0"],
            ),
        ];
        for notice in NOTICES {
            let Some((_, phrases)) = titles.iter().find(|(name, _)| *name == notice.license) else {
                panic!("{}: no title known for {:?}", notice.covers, notice.license);
            };
            for phrase in *phrases {
                assert!(
                    notice.text.contains(phrase),
                    "{}: the {:?} text lacks {phrase:?}",
                    notice.covers,
                    notice.license
                );
            }
        }
    }

    #[test]
    fn every_crate_text_carries_the_license_its_group_names() {
        let phrases: &[(&str, &[&str])] = &[
            ("Apache-2.0", &["Apache License", "Version 2.0"]),
            (
                "BSD-2-Clause",
                &["Redistribution and use in source and binary forms"],
            ),
            (
                "BSD-3-Clause",
                &[
                    "Redistribution and use in source and binary forms",
                    "endorse or promote products",
                ],
            ),
            (
                "ISC",
                &["Permission to use, copy, modify, and/or distribute this software"],
            ),
            ("MIT", &["Permission is hereby granted"]),
            ("Unicode-3.0", &["UNICODE LICENSE V3"]),
        ];
        for group in crates::GROUPS {
            let Some((_, required)) = phrases.iter().find(|(id, _)| *id == group.license) else {
                panic!("no phrases known for {:?}", group.license);
            };
            let texts = std::iter::once((group.license, group.text)).chain(
                group
                    .variants
                    .iter()
                    .map(|variant| (variant.crates[0], variant.text)),
            );
            for (carrier, text) in texts {
                // Hard wrapping differs between copies of the same license.
                let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
                for phrase in *required {
                    assert!(
                        words.contains(phrase),
                        "{carrier}: the {:?} text lacks {phrase:?}",
                        group.license
                    );
                }
            }
        }
    }

    #[test]
    fn no_crate_text_is_an_unfilled_license_template() {
        let unfilled = |text: &str| {
            let text = text.to_lowercase();
            ["<year>", "<owner>", "<copyright holder"]
                .iter()
                .any(|placeholder| text.contains(placeholder))
        };
        for group in crates::GROUPS {
            assert!(!unfilled(group.text), "{} is a template", group.license);
            for holder in group.holders {
                assert!(
                    !unfilled(holder.notice),
                    "{:?} names no copyright holder",
                    holder.crates
                );
            }
            for variant in group.variants {
                assert!(
                    !unfilled(variant.text),
                    "{:?} carry a template",
                    variant.crates
                );
            }
        }
    }

    /// A license sentence about copyright must not be filed as a notice of one.
    #[test]
    fn every_holder_notice_claims_a_copyright() {
        for group in crates::GROUPS {
            for holder in group.holders {
                let notice = holder.notice.to_lowercase();
                assert!(
                    ["copyright", "(c)", "©"]
                        .iter()
                        .any(|claim| notice.contains(claim)),
                    "{:?}: {:?} claims no copyright",
                    holder.crates,
                    holder.notice
                );
            }
        }
    }

    #[test]
    fn a_group_counts_every_crate_under_its_license() {
        let one = Group {
            license: "ISC",
            text: "",
            holders: &[Holder {
                notice: "Copyright (c) 2015, Simonas Kazlauskas",
                crates: &["libloading 0.8.9"],
            }],
            unattributed: &[],
            variants: &[],
        };
        let four = Group {
            license: "MIT",
            text: "",
            holders: &[Holder {
                notice: "Copyright (c) 2015 nwin",
                crates: &["png 0.17.16", "png 0.18.1"],
            }],
            unattributed: &["adler2 2.0.1"],
            variants: &[Text {
                crates: &["zip 2.4.2"],
                text: "",
            }],
        };
        assert_eq!(one.count(), 1);
        assert_eq!(one.held(), "1 dependency");
        assert_eq!(four.count(), 4);
        assert_eq!(four.held(), "4 dependencies");
    }

    #[test]
    fn a_crate_under_two_licenses_is_counted_once_in_the_total() {
        const RING: &[&str] = &["ring 0.17.14"];
        let group = |license, unattributed| Group {
            license,
            text: "",
            holders: &[],
            unattributed,
            variants: &[],
        };
        let groups = [
            group("Apache-2.0", RING),
            group("ISC", &["ring 0.17.14", "untrusted 0.9.0"]),
        ];
        assert_eq!(distinct(&groups), 2);
    }

    /// A count sums each holder's and each variant's crates, so a repeat inflates it.
    #[test]
    fn no_crate_is_listed_twice_under_one_license() {
        for group in crates::GROUPS {
            let mut crates: Vec<_> = group.crates().collect();
            crates.sort_unstable();
            let repeated = crates.windows(2).find(|pair| pair[0] == pair[1]);
            assert_eq!(repeated, None, "{} lists a crate twice", group.license);
        }
    }

    #[test]
    fn the_vendored_crate_licenses_match_the_lockfile() {
        let locked = reached(include_str!("../../Cargo.lock"), "drawbar");
        let vendored: BTreeSet<_> = crates::LOCKED.iter().copied().collect();
        let added: Vec<_> = locked.difference(&vendored).collect();
        let removed: Vec<_> = vendored.difference(&locked).collect();
        assert!(
            added.is_empty() && removed.is_empty(),
            "the registry packages drawbar reaches in Cargo.lock changed since the crate \
             licenses were vendored; run scripts/licenses.bash.\nadded: {added:?}\nremoved: {removed:?}"
        );
    }

    /// `(name, version)` of each registry package in a Cargo.lock that `root` depends on,
    /// directly or through another package.
    fn reached<'a>(lock: &'a str, root: &str) -> BTreeSet<(&'a str, &'a str)> {
        struct Package<'a> {
            name: &'a str,
            version: &'a str,
            registry: bool,
            dependencies: Vec<&'a str>,
        }
        let packages: Vec<Package> = lock
            .split("[[package]]")
            .skip(1)
            .map(|block| {
                let field = |key: &str| {
                    block.lines().find_map(|line| {
                        line.strip_prefix(key)?
                            .strip_prefix(" = \"")?
                            .strip_suffix('"')
                    })
                };
                let dependencies = block
                    .split_once("dependencies = [")
                    .and_then(|(_, rest)| rest.split_once(']'))
                    .map_or(Vec::new(), |(list, _)| {
                        list.lines()
                            .map(|line| line.trim().trim_end_matches(',').trim_matches('"'))
                            .filter(|dependency| !dependency.is_empty())
                            .collect()
                    });
                Package {
                    name: field("name").expect("a package has a name"),
                    version: field("version").expect("a package has a version"),
                    registry: field("source").is_some_and(|source| source.starts_with("registry+")),
                    dependencies,
                }
            })
            .collect();

        // A dependency is written `name`, or `name version` where the name is ambiguous.
        let named = |dependency: &str| -> Vec<usize> {
            let mut words = dependency.split(' ');
            let (name, version) = (words.next(), words.next());
            (0..packages.len())
                .filter(|&at| {
                    Some(packages[at].name) == name
                        && version.is_none_or(|v| packages[at].version == v)
                })
                .collect()
        };
        let mut seen = BTreeSet::new();
        let mut queue = named(root);
        while let Some(at) = queue.pop() {
            if seen.insert(at) {
                queue.extend(packages[at].dependencies.iter().flat_map(|d| named(d)));
            }
        }
        seen.into_iter()
            .map(|at| &packages[at])
            .filter(|package| package.registry)
            .map(|package| (package.name, package.version))
            .collect()
    }

    #[test]
    fn a_lockfile_yields_the_registry_packages_its_root_reaches() {
        let lock = r#"version = 4

[[package]]
name = "drawbar"
version = "0.5.0"
dependencies = [
 "egui",
 "drawbar-format",
 "rand 0.9.0",
]

[[package]]
name = "clap"
version = "4.5.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "egui"
version = "0.32.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
dependencies = [
 "forked",
]

[[package]]
name = "forked"
version = "1.0.0"
source = "git+https://example.com/forked#0000"

[[package]]
name = "drawbar-format"
version = "0.1.0"
dependencies = [
 "zip",
]

[[package]]
name = "rand"
version = "0.8.5"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "rand"
version = "0.9.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "zip"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
        assert_eq!(
            reached(lock, "drawbar"),
            BTreeSet::from([("egui", "0.32.3"), ("rand", "0.9.0"), ("zip", "2.0.0")])
        );
    }

    #[test]
    fn every_notice_points_at_its_project_over_https() {
        for notice in NOTICES {
            assert!(
                notice.page.starts_with("https://"),
                "{}: {:?}",
                notice.covers,
                notice.page
            );
        }
    }

    #[test]
    fn a_crate_link_names_the_version_that_is_compiled_in() {
        assert_eq!(
            crate_url("png 0.17.16"),
            "https://crates.io/crates/png/0.17.16"
        );
    }

    #[test]
    fn no_two_notices_cover_the_same_thing() {
        for (at, notice) in NOTICES.iter().enumerate() {
            assert!(
                NOTICES[at + 1..]
                    .iter()
                    .all(|other| other.covers != notice.covers),
                "{:?} is listed twice",
                notice.covers
            );
        }
    }

    #[test]
    fn the_ubuntu_fonts_are_listed_under_their_license() {
        assert!(
            NOTICES
                .iter()
                .any(|notice| notice.covers.starts_with("Ubuntu")
                    && notice.license == "Ubuntu Font Licence 1.0"),
            "the About box does not list the Ubuntu Font Licence"
        );
    }

    #[test]
    fn the_compiled_in_license_is_the_workspace_license() {
        let drawbar = NOTICES
            .iter()
            .find(|notice| notice.covers == "drawbar")
            .expect("drawbar lists its own license");
        assert_eq!(
            drawbar.text,
            include_str!("../../LICENSE"),
            "crates/drawbar/assets/LICENSE differs from crates/LICENSE"
        );
    }

    #[test]
    fn the_disclaimer_disclaims_what_it_has_to() {
        for required in [
            "Not affiliated with, authorized, or endorsed by Clavia DMI AB",
            "trademarks of Clavia DMI AB",
        ] {
            assert!(sheet::DISCLAIMER.contains(required), "missing: {required}");
        }
    }
}
