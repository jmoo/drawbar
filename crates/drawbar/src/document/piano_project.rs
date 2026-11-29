//! A piano project: drawbar's own small file listing the recordings a piano library is
//! built from, what they are, the order the long view shows them in, and what the whole
//! set is built with: its gain, its kind and whether it is cleaned. The marks live in the
//! recordings themselves, and a gain here is applied only when the library is built, so
//! no recording's audio is ever rewritten for it.

use std::ops::Range;

use serde::{Deserialize, Serialize};

/// A piano project's file extension: drawbar's own, so it is never taken for Nord's.
pub const EXTENSION: &str = "drawbar-piano";

/// The version of the file this drawbar writes. A later one is refused, not misread.
const VERSION: u32 = 1;

/// What the recordings are, as **New ▸ Piano project…** asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shape {
    /// One recording of the whole instrument.
    Take,
    /// A few recordings, each playing every note once at one level, the loudest first.
    PerLayer,
    /// A few recordings, each playing its own notes at every level.
    PerRange,
    /// One recording per note struck.
    PerNote,
    /// Finished strokes, cut and looped.
    Strokes,
}

impl From<Shape> for drawbar_format::take::folder::SetShape {
    fn from(shape: Shape) -> Self {
        use drawbar_format::take::folder::SetShape;
        match shape {
            Shape::Take => SetShape::Take,
            Shape::PerLayer => SetShape::PerLayer,
            Shape::PerRange => SetShape::PerRange,
            Shape::PerNote => SetShape::PerNote,
            Shape::Strokes => SetShape::Strokes,
        }
    }
}

impl From<drawbar_format::take::folder::SetShape> for Shape {
    fn from(shape: drawbar_format::take::folder::SetShape) -> Self {
        use drawbar_format::take::folder::SetShape;
        match shape {
            SetShape::Take => Shape::Take,
            SetShape::PerLayer => Shape::PerLayer,
            SetShape::PerRange => Shape::PerRange,
            SetShape::PerNote => Shape::PerNote,
            SetShape::Strokes => Shape::Strokes,
        }
    }
}

/// One stretch of one recording, as the long view shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    /// The recording, by its place in [`Project::recordings`].
    pub recording: usize,
    pub start: u32,
    pub end: u32,
}

impl Shown {
    pub fn frames(&self) -> Range<u32> {
        self.start..self.end
    }
}

/// A piano project as its file holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    version: u32,
    pub shape: Shape,
    /// Each recording's path, from the folder the project's file is in.
    pub recordings: Vec<String>,
    /// What the long view shows, in its order. Empty until the recordings are read.
    #[serde(default)]
    pub shown: Vec<Shown>,
    /// The gain every recording is built at, in dB.
    #[serde(default)]
    pub gain: f64,
    /// The kind of instrument the set is heard and built as, as `nord piano build
    /// --kind` names it, where one was picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Whether the build cleans the set of its hum and hiss, where it was said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<bool>,
    /// Whether the set's held notes decay from note-on as its kind's do, where it was
    /// said: off keeps each recording's own decay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decays: Option<bool>,
    /// The note found in each recording that marks none, by its place in
    /// [`Project::recordings`], where one was: a hit added there by hand is named after it
    /// when its own pitch is not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Option<u8>>,
}

impl Project {
    #[cfg(test)]
    pub fn new(shape: Shape, recordings: Vec<String>) -> Project {
        Project {
            version: VERSION,
            shape,
            recordings,
            shown: Vec::new(),
            gain: 0.0,
            kind: None,
            clean: None,
            decays: None,
            notes: Vec::new(),
        }
    }

