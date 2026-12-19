//! New → a Sample Editor project or a sample instrument: some WAVs, the key each was
//! recorded at, and the `.nsmpproj` or `.nsmp` made from them.
//!
//! Each gets one zone per file, ordered by root key, with key ranges derived from the
//! roots, as the Sample Editor's *Import Auto…* does.
//!
//! ⚠️ A project holds paths, not audio. A new one goes in a folder of its own with a copy
//! of each WAV it plays beside it, each named by a bare leaf, so Build and the Sample
//! Editor find them.

use drawbar_format::formats::nsmp::codec::{Layout, SOURCE_RATE};
use drawbar_format::formats::nsmp::zone::derive_top_notes;
use drawbar_format::formats::nsmp::{encode, MAX_NAME_LEN};
use drawbar_format::formats::nsmpproj::{
    project_frames, NewZone, Project, HIGHEST_NOTE, LOWEST_NOTE, PROJECT_RATE,
};
use drawbar_format::note;
use drawbar_format::take::folder::trailing_note;
use drawbar_format::wav::Pcm16;
use drawbar_format::Entity;
use eframe::egui;

use crate::document::controls::fits;
use crate::document::note_picker;
use crate::folders::Folders;
use crate::log::Log;
use crate::store::{names, LibPath};
use crate::workspace::{Origin, Workspace};

/// The most zones one draft can hold: one per key the dialog can set a root on.
const MOST_ZONES: usize = (HIGHEST_NOTE - LOWEST_NOTE) as usize + 1;

/// The root assumed for a file whose name gives none.
const MIDDLE_C: u8 = 60;

/// What a pick of WAVs is turned into.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Making {
    /// A `.nsmpproj`: the file names, and where each sits on the keyboard.
    Project,
    /// A `.nsmp`: the audio itself, one zone per file, in the generation that has been
    /// played on hardware. The document panel for a WAV is where a generation is chosen;
    /// this makes the one that plays.
    Instrument,
}

impl Making {
    /// Everything a pick of WAVs makes, in New menu order.
    pub const FROM_WAVS: [Making; 2] = [Making::Instrument, Making::Project];

    /// What it makes, as the dialog, the file picker, and the log name it.
    pub fn label(self) -> &'static str {
        match self {
            Making::Project => "Sample Editor project",
            Making::Instrument => "sample instrument",
        }
    }

    /// The New menu item's name, before its file type, and hover text.
    pub fn item(self) -> (&'static str, &'static str) {
        match self {
            Making::Project => (
                "Sample Editor project",
                "for Nord Sample Editor; copies the WAVs into a new folder",
            ),
            Making::Instrument => ("Sample instrument", "encodes the WAVs"),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Making::Project => drawbar_format::formats::nsmpproj::FORMAT,
            Making::Instrument => Layout::V2.extension(),
        }
    }

    /// Cut `name` to what the name field of what it makes holds.
    fn fit(self, name: &mut String) {
        match self {
            Making::Project => {}
            Making::Instrument => fits(name, MAX_NAME_LEN),
        }
    }

    fn caption(self) -> &'static str {
        match self {
            Making::Project => {
                "One zone per file, ordered by root key. The WAVs are copied into a new \
                 folder with the project."
            }
            Making::Instrument => "One zone per file, ordered by root key.",
        }
    }
}

/// A picked WAV's audio, or why it did not read.
pub type Source = Result<Pcm16, String>;

fn read(bytes: &[u8]) -> Source {
    drawbar_format::wav::read_pcm16(bytes).map_err(|e| e.to_string())
}

/// The audio an instrument can be encoded from, or which of the encoder's limits it hit:
/// one rate, one or two channels, and at least [`encode::MIN_FRAMES`] frames.
fn encodable(source: &Source) -> Result<&Pcm16, String> {
    let pcm = source.as_ref().map_err(String::clone)?;
    if pcm.rate != SOURCE_RATE {
        return Err(format!("{} Hz: needs {SOURCE_RATE} Hz", pcm.rate));
    }
    if pcm.channels != 1 && pcm.channels != 2 {
        return Err(format!("{} channels: needs mono or stereo", pcm.channels));
    }
    if pcm.frames() < encode::MIN_FRAMES {
        return Err(format!(
            "{} frames: needs at least {}",
            pcm.frames(),
            encode::MIN_FRAMES
        ));
    }
    Ok(pcm)
}

