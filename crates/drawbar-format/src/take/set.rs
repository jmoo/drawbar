//! A set of takes planned as one library: one take per layer, one per range of keys, or
//! one per note struck.

use crate::formats::npno::encode::{layer_values, LayerClash, LayerTag};
use crate::formats::npno::{Bank, Version};
use crate::take::folder;
use crate::take::layers::{self, Placed};
use crate::take::plan::{self, Fate, Plan, PlanOptions, SetLayer};

/// How the takes of a set divide the instrument between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Each take plays every note once, at one velocity, the loudest take first.
    PerLayer,
    /// Each take plays its own notes, at every velocity, as a single take does.
    PerRange,
    /// Each take is one note struck: its note comes from its pitch, and its layer from
    /// its level among its note's takes.
    PerNote,
}

/// What became of one take of a set.
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    /// The take's plan: its hits named and cut as the set places them.
    pub plan: Plan,
    /// Where a take of one note was placed, or none where its hit was too quiet or it had
    /// none, its plan then the take on its own. None for the other shapes.
    pub placed: Option<Placed>,
    /// Of a take of one note, the hit it strikes, as read before the set placed it.
    pub struck: Option<crate::take::detect::Hit>,
}

/// Why a set was not planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetError {
    /// Two takes of ranges both kept a hit of `note`, by their indices.
    Clash { note: u8, takes: [usize; 2] },
    /// The names of one note's takes give its layers no values, as `piano build` would
    /// refuse them.
    Layers(LayerClash),
}

impl std::fmt::Display for SetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SetError::Clash { note, takes } => write!(
                f,
                "takes {} and {} both play {}; a range's notes are its own",
                takes[0] + 1,
                takes[1] + 1,
                crate::note::name(*note)
            ),
            SetError::Layers(clash) => f.write_str(&crate::take::build::clash_said(clash)),
        }
    }
}

/// Plans `count` takes of `shape` as one library, each read by `read` as its mono audio
/// and rate, and `skips[i]` the hits of take `i` to leave out. A take that does not read
/// is the reason it did not. Each take is read once, or twice for one placed as a note's
/// layer, and never held with the others.
pub fn plan<R>(
    count: usize,
    shape: Shape,
    options: &PlanOptions,
    skips: &[Vec<usize>],
    read: R,
) -> Result<Vec<Result<Planned, String>>, SetError>
where
    R: FnMut(usize) -> Result<(Vec<f64>, u32), String>,
{
    plan_named(count, shape, options, skips, &[], read)
}

/// As [`plan()`], with each take's name in `names`: of one note per take, a take near the
/// level of a louder one of its note is kept as a layer where the two are named as one
/// series ([`one_series`]), not left out as a duplicate, and where every name ends in a
/// note name ([`crate::take::folder::proposed_notes`]), each take is placed as that note.
/// No names, no series.
pub fn plan_named<R>(
    count: usize,
    shape: Shape,
    options: &PlanOptions,
    skips: &[Vec<usize>],
    names: &[&str],
    mut read: R,
) -> Result<Vec<Result<Planned, String>>, SetError>
where
    R: FnMut(usize) -> Result<(Vec<f64>, u32), String>,
{
    let skip = |i: usize| skips.get(i).cloned().unwrap_or_default();
    match shape {
        Shape::PerLayer => Ok((0..count)
            .map(|i| {
                let (mono, rate) = read(i)?;
                let mut options = of_layers(options, i, count);
                options.skip = skip(i);
                Ok(Planned {
                    plan: plan::plan(&mono, rate, &options),
                    placed: None,
                    struck: None,
                })
            })
            .collect()),
        Shape::PerRange => {
            let planned: Vec<Result<Planned, String>> = (0..count)
                .map(|i| {
                    let (mono, rate) = read(i)?;
                    let mut options = options.clone();
                    options.skip = skip(i);
                    Ok(Planned {
                        plan: plan::plan(&mono, rate, &options),
                        placed: None,
                        struck: None,
                    })
                })
                .collect();
            let mut owner = std::collections::BTreeMap::new();
            for (i, take) in planned.iter().enumerate() {
                let Ok(take) = take else { continue };
                for note in kept_notes(&take.plan) {
                    if let Some(&first) = owner.get(&note) {
                        if first != i {
                            return Err(SetError::Clash {
                                note,
                                takes: [first, i],
                            });
                        }
                    }
                    owner.insert(note, i);
                }
            }
            Ok(planned)
        }
        Shape::PerNote => per_note(count, options, names, read),
    }
}

