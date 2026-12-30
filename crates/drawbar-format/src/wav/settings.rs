//! A take's own settings, which no other WAV reader knows: the kind of instrument it is
//! heard and built as, whether the build cleans it, and how its noise floor is read.
//! They sit in a chunk of their own, `npno`, as `key=value` lines, which other readers
//! skip. Saving replaces that chunk whole and copies every other byte of the file as it
//! was.

use super::head::Head;
use crate::error::{malformed, out_of_bounds, Error};
use crate::take::detect::Floor;
use crate::take::folder::SetShape;

/// The chunk the settings sit in.
const ID: &[u8; 4] = b"npno";

/// What a take states about how it is built, each `None` where it states nothing. Two are
/// equal where they write the same [`Settings::lines`].
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// The kind of instrument, as `drawbar-cli piano build --kind` names it: `wurlitzer`.
    pub kind: Option<String>,
    /// Whether the build cleans the take's regions of its hum and hiss.
    pub clean: Option<bool>,
    /// Whether its held notes decay from note-on as its kind's do: off, each keeps its
    /// recording's own decay and its loop holds its level.
    pub decays: Option<bool>,
    /// How the build reads the take's noise floor before cleaning it, as prep read it:
    /// a one-note file's on its quietest stretch, since its note fills most of it.
    pub floor: Option<Floor>,
    /// What the set it was made in is, which makes the folder it sits in a set.
    pub shape: Option<SetShape>,
    /// The `key=value` lines whose key or value this version does not know, in their
    /// order, written back after the ones it does. A line of a setting stated above is
    /// not written: the statement replaces it.
    pub others: Vec<String>,
}

impl PartialEq for Settings {
    fn eq(&self, other: &Settings) -> bool {
        self.lines() == other.lines()
    }
}

impl Eq for Settings {}

impl Settings {
    /// The `key=value` lines the `npno` chunk holds, each ended by a newline, which
    /// [`Settings::parse`] reads back.
    pub fn lines(&self) -> String {
        let mut lines = String::new();
        if let Some(kind) = &self.kind {
            lines.push_str(&format!("kind={kind}\n"));
        }
        if let Some(clean) = self.clean {
            lines.push_str(&format!("clean={}\n", if clean { "on" } else { "off" }));
        }
        if let Some(decays) = self.decays {
            lines.push_str(&format!("decays={}\n", if decays { "on" } else { "off" }));
        }
        if let Some(floor) = self.floor {
            lines.push_str(match floor {
                Floor::Take => "floor=take\n",
                Floor::OneNote => "floor=one-note\n",
            });
        }
        if let Some(shape) = self.shape {
            lines.push_str(&format!("shape={}\n", shape.name()));
        }
        let kept = (self.others.iter()).filter(|line| {
            (line.split_once('=')).is_none_or(|(key, _)| self.states(key) != Some(true))
        });
        for line in kept {
            lines.push_str(line);
            lines.push('\n');
        }
        lines
    }

    /// Whether the setting `key` names is stated, none where `key` names no setting this
    /// version knows.
    fn states(&self, key: &str) -> Option<bool> {
        match key {
            "kind" => Some(self.kind.is_some()),
            "clean" => Some(self.clean.is_some()),
            "decays" => Some(self.decays.is_some()),
            "floor" => Some(self.floor.is_some()),
            "shape" => Some(self.shape.is_some()),
            _ => None,
        }
    }

    /// The first line kept of a setting this version knows, stating a value it does not:
    /// the setting reads as not stated, though the take states it.
    pub fn unknown_value(&self) -> Option<&str> {
        let unknown = |line: &&String| {
            (line.split_once('=')).is_some_and(|(key, _)| self.states(key) == Some(false))
        };
        self.others.iter().find(unknown).map(String::as_str)
    }

    /// State `floor`, or no floor, in place of any line kept of one.
    pub fn set_floor(&mut self, floor: Option<Floor>) {
        self.floor = floor;
        self.others.retain(|line| !line.starts_with("floor="));
    }

