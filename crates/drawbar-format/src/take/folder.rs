//! A folder of WAVs read as one set: what it was made as, which WAVs say so, and the order
//! its WAVs are shown in.

use std::collections::{BTreeMap, BTreeSet};

use crate::formats::npno::encode::{parse_stroke_name, LayerTag, Stem};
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
/// WAV states one, so the folder is no set. A WAV stating none is one added to the set
/// later, and belongs to it.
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

/// One WAV of a set as its order needs it: its name, and the lowest note its marks name
/// with that note's loudest layer, where they name one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed<'a> {
    pub name: &'a str,
    pub first: Option<(u8, LayerTag)>,
}

/// The order a set's `wavs` are shown in, by their places: by the lowest note each marks,
/// then that note's loudest layer.
///
/// A WAV marking no note sits where its name puts it, where the set is named in sequence:
/// after its named note's WAVs, or after the WAV numbered before it that marks one.
/// Otherwise it comes after them all, in folder order.
pub fn order(wavs: &[Listed]) -> Vec<usize> {
    let mut marked = Vec::new();
    let mut unmarked = Vec::new();
    for (wav, listed) in wavs.iter().enumerate() {
        match listed.first {
            Some((note, layer)) => marked.push((note, u16::from(loudness(layer)), wav)),
            None => unmarked.push(wav),
        }
    }
    let names: Vec<&str> = wavs.iter().map(|listed| listed.name).collect();
    let named = sequence(&names);
    if let Some(named) = &named {
        // A WAV of a named note sorts after that note's every layer.
        unmarked.retain(|wav| match named[*wav] {
            Named::Note(note) => {
                marked.push((note, u16::MAX, *wav));
                false
            }
            Named::Number(_) => true,
        });
    }
    marked.sort();
    let shown: Vec<usize> = marked.into_iter().map(|(_, _, wav)| wav).collect();
    match named {
        Some(named) if !unmarked.is_empty() => numbered(shown, unmarked, &named),
        _ => shown.into_iter().chain(unmarked).collect(),
    }
}

/// A layer's place from the loudest, `l00` and `v00` both first.
pub fn loudness(layer: LayerTag) -> u8 {
    match layer {
        LayerTag::Index(n) | LayerTag::Value(n) => n,
    }
}

/// `shown` with each of `unmarked` placed after the WAV numbered before it that shows,
/// or first where none is, in number order.
fn numbered(shown: Vec<usize>, mut unmarked: Vec<usize>, named: &[Named]) -> Vec<usize> {
    let number = |wav: usize| match named[wav] {
        Named::Number(n) => n,
        Named::Note(_) => 0,
    };
    unmarked.sort_by_key(|wav| (number(*wav), *wav));
    let showing: BTreeSet<usize> = shown.iter().copied().collect();
    let mut after: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
    for wav in unmarked {
        let before = (showing.iter().copied())
            .filter(|other| (number(*other), *other) < (number(wav), wav))
            .max_by_key(|other| (number(*other), *other));
        after.entry(before).or_default().push(wav);
    }
    let mut out = after.remove(&None).unwrap_or_default();
    for wav in shown {
        out.push(wav);
        out.extend(after.remove(&Some(wav)).unwrap_or_default());
    }
    out
}

/// Where a WAV's name puts it in a set named in sequence: the note it names, as a
/// stroke's name or a note name ending its stem does (`Grand-C3.wav`), or else the
/// number ending its stem (`Grand-07.wav`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Named {
    Note(u8),
    Number(u64),
}

/// Each of `names` as its place in a set named in sequence, where every one names a
/// note or every one holds a number. None where the names mix the two or one says
/// neither, so no name is trusted.
///
/// A name's number is the last one that changes among the names of its pattern, so a
/// round robin's `_rr1` at the end of every name does not hide the note's own number
/// before it.
fn sequence(names: &[&str]) -> Option<Vec<Named>> {
    let notes: Vec<Option<u8>> = names.iter().map(|name| named_note(name)).collect();
    if notes.iter().all(Option::is_some) {
        return Some(notes.into_iter().flatten().map(Named::Note).collect());
    }
    if notes.iter().any(Option::is_some) {
        return None;
    }
    let read: Vec<(String, Vec<u64>)> = names.iter().map(|name| numbers(name)).collect();
    if read.iter().any(|(_, runs)| runs.is_empty()) {
        return None;
    }
    let mut out = Vec::with_capacity(read.len());
    for (pattern, runs) in &read {
        let same: Vec<&Vec<u64>> = (read.iter())
            .filter(|(other, _)| other == pattern)
            .map(|(_, runs)| runs)
            .collect();
        let at = (0..runs.len())
            .rev()
            .find(|&i| same.iter().any(|other| other[i] != runs[i]))
            .unwrap_or(runs.len() - 1);
        out.push(Named::Number(runs[at]));
    }
    Some(out)
}

