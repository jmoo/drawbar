//! A piano project open in the take editor: its recordings joined as one long take held
//! in memory, edited as any WAV is, each edit written back to the recordings it touched.
//!
//! The marks go back into each recording's own bytes. The gain, kind and cleaning are
//! the whole set's, so they go into the project instead, and a gain is applied only when
//! the library is built.

use super::controls::Sets;
use super::joined::{self, Piece};
use super::piano_project::{Project, Shown};
use super::{take, wav};
use crate::workspace::LocalEntity;

/// The long view of an open piano project.
pub struct Long {
    /// The recordings joined, as a WAV held only in memory.
    pub take: LocalEntity,
    /// Where each stretch of `take` came from.
    pieces: Vec<Piece>,
    /// Each recording's id in the library, in the project's order.
    pub ids: Vec<u64>,
    /// Each recording's stamp as the take was made from it or last wrote it, so a
    /// recording changed from elsewhere, by a revert or an undo, opens the take again.
    pub stamps: Vec<u64>,
    /// The project's recordings, by their paths, as the take was made from them.
    pub paths: Vec<String>,
    /// The order the project kept as the take was made from it.
    pub kept: Vec<Shown>,
    /// Each recording's marks as the take was made from it or last wrote it.
    marks: Vec<drawbar_format::wav::Marks>,
}

/// What one edit of the long view changes: the recordings whose marks moved, as their
/// new bytes, and the project, where its gain, kind or cleaning did.
#[derive(Debug, PartialEq)]
pub struct Made {
    pub recordings: Vec<(u64, Vec<u8>)>,
    pub project: Option<Project>,
}

impl Long {
    /// `project`, named `name`, open on `recordings`: each its id, its stamp and its
    /// bytes, in the project's order. With it, the take editor's state over its take,
    /// which the document keeps where it keeps any WAV's.
    ///
    /// ⚠️ Reads every sample of every recording, so it runs when the project opens or
    /// its recordings change elsewhere, and never per frame.
    pub fn open(
        name: &str,
        project: &Project,
        recordings: &[(u64, u64, &[u8])],
    ) -> Result<(Long, wav::State), String> {
        let bytes: Vec<&[u8]> = recordings.iter().map(|(_, _, bytes)| *bytes).collect();
        let kept: Vec<(usize, std::ops::Range<u32>)> = (project.shown.iter())
            .map(|shown| (shown.recording, shown.frames()))
            .collect();
        let names: Vec<&str> = project.recordings.iter().map(String::as_str).collect();
        let long = joined::open(&bytes, &names, &kept)?;
        let settings = drawbar_format::wav::Settings {
            kind: project.kind.clone(),
            clean: project.clean,
            decays: project.decays,
            ..drawbar_format::wav::Settings::default()
        };
        let bytes = drawbar_format::wav::with_settings(&long.bytes, &settings)
            .map_err(|e| e.to_string())?;
        let take = LocalEntity::held_only(format!("{name}.wav"), bytes);
        let long = joined::Long {
            bytes: Vec::new(),
            ..long
        };
        let mut wav = wav::State::new(&take);
        wav.detect.over_set = true;
        wav.detect.one_note = project.shape == crate::document::piano_project::Shape::PerNote;
        wav.recordings = (long.pieces.iter())
            .map(|piece| {
                let path = project
                    .recordings
                    .get(piece.file)
                    .cloned()
                    .unwrap_or_default();
                (piece.joined(), path)
            })
            .collect();
        wav.found_notes = (long.pieces.iter())
            .filter_map(|piece| {
                let note = (project.notes.get(piece.file).copied().flatten()).or_else(|| {
                    drawbar_format::take::folder::named_note(project.recordings.get(piece.file)?)
                })?;
                Some((piece.joined(), note))
            })
            .collect();
        wav.made(take.stamp, project.gain);
        wav.gain = project.gain;
        let long = Long {
            take,
            pieces: long.pieces,
            ids: recordings.iter().map(|(id, _, _)| *id).collect(),
            stamps: recordings.iter().map(|(_, stamp, _)| *stamp).collect(),
            marks: long.marks,
            paths: project.recordings.clone(),
            kept: project.shown.clone(),
        };
        wav.offer = long.offer();
        Ok((long, wav))
    }

