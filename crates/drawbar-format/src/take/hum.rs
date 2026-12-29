//! Mains hum: finding it in a take, and taking it out.
//!
//! A take's quiet stretches can be mostly hum. Hum lines stand out of the hiss, and the
//! mains frequency wanders, so it is tracked through the take.

use crate::take::detect::{self, Envelope};
use crate::take::fft;
use crate::take::filter;

/// Lines are notched up to this frequency, where a take's strong ones lie.
pub const TOP_HZ: f64 = 1_250.0;

/// Notes from here up (F4) get no notches, only the high-pass under the note: the strike
/// sets every notch ringing, and their hum above the fundamental is the weak part.
pub const NOTCH_UNDER_HZ: f64 = 350.0;

/// A stroke's notches are only on lines this far over the hiss, in dB.
pub const NOTCH_OVER_DB: f64 = 35.0;

/// Seconds of take each frequency estimate covers.
pub const TRACK_SECONDS: f64 = 4.0;

/// The hum of one take.
#[derive(Clone, Debug, PartialEq)]
pub struct Hum {
    /// 50 or 60.
    pub mains: u32,
    /// Each harmonic of the mains that stands out of the hiss, with how far over it, in dB.
    pub harmonics: Vec<(u32, f64)>,
    /// The mains frequency through the take: seconds into it, and Hz. Empty where it was
    /// heard but not tracked, and then there are no harmonics to notch either.
    pub track: Vec<(f64, f64)>,
}

/// Why a take has no [`Hum`] to take out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoHum {
    /// No stretch of a second near the floor to measure it on.
    NoQuiet,
    /// No harmonic stands 20 dB out of the hiss.
    None,
    /// Hum of this mains, 50 or 60, but no stretch of the take where its frequency could
    /// be read.
    Untracked(u32),
}

impl std::fmt::Display for NoHum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NoHum::NoQuiet => "no quiet stretch of 1 s to measure hum on",
            NoHum::None => "no hum found",
            NoHum::Untracked(_) => "hum found, but its frequency could not be tracked",
        })
    }
}

/// The most seconds of a take's quietest stretch its hum and hiss are measured on: the
/// transforms, and the memory they take, grow with it.
pub const QUIET_MOST: f64 = 10.0;

/// The most points the quietest stretch is padded to before its hum lines are measured,
/// which bounds the transform's memory: [`QUIET_MOST`] seconds at 48 kHz pad to about
/// twice their length, bins 0.05 Hz apart. A stretch longer than this is padded only to
/// the next power of two, never cut.
const MOST_POINTS: usize = 1 << 20;

/// The longest run of frames within 3 dB of the floor, as a range of frames, cut to its
/// first [`QUIET_MOST`] seconds.
pub(crate) fn quietest(env: &Envelope) -> std::ops::Range<usize> {
    let under = env.floor() + 3.0;
    let mut best = 0..0;
    let mut from = None;
    for (i, &db) in env.db.iter().chain([f64::INFINITY].iter()).enumerate() {
        match (db < under, from) {
            (true, None) => from = Some(i),
            (false, Some(start)) => {
                if i - start > best.len() {
                    best = start..i;
                }
                from = None;
            }
            _ => {}
        }
    }
    best.start..best.end.min(best.start + detect::frames(QUIET_MOST))
}

/// The bins of a spectrum of `n` points at `rate` whose frequency is in `lo..hi` of `f`
/// away, exclusive at both ends.
fn around(
    f: f64,
    lo: f64,
    hi: f64,
    n: usize,
    rate: u32,
    len: usize,
) -> impl Iterator<Item = usize> {
    let df = f64::from(rate) / n as f64;
    let first = ((f - hi) / df).floor().max(0.0) as usize;
    let last = (((f + hi) / df).ceil() as usize).min(len - 1);
    (first..=last).filter(move |&k| {
        let off = (k as f64 * df - f).abs();
        off > lo && off < hi
    })
}

/// The points of the transform each [`TRACK_SECONDS`] block of a take at `rate` is
/// tracked in, or `usize::MAX` where that many cannot be counted.
pub(crate) fn block_points(rate: u32) -> usize {
    (detect::samples(TRACK_SECONDS, rate).checked_mul(8))
        .and_then(usize::checked_next_power_of_two)
        .unwrap_or(usize::MAX)
}

