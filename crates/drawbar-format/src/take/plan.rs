//! A take's hits as the regions of a library: every detector in turn.

use crate::formats::npno::encode::{stroke_name, LayerTag, FADE_SUFFIX};
use crate::formats::npno::Bank;
use crate::take::clean::{self, Noise};
use crate::take::cut::{self, CutOptions, Cuts, Take};
use crate::take::detect::{self, Envelope, Hit};
use crate::take::hum::{self, Hum, NoHum};
use crate::take::layers::{self, Choice, Order};
use crate::take::sustain::{self, Sustain, SustainOptions};
use crate::wav::{Audio, Loop, Region};

/// What [`plan`] is told about a take.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanOptions {
    /// The notes played, as MIDI notes, in playing order. Empty, they are found from the
    /// hits' pitches: see [`layers::notes_of`].
    pub notes: Vec<u8>,
    /// The most layers each note gets; none, every hit it keeps, up to
    /// [`layers::MOST_LAYERS`]. [`PlanOptions::min_snr_db`] leaves out quiet hits, and by
    /// loudness [`PlanOptions::min_layer_gap_db`] leaves out near-duplicates.
    pub layers: Option<usize>,
    pub order: Order,
    /// Hits to leave out, by their number in the take.
    pub skip: Vec<usize>,
    /// Hits closer than this in level are one layer, in dB.
    pub min_layer_gap_db: f64,
    /// A hit whose level stands less than this over the hum-free floor is left out, in
    /// dB: leveled with the others, its hiss comes up with it.
    pub min_snr_db: f64,
    pub cut: CutOptions,
    pub sustain: SustainOptions,
    /// Set for a take of one layer: one of a set of takes, each holding every note at
    /// one velocity. Each note's last hit is then that layer, and [`PlanOptions::layers`]
    /// and [`PlanOptions::order`] are not read.
    pub set: Option<SetLayer>,
    /// Set for a one-note file, one of a sample set's: its floor is read on its
    /// quietest stretch ([`detect::Floor::OneNote`]), and only its loudest hit is
    /// planned, the others skipped.
    pub one_note: bool,
}

/// A take's place in a set of takes, one per layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetLayer {
    /// Its layer, counting from the loudest.
    pub layer: usize,
    /// The takes in the set.
    pub of: usize,
}

/// The [`PlanOptions::min_snr_db`] unless a caller says otherwise. Chosen by ear: a hit
/// leveled from nearer the floor loops with its hiss heard.
pub const MIN_SNR_DB: f64 = 54.0;

impl PlanOptions {
    pub fn new(notes: Vec<u8>, layers: Option<usize>) -> PlanOptions {
        PlanOptions {
            notes,
            layers,
            order: Order::Loudness,
            skip: Vec::new(),
            min_layer_gap_db: 1.0,
            min_snr_db: MIN_SNR_DB,
            cut: CutOptions::default(),
            sustain: SustainOptions::default(),
            set: None,
            one_note: false,
        }
    }
}

/// What became of a hit.
#[derive(Clone, Debug, PartialEq)]
pub enum Fate {
    /// A layer of its note, with the layer value it is named by, and how its attack
    /// sustains, in frames from the attack's start.
    Kept {
        layer: usize,
        value: u8,
        cuts: Cuts,
        sustain: Sustain,
    },
    Skipped,
    /// Its level stood this far over the floor, too little.
    TooQuiet {
        over_db: f64,
    },
    Chosen(Choice),
}

/// One hit and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub hit: Hit,
    /// The note it plays.
    pub note: Option<u8>,
    pub warning: Option<String>,
    pub fate: Fate,
}

/// The detectors' findings on a take.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub rate: u32,
    pub hits: Vec<Planned>,
    pub hum: Result<Hum, NoHum>,
    /// The take's floor with its hum taken out, in dB under full scale.
    pub floor_db: f64,
    /// Whether the floor was read on a rest. A one-note file that rests too little has
    /// none to read, and its hits are not held to [`PlanOptions::min_snr_db`].
    pub rests: bool,
    /// The notes the hits were assigned to, in playing order: the list given, or the one
    /// found from their pitches.
    pub notes: Vec<u8>,
    /// Notes of the list no hit was found for.
    pub missing: Vec<u8>,
}