/// One picked WAV, as the dialog shows it.
pub struct Take {
    /// The name it was picked under.
    pub path: String,
    /// The file itself, which a new project is filed beside. `None` for what carries the
    /// audio instead.
    file: Option<Vec<u8>>,
    /// The decoded file, or the reader's error.
    pub source: Source,
    /// Frames as a project counts them (see [`project_frames`]). Zero if the file did not
    /// read or holds no audio.
    pub frames: u64,
    pub root_key: u8,
}

impl Take {
    /// A picked file, keyed at `root`.
    fn new(making: Making, path: String, bytes: Vec<u8>, root: u8) -> Take {
        let source = read(&bytes);
        let frames = match &source {
            Ok(pcm) => project_frames(pcm.frames() as u64, pcm.rate).unwrap_or_default(),
            Err(_) => 0,
        };
        Take {
            path,
            file: (making == Making::Project).then_some(bytes),
            source,
            frames,
            root_key: root,
        }
    }

    fn pcm(&self) -> Option<&Pcm16> {
        self.source.as_ref().ok()
    }

    /// Why this file cannot be part of what is being made.
    ///
    /// A project references audio without reading it, so any file with audio will do. An
    /// instrument carries the audio, so the encoder's limits apply.
    pub fn refusal(&self, making: Making) -> Option<String> {
        match making {
            Making::Instrument => encodable(&self.source).err(),
            Making::Project => match &self.source {
                Err(why) => Some(why.clone()),
                Ok(_) => (self.frames == 0).then(|| "it holds no audio".to_string()),
            },
        }
    }
}

/// The picked files, waiting on their root keys.
pub struct Draft {
    pub making: Making,
    pub name: String,
    pub takes: Vec<Take>,
}

/// The key each file is assumed to have been recorded at.
///
/// The note name at the end of each filename, if every file carries a distinct one.
/// If any file lacks one or two share one, no name is trusted. Otherwise a chromatic run
/// from middle C, moved down if it would not fit under the highest key a project maps.
pub fn default_roots(paths: &[String]) -> Vec<u8> {
    let named: Option<Vec<u8>> = paths.iter().map(|path| trailing_note(path)).collect();
    if let Some(named) = named {
        let mut sorted = named.clone();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.len() == named.len() {
            return named;
        }
    }
    // ⚠️ Counted in usize: a pick can hold more files than there are keys, and the run
    // must still start from one end of the keyboard.
    let after_first = paths.len().min(MOST_ZONES).saturating_sub(1);
    let start = u8::try_from(usize::from(HIGHEST_NOTE).saturating_sub(after_first))
        .unwrap_or(LOWEST_NOTE)
        .clamp(LOWEST_NOTE, MIDDLE_C);
    (start..=HIGHEST_NOTE)
        .chain(std::iter::repeat(HIGHEST_NOTE))
        .take(paths.len())
        .collect()
}

/// Whether a dropped file goes to an open draft instead of opening as a document. Only
/// the extension is checked; a file that will not read is listed with the reader's error
/// beside it.
pub fn is_wav_name(name: &str) -> bool {
    crate::browser::Kind::of_name(name) == crate::browser::Kind::Wav
}

/// The starting name for a draft of these files: the first file's stem, cut to fit the
/// name field of what it makes.
fn draft_name(making: Making, paths: &[String]) -> String {
    let first = paths.first().map(String::as_str).unwrap_or_default();
    let stem = first.rsplit_once('.').map_or(first, |(stem, _)| stem);
    let mut name = stem.to_string();
    making.fit(&mut name);
    match name.trim() {
        "" => "Untitled".to_string(),
        name => name.to_string(),
    }
}

impl Draft {
    /// Read the picked files for what the dialog needs to know about them.
    ///
    /// Nothing is dropped here: a file that will not read is still listed, with the
    /// reason beside it, because the user picked it.
    pub fn plan(making: Making, files: Vec<(String, Vec<u8>)>) -> Option<Draft> {
        if files.is_empty() {
            return None;
        }
        let paths: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();
        let takes = files
            .into_iter()
            .zip(default_roots(&paths))
            .map(|((path, bytes), root)| Take::new(making, path, bytes, root))
            .collect();
        Some(Draft {
            making,
            name: draft_name(making, &paths),
            takes,
        })
    }