    /// Apply `sets` to the long view: its marks to the recordings, whose bytes
    /// `bytes_of` gives by their place in the project only where an edit changes them,
    /// and its gain, kind and cleaning to `project`. All of them or none: nothing is
    /// changed where any is refused.
    pub fn apply(
        &mut self,
        held: &mut wav::State,
        project: &Project,
        sets: &Sets,
        bytes_of: impl FnMut(usize) -> Result<Vec<u8>, String>,
    ) -> Result<Made, String> {
        let mut changed = project.clone();
        let mut rest = Vec::with_capacity(sets.len());
        for (path, value) in sets {
            match path.as_str() {
                wav::ORDER => {
                    let order = take::Order::from_word(value)
                        .ok_or_else(|| format!("{}: {value} is not an order", wav::ORDER))?;
                    changed.shown = self.ordered(order);
                }
                wav::GAIN => {
                    changed.gain = value
                        .trim()
                        .parse()
                        .map_err(|_| format!("{}: {value} is not a number of dB", wav::GAIN))?;
                }
                _ => rest.push((path.clone(), value.clone())),
            }
        }
        let (out, _) = wav::apply(&self.take.bytes, &self.take.bytes, &rest)?;
        let settings = drawbar_format::wav::read_settings(&out).map_err(|e| e.to_string())?;
        (changed.kind, changed.clean, changed.decays) =
            (settings.kind, settings.clean, settings.decays);
        // Refused here, before anything changes, where the gain is out of range.
        changed.bytes()?;
        let (marks, written) = joined::back(&out, &self.pieces, &self.marks, bytes_of)?;
        self.marks = marks;
        let recordings = (written.into_iter())
            .map(|(at, bytes)| (self.ids[at], bytes))
            .collect();
        if out != self.take.bytes[..] {
            self.take.bytes = out.into();
            self.take.stamp += 1;
        }
        held.made(self.take.stamp, changed.gain);
        held.follow(&self.take);
        held.gain = changed.gain;
        held.offer = self.offer();
        let project = (changed != *project).then_some(changed);
        Ok(Made {
            recordings,
            project,
        })
    }
}

/// The order the long view first shows `recordings` in, each a WAV's bytes, and `names`
/// their names, for a new project to keep: each recording whole, by its lowest marked
/// note and loudness, and each marking none where its name puts it or else after them.
/// Reads only their marks and lengths.
pub(crate) fn first_shown(recordings: &[&[u8]], names: &[&str]) -> Result<Vec<Shown>, String> {
    let mut marked = Vec::with_capacity(recordings.len());
    let mut lengths = Vec::with_capacity(recordings.len());
    for (at, bytes) in recordings.iter().enumerate() {
        let read =
            |e: drawbar_format::error::Error| format!("recording {} did not read: {e}", at + 1);
        let layout = drawbar_format::wav::layout(bytes).map_err(read)?;
        let marks = drawbar_format::wav::read_marks(bytes).map_err(read)?;
        let frames = u32::try_from(layout.frames())
            .map_err(|_| format!("recording {} is longer than a cue can mark", at + 1))?;
        marked.push(super::take::Marked::from_marks(&marks));
        lengths.push(frames);
    }
    let sized: Vec<_> = marked.iter().zip(lengths).collect();
    Ok((joined::order(&sized, names).into_iter())
        .map(|(recording, frames)| Shown {
            recording,
            start: frames.start,
            end: frames.end,
        })
        .collect())
}

/// What a project hands New ▸ Piano library: its recordings as the build reads them, and
/// those it leaves out.
#[derive(Debug, PartialEq)]
pub struct Handed {
    /// Each recording built, by its name, as a copy with the project's kind and cleaning
    /// in it.
    pub files: Vec<(String, Vec<u8>)>,
    /// The recordings that mark no stroke and whose names state none, by name.
    pub left_out: Vec<String>,
    /// The library's own gain the project's gain builds as, in tenths of a decibel.
    pub gain: i8,
}