    /// The settings `text` states as [`Settings::lines`] writes them. A line whose key or
    /// value this version does not know states nothing here and is kept in
    /// [`Settings::others`], so a later one's settings neither stop a take from reading
    /// nor are lost when it saves. A line that is not `key=value` is refused.
    pub fn parse(text: &str) -> Result<Settings, Error> {
        let mut settings = Settings::default();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let Some((key, value)) = line.split_once('=') else {
                return malformed(format!("npno chunk line {line:?} is not key=value"));
            };
            match key {
                "kind" => settings.kind = Some(value.to_string()),
                "clean" => settings.clean = on_off(value),
                "decays" => settings.decays = on_off(value),
                "floor" => {
                    settings.floor = match value {
                        "take" => Some(Floor::Take),
                        "one-note" => Some(Floor::OneNote),
                        _ => None,
                    }
                }
                "shape" => settings.shape = SetShape::named(value),
                _ => {}
            }
            if settings.states(key) != Some(true) {
                settings.others.push(line.to_string());
            }
        }
        Ok(settings)
    }

    fn is_empty(&self) -> bool {
        *self == Settings::default()
    }
}

/// The settings `bytes` states, none where it has no `npno` chunk. See
/// [`Settings::parse`].
pub fn read_settings(bytes: &[u8]) -> Result<Settings, Error> {
    Head::of(bytes)?.settings()
}

impl<'a> Head<'a> {
    /// The settings the head states. See [`read_settings`].
    pub fn settings(&self) -> Result<Settings, Error> {
        let Some(chunk) = self.only(ID)? else {
            return Ok(Settings::default());
        };
        let Ok(text) = std::str::from_utf8(chunk.body()) else {
            return malformed("npno chunk is not UTF-8 text");
        };
        Settings::parse(text)
    }

    /// These chunks with their `npno` chunk replaced by one stating `settings`, after
    /// every other chunk. See [`with_settings`].
    pub fn with_settings(&self, settings: &Settings) -> Result<Head<'a>, Error> {
        self.frames()?;
        if let Some(kind) = &settings.kind {
            if kind.is_empty() || kind.contains(['\n', '\r', '=']) {
                return out_of_bounds(format!("kind {kind:?}"), "a name on one line, with no =");
            }
        }
        if let Some(line) = settings
            .others
            .iter()
            .find(|line| !line.contains('=') || line.contains(['\n', '\r']))
        {
            return out_of_bounds(format!("npno line {line:?}"), "key=value on one line");
        }
        self.only(ID)?;
        let added = match settings.is_empty() {
            true => Vec::new(),
            false => vec![(*ID, settings.lines().into_bytes())],
        };
        self.rewritten(|piece| &piece.id == ID, added)
    }
}