    /// Add more files, as a drop onto the open dialog does.
    pub fn add(&mut self, files: Vec<(String, Vec<u8>)>) {
        for (path, bytes) in files {
            let root = trailing_note(&path).unwrap_or_else(|| self.free_key());
            let take = Take::new(self.making, path, bytes, root);
            self.takes.push(take);
        }
    }

    /// The lowest key a project maps that no take uses. A dropped file whose name gives
    /// no key goes there, since each zone needs its own key.
    fn free_key(&self) -> u8 {
        (LOWEST_NOTE..=HIGHEST_NOTE)
            .find(|key| self.takes.iter().all(|take| take.root_key != *key))
            .unwrap_or(HIGHEST_NOTE)
    }

    /// Why this draft cannot be made yet, in words for the user.
    pub fn refusal(&self) -> Option<String> {
        if let Some((take, why)) = self
            .takes
            .iter()
            .find_map(|take| Some((take, take.refusal(self.making)?)))
        {
            return Some(format!("{}: {why}", take.path));
        }
        if self.takes.len() > MOST_ZONES {
            return Some(format!(
                "{} files, but each file needs its own zone and a project maps only \
                 {MOST_ZONES} keys",
                self.takes.len()
            ));
        }
        if let Some(take) = self
            .takes
            .iter()
            .find(|take| !(LOWEST_NOTE..=HIGHEST_NOTE).contains(&take.root_key))
        {
            return Some(format!(
                "{} is set to {}, but the keys run from {} to {}",
                take.path,
                note::name(take.root_key),
                note::name(LOWEST_NOTE),
                note::name(HIGHEST_NOTE),
            ));
        }
        let mut roots: Vec<u8> = self.takes.iter().map(|take| take.root_key).collect();
        roots.sort_unstable();
        roots
            .windows(2)
            .find(|pair| pair[0] == pair[1])
            .map(|pair| {
                format!(
                    "two files are set to {}, but each zone needs its own key",
                    note::name(pair[0])
                )
            })
    }

    /// The file the picked WAVs make.
    fn bytes(&self) -> Result<Vec<u8>, String> {
        match self.making {
            Making::Project => self.project(),
            Making::Instrument => self.instrument(),
        }
    }

    /// Make what the draft describes, as a new asset: an instrument to be filed like any
    /// new asset, or a project filed at once in a new folder in the library's root, named
    /// after it and numbered past what is there, with its WAVs beside it under bare leaf
    /// names, numbered where two picks collide.
    pub fn make(
        &self,
        workspace: &mut Workspace,
        folders: &mut Folders,
        log: &mut Log,
    ) -> Result<u64, String> {
        let bytes = self.bytes()?;
        let name = format!("{}.{}", self.name, self.making.extension());
        if self.making != Making::Project {
            return Ok(workspace.ingest(name, Origin::Fresh, bytes, log));
        }
        let mut copies = Vec::new();
        let mut filed = std::collections::BTreeSet::new();
        for (take, leaf) in self.takes.iter().zip(leaves(&self.takes)) {
            if !filed.insert(names::key(&leaf)) {
                continue;
            }
            let bytes = take
                .file
                .clone()
                .ok_or_else(|| format!("{}: its bytes were not kept", take.path))?;
            copies.push((leaf, bytes));
        }
        let root = LibPath::root();
        let folder = folders.free(&root, &names::portable(&self.name), workspace);
        folders
            .named_or_made(&root, &folder, workspace)
            .ok_or_else(|| format!("“{folder}” is taken"))?;
        let dir = root.join(&folder);
        let name = names::portable(&name);
        let made = workspace.ingest(name.clone(), Origin::Fresh, bytes, log);
        workspace.place(made, dir.join(&name));
        for (leaf, bytes) in copies {
            let wav = workspace.ingest(leaf.clone(), Origin::Fresh, bytes, log);
            workspace.place(wav, dir.join(&leaf));
        }
        Ok(made)
    }