    /// The project in `bytes`, or why they are not one this drawbar reads.
    pub fn read(bytes: &[u8]) -> Result<Project, String> {
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }
        let versioned: Versioned =
            serde_json::from_slice(bytes).map_err(|e| format!("it is not a piano project: {e}"))?;
        if versioned.version > VERSION {
            return Err(format!(
                "it is a piano project of version {}, newer than this drawbar reads",
                versioned.version
            ));
        }
        let project: Project =
            serde_json::from_slice(bytes).map_err(|e| format!("it is not a piano project: {e}"))?;
        project.check()?;
        Ok(project)
    }

    /// The file's bytes: the project as pretty JSON, ending in a newline.
    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        self.check()?;
        let mut out = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        out.push(b'\n');
        Ok(out)
    }

    /// Refuse what no project can hold: no recordings, one listed twice, a path that
    /// leaves the project's folder, or a stretch of no recording or of no frames.
    fn check(&self) -> Result<(), String> {
        if self.recordings.is_empty() {
            return Err("a piano project needs at least one recording".to_string());
        }
        let mut seen = std::collections::BTreeSet::new();
        for path in &self.recordings {
            let parts: Vec<&str> = path.split(['/', '\\']).collect();
            if path.is_empty()
                || path.starts_with(['/', '\\'])
                || path.contains(':')
                || parts.iter().any(|part| part.is_empty() || *part == "..")
            {
                return Err(format!(
                    "{path:?} is not a path inside the project's folder"
                ));
            }
            if !seen.insert(path.to_lowercase()) {
                return Err(format!("{path} is listed twice"));
            }
        }
        for shown in &self.shown {
            if shown.recording >= self.recordings.len() {
                return Err(format!(
                    "the long view shows recording {}, but the project lists {}",
                    shown.recording + 1,
                    self.recordings.len()
                ));
            }
            if shown.start >= shown.end {
                return Err(format!(
                    "the long view shows frames {}..{} of {}, which hold none",
                    shown.start, shown.end, self.recordings[shown.recording]
                ));
            }
        }
        if !super::wav::PROJECT_GAINS.contains(&self.gain) {
            return Err(format!(
                "a gain of {} dB: the gain runs from {} to {} dB",
                self.gain,
                super::wav::PROJECT_GAINS.start(),
                super::wav::PROJECT_GAINS.end()
            ));
        }
        if let Some(kind) = &self.kind {
            if drawbar_format::formats::npno::encode::Kind::from_word(kind).is_none() {
                return Err(format!("{kind} is no kind of instrument"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        let mut project = Project::new(
            Shape::PerNote,
            vec!["Grand/01.wav".into(), "Grand/02.wav".into()],
        );
        project.shown = vec![
            Shown {
                recording: 1,
                start: 0,
                end: 900,
            },
            Shown {
                recording: 0,
                start: 10,
                end: 500,
            },
        ];
        project
    }

    #[test]
    fn a_project_reads_back_as_it_was_written() {
        let bytes = project().bytes().expect("writes");
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.contains("\"shape\": \"per-note\""), "{text}");
        assert!(text.ends_with('\n'));
        assert_eq!(Project::read(&bytes), Ok(project()));
    }

    #[test]
    fn the_set_s_gain_kind_and_clean_read_back_and_may_be_left_out() {
        let mut set = project();
        set.gain = -3.5;
        set.kind = Some("wurlitzer".into());
        set.clean = Some(false);
        let bytes = set.bytes().unwrap();
        assert_eq!(Project::read(&bytes), Ok(set));
        let plain = String::from_utf8(project().bytes().unwrap()).unwrap();
        assert!(
            !plain.contains("kind") && !plain.contains("clean"),
            "{plain}"
        );
        let read = Project::read(br#"{"version": 1, "shape": "take", "recordings": ["a.wav"]}"#);
        let read = read.unwrap();
        assert_eq!((read.gain, read.kind, read.clean), (0.0, None, None));
    }

    #[test]
    fn every_shape_has_its_own_word() {
        for shape in [
            Shape::Take,
            Shape::PerLayer,
            Shape::PerRange,
            Shape::PerNote,
            Shape::Strokes,
        ] {
            let bytes = Project::new(shape, vec!["a.wav".into()]).bytes().unwrap();
            assert_eq!(Project::read(&bytes).unwrap().shape, shape);
        }
    }

    #[test]
    fn a_newer_file_is_refused_not_misread() {
        let text = r#"{"version": 2, "shape": "per-note", "recordings": ["a.wav"]}"#;
        let why = Project::read(text.as_bytes()).unwrap_err();
        assert!(why.contains("version 2, newer"), "{why}");
        let older = r#"{"version": 1, "shape": "take", "recordings": ["a.wav"]}"#;
        assert!(
            Project::read(older.as_bytes()).is_ok(),
            "shown may be left out"
        );
    }

    #[test]
    fn what_no_project_holds_is_refused() {
        let refused = |edit: fn(&mut Project), says: &str| {
            let mut bad = project();
            edit(&mut bad);
            let why = bad.bytes().unwrap_err();
            assert!(why.contains(says), "{why}");
        };
        refused(|p| p.recordings.clear(), "at least one recording");
        refused(|p| p.recordings[1] = "grand/01.WAV".into(), "listed twice");
        refused(
            |p| p.recordings[0] = "../elsewhere.wav".into(),
            "inside the project",
        );
        refused(
            |p| p.recordings[0] = "C:/elsewhere.wav".into(),
            "inside the project",
        );
        refused(
            |p| p.recordings[0] = "/elsewhere.wav".into(),
            "inside the project",
        );
        refused(|p| p.shown[0].recording = 2, "shows recording 3");
        refused(|p| p.shown[1].end = 10, "which hold none");
        refused(|p| p.gain = 30.0, "the gain runs from");
        refused(|p| p.kind = Some("kazoo".into()), "no kind of instrument");
        assert!(Project::read(b"not json")
            .unwrap_err()
            .contains("not a piano project"));
    }
}