/// How the `layer`th of a set of `of` takes of layers is planned, each playing every note,
/// the loudest first.
pub fn of_layers(options: &PlanOptions, layer: usize, of: usize) -> PlanOptions {
    PlanOptions {
        set: Some(SetLayer { layer, of }),
        ..options.clone()
    }
}

/// Whether two takes are named as one series, as `Grand-C5v00.wav` and `Grand-C5v01.wav`
/// are: the same name once each drops its extension and the last run of digits in it.
pub fn one_series(a: &str, b: &str) -> bool {
    a != b && series_of(a).0 == series_of(b).0
}

/// A take's name without its extension and last run of digits, and that run: the
/// series it is one of, and its number there, where it has one.
fn series_of(name: &str) -> (String, Option<u32>) {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem);
    let Some(last) = stem.rfind(|c: char| c.is_ascii_digit()) else {
        return (stem.to_string(), None);
    };
    let first = stem[..=last]
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |at| at + 1);
    let series = format!("{}{}", &stem[..first], &stem[last + 1..]);
    (series, stem[first..=last].parse().ok())
}

/// The fewest takes of a series whose notes [`in_series`] puts in order.
const SERIES_LEAST: usize = 5;

/// How far a pitch read lies off its series' line, in semitones, to be on it, and to be
/// put on it.
const ON_LINE: f64 = 1.0;
const OFF_LINE: f64 = 3.0;

