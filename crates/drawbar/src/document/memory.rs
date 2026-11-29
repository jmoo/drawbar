//! What a piano project shows when drawbar cannot hold its recordings: the unsaved files
//! using the room, by the folder each rests in, each folder to save or revert from here.
//!
//! ⚠️ An unsaved edit is never let go for room, so saving or reverting is what makes room.
//! Closing a tab does not: drawbar keeps its unsaved edits.

use eframe::egui;

use crate::browser::Act;
use crate::workspace::Workspace;

/// The unsaved files of one folder, which drawbar holds whole until they are saved or
/// reverted.
#[derive(Clone, Debug, PartialEq)]
pub struct Holder {
    /// The piano project in the folder, or the folder, by the name the browser shows.
    pub name: String,
    pub ids: Vec<u64>,
    pub wavs: usize,
    pub bytes: u64,
}

/// What the panel keeps between frames.
#[derive(Default)]
pub struct Room {
    pub holders: Vec<Holder>,
    /// The folder whose Revert waits to be confirmed, by name.
    pub confirming: Option<String>,
    /// The saves and reverts clicked, for the app to run.
    pub acts: Vec<Act>,
    /// Try again was clicked.
    pub retry: bool,
}

/// Every unsaved file holding its bytes whole, by folder, the most held first. A folder
/// holding a piano project is named after it; `this` is the project open, so named.
pub fn holders(workspace: &Workspace, this: u64) -> Vec<Holder> {
    let mut by_folder: Vec<(crate::store::LibPath, Holder)> = Vec::new();
    for entity in workspace.entities() {
        let held = entity.held_whole();
        let Some(path) = entity
            .path
            .as_ref()
            .filter(|_| entity.is_unsaved() && held > 0)
        else {
            continue;
        };
        let folder = path.parent();
        let at = match by_folder.iter().position(|(at, _)| *at == folder) {
            Some(at) => at,
            None => {
                let name = match folder.is_root() {
                    true => "Other files".to_string(),
                    false => folder.leaf().to_string(),
                };
                let holder = Holder {
                    name,
                    ids: Vec::new(),
                    wavs: 0,
                    bytes: 0,
                };
                by_folder.push((folder, holder));
                by_folder.len() - 1
            }
        };
        let holder = &mut by_folder[at].1;
        holder.ids.push(entity.id);
        holder.bytes += held;
        holder.wavs += usize::from(entity.is_wav());
    }
    for (folder, holder) in &mut by_folder {
        let project = workspace.entities().iter().find(|entity| {
            entity
                .path
                .as_ref()
                .is_some_and(|path| path.parent() == *folder)
                && super::shape(entity) == super::Shape::PianoProject
        });
        if let Some(project) = project.filter(|_| !folder.is_root()) {
            holder.name = crate::strings::display_name(&project.name).to_string();
            if project.id == this {
                holder.name.push_str(" (this project)");
            }
        }
    }
    let mut holders: Vec<Holder> = by_folder.into_iter().map(|(_, holder)| holder).collect();
    holders.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    holders
}

/// `bytes` in whole megabytes, as the panel lists them.
fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes + 500_000) / 1_000_000)
}

/// What a row says it holds: its WAVs, or its files where some are not WAVs.
fn held(holder: &Holder) -> String {
    let files = holder.ids.len();
    match (holder.wavs == files, files) {
        (true, 1) => "1 unsaved WAV".to_string(),
        (true, n) => format!("{n} unsaved WAVs"),
        (false, 1) => "1 unsaved file".to_string(),
        (false, n) => format!("{n} unsaved files"),
    }
}

/// What a row's Revert asks before it discards: what is lost, by count, as Detect's marks
/// are kept in the WAVs.
///
/// ⚠️ A row is named after the project in its folder as the file is named, which a rename
/// from the tab's name box does not change; the count says what is at stake whatever it
/// is called.
fn discarding(holder: &Holder) -> String {
    let files = holder.ids.len();
    let what = match (holder.wavs == files, files) {
        (true, 1) => "1 WAV".to_string(),
        (true, n) => format!("{n} WAVs"),
        (false, 1) => "1 file".to_string(),
        (false, n) => format!("{n} files"),
    };
    match holder.wavs {
        0 => format!("Discard every unsaved edit to {what}?"),
        _ => format!("Discard every unsaved edit to {what}, Detect's marks included?"),
    }
}

/// Draw the panel in place of the long view.
pub fn ui(ui: &mut egui::Ui, room: &mut Room) {
    ui.label(egui::RichText::new("Not enough memory to open this project").strong());
    ui.add_space(4.0);
    let most = crate::store::MOST_BYTES >> 30;
    if room.holders.is_empty() {
        ui.label(format!(
            "drawbar holds at most {most} GiB of the library's files, and this project's \
             recordings, with what it holds already, come to more."
        ));
    } else {
        ui.label(format!(
            "drawbar holds at most {most} GiB of the library's files, and unsaved edits in \
             other projects are using it:"
        ));
        ui.add_space(4.0);
        if let Some(name) = &room.confirming {
            if !room.holders.iter().any(|holder| holder.name == *name) {
                room.confirming = None;
            }
        }
        egui::Grid::new("memory")
            .num_columns(4)
            .spacing([16.0, 6.0])
            .show(ui, |ui| {
                for holder in &room.holders {
                    ui.label(&holder.name);
                    ui.label(held(holder));
                    ui.label(megabytes(holder.bytes));
                    ui.horizontal(|ui| {
                        if room.confirming.as_deref() == Some(holder.name.as_str()) {
                            ui.label(discarding(holder));
                            if ui.button("Discard").clicked() {
                                room.acts
                                    .extend(holder.ids.iter().copied().map(Act::Revert));
                                room.confirming = None;
                            }
                            if ui.button("Cancel").clicked() {
                                room.confirming = None;
                            }
                        } else {
                            if ui.button("Save").clicked() {
                                room.acts
                                    .extend(holder.ids.iter().copied().map(Act::SaveDoc));
                            }
                            if ui.button("Revert").clicked() {
                                room.confirming = Some(holder.name.clone());
                            }
                        }
                    });
                    ui.end_row();
                }
            });
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if !room.holders.is_empty() {
            ui.label("Save or revert one of these to make room.");
        }
        if ui.button("Try again").clicked() {
            room.retry = true;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_counts_read_as_the_panel_lists_them() {
        assert_eq!(megabytes(243_400_000), "243 MB");
        assert_eq!(megabytes(499_999), "0 MB");
        let holder = |files: usize, wavs: usize| Holder {
            name: "Grand".into(),
            ids: (0..files as u64).collect(),
            wavs,
            bytes: 0,
        };
        assert_eq!(held(&holder(69, 69)), "69 unsaved WAVs");
        assert_eq!(held(&holder(1, 1)), "1 unsaved WAV");
        assert_eq!(held(&holder(70, 69)), "70 unsaved files");
        assert_eq!(
            discarding(&holder(69, 69)),
            "Discard every unsaved edit to 69 WAVs, Detect's marks included?"
        );
        assert_eq!(
            discarding(&holder(1, 0)),
            "Discard every unsaved edit to 1 file?"
        );
    }
}