/// `recordings`, each its name and its bytes as they are now, as a build of `project`
/// takes them: its kind and cleaning in the settings, so the draft states what the long
/// view showed, and its gain as the library's own.
///
/// ⚠️ A project's gain changes no sample: the Nord applies the library's gain, and the
/// build already brings every stroke to one peak.
///
/// ⚠️ A recording that marks no stroke would build as one stroke of the whole file, so
/// it is left out, unless its name states a stroke, as a finished stroke's does.
pub(crate) fn handed(
    project: &Project,
    recordings: Vec<(String, Vec<u8>)>,
) -> Result<Handed, String> {
    let gain = wav::library_gain(project.gain).ok_or_else(|| {
        format!(
            "a gain of {} dB: the gain runs from {} to {} dB",
            project.gain,
            wav::PROJECT_GAINS.start(),
            wav::PROJECT_GAINS.end()
        )
    })?;
    let mut handed = Handed {
        files: Vec::with_capacity(recordings.len()),
        left_out: Vec::new(),
        gain,
    };
    for (name, bytes) in recordings {
        let error = |e: drawbar_format::error::Error| format!("{name}: {e}");
        let marks = drawbar_format::wav::read_marks(&bytes).map_err(error)?;
        if !wav::marks_a_stroke(&marks) && !crate::newproject::names_a_stroke(&name) {
            handed.left_out.push(name);
            continue;
        }
        let settings = drawbar_format::wav::Settings {
            kind: project.kind.clone(),
            clean: project.clean,
            decays: project.decays,
            ..drawbar_format::wav::read_settings(&bytes).map_err(error)?
        };
        let bytes = drawbar_format::wav::with_settings(&bytes, &settings).map_err(error)?;
        handed.files.push((name, bytes));
    }
    Ok(handed)
}

impl Long {
    /// The order the long view's order button offers: by note where it shows any other,
    /// else as added. None where both are the same.
    pub fn offer(&self) -> Option<take::Order> {
        let by_note = self.ordered(take::Order::ByNote);
        if by_note == self.ordered(take::Order::AsAdded) {
            return None;
        }
        Some(match self.shown() == by_note {
            true => take::Order::AsAdded,
            false => take::Order::ByNote,
        })
    }

    /// What the take shows, each recording's stretches kept together and in their own
    /// order, put in `order`: by note as a new project first orders them, from their
    /// marks as they are now, or as the project lists them.
    pub fn ordered(&self, order: take::Order) -> Vec<Shown> {
        let rank: Vec<usize> = match order {
            take::Order::AsAdded => (0..self.marks.len()).collect(),
            take::Order::ByNote => {
                let marked: Vec<take::Marked> =
                    self.marks.iter().map(take::Marked::from_marks).collect();
                let sized: Vec<(&take::Marked, u32)> = marked.iter().map(|m| (m, 0)).collect();
                let names: Vec<&str> = self.paths.iter().map(String::as_str).collect();
                let mut rank = vec![usize::MAX; self.marks.len()];
                for (place, (file, _)) in joined::order(&sized, &names).into_iter().enumerate() {
                    rank[file] = place;
                }
                rank
            }
        };
        let mut shown = self.shown();
        shown.sort_by_key(|stretch| rank.get(stretch.recording).copied().unwrap_or(usize::MAX));
        shown
    }

    /// What the take shows, in its order, for the project to keep.
    pub fn shown(&self) -> Vec<Shown> {
        (self.pieces.iter())
            .map(|piece| Shown {
                recording: piece.file,
                start: piece.frames.start,
                end: piece.frames.end,
            })
            .collect()
    }
}