fn on_off(value: &str) -> Option<bool> {
    match value {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// `bytes` with its `npno` chunk replaced by one stating `settings`, written after every
/// other chunk, which is copied as it was. Settings that state nothing write no chunk.
pub fn with_settings(bytes: &[u8], settings: &Settings) -> Result<Vec<u8>, Error> {
    Ok(Head::of(bytes)?.with_settings(settings)?.write(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wav::marks::push_chunk;
    use crate::wav::{read, read_marks, with_marks, write, Audio, Encoding, Marks, Region};

    fn take() -> Vec<u8> {
        let audio = Audio {
            rate: 35_002,
            channels: 2,
            samples: (0..2000).map(|i| (i as f32 / 2000.0) - 0.5).collect(),
        };
        let bytes = write(&audio, Encoding::Int { bits: 24 }).unwrap();
        let marks = Marks {
            regions: vec![Region {
                start: 10,
                frames: 100,
                label: "060-b0-v22".into(),
            }],
            loops: Vec::new(),
        };
        with_marks(&bytes, &marks).unwrap()
    }

    /// [`take`] with an `npno` chunk of `lines`.
    fn stating(lines: &str) -> Vec<u8> {
        let mut bytes = take();
        push_chunk(&mut bytes, ID, lines.as_bytes());
        let riff = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff.to_le_bytes());
        bytes
    }

    #[test]
    fn settings_are_written_beside_the_marks_and_read_back_with_the_audio_untouched() {
        let bytes = take();
        assert_eq!(read_settings(&bytes).unwrap(), Settings::default());
        let settings = Settings {
            kind: Some("wurlitzer".into()),
            clean: Some(false),
            decays: Some(false),
            ..Settings::default()
        };
        let saved = with_settings(&bytes, &settings).unwrap();
        assert_eq!(read_settings(&saved).unwrap(), settings);
        assert_eq!(read(&saved).unwrap(), read(&bytes).unwrap());
        assert_eq!(read_marks(&saved).unwrap(), read_marks(&bytes).unwrap());

        let again = with_settings(
            &saved,
            &Settings {
                clean: Some(true),
                ..settings
            },
        )
        .unwrap();
        assert_eq!(read_settings(&again).unwrap().clean, Some(true));
        assert_eq!(
            again.windows(4).filter(|id| id == ID).count(),
            1,
            "replaced, not added"
        );
        assert_eq!(with_settings(&again, &Settings::default()).unwrap(), bytes);
    }

    #[test]
    fn a_line_a_later_version_wrote_does_not_stop_a_read_and_a_bad_one_is_refused() {
        let bytes = take();
        let odd = stating("kind=grand\ntempo=fast\n");
        assert_eq!(read_settings(&odd).unwrap().kind.as_deref(), Some("grand"));
        assert!(read_settings(&stating("kind=grand\ntempo\n")).is_err());
        let refused = Settings {
            kind: Some("a=b".into()),
            ..Settings::default()
        };
        assert!(with_settings(&bytes, &refused).is_err());
        for line in ["tempo", "tempo=fast\nmood=calm"] {
            let refused = Settings {
                others: vec![line.into()],
                ..Settings::default()
            };
            assert!(with_settings(&bytes, &refused).is_err(), "{line:?}");
        }
    }

    #[test]
    fn a_value_a_later_version_wrote_leaves_its_setting_unstated_and_the_rest_reads() {
        for line in [
            "shape=per-pedal",
            "decays=slow",
            "clean=light",
            "floor=loud",
        ] {
            let odd = stating(&format!("kind=grand\n{line}\n"));
            let expected = Settings {
                kind: Some("grand".into()),
                others: vec![line.into()],
                ..Settings::default()
            };
            assert_eq!(read_settings(&odd).unwrap(), expected, "{line}");
            assert_eq!(expected.unknown_value(), Some(line));
            let skimmed = crate::wav::skim(&mut std::io::Cursor::new(&odd)).unwrap();
            assert_eq!(skimmed.settings, expected, "{line}");
            assert_eq!(skimmed.marks, read_marks(&take()).unwrap(), "{line}");
            assert_eq!(read(&odd).unwrap(), read(&take()).unwrap(), "{line}");

            let edited = Settings {
                kind: Some("upright".into()),
                ..expected
            };
            let saved = with_settings(&odd, &edited).unwrap();
            assert_eq!(
                &saved[Head::body_of(&saved, ID)],
                format!("kind=upright\n{line}\n").as_bytes()
            );
        }
    }

    #[test]
    fn a_setting_stated_here_replaces_the_line_kept_of_it() {
        let odd = stating("shape=per-pedal\ndecays=slow\nclean=light\nfloor=loud\ntempo=fast\n");
        let settings = Settings {
            clean: Some(true),
            decays: Some(false),
            floor: Some(Floor::Take),
            shape: Some(SetShape::PerNote),
            ..read_settings(&odd).unwrap()
        };
        let saved = with_settings(&odd, &settings).unwrap();
        assert_eq!(
            &saved[Head::body_of(&saved, ID)],
            b"clean=on\ndecays=off\nfloor=take\nshape=per-note\ntempo=fast\n"
        );
        assert_eq!(read_settings(&saved).unwrap(), settings);
        assert_eq!(settings.unknown_value(), None);
    }

    #[test]
    fn a_floor_set_to_none_leaves_no_line_of_one() {
        let mut settings = Settings::parse("floor=loud\ntempo=fast\n").unwrap();
        settings.set_floor(None);
        assert_eq!(settings.lines(), "tempo=fast\n");
    }

    #[test]
    fn lines_a_later_version_wrote_are_saved_again_in_their_order() {
        let mut odd = take();
        push_chunk(&mut odd, ID, b"tempo=fast\nkind=grand\nmood=calm\n");
        let riff = (odd.len() - 8) as u32;
        odd[4..8].copy_from_slice(&riff.to_le_bytes());

        let mut read = read_settings(&odd).unwrap();
        read.clean = Some(true);
        read.floor = Some(Floor::OneNote);
        read.shape = Some(SetShape::PerNote);
        let saved = with_settings(&odd, &read).unwrap();
        let body = Head::body_of(&saved, ID);
        assert_eq!(
            &saved[body],
            b"kind=grand\nclean=on\nfloor=one-note\nshape=per-note\ntempo=fast\nmood=calm\n"
        );
    }
}