/// Finds the hum in `x`, a take as [`detect::highpassed`] returns it.
///
/// Its harmonics are measured on the take's quietest stretch: each harmonic of 50 or
/// 60 Hz, up to 4 kHz, whose line stands 6 dB over the hiss beside it, if one stands 20.
/// Its frequency is then read every [`TRACK_SECONDS`] from the odd harmonics, where
/// transformer hum is strongest.
pub fn find(x: &[f64], rate: u32, env: &Envelope) -> Result<Hum, NoHum> {
    let quiet = quietest(env);
    let gap = &x[(quiet.start * env.width).min(x.len())..(quiet.end * env.width).min(x.len())];
    if gap.len() < rate as usize {
        return Err(NoHum::NoQuiet);
    }
    let n = (gap.len() * 4)
        .next_power_of_two()
        .min(MOST_POINTS.max(gap.len().next_power_of_two()));
    let power: Vec<f64> = detect::spectrum(gap, &fft::Plan::new(n))
        .iter()
        .map(|m| m * m)
        .collect();
    let over_hiss = |f: f64| {
        let line = around(f, -1.0, 1.5, n, rate, power.len())
            .map(|k| power[k])
            .fold(0.0, f64::max);
        let side: Vec<f64> = around(f, 5.0, 20.0, n, rate, power.len())
            .map(|k| power[k])
            .collect();
        10.0 * (line / (side.iter().sum::<f64>() / side.len() as f64)).log10()
    };
    let strength = |mains: u32| {
        [1, 2, 3, 5]
            .iter()
            .map(|k| over_hiss(f64::from(mains * k)))
            .sum::<f64>()
    };
    let mains = if strength(60) > strength(50) { 60 } else { 50 };
    let harmonics: Vec<(u32, f64)> = (1..=4_000 / mains)
        .map(|k| (k, over_hiss(f64::from(mains * k))))
        .filter(|&(_, db)| db > 6.0)
        .collect();
    if harmonics.iter().all(|&(_, db)| db < 20.0) {
        return Err(NoHum::None);
    }

    let block = detect::samples(TRACK_SECONDS, rate);
    let blocks = x.len().saturating_sub(1) / block.max(1);
    if blocks == 0 {
        return Err(NoHum::Untracked(mains));
    }
    let nf = block_points(rate);
    let plan = fft::Plan::new(nf);
    let most = crate::take::blocks_at_once(x.len(), rate);
    let track: Vec<(f64, f64)> = crate::take::each_on(most, blocks, |i| {
        let start = i * block;
        let spec = detect::spectrum(&x[start..start + block], &plan);
        let mut found: Vec<f64> = Vec::new();
        for k in [3u32, 5, 7, 9, 13, 17] {
            let f = f64::from(mains * k);
            let k = f64::from(k);
            let near: Vec<usize> = around(
                f,
                -1.0,
                0.1 * k * f64::from(mains) / 50.0,
                nf,
                rate,
                spec.len(),
            )
            .collect();
            let side: Vec<f64> = around(f, 0.3 * k, 0.6 * k, nf, rate, spec.len())
                .map(|b| spec[b])
                .collect();
            let side = side.iter().sum::<f64>() / side.len() as f64;
            let Some(&top) = near
                .iter()
                .reduce(|a, b| if spec[*b] > spec[*a] { b } else { a })
            else {
                continue;
            };
            if spec[top] > 10.0 * side {
                found.push(top as f64 * f64::from(rate) / nf as f64 / k);
            }
        }
        (!found.is_empty()).then(|| {
            (
                (start as f64 + block as f64 / 2.0) / f64::from(rate),
                detect::median(&found),
            )
        })
    })
    .into_iter()
    .flatten()
    .collect();
    if track.is_empty() {
        return Err(NoHum::Untracked(mains));
    }
    Ok(Hum {
        mains,
        harmonics,
        track,
    })
}

impl Hum {
    /// The hum to take out of a take's strokes, from what [`find`] made of it: one heard
    /// but not tracked is only what lies under each note.
    pub fn heard(found: &Result<Hum, NoHum>) -> Option<Hum> {
        match found {
            Ok(hum) => Some(hum.clone()),
            Err(NoHum::Untracked(mains)) => Some(Hum {
                mains: *mains,
                harmonics: Vec::new(),
                track: Vec::new(),
            }),
            Err(NoHum::NoQuiet | NoHum::None) => None,
        }
    }

    /// The mains frequency `seconds` into the take, held at the ends of the track, or
    /// [`Hum::mains`] where there is none.
    pub fn mains_at(&self, seconds: f64) -> f64 {
        let (Some(&first), Some(&last)) = (self.track.first(), self.track.last()) else {
            return f64::from(self.mains);
        };
        if seconds <= first.0 {
            return first.1;
        }
        if seconds >= last.0 {
            return last.1;
        }
        let k = self.track.partition_point(|&(t, _)| t <= seconds);
        let ((t0, f0), (t1, f1)) = (self.track[k - 1], self.track[k]);
        f0 + (f1 - f0) * (seconds - t0) / (t1 - t0)
    }