/// A path's last part, without its extension.
fn stem(path: &str) -> &str {
    let leaf = path.rsplit(['/', '\\']).next().unwrap_or(path);
    leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem)
}

/// A name's stem as its pattern, each run of digits in it a `#`, and those runs' values:
/// `NT5_PedalQuiet_064_rr1` is `NT#_PedalQuiet_#_rr#` and 5, 64, 1.
fn numbers(path: &str) -> (String, Vec<u64>) {
    let (mut pattern, mut runs, mut run) = (String::new(), Vec::new(), String::new());
    for c in stem(path).chars().chain(std::iter::once('\0')) {
        if c.is_ascii_digit() {
            run.push(c);
            continue;
        }
        if !run.is_empty() {
            pattern.push('#');
            runs.push(run.parse().unwrap_or(u64::MAX));
            run.clear();
        }
        if c != '\0' {
            pattern.push(c);
        }
    }
    (pattern, runs)
}

/// The note a WAV's name states: a stroke's root, as `060-b0-l00.wav` names it, or a note
/// name ending its stem, as `Grand-C3.wav`.
pub fn named_note(path: &str) -> Option<u8> {
    parse_stroke_name(stem(path), Stem::Any)
        .map(|(root, _, _)| root)
        .or_else(|| trailing_note(path))
}

/// The note a name ending a WAV's stem states, as `Grand-C3.wav` and `hit-Bb2.wav` do.
/// The name must start with a letter, so a trailing `1` is a take number, not MIDI note 1.
pub fn trailing_note(path: &str) -> Option<u8> {
    let token = stem(path).rsplit(['-', '_', ' ']).next()?;
    token
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)
        .and_then(|_| note::parse(token).ok())
        .filter(|note| (LOWEST_NOTE..=HIGHEST_NOTE).contains(note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed<'a>(name: &'a str, first: Option<(u8, LayerTag)>) -> Listed<'a> {
        Listed { name, first }
    }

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
            "a WAV added later states none and still belongs"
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
    fn wavs_are_shown_by_lowest_note_then_loudest_layer() {
        let wavs = [
            listed("b.wav", Some((62, LayerTag::Index(1)))),
            listed("a.wav", Some((60, LayerTag::Index(2)))),
            listed("c.wav", Some((62, LayerTag::Index(0)))),
            listed("d.wav", None),
        ];
        assert_eq!(
            order(&wavs),
            [1, 2, 0, 3],
            "unnamed and unmarked comes last"
        );
    }

    #[test]
    fn an_unmarked_wav_sits_where_its_name_puts_it() {
        let notes = [
            listed("Grand-D3.wav", None),
            listed("Grand-C3.wav", Some((48, LayerTag::Index(0)))),
            listed("Grand-E3.wav", Some((52, LayerTag::Index(0)))),
        ];
        assert_eq!(order(&notes), [1, 0, 2], "after its named note");

        let numbered = [
            listed("Organ_03.wav", None),
            listed("Organ_01.wav", Some((48, LayerTag::Index(0)))),
            listed("Organ_02.wav", Some((50, LayerTag::Index(0)))),
            listed("Organ_00.wav", None),
        ];
        assert_eq!(
            order(&numbered),
            [3, 1, 2, 0],
            "after the one numbered before it"
        );
    }

    #[test]
    fn a_round_robin_number_does_not_hide_the_note_s_own() {
        let wavs = [
            listed("NT5_Pedal_066_rr1.wav", None),
            listed("NT5_Pedal_064_rr1.wav", Some((40, LayerTag::Index(0)))),
            listed("NT5_Pedal_068_rr1.wav", Some((44, LayerTag::Index(0)))),
        ];
        assert_eq!(order(&wavs), [1, 0, 2]);
    }

    #[test]
    fn a_name_states_its_note_as_a_stroke_or_a_trailing_note_name() {
        assert_eq!(named_note("dir/060-b0-l00.wav"), Some(60));
        assert_eq!(named_note("Grand-060-b0-l00.wav"), Some(60));
        assert_eq!(named_note("Grand-C3.wav"), note::parse("C3").ok());
        assert_eq!(named_note("Grand-07.wav"), None);
        assert_eq!(named_note("Grand.wav"), None);
    }
}
