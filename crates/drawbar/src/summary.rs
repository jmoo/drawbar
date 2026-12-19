//! What a read of a file found, kept without its bytes.
//!
//! An asset let go of for room still draws as it did once read: its kind, its family, the
//! slot it matches and the library it plays come from its [`Summary`]
//! ([`crate::workspace::Workspace::evict`]).

use drawbar_format::fields::Library;
use drawbar_format::formats::nsmpproj::build::AudioPath;
use drawbar_format::Entity;
use drawbar_usb::ObjectClass;

use crate::browser::Kind;
use crate::store::LibPath;
use crate::workspace::{LocalEntity, VerifyState};

/// What a row draws from a decode of an asset's saved bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub kind: Kind,
    /// The format tag, which names the family and model: `ne5p`. See
    /// [`LocalEntity::tag`].
    pub tag: String,
    /// What a slot holding these bytes would report. See
    /// [`crate::workspace::Baseline::print`].
    pub slot: Option<crate::link::Print>,
    /// The pianos and samples a program plays, piano first.
    pub plays: Vec<Plays>,
    pub verdict: Verdict,
    /// For a sample instrument, its generation. See [`LocalEntity::generation`].
    pub generation: Option<&'static str>,
    /// For a piano library, the category code it states. See
    /// [`crate::document::piano::library_says`].
    pub piano_kind: Option<u8>,
    /// For a Sample Editor project, the WAVs it names, as it names them with `/` between
    /// folders: relative to the project's folder in every project the editor writes.
    pub wavs: Vec<String>,
}

impl Summary {
    /// What `entity` holds, as a summary: the one it was given while it is unread, or one
    /// taken from its decode. `None` while it is still being read, decoded or checked, or
    /// could not be read.
    ///
    /// ⚠️ Describes what it holds now, an edit included. Only a clean asset's summary
    /// describes its file.
    pub fn of(entity: &LocalEntity) -> Option<Summary> {
        if entity.unread() {
            return entity.remembered().cloned();
        }
        let verdict = Verdict::of(&entity.verify())?;
        let decoded = entity.entity.as_deref();
        Some(Summary {
            kind: Kind::of(entity),
            tag: entity.tag(),
            slot: entity.saved.print(),
            plays: entity.plays.clone(),
            verdict,
            generation: entity.generation(),
            piano_kind: crate::document::piano::library_says(entity, |library| library.kind_code()),
            wavs: match decoded {
                Some(Entity::SampleProject(project)) => project
                    .audio_files()
                    .map(|files| files.into_iter().map(|file| slashed(&file.path)).collect())
                    .unwrap_or_default(),
                _ => Vec::new(),
            },
        })
    }

    /// What a WAV's name says of it: no slot checksum, nothing it plays, and no check that
    /// applies.
    pub fn wav() -> Summary {
        Summary {
            kind: Kind::Wav,
            tag: crate::document::wav::EXTENSION.to_string(),
            slot: None,
            plays: Vec::new(),
            verdict: Verdict::NotApplicable,
            generation: None,
            piano_kind: None,
            wavs: Vec::new(),
        }
    }
}

/// A piano or sample a program plays: its class, and the id the program names it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plays {
    Piano(u32),
    Sample(u32),
}

impl Plays {
    /// Every piano and sample a program names, piano first.
    pub fn of(entity: &Entity) -> Vec<Plays> {
        entity
            .plays()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|reference| match reference.library {
                Library::Piano => Some(Plays::Piano(reference.id)),
                Library::Sample => Some(Plays::Sample(reference.id)),
                Library::Program | Library::SetList => None,
            })
            .collect()
    }

    pub fn class(self) -> ObjectClass {
        match self {
            Plays::Piano(_) => ObjectClass::Piano,
            Plays::Sample(_) => ObjectClass::Sample,
        }
    }

    pub fn id(self) -> u32 {
        match self {
            Plays::Piano(id) | Plays::Sample(id) => id,
        }
    }
}

/// What checking a file found, as [`VerifyState`] says it, without the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    Checked,
    Differs { at: u64 },
    Failed,
    NotApplicable,
}

impl Verdict {
    /// The verdict a check reached, or `None` where none has been reached.
    pub fn of(verify: &VerifyState) -> Option<Verdict> {
        match verify {
            VerifyState::Ok => Some(Verdict::Ok),
            VerifyState::Checked => Some(Verdict::Checked),
            VerifyState::Differs { at } => Some(Verdict::Differs { at: *at as u64 }),
            VerifyState::Failed(_) => Some(Verdict::Failed),
            VerifyState::NotApplicable(_) => Some(Verdict::NotApplicable),
            VerifyState::Remembered(verdict) => Some(*verdict),
            VerifyState::Checking
            | VerifyState::Unchecked
            | VerifyState::Reading
            | VerifyState::NotRead(_) => None,
        }
    }
}

/// The projects that name one WAV.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Naming {
    /// The projects naming it, by id.
    pub by: Vec<u64>,
    /// The projects not read this session or before, which may name it.
    pub unknown: Vec<u64>,
}

/// A path as a project names it, with `/` between folders.
fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

/// The file a project in `dir` means by `named`: a path relative to its folder, read as
/// [`AudioPath`] reads it. `None` for an absolute path, or one that leaves the library.
pub fn resolve(dir: &LibPath, named: &str) -> Option<LibPath> {
    LibPath::parse(&AudioPath::parse(named).within(dir.components())?.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> LibPath {
        LibPath::parse(text).unwrap()
    }

    #[test]
    fn a_project_names_a_wav_relative_to_its_own_folder() {
        let dir = path("Marimba");
        assert_eq!(
            resolve(&dir, "audio/c4.wav"),
            Some(path("Marimba/audio/c4.wav"))
        );
        assert_eq!(
            resolve(&dir, r"audio\c4.wav"),
            Some(path("Marimba/audio/c4.wav"))
        );
        assert_eq!(resolve(&dir, "./c4.wav"), Some(path("Marimba/c4.wav")));
        assert_eq!(
            resolve(&dir, "../Shared/c4.wav"),
            Some(path("Shared/c4.wav"))
        );
        assert_eq!(resolve(&LibPath::root(), "c4.wav"), Some(path("c4.wav")));
    }

    #[test]
    fn a_wav_outside_the_library_resolves_to_nothing() {
        let dir = path("Marimba");
        assert_eq!(resolve(&dir, "../../c4.wav"), None);
        assert_eq!(resolve(&dir, "/Users/jo/c4.wav"), None);
        assert_eq!(resolve(&dir, r"C:\Samples\c4.wav"), None);
        assert_eq!(resolve(&dir, ".."), None);
    }
}
