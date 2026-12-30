//! A folder of WAVs read as one set: what it was made as, which WAVs say so, the order
//! its WAVs are shown in, and the note a WAV's name states, which New reads once.

use crate::formats::npno::encode::{parse_stroke_name, LayerTag, Stem};
use crate::formats::npno::Bank;
use crate::formats::nsmpproj::{HIGHEST_NOTE, LOWEST_NOTE};
use crate::note;

/// What a set's recordings are. Each WAV a set is made from states it in its settings,
/// which is what makes the folder it sits in a set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetShape {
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

/// Each shape and its name in a WAV's settings.
const NAMES: [(SetShape, &str); 5] = [
    (SetShape::Take, "take"),
    (SetShape::PerLayer, "per-layer"),
    (SetShape::PerRange, "per-range"),
    (SetShape::PerNote, "per-note"),
    (SetShape::Strokes, "strokes"),
];

impl SetShape {
    pub fn name(self) -> &'static str {
        NAMES
            .iter()
            .find(|(shape, _)| *shape == self)
            .map_or("", |(_, name)| name)
    }

    /// The shape `name` names, where it names one.
    pub fn named(name: &str) -> Option<SetShape> {
        NAMES
            .iter()
            .find(|(_, of)| *of == name)
            .map(|(shape, _)| *shape)
    }
}

/// What a folder's WAVs make it, each WAV's shape as its settings state it: none where no
/// WAV states one, so the folder is no set. The set is the WAVs stating its shape; a WAV
/// stating none is not part of it until the shape is written into it.
pub fn shape_of(stated: &[Option<SetShape>]) -> Result<Option<SetShape>, Mixed> {
    let mut found = stated
        .iter()
        .enumerate()
        .filter_map(|(i, shape)| Some((i, (*shape)?)));
    let Some((first, shape)) = found.next() else {
        return Ok(None);
    };
    match found.find(|(_, other)| *other != shape) {
        Some((at, other)) => Err(Mixed {
            wavs: [first, at],
            shapes: [shape, other],
        }),
        None => Ok(Some(shape)),
    }
}

/// Two WAVs of one folder that state different shapes, by their places in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mixed {
    pub wavs: [usize; 2],
    pub shapes: [SetShape; 2],
}

/// The order a set's WAVs are shown in, by their places, each given by the lowest note
/// its marks name with that note's loudest layer: by that note, then that layer. A WAV
/// marking no note comes after them all, in folder order.
pub fn order(firsts: &[Option<(u8, LayerTag)>]) -> Vec<usize> {
    let mut marked = Vec::new();
    let mut unmarked = Vec::new();
    for (wav, first) in firsts.iter().enumerate() {
        match first {
            Some((note, layer)) => marked.push((*note, loudness(*layer), wav)),
            None => unmarked.push(wav),
        }
    }
    marked.sort();
    (marked.into_iter().map(|(_, _, wav)| wav))
        .chain(unmarked)
        .collect()
}

/// A layer's place from the loudest, `l00` and `v00` both first.
pub fn loudness(layer: LayerTag) -> u8 {
    match layer {
        LayerTag::Index(n) | LayerTag::Value(n) => n,
    }
}

/// A path's last part, without its extension.
fn stem(path: &str) -> &str {
    let leaf = path.rsplit(['/', '\\']).next().unwrap_or(path);
    leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem)
}

/// The stroke a WAV's name states, as `060-b0-l00.wav` and `Grand-060-b2-v30.wav` do:
/// its root, bank and layer.
pub fn named_stroke(path: &str) -> Option<(u8, Bank, LayerTag)> {
    parse_stroke_name(stem(path), Stem::Any)
}

/// The note a WAV's name states: a stroke's root, as `060-b0-l00.wav` names it, or a note
/// name ending its stem, as `Grand-C3.wav`.
pub fn named_note(path: &str) -> Option<u8> {
    named_stroke(path)
        .map(|(root, _, _)| root)
        .or_else(|| trailing_note(path))
}

/// The note a name ending a WAV's stem states, as `Grand-C3.wav` and `hit-Bb2.wav` do,
/// or ending it before take numbers, as `Steel_083_B5_4.wav` and `Grand-C3_v2.wav` do.
/// The name must start with a letter, so a trailing `1` is a take number, not MIDI note 1.
/// None for a stroke name ([`named_stroke`]), whose `b0` is a bank and `v30` a layer.
pub fn trailing_note(path: &str) -> Option<u8> {
    split_trailing_note(stem(path)).map(|(_, note)| note)
}

/// The part of a WAV's stem before the note name ending it ([`trailing_note`]):
/// `Steel_083_` of `Steel_083_B5_4.wav`.
pub fn before_trailing_note(path: &str) -> Option<&str> {
    split_trailing_note(stem(path)).map(|(head, _)| head)
}