/// The mean of `audio`'s channels, as the detectors read it.
pub fn mono(audio: &Audio) -> Vec<f64> {
    let channels = usize::from(audio.channels.max(1));
    audio
        .samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().map(|&v| f64::from(v)).sum::<f64>() / channels as f64)
        .collect()
}

/// Finds the hits of `mono`, a take at `rate`, assigns them to `options.notes`, or to the
/// notes their pitches name where none are given, chooses each note's layers and cuts
/// their strokes.
///
/// Hits, pitch and key-ups are found on the take as recorded, and levels against the
/// floor on the take with its hum taken out, whose floor is lower. Each attack's loop or
/// fade is found on the attack as the build cleans it.
pub fn plan(mono: &[f64], rate: u32, options: &PlanOptions) -> Plan {
    let floor_rule = match options.one_note {
        true => detect::Floor::OneNote,
        false => detect::Floor::Take,
    };
    let x = detect::highpassed(mono, rate);
    let env = Envelope::read(&x, rate, floor_rule);
    let hits = detect::hits(&x, rate, &env);
    let hum = hum::find(&x, rate, &env);
    let cleaned = match &hum {
        Ok(found) => found.removed(&x, rate),
        Err(_) => x.clone(),
    };
    let quiet = Envelope::read(&cleaned, rate, floor_rule);
    let floor = quiet.floor();
    let noise = Noise::measured(rate, Hum::heard(&hum), &cleaned, &quiet);

    let loudest = hits
        .iter()
        .reduce(|a, b| if b.level_db > a.level_db { b } else { a })
        .map(|hit| hit.number);
    let skipped = |hit: &Hit| {
        options.skip.contains(&hit.number) || (options.one_note && Some(hit.number) != loudest)
    };
    let (notes, assigned): (Vec<u8>, Vec<layers::Named>) = match options.notes.is_empty() {
        true => (
            layers::notes_of(&hits, skipped),
            layers::self_named(&hits, skipped),
        ),
        false => (
            options.notes.clone(),
            layers::assign(&hits, &options.notes, skipped)
                .into_iter()
                .map(|a| a.map(|(j, warning)| (options.notes[j], warning)))
                .collect(),
        ),
    };
    let mut planned: Vec<Planned> = hits
        .iter()
        .zip(assigned)
        .map(|(hit, assigned)| {
            let (note, warning) = match assigned {
                Some((note, warning)) => (Some(note), warning),
                None => (None, None),
            };
            let over_db = hit.level_db - floor;
            let too_quiet = quiet.rests() && over_db < options.min_snr_db;
            let fate = match (skipped(hit), too_quiet, note) {
                (true, _, _) | (false, false, None) => Fate::Skipped,
                (false, true, _) => Fate::TooQuiet { over_db },
                (false, false, Some(_)) => Fate::Chosen(Choice::Extra),
            };
            Planned {
                hit: hit.clone(),
                note,
                warning,
                fate,
            }
        })
        .collect();

    let take = Take {
        rate,
        x: &x,
        env: &env,
        quiet: &quiet,
        one_note: options.one_note,
        whole: false,
    };
    let mut missing = Vec::new();
    let mut seen = Vec::new();
    for &note in &notes {
        if seen.contains(&note) {
            continue;
        }
        seen.push(note);
        let members: Vec<usize> = (0..planned.len())
            .filter(|&i| {
                planned[i].note == Some(note) && planned[i].fate == Fate::Chosen(Choice::Extra)
            })
            .collect();
        if members.is_empty() {
            missing.push(note);
            continue;
        }
        let group: Vec<&Hit> = members.iter().map(|&i| &planned[i].hit).collect();
        let (choices, values) = match options.set {
            Some(set) => {
                let last = group[group.len() - 1].number;
                let choices = (0..group.len())
                    .map(|i| match i + 1 == group.len() {
                        true => Choice::Layer(set.layer),
                        false => Choice::Replaced { by: last },
                    })
                    .collect();
                (choices, layers::v6_values(set.of))
            }
            None => {
                let choices = layers::pick(
                    &group,
                    options.layers,
                    options.order,
                    options.min_layer_gap_db,
                );
                let count = choices
                    .iter()
                    .filter(|c| matches!(c, Choice::Layer(_)))
                    .count();
                (choices, layers::v6_values(count))
            }
        };
        for (&i, choice) in members.iter().zip(choices) {
            planned[i].fate = match choice {
                Choice::Layer(layer) => {
                    let frame_seconds = quiet.width as f64 / f64::from(rate);
                    let whole = options.one_note
                        && !quiet.rests()
                        && sustain::plays_whole(
                            &quiet.db,
                            planned[i].hit.onset,
                            frame_seconds,
                            x.len() as f64 / f64::from(rate),
                        );
                    let take = Take { whole, ..take };
                    let cuts = cut::cut(&take, &planned[i].hit, &options.cut);
                    let attack = noise.stroke_mono(
                        mono,
                        cuts.attack.start,
                        cuts.attack.len(),
                        clean::f0(note),
                    );
                    let uncut = cuts.keyup.is_none() && cuts.attack.end == x.len();
                    let sustain = match whole && uncut {
                        true => Sustain::Whole,
                        false => sustain::find(&attack, rate, note, floor, &options.sustain),
                    };
                    Fate::Kept {
                        layer,
                        value: values[layer],
                        cuts,
                        sustain,
                    }
                }
                other => Fate::Chosen(other),
            };
        }
    }
    Plan {
        rate,
        hits: planned,
        hum,
        floor_db: floor,
        rests: quiet.rests(),
        notes,
        missing,
    }
}