/// `struck`, the hit of each take named in `names`, with a pitch that breaks its series
/// put where the series puts it: a sample set numbers its takes up the keyboard, and a
/// top note's knock or a low note's missing fundamental is read as another note.
///
/// A series of at least [`SERIES_LEAST`] takes, two in three of whose pitches lie within
/// [`ON_LINE`] of a straight line by number, is evenly spaced: a pitch [`OFF_LINE`] or
/// more off it takes the line's note, within the 88 keys. The line is the median of the
/// slopes between every two takes, so a few wrong reads do not move it. Any other series
/// is left as read.
fn in_series(struck: &mut [Option<crate::take::detect::Hit>], names: &[&str]) {
    let mut series: std::collections::BTreeMap<String, Vec<(usize, f64, f64)>> =
        std::collections::BTreeMap::new();
    for (i, hit) in struck.iter().enumerate() {
        let (Some(pitch), Some((stem, Some(number)))) = (
            hit.as_ref().and_then(|hit| hit.pitch),
            names.get(i).map(|name| series_of(name)),
        ) else {
            continue;
        };
        series
            .entry(stem)
            .or_default()
            .push((i, f64::from(number), pitch));
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    for takes in series.values().filter(|takes| takes.len() >= SERIES_LEAST) {
        let slopes: Vec<f64> = (takes.iter().enumerate())
            .flat_map(|(k, a)| takes[k + 1..].iter().map(move |b| (a, b)))
            .filter(|(a, b)| a.1 != b.1)
            .map(|(a, b)| (b.2 - a.2) / (b.1 - a.1))
            .collect();
        if slopes.is_empty() {
            continue;
        }
        let slope = median(slopes);
        let base = median(takes.iter().map(|t| t.2 - slope * t.1).collect());
        let line = |number: f64| base + slope * number;
        let on = (takes.iter())
            .filter(|t| (t.2 - line(t.1)).abs() <= ON_LINE)
            .count();
        if on * 3 < takes.len() * 2 {
            continue;
        }
        for &(i, number, pitch) in takes {
            if (pitch - line(number)).abs() >= OFF_LINE {
                if let Some(hit) = &mut struck[i] {
                    hit.pitch = Some(line(number).clamp(21.0, 108.0));
                }
            }
        }
    }
}

/// Each take of one note, planned on its own for its loudest hit, then placed among the
/// others, as [`place_notes`] places them, each pinned to the note its name proposes
/// ([`folder::proposed_notes`]), and planned again as its note's layer, at the
/// value its name gives it ([`named_values`]). A take named as a key-off is placed
/// nowhere, its plan the take on its own. Refused where the names give a note's layers
/// no values.
pub fn per_note<R>(
    count: usize,
    options: &PlanOptions,
    names: &[&str],
    mut read: R,
) -> Result<Vec<Result<Planned, String>>, SetError>
where
    R: FnMut(usize) -> Result<(Vec<f64>, u32), String>,
{
    let alone = one_note(options);
    let found: Vec<Result<Plan, String>> = (0..count)
        .map(|i| read(i).map(|(mono, rate)| plan::plan(&mono, rate, &alone)))
        .collect();
    let struck: Vec<_> = (found.iter())
        .map(|plan| struck(plan.as_ref().ok()?))
        .collect();
    let proposed = folder::proposed_notes(names);
    let placed = place_notes(struck.clone(), names, &proposed, options);
    let values = named_values(names, &placed)?;
    let layered: Vec<Option<Result<Plan, String>>> = (0..count)
        .map(|i| {
            found[i].as_ref().ok()?;
            let options = as_layer(options, placed[i].as_ref())?;
            Some(read(i).map(|(mono, rate)| valued(plan::plan(&mono, rate, &options), values[i])))
        })
        .collect();
    Ok((found.into_iter().zip(layered).zip(placed).zip(struck))
        .map(|(((found, layered), placed), struck)| {
            Ok(Planned {
                plan: layered.unwrap_or(found)?,
                placed,
                struck,
            })
        })
        .collect())
}

/// How a take of one note is first planned, on its own, before the set places it.
pub fn one_note(options: &PlanOptions) -> PlanOptions {
    let mut alone = options.clone();
    alone.notes = Vec::new();
    alone.one_note = true;
    alone
}

/// The hit a take of one note planned [`one_note`] strikes, as the set places it: its
/// loudest, none where that is too quiet or it has none.
pub fn struck(plan: &Plan) -> Option<crate::take::detect::Hit> {
    let loudest = loudest(plan).map(|planned| &planned.hit);
    placing_hit(loudest, too_quiet(plan).is_some(), false)
}

/// How far over the noise the loudest of `plan`'s hits stood, where that is too little
/// to keep it.
pub fn too_quiet(plan: &Plan) -> Option<f64> {
    match loudest(plan)?.fate {
        Fate::TooQuiet { over_db } => Some(over_db),
        _ => None,
    }
}

/// The hit a take of one note is placed by, from its `loudest` and whether that is too
/// `quiet` to keep: none where it is, unless the take is `pinned` to a note.
pub fn placing_hit(
    loudest: Option<&crate::take::detect::Hit>,
    quiet: bool,
    pinned: bool,
) -> Option<crate::take::detect::Hit> {
    loudest.filter(|_| pinned || !quiet).cloned()
}

/// Where each take of one note is placed, from what each [`struck`] and the takes'
/// `names`: of a series, its pitch first set back on the series' line. A take `pinned`
/// to a note is placed as that note, whatever its pitch reads. No names, no series.
///
/// A take named as a key-off ([`named_release`]) is placed nowhere, whatever it strikes.
/// Where every take's name states its stroke ([`named_strokes`]), the names place the
/// set and the levels do not: a sample set leveled layer by layer gives no loudness
/// order to go by.
pub fn place_notes(
    mut struck: Vec<Option<crate::take::detect::Hit>>,
    names: &[&str],
    pinned: &[Option<u8>],
    options: &PlanOptions,
) -> Vec<Option<Placed>> {
    for (hit, name) in struck.iter_mut().zip(names) {
        if named_release(name).is_some() {
            *hit = None;
        }
    }
    if let Some(named) = named_strokes(names) {
        return placed_by_names(&struck, &named, pinned, options.layers);
    }
    in_series(&mut struck, names);
    for (hit, note) in struck.iter_mut().zip(pinned) {
        if let (Some(hit), Some(note)) = (hit, note) {
            hit.pitch = Some(f64::from(*note));
        }
    }
    let series = |a: usize, b: usize| match (names.get(a), names.get(b)) {
        (Some(a), Some(b)) => one_series(a, b),
        _ => false,
    };
    layers::place_series(&struck, options.layers, options.min_layer_gap_db, series)
}

/// The key-off `name` states, as `060-b2-v00.wav` does: its note and layer. None where it
/// names an attack or no stroke. Such a take is that key-off over the whole take, and is
/// never a note's layer.
pub fn named_release(name: &str) -> Option<(u8, LayerTag)> {
    match folder::named_stroke(name)? {
        (root, Bank::Release, layer) => Some((root, layer)),
        _ => None,
    }
}

/// The attack stroke each of `names` states, as `060-b0-v30.wav` or
/// `Grand-060-b0-l02.wav` do, where every one not named as a key-off
/// ([`named_release`]) states one: its note, and its layer by index or by value. A
/// key-off's is none. None where any other names no attack, or none names one.
pub fn named_strokes(names: &[&str]) -> Option<Vec<Option<(u8, LayerTag)>>> {
    // Each name's attack, or none for a key-off; a name of neither refuses the set.
    let named: Vec<Option<(u8, LayerTag)>> = (names.iter())
        .map(|name| match folder::named_stroke(name)? {
            (root, Bank::Attack, layer) => Some(Some((root, layer))),
            (_, Bank::Release, _) => Some(None),
            _ => None,
        })
        .collect::<Option<_>>()?;
    named.iter().any(Option::is_some).then_some(named)
}

/// The layer value each take `placed` by its name ([`named_strokes`]) is built at: the
/// value of the stroke its name states at the note it is placed as, as
/// [`layer_values`] gives a format 6 library one, so `v30` is 30 and `l01` is spread
/// over its note's layers as `piano build` spreads it. None for a take not placed by
/// its name. Refused where one note's names mix `l` and `v` or name a layer twice, an
/// extra past the layer limit included.
pub fn named_values(
    names: &[&str],
    placed: &[Option<Placed>],
) -> Result<Vec<Option<u8>>, SetError> {
    let mut values = vec![None; placed.len()];
    let Some(named) = named_strokes(names) else {
        return Ok(values);
    };
    // Each named take placed as a note's layer, or as an extra past the layer limit.
    let strokes: Vec<(usize, bool, (u8, Bank, LayerTag))> = (named.iter().zip(placed))
        .enumerate()
        .filter_map(|(at, stroke)| match stroke {
            (Some((_, layer)), Some(Placed::Layer { note, .. })) => {
                Some((at, true, (*note, Bank::Attack, *layer)))
            }
            (Some((_, layer)), Some(Placed::Extra { note })) => {
                Some((at, false, (*note, Bank::Attack, *layer)))
            }
            _ => None,
        })
        .collect();
    let all: Vec<_> = strokes.iter().map(|&(_, _, stroke)| stroke).collect();
    layer_values(&all, Version::V6).map_err(SetError::Layers)?;
    let kept: Vec<_> = strokes.into_iter().filter(|&(_, kept, _)| kept).collect();
    let stated: Vec<_> = kept.iter().map(|&(_, _, stroke)| stroke).collect();
    let spread = layer_values(&stated, Version::V6).map_err(SetError::Layers)?;
    for ((at, _, _), value) in kept.into_iter().zip(spread) {
        values[at] = Some(value);
    }
    Ok(values)
}

/// Each take placed as the attack stroke `named` states, or at the note it is `pinned`
/// to: a note's takes in the order of their stated layers, loudest first, as
/// [`layer_values`] orders them, past the first `layers` of them an extra. A take with no
/// hit `struck`, or named as a key-off, is placed nowhere.
fn placed_by_names(
    struck: &[Option<crate::take::detect::Hit>],
    named: &[Option<(u8, LayerTag)>],
    pinned: &[Option<u8>],
    layers: Option<usize>,
) -> Vec<Option<Placed>> {
    let mut by_note: std::collections::BTreeMap<u8, Vec<(LayerTag, usize)>> = Default::default();
    for (at, named) in named.iter().enumerate() {
        let Some((root, layer)) = named else { continue };
        if struck.get(at).is_some_and(Option::is_some) {
            let note = pinned.get(at).copied().flatten().unwrap_or(*root);
            by_note.entry(note).or_default().push((*layer, at));
        }
    }
    let mut placed = vec![None; named.len()];
    for (note, mut takes) in by_note {
        takes.sort();
        let of = layers.map_or(takes.len(), |layers| takes.len().min(layers));
        for (layer, (_, at)) in takes.into_iter().enumerate() {
            placed[at] = Some(match layer < of {
                true => Placed::Layer { note, layer, of },
                false => Placed::Extra { note },
            });
        }
    }
    placed
}

/// `plan` with every hit it keeps at the layer `value`, where one is given, as
/// [`named_values`] gives one.
pub fn valued(mut plan: Plan, value: Option<u8>) -> Plan {
    if let Some(stated) = value {
        for planned in &mut plan.hits {
            if let Fate::Kept { value, .. } = &mut planned.fate {
                *value = stated;
            }
        }
    }
    plan
}

/// How a take placed as a note's layer is planned again, as that layer: none where it
/// was not placed as one, and its first plan stands.
pub fn as_layer(options: &PlanOptions, placed: Option<&Placed>) -> Option<PlanOptions> {
    let Some(&Placed::Layer { note, layer, of }) = placed else {
        return None;
    };
    let mut options = one_note(options);
    options.notes = vec![note];
    options.set = Some(SetLayer { layer, of });
    Some(options)
}

/// `options` for a take whose note the user stated, which is kept however quiet it
/// stands.
pub fn stated(options: &PlanOptions) -> PlanOptions {
    PlanOptions {
        min_snr_db: 0.0,
        ..options.clone()
    }
}

/// As [`as_layer`], and [`stated`] where the take is `pinned` to its note.
pub fn layer_options(
    options: &PlanOptions,
    placed: Option<&Placed>,
    pinned: bool,
) -> Option<PlanOptions> {
    let options = as_layer(options, placed)?;
    Some(match pinned {
        true => stated(&options),
        false => options,
    })
}

/// The loudest of `plan`'s hits, which is a one-note take's note, a hit with no pitch
/// included.
pub fn loudest(plan: &Plan) -> Option<&plan::Planned> {
    (plan.hits.iter()).reduce(|a, b| match b.hit.level_db > a.hit.level_db {
        true => b,
        false => a,
    })
}

/// The notes `plan` keeps a hit of.
fn kept_notes(plan: &Plan) -> std::collections::BTreeSet<u8> {
    (plan.hits.iter())
        .filter(|p| matches!(p.fate, Fate::Kept { .. }))
        .filter_map(|p| p.note)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_are_one_series_where_only_their_last_number_differs() {
        assert!(one_series("Grand-C5v00.wav", "Grand-C5v01.wav"));
        assert!(one_series("dir/Organ_158_rr1.wav", "Organ_158_rr2.wav"));
        assert!(!one_series(
            "NT5_Man3Quiet_158_rr1.wav",
            "Rode_Man3Open_49.wav"
        ));
        assert!(!one_series("Grand-C5.wav", "Grand-D5.wav"));
        assert!(
            !one_series("Grand-C5v00.wav", "Grand-C5v00.wav"),
            "not itself"
        );
    }

    /// A sample set numbered up the keyboard, four semitones a take: a top note read as
    /// F1 and a low note read an octave and more up go back on the series' line, and an
    /// irregular series is left as read.
    #[test]
    fn a_pitch_that_breaks_an_evenly_spaced_series_takes_the_series_note() {
        let hit = |pitch: f64| {
            Some(crate::take::detect::Hit {
                number: 1,
                onset: 0,
                next: 1,
                level_db: -12.0,
                pitch: Some(pitch),
            })
        };
        let names: Vec<String> = (0..8)
            .map(|k| format!("Set_dyn3_{:03}.wav", 2 * k))
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let read = [37.0, 25.1, 29.0, 32.9, 37.0, 41.0, 45.0, 29.0];
        let mut struck: Vec<_> = read.iter().map(|&p| hit(p)).collect();
        in_series(&mut struck, &names);
        let pitches: Vec<f64> = struck
            .iter()
            .map(|h| h.as_ref().unwrap().pitch.unwrap())
            .collect();
        assert_eq!(pitches[1..7], read[1..7], "{pitches:?}");
        assert_eq!(
            (pitches[0].round(), pitches[7].round()),
            (21.0, 49.0),
            "{pitches:?}"
        );

        let scattered = [21.0, 40.0, 25.0, 60.0, 33.0, 30.0, 70.0, 22.0];
        let mut struck: Vec<_> = scattered.iter().map(|&p| hit(p)).collect();
        in_series(&mut struck, &names);
        let pitches: Vec<f64> = struck
            .iter()
            .map(|h| h.as_ref().unwrap().pitch.unwrap())
            .collect();
        assert_eq!(pitches, scattered, "no line to go by");
    }

    const RATE: u32 = 35_002;

    /// `notes` struck in a row, each `gain` loud, held 1.5 s and damped, after a second of
    /// quiet hiss.
    fn take(notes: &[(u8, f64)]) -> Vec<f64> {
        let rate = f64::from(RATE);
        let mut x = vec![0.0; RATE as usize];
        for &(midi, gain) in notes {
            let f0 = 440.0 * 2f64.powf((f64::from(midi) - 69.0) / 12.0);
            for n in 0..(2.5 * rate) as usize {
                let t = n as f64 / rate;
                let held = match t < 1.5 {
                    true => (-t * 1.5).exp(),
                    false => (-1.5 * 1.5f64).exp() * (-(t - 1.5) * 30.0).exp(),
                };
                let tone: f64 = (1..=4)
                    .map(|k| (2.0 * std::f64::consts::PI * f0 * k as f64 * t).sin() / k as f64)
                    .sum();
                x.push(gain * held * tone * 0.5);
            }
        }
        let mut seed = 1u32;
        for v in &mut x {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            *v += (f64::from(seed >> 8) / f64::from(1u32 << 24) - 0.5) * 1e-5;
        }
        x
    }

    fn kept(plan: &Plan) -> Vec<(u8, u8)> {
        (plan.hits.iter())
            .filter_map(|p| match p.fate {
                Fate::Kept { value, .. } => Some((p.note?, value)),
                _ => None,
            })
            .collect()
    }

    fn planned(takes: &[Vec<f64>], shape: Shape) -> Result<Vec<Plan>, SetError> {
        let options = PlanOptions::new(Vec::new(), None);
        let set = plan(takes.len(), shape, &options, &[], |i| {
            Ok((takes[i].clone(), RATE))
        })?;
        Ok(set.into_iter().map(|p| p.expect("read").plan).collect())
    }

    #[test]
    fn a_take_of_each_range_keeps_its_own_notes_and_layers() {
        let low = take(&[(48, 0.8), (48, 0.3), (50, 0.8), (50, 0.3)]);
        let high = take(&[(72, 0.8), (72, 0.4), (72, 0.15)]);
        let plans = planned(&[low, high], Shape::PerRange).expect("no clash");
        let notes = |plan: &Plan| -> std::collections::BTreeMap<u8, usize> {
            kept(plan)
                .into_iter()
                .fold(Default::default(), |mut m, (n, _)| {
                    *m.entry(n).or_default() += 1;
                    m
                })
        };
        assert_eq!(notes(&plans[0]), [(48, 2), (50, 2)].into());
        assert_eq!(notes(&plans[1]), [(72, 3)].into());
    }

    #[test]
    fn two_ranges_playing_one_note_are_refused() {
        let low = take(&[(48, 0.8), (60, 0.8)]);
        let high = take(&[(60, 0.5), (72, 0.8)]);
        assert_eq!(
            planned(&[low, high], Shape::PerRange),
            Err(SetError::Clash {
                note: 60,
                takes: [0, 1]
            })
        );
    }

    #[test]
    fn a_take_of_each_note_is_placed_as_its_note_s_layer() {
        let takes: Vec<Vec<f64>> = [(60, 0.8), (60, 0.2), (64, 0.5)]
            .iter()
            .map(|&note| take(&[note]))
            .collect();
        let options = PlanOptions::new(Vec::new(), None);
        let set = plan(3, Shape::PerNote, &options, &[], |i| {
            Ok((takes[i].clone(), RATE))
        })
        .expect("no clash");
        let placed: Vec<_> = set
            .iter()
            .map(|p| p.as_ref().expect("read").placed.clone())
            .collect();
        assert_eq!(
            placed,
            [
                Some(Placed::Layer {
                    note: 60,
                    layer: 0,
                    of: 2
                }),
                Some(Placed::Layer {
                    note: 60,
                    layer: 1,
                    of: 2
                }),
                Some(Placed::Layer {
                    note: 64,
                    layer: 0,
                    of: 1
                }),
            ]
        );
        let values: Vec<_> = (set.iter())
            .map(|p| kept(&p.as_ref().expect("read").plan))
            .collect();
        assert_ne!(values[0], values[1], "a note's two takes are two layers");
    }

    /// Every take named as an attack stroke: the names place them, whatever their levels,
    /// and a note set by hand still wins; one take named otherwise and none do.
    #[test]
    fn takes_named_as_strokes_are_placed_by_their_names() {
        let hit = |level_db: f64, pitch: f64| {
            Some(crate::take::detect::Hit {
                number: 1,
                onset: 0,
                next: 1,
                level_db,
                pitch: Some(pitch),
            })
        };
        let names = ["J-048-b0-v85.wav", "J-048-b0-v00.wav", "dir/048-b0-v30.wav"];
        // The softest is the loudest, as a set leveled layer by layer can measure.
        let struck = vec![hit(-3.0, 48.0), hit(-12.0, 48.0), hit(-6.0, 48.0)];
        let options = PlanOptions::new(Vec::new(), None);
        let layer = |layer, of| {
            Some(Placed::Layer {
                note: 48,
                layer,
                of,
            })
        };
        let placed = place_notes(struck.clone(), &names, &[], &options);
        assert_eq!(placed, [layer(2, 3), layer(0, 3), layer(1, 3)]);
        assert_eq!(
            named_values(&names, &placed),
            Ok(vec![Some(85), Some(0), Some(30)])
        );

        let pinned = [None, None, Some(50)];
        let placed = place_notes(struck.clone(), &names, &pinned, &options);
        assert_eq!(placed[0], layer(1, 2));
        assert_eq!(
            placed[2],
            Some(Placed::Layer {
                note: 50,
                layer: 0,
                of: 1
            })
        );

        let mixed = ["J-048-b0-v85.wav", "J-048-b0-v00.wav", "J-C3.wav"];
        assert_eq!(named_strokes(&mixed), None);
        assert_eq!(named_values(&mixed, &placed), Ok(vec![None, None, None]));
        let released = ["048-b0-v00.wav", "048-b2-v00.wav", "Toy-050-b2-l01.wav"];
        assert_eq!(
            named_strokes(&released),
            Some(vec![Some((48, LayerTag::Value(0))), None, None]),
            "a key-off is no take of one note, and keeps the names placing the rest"
        );
        let placed = [layer(0, 1), None, None];
        assert_eq!(
            named_values(&released, &placed),
            Ok(vec![Some(0), None, None])
        );
        assert_eq!(
            [
                named_release(released[0]),
                named_release(released[1]),
                named_release(released[2])
            ],
            [
                None,
                Some((48, LayerTag::Value(0))),
                Some((50, LayerTag::Index(1)))
            ]
        );
        let struck_too = vec![hit(-6.0, 48.0), hit(-20.0, 48.0), hit(-20.0, 50.0)];
        assert_eq!(
            place_notes(struck_too, &released, &[], &options),
            [layer(0, 1), None, None],
            "a key-off is placed as no layer, though a hit reads in it"
        );
        assert_eq!(named_strokes(&["048-b2-v00.wav"]), None, "no attack named");
        assert_eq!(named_strokes(&[]), None);
    }

    /// A name means one layer value however the set comes in: the value `piano build`
    /// gives the stroke it states, `l` spread over the layers of the note the take is
    /// placed as.
    #[test]
    fn a_take_placed_by_its_name_is_valued_as_piano_build_values_that_name() {
        let hit = Some(crate::take::detect::Hit {
            number: 1,
            onset: 0,
            next: 1,
            level_db: -6.0,
            pitch: Some(48.0),
        });
        let names = [
            "048-b0-l00.wav",
            "048-b0-l01.wav",
            "048-b0-l02.wav",
            "050-b0-l00.wav",
        ];
        let options = PlanOptions::new(Vec::new(), None);
        let built = |notes: [u8; 4]| -> Vec<Option<u8>> {
            let strokes: Vec<_> = (notes.iter().zip(&names))
                .map(|(&note, name)| (note, folder::named_stroke(name).unwrap()))
                .map(|(note, (_, bank, layer))| (note, bank, layer))
                .collect();
            let values = layer_values(&strokes, Version::V6).unwrap();
            values.into_iter().map(Some).collect()
        };

        let placed = place_notes(vec![hit.clone(); 4], &names, &[], &options);
        assert_eq!(named_values(&names, &placed), Ok(built([48, 48, 48, 50])));
        let pinned = [None, None, Some(50), None];
        let placed = place_notes(vec![hit; 4], &names, &pinned, &options);
        assert_eq!(named_values(&names, &placed), Ok(built([48, 48, 50, 50])));
    }

    /// Names `piano build` would refuse, `l` and `v` on one note or one layer named
    /// twice, refuse the set before anything is planned as a layer, however few layers
    /// each note is limited to.
    #[test]
    fn names_that_give_a_note_no_layer_values_refuse_the_set() {
        use crate::formats::npno::encode::Clash;
        let takes = [take(&[(48, 0.8)]), take(&[(48, 0.3)])];
        let clash = |how| {
            Some(SetError::Layers(LayerClash {
                root: 48,
                bank: Bank::Attack,
                how,
            }))
        };
        for layers in [None, Some(1)] {
            let refused = |names: &[&str]| {
                let mut options = PlanOptions::new(Vec::new(), None);
                options.layers = layers;
                let read = |i: usize| Ok((takes[i].clone(), RATE));
                plan_named(2, Shape::PerNote, &options, &[], names, read).err()
            };
            assert_eq!(
                refused(&["048-b0-l00.wav", "048-b0-v30.wav"]),
                clash(Clash::BothForms),
                "layers {layers:?}"
            );
            assert_eq!(
                refused(&["A-048-b0-v30.wav", "B-048-b0-v30.wav"]),
                clash(Clash::Twice),
                "layers {layers:?}"
            );
            assert_eq!(
                refused(&["048-b0-l00.wav", "Other-048-b0-l00.wav"]),
                clash(Clash::Twice),
                "layers {layers:?}"
            );
            assert_eq!(
                refused(&["048-b0-v00.wav", "048-b0-v30.wav"]),
                None,
                "layers {layers:?}"
            );
        }
    }

    /// A take named as a key-off is no note's layer, whether or not the others are
    /// named as strokes.
    #[test]
    fn a_take_named_as_a_key_off_is_placed_as_no_layer() {
        let takes = [take(&[(48, 0.8)]), take(&[(48, 0.3)])];
        let options = PlanOptions::new(Vec::new(), None);
        for names in [
            ["Grand-C3.wav", "Grand-048-b2-v00.wav"],
            ["048-b0-v00.wav", "048-b2-v00.wav"],
        ] {
            let read = |i: usize| Ok((takes[i].clone(), RATE));
            let set = plan_named(2, Shape::PerNote, &options, &[], &names, read).unwrap();
            let placed: Vec<_> = (set.into_iter())
                .map(|planned| planned.unwrap().placed)
                .collect();
            let alone = Placed::Layer {
                note: 48,
                layer: 0,
                of: 1,
            };
            assert_eq!(placed, [Some(alone), None], "{names:?}");
        }
    }

    #[test]
    fn a_take_too_quiet_to_keep_is_placed_by_its_hit_only_where_it_is_pinned() {
        let hit = crate::take::detect::Hit {
            number: 1,
            onset: 0,
            next: 1,
            level_db: -60.0,
            pitch: Some(60.0),
        };
        assert_eq!(placing_hit(Some(&hit), false, false), Some(hit.clone()));
        assert_eq!(placing_hit(Some(&hit), true, false), None);
        assert_eq!(placing_hit(Some(&hit), true, true), Some(hit));
        assert_eq!(placing_hit(None, false, true), None);
    }

    #[test]
    fn a_pinned_take_is_planned_as_its_layer_however_quiet() {
        let options = PlanOptions::new(Vec::new(), None);
        let placed = Placed::Layer {
            note: 60,
            layer: 1,
            of: 2,
        };
        let limit = |pinned| layer_options(&options, Some(&placed), pinned).map(|o| o.min_snr_db);
        assert_eq!(limit(true), Some(0.0));
        assert_eq!(limit(false), Some(options.min_snr_db));
        let laid = layer_options(&options, Some(&placed), false).unwrap();
        assert_eq!(
            (laid.notes, laid.set),
            (vec![60], Some(SetLayer { layer: 1, of: 2 }))
        );
        assert_eq!(layer_options(&options, None, true), None);
    }

    /// A set whose every name ends in a note name, before its take number, is placed by
    /// the names: a note whose pitch reads an octave up stays the note its name says.
    /// Where one name states no note, every take is placed by its pitch.
    #[test]
    fn a_set_named_note_by_note_is_placed_by_its_names() {
        let takes: Vec<Vec<f64>> = [(60, 0.8), (76, 0.8)]
            .iter()
            .map(|&note| take(&[note]))
            .collect();
        let options = PlanOptions::new(Vec::new(), None);
        let notes = |names: &[&str]| -> Vec<Option<u8>> {
            let set = plan_named(2, Shape::PerNote, &options, &[], names, |i| {
                Ok((takes[i].clone(), RATE))
            })
            .expect("no clash");
            (set.iter())
                .map(|p| match p.as_ref().expect("read").placed {
                    Some(Placed::Layer { note, .. }) => Some(note),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            notes(&["Steel_060_C4_4.wav", "Steel_064_E4_4.wav"]),
            [Some(60), Some(64)]
        );
        assert_eq!(
            notes(&["Steel_060_C4_4.wav", "Steel_064_4.wav"]),
            [Some(60), Some(76)],
            "one name states no note"
        );
    }

    #[test]
    fn a_take_that_does_not_read_is_its_reason_and_the_rest_go_on() {
        let one = take(&[(60, 0.8)]);
        let options = PlanOptions::new(Vec::new(), None);
        for shape in [Shape::PerLayer, Shape::PerRange, Shape::PerNote] {
            let set = plan(2, shape, &options, &[], |i| match i {
                0 => Err("not a WAV".into()),
                _ => Ok((one.clone(), RATE)),
            })
            .expect("no clash");
            assert_eq!(set[0], Err("not a WAV".into()), "{shape:?}");
            assert!(set[1].is_ok(), "{shape:?}");
        }
    }
}