fn split_trailing_note(stem: &str) -> Option<(&str, u8)> {
    if parse_stroke_name(stem, Stem::Any).is_some() {
        return None;
    }
    let mut end = stem.len();
    loop {
        let start = stem[..end].rfind(['-', '_', ' ']).map_or(0, |at| at + 1);
        let token = &stem[start..end];
        if !token.is_empty() && !take_number(token) {
            let note = (token.chars().next())
                .filter(char::is_ascii_alphabetic)
                .and_then(|_| note::parse(token).ok())
                .filter(|note| (LOWEST_NOTE..=HIGHEST_NOTE).contains(note))?;
            return Some((&stem[..start], note));
        }
        end = start.checked_sub(1)?;
    }
}

/// The note each of `names` proposes, where every one ends in a note name as
/// [`trailing_note`] reads it: a set named note by note, which pitch can misread by an
/// octave or more. None for every one where any name states no note.
pub fn proposed_notes(names: &[&str]) -> Vec<Option<u8>> {
    let named: Vec<Option<u8>> = names.iter().map(|name| trailing_note(name)).collect();
    match named.iter().all(Option::is_some) {
        true => named,
        false => vec![None; names.len()],
    }
}

/// Whether a part of a WAV's name numbers its take rather than naming anything: digits
/// alone, or a velocity or round-robin count such as `v2`, `vel3` or `rr1`.
fn take_number(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let count = ["vel", "rr", "v"]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
        .unwrap_or(&lower);
    !count.is_empty() && count.chars().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_reads_back_from_its_name() {
        for (shape, name) in NAMES {
            assert_eq!(shape.name(), name);
            assert_eq!(SetShape::named(name), Some(shape));
        }
        assert_eq!(SetShape::named("pile"), None);
    }

    #[test]
    fn a_folder_is_a_set_where_its_wavs_state_one_shape() {
        use SetShape::*;
        assert_eq!(shape_of(&[None, None]), Ok(None), "none states one");
        assert_eq!(shape_of(&[]), Ok(None));
        assert_eq!(
            shape_of(&[None, Some(PerNote), Some(PerNote)]),
            Ok(Some(PerNote)),
            "a WAV stating none does not keep the others from being a set"
        );
        assert_eq!(
            shape_of(&[Some(PerNote), None, Some(PerLayer)]),
            Err(Mixed {
                wavs: [0, 2],
                shapes: [PerNote, PerLayer]
            })
        );
    }

    #[test]
    fn wavs_are_shown_by_lowest_note_then_loudest_layer_and_unmarked_last() {
        let firsts = [
            None,
            Some((62, LayerTag::Index(1))),
            Some((60, LayerTag::Index(2))),
            None,
            Some((62, LayerTag::Index(0))),
        ];
        assert_eq!(order(&firsts), [2, 4, 1, 0, 3]);
    }

    #[test]
    fn a_name_states_its_note_as_a_stroke_or_a_trailing_note_name() {
        assert_eq!(named_note("dir/060-b0-l00.wav"), Some(60));
        assert_eq!(named_note("Grand-060-b0-l00.wav"), Some(60));
        assert_eq!(named_note("Grand-C3.wav"), note::parse("C3").ok());
        assert_eq!(named_note("Grand-07.wav"), None);
        assert_eq!(named_note("Grand.wav"), None);
    }

    #[test]
    fn a_note_name_is_read_past_the_take_numbers_after_it() {
        let b5 = note::parse("B5").ok();
        assert_eq!(trailing_note("SteelDrum_083__B5_4.wav"), b5);
        assert_eq!(trailing_note("Grand-B5_v2.wav"), b5);
        assert_eq!(trailing_note("Grand B5 rr1.wav"), b5);
        assert_eq!(trailing_note("Grand-B5-vel10_3.wav"), b5);
        assert_eq!(
            trailing_note("Grand-B5_soft_2.wav"),
            None,
            "a word after the note is not a take number"
        );
        assert_eq!(trailing_note("Grand_083_4.wav"), None, "numbers only");
        assert_eq!(
            before_trailing_note("dir/SteelDrum_083__B5_4.wav"),
            Some("SteelDrum_083__")
        );
    }

    #[test]
    fn a_stroke_name_states_no_trailing_note() {
        for name in [
            "Rhodes-048-b0-v30.wav",
            "Toy-055-b0-v00.wav",
            "055-b2-v00.wav",
        ] {
            assert_eq!(trailing_note(name), None, "{name}");
        }
        assert_eq!(named_note("Toy-055-b0-v00.wav"), Some(55));
    }
}