impl Plan {
    /// The regions of every kept hit's strokes, in the take's order: an attack labeled
    /// `060-b0-v00`, and a release `060-b2-v00` where it has one. A dying attack ends
    /// where its fade reaches silence, and its fade is a region of its own within it,
    /// labeled `060-b0-v00-fade`, ending with it.
    pub fn regions(&self) -> Vec<Region> {
        let mut regions = Vec::new();
        for planned in &self.hits {
            let (
                Some(note),
                Fate::Kept {
                    value,
                    cuts,
                    sustain,
                    ..
                },
            ) = (planned.note, &planned.fate)
            else {
                continue;
            };
            let mut attack = cuts.attack.clone();
            let mut fade = None;
            if let Sustain::Dies { fade: from, end } = *sustain {
                attack.end = attack.start + end.min(attack.len());
                fade = Some(attack.start + from..attack.end);
            }
            let strokes = [
                (Bank::Attack, Some(attack), ""),
                (Bank::Attack, fade, FADE_SUFFIX),
                (Bank::Release, cuts.release.clone(), ""),
            ];
            for (bank, span, suffix) in strokes {
                let Some(span) = span.filter(|span| !span.is_empty()) else {
                    continue;
                };
                regions.push(Region {
                    start: span.start as u32,
                    frames: span.len() as u32,
                    label: stroke_name(note, bank, LayerTag::Value(*value)) + suffix,
                });
            }
        }
        regions
    }