    /// `x` with every hum line up to [`TOP_HZ`] notched, each notch 0.6 Hz plus 0.02 Hz
    /// per harmonic wide. Nothing else is touched.
    pub fn removed(&self, x: &[f64], rate: u32) -> Vec<f64> {
        self.blocks(x, rate, 0.0, |mains| {
            self.lines(mains)
                .map(|(hz, width)| filter::notch(hz, hz / width, rate))
                .collect()
        })
    }

    /// `x`, starting `at` seconds into the take and playing a note of fundamental `f0`
    /// Hz, with its hum taken out as a stroke's is.
    ///
    /// Under 0.7 × `f0` a 4th-order high-pass does the work: nothing of the note is
    /// there, and it also takes out the action's knock. Above it, a notch rings on with
    /// the note's own energy, and the strike sets every notch ringing, so only notes
    /// under [`NOTCH_UNDER_HZ`] get notches, and only on lines [`NOTCH_OVER_DB`] over
    /// the hiss and 30 notch widths from the nearest partial. Confirmed on hardware.
    pub fn under(&self, x: &[f64], rate: u32, at: f64, f0: f64) -> Vec<f64> {
        let highpass = filter::highpass(4, 0.7 * f0, rate);
        self.blocks(x, rate, at, |mains| {
            let mut sections = highpass.clone();
            if f0 < NOTCH_UNDER_HZ {
                sections.extend(
                    self.lines(mains)
                        .zip(&self.harmonics)
                        .filter(|&((hz, width), &(_, db))| {
                            let partial = (hz / f0).round().max(1.0) * f0;
                            db >= NOTCH_OVER_DB
                                && hz > 0.7 * f0
                                && (hz - partial).abs() >= 30.0 * width
                        })
                        .map(|((hz, width), _)| filter::notch(hz, hz / width, rate)),
                );
            }
            sections
        })
    }

    /// Each harmonic's line at `mains`, up to [`TOP_HZ`], and its notch's width, both
    /// in Hz, in the order of [`Hum::harmonics`].
    fn lines(&self, mains: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.harmonics
            .iter()
            .map(move |&(k, _)| (f64::from(k) * mains, 0.6 + 0.02 * f64::from(k)))
            .take_while(|&(hz, _)| hz < TOP_HZ)
    }