#[cfg(test)]
impl Long {
    /// The take's frame that shows `frame` of the recording at `at` in the project.
    pub fn frame_of(&self, at: usize, frame: u32) -> Option<u32> {
        (self.pieces.iter())
            .find(|piece| piece.file == at && piece.frames.contains(&frame))
            .map(|piece| piece.at + (frame - piece.frames.start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::hit::Cut;
    use crate::document::piano_project::Shape;
    use drawbar_format::wav::{Audio, Encoding, Marks, Region};

    fn recording(frames: u32, regions: &[(u32, u32, &str)]) -> Vec<u8> {
        let audio = Audio {
            rate: 1000,
            channels: 1,
            samples: (0..frames).map(|i| (i % 50) as f32 / 400.0).collect(),
        };
        let marks = Marks {
            regions: (regions.iter())
                .map(|(start, frames, label)| Region {
                    start: *start,
                    frames: *frames,
                    label: label.to_string(),
                })
                .collect(),
            loops: Vec::new(),
        };
        let bytes = drawbar_format::wav::write(&audio, Encoding::Int { bits: 16 }).unwrap();
        drawbar_format::wav::with_marks(&bytes, &marks).unwrap()
    }

    fn set() -> (Project, Vec<Vec<u8>>) {
        let project = Project::new(Shape::PerNote, vec!["a.wav".into(), "b.wav".into()]);
        let files = vec![
            recording(400, &[(100, 100, "060-b0-v00"), (200, 100, "060-b2-v00")]),
            recording(400, &[(50, 100, "060-b0-v50"), (150, 100, "060-b2-v50")]),
        ];
        (project, files)
    }

    fn opened(project: &Project, files: &[Vec<u8>]) -> (Long, wav::State) {
        let held: Vec<(u64, u64, &[u8])> = (files.iter().enumerate())
            .map(|(at, bytes)| (10 + at as u64, 1, bytes.as_slice()))
            .collect();
        Long::open("Grand", project, &held).expect("opens")
    }

    fn slices(files: &[Vec<u8>]) -> impl FnMut(usize) -> Result<Vec<u8>, String> + '_ {
        |at| Ok(files[at].clone())
    }

    #[test]
    fn a_moved_cut_rewrites_only_its_own_recording() {
        let (project, files) = set();
        let (mut long, mut held) = opened(&project, &files);
        let piece = (long.pieces.iter())
            .find(|piece| piece.file == 1)
            .expect("shown")
            .clone();
        let to = piece.at + (60 - piece.frames.start);
        let sets = vec![(
            wav::cut_path("060-b0-v50", Cut::AttackStart),
            to.to_string(),
        )];
        let made = long
            .apply(&mut held, &project, &sets, slices(&files))
            .expect("applies");
        assert_eq!(made.project, None);
        assert_eq!(made.recordings.len(), 1);
        let (id, bytes) = &made.recordings[0];
        assert_eq!(*id, 11);
        let marks = drawbar_format::wav::read_marks(bytes).unwrap();
        let attack = (marks.regions.iter())
            .find(|region| region.label == "060-b0-v50")
            .unwrap();
        assert_eq!(attack.start, 60);
        assert_eq!(long.take.stamp, 1, "the take holds the edit");
    }

    #[test]
    fn a_gain_kind_or_clean_goes_to_the_project_not_the_recordings() {
        let (project, files) = set();
        let (mut long, mut held) = opened(&project, &files);
        let sets = vec![
            (wav::GAIN.to_string(), "-3.5".to_string()),
            (wav::KIND.to_string(), "wurlitzer".to_string()),
            (wav::CLEAN.to_string(), "off".to_string()),
            (wav::DECAYS.to_string(), "off".to_string()),
        ];
        let made = long
            .apply(&mut held, &project, &sets, slices(&files))
            .expect("applies");
        assert!(made.recordings.is_empty());
        let now = made.project.expect("the project changed");
        assert_eq!(now.gain, -3.5);
        assert_eq!(now.kind.as_deref(), Some("wurlitzer"));
        assert_eq!(now.clean, Some(false));
        assert_eq!(now.decays, Some(false));
        assert_eq!(held.gain, -3.5);
        assert!(!held.clean());
        assert!(!held.decays());
        let audio = |bytes: &[u8]| drawbar_format::wav::read(bytes).unwrap().samples;
        let (fresh, _) = opened(&project, &files);
        assert_eq!(
            audio(&long.take.bytes),
            audio(&fresh.take.bytes),
            "no audio is scaled"
        );
    }

    #[test]
    fn a_gain_out_of_range_changes_nothing() {
        let (project, files) = set();
        let (mut long, mut held) = opened(&project, &files);
        let sets = vec![(wav::GAIN.to_string(), "40".to_string())];
        let why = long
            .apply(&mut held, &project, &sets, slices(&files))
            .unwrap_err();
        assert!(why.contains("the gain runs from"), "{why}");
        assert_eq!((long.take.stamp, held.gain), (0, 0.0));
    }

    #[test]
    fn the_order_button_offers_the_order_not_shown_and_puts_the_recordings_in_it() {
        let mut project = Project::new(Shape::PerNote, vec!["a.wav".into(), "b.wav".into()]);
        let files = vec![
            recording(400, &[(100, 100, "062-b0-v00")]),
            recording(400, &[(100, 100, "060-b0-v00")]),
        ];
        let files_of = |shown: &[Shown]| shown.iter().map(|s| s.recording).collect::<Vec<_>>();
        project.shown = opened(&project, &files).0.ordered(take::Order::AsAdded);
        let (mut long, mut held) = opened(&project, &files);
        assert_eq!(files_of(&long.shown()), [0, 1]);
        assert_eq!(held.offer, Some(take::Order::ByNote));
        let sets = vec![(wav::ORDER.to_string(), "note".to_string())];
        let made = long
            .apply(&mut held, &project, &sets, slices(&files))
            .expect("applies");
        assert!(made.recordings.is_empty());
        let now = made.project.expect("the order changed");
        assert_eq!(files_of(&now.shown), [1, 0]);
        let (sorted, held) = opened(&now, &files);
        assert_eq!(files_of(&sorted.shown()), [1, 0]);
        assert_eq!(held.offer, Some(take::Order::AsAdded));
    }

    #[test]
    fn a_project_opens_in_the_order_it_keeps() {
        let (mut project, files) = set();
        let (long, _) = opened(&project, &files);
        let mut kept = long.shown();
        assert_eq!(kept.len(), 2);
        kept.reverse();
        project.shown = kept.clone();
        let (again, _) = opened(&project, &files);
        assert_eq!(again.shown(), kept);
    }

    /// ⚠️ The build gets the project's kind and cleaning in its copies and its gain as
    /// the library's own, the audio untouched; a recording marking no stroke is left
    /// out, unless its name states one.
    #[test]
    fn a_build_takes_copies_with_the_project_s_kind_and_clean_and_its_gain() {
        let (mut project, mut files) = set();
        (project.gain, project.kind, project.clean) = (-6.0, Some("upright".into()), Some(false));
        project.decays = Some(false);
        files.push(recording(400, &[]));
        files.push(recording(400, &[]));
        let names = ["a.wav", "b.wav", "c.wav", "Grand-060-b0-l00.wav"];
        let given: Vec<(String, Vec<u8>)> = (names.iter().map(|name| name.to_string()))
            .zip(files.clone())
            .collect();
        let handed = handed(&project, given).expect("builds");
        assert_eq!(handed.left_out, ["c.wav"]);
        assert_eq!(handed.gain, 50 - 60, "-6 dB under the library's +5.0 dB");
        let built: Vec<&str> = handed.files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(built, ["a.wav", "b.wav", "Grand-060-b0-l00.wav"]);
        let audio = |bytes: &[u8]| drawbar_format::wav::read(bytes).unwrap().samples;
        for ((_, copy), original) in handed.files.iter().zip([&files[0], &files[1], &files[3]]) {
            let settings = drawbar_format::wav::read_settings(copy).unwrap();
            assert_eq!(settings.kind.as_deref(), Some("upright"));
            assert_eq!(settings.clean, Some(false));
            assert_eq!(
                settings.decays,
                Some(false),
                "held notes keep their own decay"
            );
            assert_eq!(audio(copy), audio(original), "no sample scaled");
            assert_eq!(
                drawbar_format::wav::read_marks(copy).unwrap(),
                drawbar_format::wav::read_marks(original).unwrap()
            );
        }
        project.gain = 8.0;
        assert!(
            super::handed(&project, Vec::new()).is_err(),
            "more than the library holds"
        );
    }

    #[test]
    fn a_project_opens_on_its_own_gain_kind_and_clean() {
        let (mut project, files) = set();
        project.gain = 2.0;
        project.kind = Some("wurlitzer".into());
        project.clean = Some(false);
        let (long, held) = opened(&project, &files);
        assert_eq!((held.gain, held.applied()), (2.0, 2.0));
        assert!(!held.clean());
        assert_eq!(long.ids, vec![10, 11]);
    }
}