    /// The loop of every kept attack that loops, in the take's order.
    pub fn loops(&self) -> Vec<Loop> {
        self.hits
            .iter()
            .filter_map(|planned| match &planned.fate {
                Fate::Kept { cuts, sustain, .. } => sustain.sample_loop(cuts.attack.start),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::take::detect::tests::take;

    #[test]
    fn a_take_becomes_a_region_per_stroke_named_by_its_note_and_layer() {
        let rate = 35_002;
        let notes = [
            (1.0, 48.0, -12.0, 3.0),
            (4.0, 48.0, -24.0, 6.0),
            (7.0, 48.0, -24.5, 9.0),
            (10.0, 55.0, -14.0, 12.0),
            (13.0, 55.0, -75.0, 15.0),
        ];
        let x = take(rate, 16.5, &notes, -110.0);
        let plan = plan(&x, rate, &PlanOptions::new(vec![48, 55], Some(2)));
        let fates: Vec<&Fate> = plan.hits.iter().map(|p| &p.fate).collect();
        assert_eq!(fates.len(), 5, "{fates:?}");
        assert!(
            matches!(
                fates[1],
                Fate::Kept {
                    layer: 1,
                    value: 40,
                    ..
                }
            ),
            "{fates:?}"
        );
        assert_eq!(fates[2], &Fate::Chosen(Choice::Duplicate { of: 2 }));
        assert!(matches!(fates[4], Fate::TooQuiet { .. }), "{fates:?}");
        let labels: Vec<String> = plan.regions().into_iter().map(|r| r.label).collect();
        assert_eq!(
            labels,
            [
                "048-b0-v00",
                "048-b2-v00",
                "048-b0-v40",
                "048-b2-v40",
                "055-b0-v00",
                "055-b2-v00"
            ]
        );
        assert!(plan.missing.is_empty());

        let lenient = PlanOptions {
            min_snr_db: 25.0,
            ..PlanOptions::new(vec![48, 55], Some(2))
        };
        let fates: Vec<Fate> = super::plan(&x, rate, &lenient)
            .hits
            .into_iter()
            .map(|p| p.fate)
            .collect();
        assert!(
            matches!(fates[4], Fate::Kept { .. }),
            "a lower limit keeps it: {fates:?}"
        );
    }

    #[test]
    fn a_one_note_file_cut_at_its_strike_is_a_hit_with_its_release() {
        let rate = 35_002;
        let x = take(rate, 6.0, &[(0.0, 60.0, -12.0, 4.0)], -110.0);
        let options = PlanOptions {
            one_note: true,
            ..PlanOptions::new(Vec::new(), Some(1))
        };
        let plan = plan(&x, rate, &options);
        assert_eq!(plan.hits.len(), 1, "{:?}", plan.hits);
        assert!(plan.rests);
        assert_eq!(plan.hits[0].hit.onset, 0);
        assert_eq!(plan.notes, [60]);
        match &plan.hits[0].fate {
            Fate::Kept { cuts, .. } => assert!(cuts.release.is_some(), "{:?}", cuts.no_release),
            other => panic!("{other:?}"),
        }
    }

    /// A one-note file with less than half a second of rest, or a tail faded to digital
    /// silence, has no floor to read: it is still a hit, and is not held to the limit.
    #[test]
    fn a_one_note_file_with_little_rest_is_still_a_hit() {
        let rate = 35_002;
        let options = PlanOptions {
            one_note: true,
            ..PlanOptions::new(Vec::new(), Some(1))
        };
        for (what, seconds, up, floor_db) in [
            ("0.4 s", 0.4, 10.0, -80.0),
            ("no tail", 3.0, 10.0, -80.0),
            ("a 0.3 s tail", 3.3, 3.0, -80.0),
            ("faded to silence", 4.0, 3.0, -200.0),
        ] {
            let x = take(rate, seconds, &[(0.0, 60.0, -12.0, up)], floor_db);
            let plan = plan(&x, rate, &options);
            assert!(!plan.rests, "{what}");
            let fates: Vec<&Fate> = plan.hits.iter().map(|p| &p.fate).collect();
            assert!(
                matches!(fates.as_slice(), [Fate::Kept { .. }]),
                "{what}: {fates:?}"
            );
        }
    }

    #[test]
    fn with_no_most_a_note_keeps_every_hit_as_a_layer() {
        let rate = 35_002;
        let notes: Vec<(f64, f64, f64, f64)> = (0..6)
            .map(|i| {
                (
                    1.0 + 3.0 * f64::from(i),
                    48.0,
                    -12.0 - 5.0 * f64::from(i),
                    3.0 * f64::from(i) + 3.0,
                )
            })
            .collect();
        let x = take(rate, 19.5, &notes, -110.0);
        let values = |most: Option<usize>| -> Vec<u8> {
            let plan = plan(&x, rate, &PlanOptions::new(Vec::new(), most));
            (plan.hits.iter())
                .filter_map(|p| match p.fate {
                    Fate::Kept { value, .. } => Some(value),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(values(None), layers::v6_values(6));
        assert_eq!(values(Some(4)).len(), 4);
    }

    fn one_note() -> PlanOptions {
        PlanOptions {
            one_note: true,
            ..PlanOptions::new(Vec::new(), Some(1))
        }
    }

    /// A one-note file's floor is read on its rest however quiet the note: a C4 peaking
    /// at -56 dB over -80 dB hiss, with 3 s of rest, stands 24 dB over it and is too
    /// quiet.
    #[test]
    fn a_quiet_one_note_file_is_held_to_the_limit() {
        let rate = 35_002;
        let x = take(rate, 6.0, &[(0.0, 60.0, -56.0, 3.0)], -80.0);
        let plan = plan(&x, rate, &one_note());
        assert!(plan.rests);
        assert!((plan.floor_db + 80.0).abs() < 2.0, "{}", plan.floor_db);
        let fates: Vec<&Fate> = plan.hits.iter().map(|p| &p.fate).collect();
        assert!(
            matches!(fates.as_slice(), [Fate::TooQuiet { .. }]),
            "{fates:?}"
        );
    }

    /// A hit with no pitch is held to the limit as any other: a 150 Hz file has no band to
    /// read one in.
    #[test]
    fn a_quiet_hit_with_no_pitch_is_too_quiet() {
        let rate = 150;
        let x = take(rate, 60.0, &[(1.0, 0.0, -56.0, 30.0)], -80.0);
        let plan = plan(&x, rate, &one_note());
        let unskipped: Vec<(Option<f64>, &Fate)> = (plan.hits.iter())
            .filter(|p| p.fate != Fate::Skipped)
            .map(|p| (p.hit.pitch, &p.fate))
            .collect();
        assert!(
            matches!(unskipped[..], [(None, Fate::TooQuiet { .. })]),
            "{unskipped:?}"
        );
    }

    /// A fade or zero padding after the rest does not move the floor read on it.
    #[test]
    fn a_fade_or_padding_after_the_rest_leaves_its_floor() {
        let rate = 35_002;
        let x = take(rate, 6.0, &[(0.0, 60.0, -12.0, 3.0)], -80.0);
        let faded = |seconds: f64| {
            let mut y = x.clone();
            let n = (seconds * f64::from(rate)) as usize;
            let len = y.len();
            for (i, v) in y[len - n..].iter_mut().enumerate() {
                *v *= 1.0 - (i + 1) as f64 / n as f64;
            }
            y
        };
        let padded = [x.clone(), vec![0.0; rate as usize]].concat();
        for (what, y) in [
            ("as recorded", x.clone()),
            ("a 30 ms fade", faded(0.03)),
            ("a 200 ms fade", faded(0.2)),
            ("zero padding", padded),
        ] {
            let plan = plan(&y, rate, &one_note());
            assert!(plan.rests, "{what}");
            assert!(
                (plan.floor_db + 80.0).abs() < 2.0,
                "{what}: {}",
                plan.floor_db
            );
        }
    }

    /// A note dying 6 dB a second is no rest: over -110 dB hiss for 9 s, it never rests,
    /// and is kept, not taken for too quiet over its own tail.
    #[test]
    fn a_slow_decay_is_no_rest() {
        let rate = 35_002;
        let x = take(rate, 9.0, &[(0.0, 60.0, -12.0, 9.0)], -110.0);
        let plan = plan(&x, rate, &one_note());
        assert!(!plan.rests, "a floor of {}", plan.floor_db);
        let fates: Vec<&Fate> = plan.hits.iter().map(|p| &p.fate).collect();
        assert!(matches!(fates.as_slice(), [Fate::Kept { .. }]), "{fates:?}");
    }

    /// A clean note cut while it still dies slowly is kept and built as recorded: its
    /// tail sounds its note, so it is no rest to hold the note to.
    #[test]
    fn a_clean_note_cut_while_dying_slowly_is_kept() {
        let rate = 35_002;
        for db_per_s in [1.0, 2.0, 4.0] {
            let x = crate::take::detect::tests::dying(rate, 60.0, 12.0, db_per_s, 0.0);
            let plan = plan(&x, rate, &one_note());
            assert!(!plan.rests, "{db_per_s} dB/s: a floor of {}", plan.floor_db);
            let fates: Vec<&Fate> = plan.hits.iter().map(|p| &p.fate).collect();
            assert!(
                matches!(fates.as_slice(), [Fate::Kept { .. }]),
                "{db_per_s} dB/s: {fates:?}"
            );
        }
    }

    /// Playing whole means no loop, no fade and no release. A longer note, a short one
    /// still sounding at its end, or one damped into a rest is cut as before.
    #[test]
    fn a_short_note_that_dies_within_its_file_plays_whole() {
        let rate = 35_002;
        let kept = |x: &[f64]| match plan(x, rate, &one_note()).hits.as_slice() {
            [planned] => match &planned.fate {
                Fate::Kept { cuts, sustain, .. } => (cuts.clone(), *sustain),
                other => panic!("{other:?}"),
            },
            hits => panic!("{hits:?}"),
        };
        // 60 dB/s to its end: 66 dB down at 1.1 s, with no rest.
        let short: Vec<f64> = (0..(1.1 * f64::from(rate)) as usize)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                let db = -10.0 - 60.0 * t;
                let w = std::f64::consts::TAU * 261.6 * t;
                10f64.powf(db / 20.0) * (w.sin() + 0.3 * (2.0 * w).sin())
            })
            .collect();
        let (cuts, sustain) = kept(&short);
        assert_eq!(sustain, Sustain::Whole);
        assert_eq!(cuts.release, None);
        assert_eq!(
            cuts.attack.end,
            short.len(),
            "the attack runs to the file's end"
        );

        let long = take(rate, 6.0, &[(0.0, 60.0, -12.0, 4.0)], -110.0);
        assert_ne!(kept(&long).1, Sustain::Whole, "longer than 4 s");
        let dies = |seconds| crate::take::detect::tests::dying(rate, 60.0, seconds, 15.0, 0.0);
        assert_eq!(kept(&dies(3.99)).1, Sustain::Whole, "60 dB down in 3.99 s");
        assert_ne!(kept(&dies(4.005)).1, Sustain::Whole, "4.005 s long");
        let damped = take(rate, 3.0, &[(0.0, 60.0, -12.0, 1.0)], -110.0);
        let (cuts, sustain) = kept(&damped);
        assert_ne!(sustain, Sustain::Whole, "damped into a rest");
        assert!(cuts.release.is_some(), "{:?}", cuts.no_release);
        let sounding = crate::take::detect::tests::dying(rate, 60.0, 2.0, 10.0, 0.0);
        assert_ne!(kept(&sounding).1, Sustain::Whole, "20 dB down at its end");
    }

    /// A note short enough to play whole, cut by the longest attack while it still
    /// sounds, loops or fades there.
    #[test]
    fn a_short_note_cut_by_the_longest_attack_does_not_play_whole() {
        let rate = 35_002;
        let short: Vec<f64> = (0..(1.1 * f64::from(rate)) as usize)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                let w = std::f64::consts::TAU * 261.6 * t;
                10f64.powf((-10.0 - 60.0 * t) / 20.0) * (w.sin() + 0.3 * (2.0 * w).sin())
            })
            .collect();
        let mut options = one_note();
        options.cut.max_seconds = 0.3;
        let plan = plan(&short, rate, &options);
        let [planned] = plan.hits.as_slice() else {
            panic!("{:?}", plan.hits)
        };
        let Fate::Kept { cuts, sustain, .. } = &planned.fate else {
            panic!("{:?}", planned.fate)
        };
        assert!(cuts.attack.end < short.len(), "cut short");
        assert_ne!(*sustain, Sustain::Whole);
    }

    /// A damped note trimmed soon after its key-up, with no rest after it, keeps its
    /// key-up and release though it dies away within its file: one damped at 1 s and
    /// trimmed 0.4 s later, and one damped at 0.33 s and trimmed 0.12 s later.
    #[test]
    fn a_damped_note_trimmed_tight_keeps_its_release() {
        let rate = 35_002;
        for (seconds, up) in [(1.4, 1.0), (0.45, 0.33)] {
            let x = take(rate, seconds, &[(0.0, 60.0, -12.0, up)], -110.0);
            let plan = plan(&x, rate, &one_note());
            assert!(!plan.rests, "{seconds} s");
            let [planned] = plan.hits.as_slice() else {
                panic!("{seconds} s: {:?}", plan.hits);
            };
            let Fate::Kept { cuts, sustain, .. } = &planned.fate else {
                panic!("{seconds} s: {:?}", planned.fate);
            };
            assert_ne!(*sustain, Sustain::Whole, "{seconds} s");
            let keyup = cuts.keyup.map(|at| at as f64 * detect::FRAME);
            assert!(
                keyup.is_some_and(|at| (at - up).abs() < 0.05),
                "{seconds} s: key-up at {keyup:?} s"
            );
            assert!(cuts.release.is_some(), "{seconds} s: {:?}", cuts.no_release);
        }
    }

    /// Trimmed so soon, the file holds as little as 20 dB of these dampers' fall, and where
    /// it opens on a moment of hiss it ends well over that floor.
    #[test]
    fn a_slowly_damped_note_trimmed_tight_keeps_its_release() {
        let rate = 35_002;
        let up = 2.0;
        let trims = [
            (0.0, 100.0, 0.1),
            (0.0, 150.0, 0.1),
            (0.0, 200.0, 0.15),
            (0.0, 264.0, 0.15),
            (0.05, 150.0, 0.15),
            (0.05, 264.0, 0.15),
            (0.05, 264.0, 0.25),
        ];
        for (lead, ms, tail) in trims {
            let hiss = take(rate, lead + up + tail, &[], -90.0);
            let x: Vec<f64> = (hiss.iter().enumerate())
                .map(|(i, n)| {
                    let t = i as f64 / f64::from(rate) - lead;
                    if t < 0.0 {
                        return *n;
                    }
                    let db = -12.0 - 6.0 * t - (t - up).max(0.0) * 40_000.0 / ms;
                    n + 10f64.powf(db / 20.0) * (std::f64::consts::TAU * 261.6 * t).sin()
                })
                .collect();
            let plan = plan(&x, rate, &one_note());
            let [planned] = plan.hits.as_slice() else {
                panic!("{lead} s, 40 dB in {ms} ms: {:?}", plan.hits);
            };
            let Fate::Kept { cuts, .. } = &planned.fate else {
                panic!("{lead} s, 40 dB in {ms} ms: {:?}", planned.fate);
            };
            let keyup = cuts.keyup.map(|at| at as f64 * detect::FRAME);
            assert!(
                keyup.is_some_and(|at| (at - lead - up).abs() < 0.05) && cuts.release.is_some(),
                "{lead} s of lead-in, 40 dB in {ms} ms, trimmed {tail} s after: {cuts:?}"
            );
        }
    }

    /// Only a one-note file starts with a hit: a take that starts mid-note does not.
    #[test]
    fn a_take_that_starts_mid_note_has_no_hit_at_its_start() {
        let rate = 35_002;
        let x = take(rate, 6.0, &[(0.0, 60.0, -12.0, 4.0)], -110.0);
        let plan = plan(&x, rate, &PlanOptions::new(Vec::new(), Some(1)));
        assert!(plan.hits.is_empty(), "{:?}", plan.hits);
    }

    #[test]
    fn a_take_with_no_note_list_is_planned_as_with_the_notes_its_pitches_name() {
        let rate = 35_002;
        let notes = [
            (1.0, 48.0, -12.0, 3.0),
            (4.0, 48.0, -24.0, 6.0),
            (7.0, 48.0, -24.5, 9.0),
            (10.0, 55.0, -14.0, 12.0),
            (13.0, 55.0, -75.0, 15.0),
        ];
        let x = take(rate, 16.5, &notes, -110.0);
        let given = plan(&x, rate, &PlanOptions::new(vec![48, 55], Some(2)));
        let found = plan(&x, rate, &PlanOptions::new(Vec::new(), Some(2)));
        assert_eq!(found.notes, [48, 55]);
        assert_eq!(given.notes, [48, 55]);
        let fates = |plan: &Plan| plan.hits.iter().map(|p| p.fate.clone()).collect::<Vec<_>>();
        assert_eq!(fates(&found), fates(&given));
        assert_eq!(found.regions(), given.regions());
        assert_eq!(found.loops(), given.loops());
    }

    /// The second of a set of three takes names every note's last hit with the second
    /// of three layer values, however loud it was played.
    #[test]
    fn a_take_of_one_layer_keeps_each_notes_last_hit_as_that_layer() {
        let rate = 35_002;
        let notes = [
            (1.0, 48.0, -30.0, 3.0),
            (4.0, 48.0, -12.0, 6.0),
            (7.0, 55.0, -14.0, 9.0),
        ];
        let x = take(rate, 10.5, &notes, -110.0);
        let mut options = PlanOptions::new(vec![48, 55], Some(4));
        options.set = Some(SetLayer { layer: 1, of: 3 });
        let plan = plan(&x, rate, &options);
        let fates: Vec<&Fate> = plan.hits.iter().map(|p| &p.fate).collect();
        assert_eq!(fates[0], &Fate::Chosen(Choice::Replaced { by: 2 }));
        let labels: Vec<String> = plan.regions().into_iter().map(|r| r.label).collect();
        assert_eq!(
            labels,
            ["048-b0-v20", "048-b2-v20", "055-b0-v20", "055-b2-v20"]
        );
    }

    #[test]
    fn a_take_shorter_than_one_envelope_frame_has_no_hits_and_no_noise() {
        let rate = 35_002;
        for len in [0, 1, 349] {
            let x = vec![0.1; len];
            let plan = plan(&x, rate, &PlanOptions::new(vec![48], Some(4)));
            assert!(plan.hits.is_empty(), "{len} samples");
            assert_eq!(plan.missing, [48]);
            assert_eq!(plan.hum, Err(NoHum::NoQuiet));
            let noise = Noise::of(&x, rate, detect::Floor::Take);
            assert_eq!((noise.hum, noise.hiss), (None, None));
        }
    }
}