    /// `x`, starting `at` seconds into the take, through `sections` for the mains
    /// frequency of each 2 s block, each with 2 s of run-in, the blocks overlap-added
    /// under a Hann window.
    fn blocks(
        &self,
        x: &[f64],
        rate: u32,
        at: f64,
        sections: impl Fn(f64) -> Vec<filter::Section> + Sync,
    ) -> Vec<f64> {
        let hop = detect::samples(2.0, rate);
        let window: Vec<f64> = detect::hann(2 * hop + 1)[..2 * hop].to_vec();
        let mut padded = vec![0.0; hop];
        padded.extend_from_slice(x);
        padded.resize(x.len() + 2 * hop, 0.0);
        let mut y = vec![0.0; x.len() + 2 * hop];
        let starts: Vec<usize> = (0..x.len() + hop).step_by(hop).collect();
        let run = |c: usize| {
            let chosen = sections(self.mains_at(at + c as f64 / f64::from(rate)));
            let from = c.saturating_sub(hop);
            let to = (c + 2 * hop).min(padded.len());
            (from, to, filter::run(&chosen, &padded[from..to]))
        };
        // A batch at a time, each added in the take's order, so the sum is the same
        // however many threads ran it.
        for batch in starts.chunks(crate::take::MOST_THREADS) {
            let runs = crate::take::each(batch.len(), |i| run(batch[i]));
            for (&c, (from, to, run)) in batch.iter().zip(runs) {
                let m = (2 * hop).min(y.len() - c).min(to - c);
                for i in 0..m {
                    y[c + i] += run[c - from + i] * window[i];
                }
            }
        }
        y[hop..hop + x.len()].to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::take::detect::tests::take;
    use crate::take::detect::FRAME;

    /// A take with hum on the 3rd and 5th harmonics of `mains`, which wanders 0.05 Hz.
    fn hummed(rate: u32, seconds: f64, mains: f64) -> Vec<f64> {
        let mut x = take(rate, seconds, &[(3.0, 60.0, -10.0, 5.0)], -90.0);
        let mut phase = 0.0;
        for (i, v) in x.iter_mut().enumerate() {
            let t = i as f64 / f64::from(rate);
            phase +=
                2.0 * std::f64::consts::PI * (mains + 0.05 * (t / 3.0).sin()) / f64::from(rate);
            *v += 10f64.powf(-70.0 / 20.0) * (3.0 * phase).sin();
            *v += 10f64.powf(-76.0 / 20.0) * (5.0 * phase).sin();
        }
        detect::highpassed(&x, rate)
    }

    #[test]
    fn hum_is_found_on_its_mains_and_taken_out_of_the_quiet() {
        let rate = 35_002;
        let x = hummed(rate, 12.0, 50.0);
        let env = Envelope::of(&x, rate);
        let hum = find(&x, rate, &env).unwrap();
        assert_eq!(hum.mains, 50);
        let found: Vec<u32> = hum.harmonics.iter().map(|&(k, _)| k).collect();
        assert!(found.contains(&3) && found.contains(&5), "{found:?}");
        assert!(
            hum.track.iter().all(|&(_, f)| (f - 50.0).abs() < 0.1),
            "{:?}",
            hum.track
        );

        let clean = Envelope::of(&hum.removed(&x, rate), rate);
        let quiet = detect::frames(7.0)..detect::frames(11.0);
        let mean = |e: &Envelope| e.db[quiet.clone()].iter().sum::<f64>() / quiet.len() as f64;
        assert!(
            mean(&env) - mean(&clean) > 10.0,
            "{} -> {}",
            mean(&env),
            mean(&clean)
        );
        let note = detect::frames(3.2)..detect::frames(4.5);
        for i in note {
            assert!(
                (env.db[i] - clean.db[i]).abs() < 0.5,
                "the note at {}",
                i as f64 * FRAME
            );
        }
    }

    /// Under C4, its 150 Hz line comes down with the high-pass at 183 Hz, 8 dB, and its
    /// 250 Hz line stays: a notch 12 Hz from the note's fundamental would ring on with it.
    #[test]
    fn a_stroke_loses_the_hum_under_its_note_and_keeps_a_line_by_a_partial() {
        let rate = 35_002;
        let x = hummed(rate, 12.0, 50.0);
        let hum = find(&x, rate, &Envelope::of(&x, rate)).unwrap();
        let f0 = 261.63;
        let y = hum.under(&x, rate, 0.0, f0);
        let quiet = detect::samples(8.0, rate)..detect::samples(11.0, rate);
        let line = |v: &[f64], hz: f64| {
            let (mut re, mut im) = (0.0, 0.0);
            for i in quiet.clone() {
                let angle = 2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(rate);
                re += v[i] * angle.cos();
                im += v[i] * angle.sin();
            }
            (re * re + im * im).sqrt()
        };
        let db = |hz: f64| 20.0 * (line(&y, hz) / line(&x, hz)).log10();
        assert!(db(150.0) < -7.0, "150 Hz: {} dB", db(150.0));
        assert!(db(250.0).abs() < 1.0, "250 Hz: {} dB", db(250.0));
        let note = detect::samples(3.2, rate)..detect::samples(4.5, rate);
        let rms = |v: &[f64]| (v[note.clone()].iter().map(|s| s * s).sum::<f64>()).sqrt();
        let change = 20.0 * (rms(&y) / rms(&x)).log10();
        assert!(change.abs() < 0.5, "the note changed {change} dB");
    }

    #[test]
    fn a_long_quiet_stretch_is_measured_on_its_first_ten_seconds() {
        let mut db = vec![-20.0; 100];
        db.extend(std::iter::repeat_n(-90.0, detect::frames(60.0)));
        db.extend([-20.0; 100]);
        let env = Envelope {
            width: 350,
            db,
            floor: detect::Floor::Take,
            rest: None,
        };
        assert_eq!(quietest(&env), 100..100 + detect::frames(QUIET_MOST));
        let short = Envelope {
            width: 350,
            db: [vec![-20.0; 10], vec![-90.0; 300], vec![-20.0; 10]].concat(),
            floor: detect::Floor::Take,
            rest: None,
        };
        assert_eq!(quietest(&short), 10..310);
    }

    /// Hum in a file too short to track is still of the mains it was measured on.
    #[test]
    fn hum_that_cannot_be_tracked_keeps_its_mains() {
        let rate = 35_002;
        for mains in [50, 60] {
            let mut x = take(rate, 3.5, &[], -90.0);
            for (i, v) in x.iter_mut().enumerate() {
                let t = i as f64 / f64::from(rate);
                *v += 0.001 * (2.0 * std::f64::consts::PI * f64::from(3 * mains) * t).sin();
            }
            let found = find(&x, rate, &Envelope::of(&x, rate));
            let hum = Hum::heard(&found).expect("hum");
            assert!(hum.track.is_empty(), "too short to track");
            assert_eq!(hum.mains, mains);
        }
    }

    #[test]
    fn a_take_without_hum_has_none_to_take_out() {
        let rate = 35_002;
        let x = detect::highpassed(&take(rate, 6.0, &[(3.0, 60.0, -10.0, 5.0)], -80.0), rate);
        assert_eq!(find(&x, rate, &Envelope::of(&x, rate)), Err(NoHum::None));
    }
}