    fn project(&self) -> Result<Vec<u8>, String> {
        let zones: Vec<NewZone> = self
            .takes
            .iter()
            .zip(leaves(&self.takes))
            .map(|(take, path)| NewZone {
                path,
                sample_rate: take.pcm().map_or(0, |pcm| pcm.rate),
                frames: take.frames,
                root_key: take.root_key,
            })
            .collect();
        let modified = crate::work::unix_seconds().unwrap_or(0);
        let project = Project::new(&self.name, &zones, modified).map_err(|e| e.to_string())?;
        drawbar_format::to_bytes(&Entity::SampleProject(project)).map_err(|e| e.to_string())
    }

    /// One `stk` per file, highest root first, each zone reaching up to where
    /// [`derive_top_notes`] puts it. This is the layout `Project::new` writes, with the
    /// audio encoded instead of referenced.
    fn instrument(&self) -> Result<Vec<u8>, String> {
        let mut order: Vec<&Take> = self.takes.iter().collect();
        order.sort_by_key(|take| std::cmp::Reverse(take.root_key));
        let roots: Vec<u8> = order.iter().map(|take| take.root_key).collect();
        let tops = derive_top_notes(&roots);
        let mut audio = Vec::with_capacity(order.len());
        for take in &order {
            audio.push(
                take.pcm()
                    .ok_or_else(|| format!("{}: it did not read as a WAV", take.path))?,
            );
        }
        let zones: Vec<encode::NewZone> = order
            .iter()
            .zip(&audio)
            .zip(&tops)
            .enumerate()
            .map(|(i, ((take, pcm), top_note))| encode::NewZone {
                source: &pcm.samples,
                channels: pcm.channels,
                root_key: take.root_key,
                top_note: *top_note,
                global_id: i as u32 + 1,
                loops: None,
                secondary_start: encode::default_secondary_start(pcm.frames(), None),
                shift: None,
                gain: 1.0,
                loop_decay: encode::DEFAULT_LOOP_DECAY,
            })
            .collect();
        let instrument = encode::multi_zone(
            encode::Instrument {
                name: &self.name,
                map_gain: 1.0,
                predictor: encode::Predictor::Minimizing,
                layout: Layout::V2,
                preset: encode::Preset::default(),
            },
            &zones,
        )
        .map_err(|e| e.to_string())?;
        instrument.to_bytes().map_err(|e| e.to_string())
    }
}

/// The leaf each take's WAV is filed under beside a new project: the leaf it was picked
/// under, made portable, and numbered past an earlier take's under the same
/// [`names::key`], unless the two hold the same bytes and so share one file.
fn leaves(takes: &[Take]) -> Vec<String> {
    let mut filed: Vec<(String, String, Option<&[u8]>)> = Vec::new();
    takes
        .iter()
        .map(|take| {
            let picked = take.path.rsplit(['/', '\\']).next().unwrap_or_default();
            let wanted = names::portable(picked);
            let (key, bytes) = (names::key(&wanted), take.file.as_deref());
            if let Some((_, leaf, _)) = filed
                .iter()
                .find(|(held, _, same)| *held == key && *same == bytes)
            {
                return leaf.clone();
            }
            let leaf = names::free(&wanted, |taken| {
                filed.iter().any(|(_, leaf, _)| names::key(leaf) == taken)
            });
            filed.push((key, leaf.clone(), bytes));
            leaf
        })
        .collect()
}

/// The dialog between picking WAVs and having what they make, if a draft is waiting.
///
/// Returns the new asset once it is made, for the caller to open a tab on.
pub fn dialog(
    ctx: &egui::Context,
    workspace: &mut Workspace,
    folders: &mut Folders,
    log: &mut Log,
) -> Option<u64> {
    let mut make = false;
    let mut cancel = false;
    let draft = workspace.draft_mut()?;
    let making = draft.making;
    egui::Modal::new(egui::Id::new("new_project")).show(ctx, |ui| {
        ui.set_width(520.0);
        ui.heading(format!("New {}", making.label()));
        ui.label(egui::RichText::new(making.caption()).small().weak());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Name");
            let mut shown = egui::TextEdit::singleline(&mut draft.name)
                .desired_width(240.0)
                .show(ui);
            let typed = draft.name.clone();
            making.fit(&mut draft.name);
            // A cut can leave the cursor past the end of the name, so it keeps only the
            // letters before it that the fit kept.
            if let Some(range) = shown.cursor_range.filter(|_| draft.name != typed) {
                let kept = |at: egui::text::CCursor| {
                    let mut before: String = typed.chars().take(at.index).collect();
                    making.fit(&mut before);
                    egui::text::CCursor::new(before.chars().count())
                };
                let range =
                    egui::text::CCursorRange::two(kept(range.secondary), kept(range.primary));
                shown.state.cursor.set_char_range(Some(range));
                shown.state.store(ui.ctx(), shown.response.id);
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .show(ui, |ui| {
                for (i, take) in draft.takes.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [260.0, ui.spacing().interact_size.y],
                            egui::Label::new(&take.path)
                                .halign(egui::Align::LEFT)
                                .truncate(),
                        );
                        ui.label("root key");
                        if let Some(note) = note_picker(ui, ("draft_root", i), Some(take.root_key))
                        {
                            take.root_key = note;
                        }
                        match (take.refusal(making), take.pcm()) {
                            (Some(why), _) => {
                                ui.label(
                                    egui::RichText::new(why)
                                        .small()
                                        .color(crate::app::bad(ui.visuals())),
                                );
                            }
                            (None, Some(pcm)) => {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} Hz, {:.2} s",
                                        pcm.rate,
                                        take.frames as f64 / PROJECT_RATE as f64,
                                    ))
                                    .small()
                                    .weak(),
                                );
                            }
                            (None, None) => {}
                        }
                    });
                }
            });
        let refusal = draft.refusal();
        if let Some(why) = refusal.as_deref() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(why).color(crate::app::bad(ui.visuals())));
        }
        ui.add_space(8.0);
        ui.separator();
        ui.horizontal(|ui| {
            cancel = ui.button("Cancel").clicked();
            make = ui
                .add_enabled(
                    refusal.is_none(),
                    egui::Button::new(egui::RichText::new("Create").strong()),
                )
                .clicked();
        });
    });

    if cancel {
        workspace.take_draft();
        return None;
    }
    if !make {
        return None;
    }
    let draft = workspace.take_draft()?;
    match draft.make(workspace, folders, log) {
        Ok(made) => Some(made),
        Err(why) => {
            log.error(format!("new {}: {why}", making.label()));
            log.trouble(format!(
                "Could not make a {} out of those files.",
                making.label()
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_says_which_limit_it_hit() {
        let refused = |samples: &[i16], rate, channels| {
            encodable(&read(
                &drawbar_format::wav::pcm16(samples, rate, channels).unwrap(),
            ))
            .err()
        };
        let frames = |count: usize, channels: usize| vec![0i16; count * channels];
        let least = encode::MIN_FRAMES;

        assert_eq!(refused(&frames(least, 1), SOURCE_RATE, 1), None);
        assert_eq!(refused(&frames(least, 2), SOURCE_RATE, 2), None);

        let slow = refused(&frames(least, 1), 22_050, 1).expect("the wrong rate");
        assert_eq!(slow, format!("22050 Hz: needs {SOURCE_RATE} Hz"));
        let wide = refused(&frames(least, 3), SOURCE_RATE, 3).expect("three channels");
        assert_eq!(wide, "3 channels: needs mono or stereo");
        let short = refused(&frames(least - 1, 1), SOURCE_RATE, 1).expect("too short");
        assert_eq!(
            short,
            format!("{} frames: needs at least {least}", least - 1)
        );

        let unreadable = encodable(&read(b"RIFF\0\0\0\0WAVE")).expect_err("not readable");
        assert!(!unreadable.is_empty());
    }

    #[test]
    fn root_keys_are_read_off_the_names_or_counted_from_middle_c() {
        let named = ["Marimba-C3.wav", "Marimba-C4.wav", "Marimba_F#4.wav"].map(String::from);
        assert_eq!(default_roots(&named), vec![48, 60, 66]);

        // If one file names no key, the whole run is guessed.
        let mixed = ["Marimba-C3.wav", "Marimba-take2.wav"].map(String::from);
        assert_eq!(default_roots(&mixed), vec![60, 61]);

        // Two files naming one key would make a project that cannot be built.
        let clashing = ["a-C3.wav", "b-C3.wav"].map(String::from);
        assert_eq!(default_roots(&clashing), vec![60, 61]);

        // A trailing number is a take, not MIDI note 1.
        assert_eq!(trailing_note("hit-1.wav"), None);
        assert_eq!(trailing_note("hit-Bb2.wav"), Some(46));
    }

    #[test]
    fn the_default_run_fits_under_the_highest_key_a_project_maps() {
        let many: Vec<String> = (0..MOST_ZONES).map(|i| format!("{i}.wav")).collect();
        let roots = default_roots(&many);
        assert_eq!(roots.first(), Some(&LOWEST_NOTE));
        assert_eq!(roots.last(), Some(&HIGHEST_NOTE));
        let mut unique = roots.clone();
        unique.dedup();
        assert_eq!(unique.len(), roots.len(), "one key each");
    }

    /// ⚠️ A pick this long is refused for its count, but the default run still climbs
    /// from the lowest key, one file per key while keys last.
    #[test]
    fn a_pick_longer_than_a_u8_counts_still_walks_up_from_the_lowest_key() {
        let many: Vec<String> = (0..MOST_ZONES + 200).map(|i| format!("{i}.wav")).collect();
        let roots = default_roots(&many);
        assert_eq!(roots.len(), many.len(), "a key per file");
        assert_eq!(roots.first(), Some(&LOWEST_NOTE));
        assert_eq!(roots[MOST_ZONES - 1], HIGHEST_NOTE);
        let mut laid = roots[..MOST_ZONES].to_vec();
        laid.dedup();
        assert_eq!(laid.len(), MOST_ZONES, "one key each, while there are keys");
    }

    fn wav(rate: u32, frames: usize) -> Vec<u8> {
        drawbar_format::wav::mono_pcm16(&vec![0i16; frames], rate).unwrap()
    }

    #[test]
    fn a_draft_becomes_a_project_over_the_picked_files() {
        let draft = Draft::plan(
            Making::Project,
            vec![
                ("Low-C3.wav".into(), wav(44_100, 4_410)),
                ("High-C5.wav".into(), wav(22_050, 2_205)),
            ],
        )
        .expect("two files were picked");
        assert_eq!(draft.name, "Low-C3");
        assert_eq!(
            draft.takes.iter().map(|t| t.root_key).collect::<Vec<_>>(),
            vec![48, 72]
        );
        // Both are a tenth of a second, so both count 4410 frames.
        assert_eq!(draft.takes[0].frames, 4_410);
        assert_eq!(draft.takes[1].frames, 4_410);
        assert_eq!(
            draft.takes[1].pcm().unwrap().rate,
            22_050,
            "the file's own rate is kept"
        );
        assert!(draft.refusal().is_none());

        let bytes = draft.bytes().expect("a project");
        let entity = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).unwrap();
        let Entity::SampleProject(project) = &entity else {
            panic!("a Sample Editor project");
        };
        assert_eq!(project.name().unwrap(), "Low-C3");
        let paths: Vec<String> = project
            .audio_files()
            .unwrap()
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(paths, ["Low-C3.wav", "High-C5.wav"]);
        let roots: Vec<u8> = project
            .zones()
            .unwrap()
            .iter()
            .map(|zone| zone.root_key)
            .collect();
        assert_eq!(roots, [72, 48], "zones are stored high to low");
        assert_eq!(drawbar_format::to_bytes(&entity).unwrap(), bytes);
    }

    /// The same pick made into an instrument: the audio itself, one zone per file, and
    /// bytes that round-trip.
    #[test]
    fn a_draft_becomes_an_instrument_over_the_same_files() {
        use drawbar_format::formats::nsmp::encode::MIN_FRAMES;

        let draft = Draft::plan(
            Making::Instrument,
            vec![
                ("Marimba-C3.wav".into(), wav(SOURCE_RATE, MIN_FRAMES)),
                ("Marimba-C5.wav".into(), wav(SOURCE_RATE, MIN_FRAMES * 2)),
            ],
        )
        .expect("two files were picked");
        assert_eq!(draft.name, "Marimba-C3");
        assert!(draft.refusal().is_none());

        let bytes = draft.bytes().expect("an instrument");
        let entity = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).unwrap();
        assert!(matches!(entity, Entity::Sample(_)), "{entity:?}");
        assert_eq!(drawbar_format::to_bytes(&entity).unwrap(), bytes);

        let snapshot = crate::document::sample::snapshot(&entity)
            .expect("a sample instrument")
            .expect("it reads");
        assert_eq!(snapshot.name, "Marimba-C3");
        assert_eq!(snapshot.generation, "v2");
        let zones: Vec<(u8, u8)> = snapshot
            .zones
            .iter()
            .map(|zone| (zone.root_key, zone.top_note))
            .collect();
        // High to low, and the top notes are the ones a project derives for these roots.
        assert_eq!(zones, [(72, 96), (48, 59)]);
    }

    /// ⚠️ The instrument carries the audio, so the dialog refuses what the encoder would
    /// refuse before Create, instead of failing after it. A project references the file
    /// and accepts it as it is.
    #[test]
    fn a_wav_the_encoder_will_not_take_is_refused_before_create() {
        let slow = vec![("Marimba-C3.wav".into(), wav(22_050, 4_410))];
        let project = Draft::plan(Making::Project, slow.clone()).unwrap();
        assert!(project.refusal().is_none(), "a project keeps the rate");

        let instrument = Draft::plan(Making::Instrument, slow).unwrap();
        let why = instrument.refusal().expect("22 050 Hz is not encodable");
        assert!(why.contains("22050 Hz"), "{why}");
        assert!(why.starts_with("Marimba-C3.wav: "), "{why}");
    }

    /// An instrument's name field holds 31 bytes, and a filename can be longer.
    #[test]
    fn an_instrument_opens_on_a_name_its_own_field_holds() {
        let long = ["an extremely long marimba sample name.wav".to_string()];
        assert_eq!(draft_name(Making::Instrument, &long).len(), MAX_NAME_LEN);
        assert!(draft_name(Making::Project, &long).len() > MAX_NAME_LEN);

        let accented = [format!("{}.wav", "é".repeat(MAX_NAME_LEN))];
        let cut = draft_name(Making::Instrument, &accented);
        assert_eq!(
            cut,
            "é".repeat(MAX_NAME_LEN / 2),
            "a whole letter at the end"
        );
        let spaced = [format!("{} tail.wav", "x".repeat(MAX_NAME_LEN - 1))];
        let cut = draft_name(Making::Instrument, &spaced);
        assert_eq!(cut, "x".repeat(MAX_NAME_LEN - 1), "a cut ending on a space");
    }

    /// The name the New dialog's Name box holds after each frame of `frames` reaches it,
    /// with its cursor at the end of the name a WAV called `file` starts it on.
    fn name_box_after(making: Making, file: &str, frames: Vec<Vec<egui::Event>>) -> String {
        let ctx = crate::testing::context();
        let mut workspace = Workspace::new(ctx.clone());
        let (mut folders, mut log) = (Folders::default(), Log::default());
        let bytes = wav(SOURCE_RATE, encode::MIN_FRAMES);
        workspace.draft_from(making, vec![(file.to_string(), bytes)]);
        let shown = workspace.draft_mut().unwrap().name.clone();
        let mut frame = |events| {
            let input = crate::testing::screen(egui::vec2(1280.0, 720.0), events);
            crate::testing::run(&ctx, input, |ctx| {
                dialog(ctx, &mut workspace, &mut folders, &mut log);
            })
        };
        frame(Vec::new());
        let said = crate::testing::painted(&frame(Vec::new()));
        frame(crate::testing::click(
            crate::testing::where_(&said, &shown).center(),
        ));
        frame(vec![crate::testing::key(egui::Key::End)]);
        frames.into_iter().for_each(|events| {
            frame(events);
        });
        workspace.draft_mut().unwrap().name.clone()
    }

    #[test]
    fn a_typed_or_pasted_instrument_name_stops_at_what_its_field_holds() {
        let long = "x".repeat(MAX_NAME_LEN);
        let typed = name_box_after(
            Making::Instrument,
            "Marimba.wav",
            vec![vec![egui::Event::Text(long.clone())]],
        );
        assert_eq!(typed, format!("Marimba{}", "x".repeat(MAX_NAME_LEN - 7)));
        let pasted = name_box_after(
            Making::Instrument,
            "Marimba.wav",
            vec![vec![egui::Event::Paste(long.clone())]],
        );
        assert_eq!(pasted, typed);

        let accented = name_box_after(
            Making::Instrument,
            "Marimba.wav",
            vec![vec![egui::Event::Text("é".repeat(MAX_NAME_LEN))]],
        );
        assert_eq!(
            accented,
            format!("Marimba{}", "é".repeat((MAX_NAME_LEN - 7) / 2)),
            "a multi-byte name is cut on a whole letter"
        );

        let project = name_box_after(
            Making::Project,
            "Marimba.wav",
            vec![vec![egui::Event::Text(long.clone())]],
        );
        assert_eq!(
            project,
            format!("Marimba{long}"),
            "a project's name has no field"
        );
    }

    /// The project lands in a folder of its own, beside a copy of each WAV under a leaf
    /// of its own: two picks of one name are numbered apart, and the project names each
    /// by its leaf, while two picks of the same bytes share a file.
    #[test]
    fn a_new_project_is_filed_in_a_folder_of_its_own_beside_its_wavs() {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut folders = Folders::default();
        let mut log = Log::default();
        folders.named_or_made(&LibPath::root(), "Marimba", &workspace);
        let (low, high) = (wav(44_100, 4_410), wav(22_050, 2_205));
        let mut draft = Draft::plan(
            Making::Project,
            vec![
                ("c3.wav".into(), low.clone()),
                ("C3.wav".into(), high.clone()),
                ("c3.wav".into(), low.clone()),
            ],
        )
        .unwrap();
        draft.name = "Marimba".into();
        let id = draft.make(&mut workspace, &mut folders, &mut log).unwrap();

        let dir = LibPath::parse("Marimba 2").unwrap();
        assert!(folders.id_of(&dir).is_some(), "a folder of its own");
        let mut filed: Vec<(String, Vec<u8>)> = workspace
            .listed()
            .filter(|entity| entity.path.as_ref().is_some_and(|at| at.parent() == dir))
            .map(|entity| (entity.name.clone(), entity.bytes.to_vec()))
            .collect();
        filed.sort();
        let names: Vec<&str> = filed.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["C3 2.wav", "Marimba.nsmpproj", "c3.wav"]);
        assert!(
            filed[0].1 == high && filed[2].1 == low,
            "each holds its pick"
        );

        let Some(Entity::SampleProject(project)) = workspace.get(id).unwrap().entity.as_deref()
        else {
            panic!("a Sample Editor project");
        };
        let mut paths: Vec<String> = project
            .audio_files()
            .unwrap()
            .into_iter()
            .map(|file| file.path)
            .collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths, ["C3 2.wav", "c3.wav"]);
    }

    #[test]
    fn a_canceled_pick_raises_no_dialog() {
        assert!(Draft::plan(Making::Project, Vec::new()).is_none());
        assert!(Draft::plan(Making::Instrument, Vec::new()).is_none());
    }

    #[test]
    fn a_draft_says_why_it_cannot_be_made() {
        let unreadable = Draft::plan(
            Making::Project,
            vec![("notes.txt".into(), b"not a wav".to_vec())],
        )
        .unwrap();
        let why = unreadable.refusal().expect("it will not read");
        assert!(why.starts_with("notes.txt: "), "{why}");

        let mut clashing = Draft::plan(
            Making::Project,
            vec![
                ("a.wav".into(), wav(44_100, 4_410)),
                ("b.wav".into(), wav(44_100, 4_410)),
            ],
        )
        .unwrap();
        assert!(clashing.refusal().is_none());
        clashing.takes[1].root_key = clashing.takes[0].root_key;
        let why = clashing.refusal().expect("two zones on one key");
        assert!(why.contains("C4"), "{why}");
        assert!(clashing.bytes().is_err());
    }
}
