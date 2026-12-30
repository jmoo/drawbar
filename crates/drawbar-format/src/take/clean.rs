//! A stroke with the take's noise taken out: hum under and around the note, and the
//! hiss above it as the note dies. Where a take has no hum, what lies under its note
//! (a piano's hammer knock, an action's thump) is kept, but for rumble under 15 Hz, so
//! the strokes of a set keep it alike whether or not hiss was found.
//!
//! A take's noise is measured once, as [`Noise`]; each stroke is then cleaned by its
//! own pitch. The build cleans every stroke of a take this way, and Detect searches for
//! loops on the strokes as the build leaves them.

use crate::take::detect::{self, Envelope, Floor};
use crate::take::fft;
use crate::take::hum::{self, Hum};
use crate::take::sustain::STRUCK_DB;

/// The size of the hiss follow's transform, 59 ms at 35,002 Hz.
pub const HISS_N: usize = 2048;

/// A band holds the note while its power stands this far over the take's hiss, in dB.
pub const HISS_SNR_DB: f64 = 6.0;

/// Seconds of take each stroke's filters run in over before it starts.
pub const RUN_IN: f64 = 2.5;

/// The fundamental of MIDI `note` in equal temperament, in Hz: what a stroke of that
/// root is cleaned by.
pub fn f0(note: u8) -> f64 {
    440.0 * 2f64.powf((f64::from(note) - 69.0) / 12.0)
}

/// The noise of one take.
#[derive(Clone, Debug, PartialEq)]
pub struct Noise {
    pub rate: u32,
    pub hum: Option<Hum>,
    /// The take's hiss, with its hum out: the mean power in each bin of a
    /// [`HISS_N`]-point transform over its quietest stretch. None where it has no
    /// stretch that long, or that stretch is digital silence.
    pub hiss: Option<Vec<f64>>,
}

impl Noise {
    /// The noise of `mono`, a take at `rate` as [`crate::take::plan::mono`] reads it,
    /// its floor read by `floor`, as prep read it. A one-note file with no rest has no
    /// noise to read apart from its note, so none is found and it builds as recorded.
    pub fn of(mono: &[f64], rate: u32, floor: Floor) -> Noise {
        let x = detect::highpassed(mono, rate);
        let env = Envelope::read(&x, rate, floor);
        if !env.rests() {
            return Noise {
                rate,
                hum: None,
                hiss: None,
            };
        }
        let hum = hum::find(&x, rate, &env);
        let cleaned = match &hum {
            Ok(found) => found.removed(&x, rate),
            Err(_) => x,
        };
        let quiet = Envelope::read(&cleaned, rate, floor);
        Noise::measured(rate, Hum::heard(&hum), &cleaned, &quiet)
    }

    /// The noise of a take at `rate` with `hum`, whose hum `cleaned` is with all of it
    /// out, and `quiet` its envelope.
    pub fn measured(rate: u32, hum: Option<Hum>, cleaned: &[f64], quiet: &Envelope) -> Noise {
        let quietest = hum::quietest(quiet);
        let from = (quietest.start * quiet.width).min(cleaned.len());
        let to = (quietest.end * quiet.width).min(cleaned.len());
        // By level: the high-pass rings on into silence after a note.
        let silent = (quiet.db[quietest].iter()).all(|&db| db <= detect::DIGITAL_SILENCE_DB);
        let hiss = (to - from >= HISS_N && !silent).then(|| {
            let frames = Stft::new().frames(&cleaned[from..to]);
            let mut mean = vec![0.0; HISS_N / 2 + 1];
            for frame in &frames {
                for (m, &(re, im)) in mean.iter_mut().zip(frame) {
                    *m += (re * re + im * im) / frames.len() as f64;
                }
            }
            mean
        });
        Noise { rate, hum, hiss }
    }

    /// Whether any hum or hiss was found. Where none was, a stroke is cleaned of
    /// nothing: it comes through as recorded.
    pub fn found(&self) -> bool {
        self.hum.is_some() || self.hiss.is_some()
    }

    /// `frames` frames of `take`, `channels` interleaved, from frame `start`, cleaned as
    /// a stroke of fundamental `f0` Hz.
    pub fn stroke(
        &self,
        take: &[f32],
        channels: usize,
        start: usize,
        frames: usize,
        f0: f64,
    ) -> Vec<f32> {
        let from = start.saturating_sub(detect::samples(RUN_IN, self.rate));
        let window = &take[from * channels..(start + frames) * channels];
        let split: Vec<Vec<f64>> = (0..channels)
            .map(|c| {
                window
                    .iter()
                    .skip(c)
                    .step_by(channels)
                    .map(|&v| f64::from(v))
                    .collect()
            })
            .collect();
        let cleaned = self.channels(split, from, start - from, f0);
        (0..frames)
            .flat_map(|i| cleaned.iter().map(move |c| c[i] as f32))
            .collect()
    }

    /// `frames` samples of `mono` from `start`, cleaned as [`Noise::stroke`] cleans
    /// them.
    pub fn stroke_mono(&self, mono: &[f64], start: usize, frames: usize, f0: f64) -> Vec<f64> {
        let from = start.saturating_sub(detect::samples(RUN_IN, self.rate));
        let window = mono[from..start + frames].to_vec();
        self.channels(vec![window], from, start - from, f0)
            .swap_remove(0)
    }

    /// `channels`, each starting at frame `from` of the take, cleaned and with their
    /// first `skip` frames of run-in dropped.
    fn channels(
        &self,
        channels: Vec<Vec<f64>>,
        from: usize,
        skip: usize,
        f0: f64,
    ) -> Vec<Vec<f64>> {
        if !self.found() {
            return (channels.into_iter()).map(|x| x[skip..].to_vec()).collect();
        }
        let at = from as f64 / f64::from(self.rate);
        // Hiss under the note is left: the note masks it, and a high-pass at the note takes
        // the knock too. The offset and rumble the detectors do not read go either way.
        let channels: Vec<Vec<f64>> = channels
            .into_iter()
            .map(|x| match &self.hum {
                Some(hum) => hum.under(&x, self.rate, at, f0)[skip..].to_vec(),
                None => detect::highpassed(&x, self.rate)[skip..].to_vec(),
            })
            .collect();
        match &self.hiss {
            Some(hiss) => follow(channels, hiss, self.rate, f0),
            None => channels,
        }
    }
}

/// A short-time transform of [`HISS_N`] points, a quarter of them apart, under a
/// periodic Hann window. The signal is padded with half a window of zeros at each end,
/// so its first and last samples come back whole.
struct Stft {
    plan: fft::Plan,
    window: Vec<f64>,
}

impl Stft {
    const HOP: usize = HISS_N / 4;

    fn new() -> Stft {
        let window = (0..HISS_N)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / HISS_N as f64).cos())
            .collect();
        Stft {
            plan: fft::Plan::new(HISS_N),
            window,
        }
    }

    fn frames(&self, x: &[f64]) -> Vec<Vec<(f64, f64)>> {
        let mut padded = vec![0.0; HISS_N / 2];
        padded.extend_from_slice(x);
        padded.resize(padded.len() + HISS_N / 2, 0.0);
        let extra = (Self::HOP - (padded.len() - HISS_N) % Self::HOP) % Self::HOP;
        padded.resize(padded.len() + extra, 0.0);
        (0..=(padded.len() - HISS_N) / Self::HOP)
            .map(|t| {
                let span = &padded[t * Self::HOP..t * Self::HOP + HISS_N];
                let windowed: Vec<f64> =
                    span.iter().zip(&self.window).map(|(v, w)| v * w).collect();
                self.plan.forward(&windowed)
            })
            .collect()
    }

    /// The `len` samples `frames` hold, windowed again and overlap-added.
    fn samples(&self, frames: &[Vec<(f64, f64)>], len: usize) -> Vec<f64> {
        let total = (frames.len() - 1) * Self::HOP + HISS_N;
        let (mut y, mut norm) = (vec![0.0; total], vec![0.0; total]);
        for (t, frame) in frames.iter().enumerate() {
            for (i, v) in self.plan.inverse(frame).iter().enumerate() {
                y[t * Self::HOP + i] += v * self.window[i];
                norm[t * Self::HOP + i] += self.window[i] * self.window[i];
            }
        }
        (HISS_N / 2..HISS_N / 2 + len)
            .map(|i| match norm[i] > 1e-10 {
                true => y[i] / norm[i],
                false => 0.0,
            })
            .collect()
    }
}

/// The samples of `x`, one stroke's region at `rate`, its strike rises over: from the
/// start of its first frame within [`detect::RISE_DB`] of its loudest to that of its first
/// within [`STRUCK_DB`].
fn strike(x: &[f64], rate: u32) -> std::ops::Range<usize> {
    let env = Envelope::of(x, rate);
    let loudest = env.db.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let within = |db: f64| {
        let at = env.db.iter().position(|&d| d >= loudest - db);
        at.unwrap_or(0) * env.width
    };
    within(detect::RISE_DB)..within(STRUCK_DB)
}

/// `channels` through a low-pass that follows the note's own top end down as it dies, so
/// the hiss above it goes with it, with `hiss` the take's as [`Noise::hiss`] holds it.
///
/// Per 1/6 octave from 500 Hz, the note is there while its power, on the channels' mean
/// and smoothed over 30 ms, stands [`HISS_SNR_DB`] over the hiss in that band. The
/// cutoff is the top of the highest band where it is, never rising again from 50 ms
/// after the [`strike`] so it keeps all its treble, gliding down over 50 ms, never under
/// 1.5 × `f0`, and rolling off at 24 dB an octave. Nothing is removed where the note is
/// above the hiss. Treble boost and Dyno had made that hiss very loud. Confirmed on
/// hardware for strokes struck at their region's start; a later strike is not confirmed
/// on hardware.
fn follow(channels: Vec<Vec<f64>>, hiss: &[f64], rate: u32, f0: f64) -> Vec<Vec<f64>> {
    let len = channels[0].len();
    let padded: Vec<Vec<f64>> = channels
        .into_iter()
        .map(|mut x| {
            x.resize(len.max(4 * HISS_N), 0.0);
            x
        })
        .collect();
    let stft = Stft::new();
    let mono: Vec<f64> = (0..padded[0].len())
        .map(|i| padded.iter().map(|x| x[i]).sum::<f64>() / padded.len() as f64)
        .collect();
    let spectra = stft.frames(&mono);
    let frames = spectra.len();
    let hz = |bin: usize| bin as f64 * f64::from(rate) / HISS_N as f64;
    let hop = Stft::HOP as f64;
    let smooth = ((0.03 * f64::from(rate) / hop) as usize).max(1);

    let mut top = vec![1.5 * f0; frames];
    let edges: Vec<f64> = (0..60)
        .map(|i| 500.0 * 2f64.powf(f64::from(i) / 6.0))
        .take_while(|&f| f < f64::from(rate) / 2.0)
        .collect();
    for pair in edges.windows(2) {
        let (lo, hi) = (pair[0], pair[1]);
        let bins: Vec<usize> = (0..=HISS_N / 2)
            .filter(|&b| hz(b) >= lo && hz(b) < hi)
            .collect();
        if bins.is_empty() {
            continue;
        }
        let floor: f64 = bins.iter().map(|&b| hiss[b]).sum();
        let power: Vec<f64> = spectra
            .iter()
            .map(|frame| {
                bins.iter()
                    .map(|&b| frame[b].0 * frame[b].0 + frame[b].1 * frame[b].1)
                    .sum()
            })
            .collect();
        let lead = (smooth - 1) / 2;
        for (t, top) in top.iter_mut().enumerate() {
            let sum: f64 = (0..smooth)
                .filter_map(|j| (t + lead).checked_sub(j))
                .filter_map(|i| power.get(i))
                .sum();
            if 10.0 * (sum / smooth as f64 / floor + 1e-30).log10() > HISS_SNR_DB {
                *top = top.max(hi);
            }
        }
    }
    let struck = strike(&mono, rate);
    let settle = (((struck.end as f64 + 0.05 * f64::from(rate)) / hop) as usize).min(frames);
    let from = (struck.start / Stft::HOP).min(settle);
    let mut lowest = (top[from..settle].iter().copied())
        .reduce(f64::max)
        .unwrap_or(f64::INFINITY);
    for t in top.iter_mut().skip(settle) {
        lowest = lowest.min(*t);
        *t = lowest;
    }
    let glide = (hop / (0.05 * f64::from(rate))).min(1.0);
    let mut cutoff: Vec<f64> = top.iter().map(|t| t.ln()).collect();
    for t in settle + 1..frames {
        cutoff[t] = cutoff[t - 1] + (cutoff[t] - cutoff[t - 1]) * glide;
    }

    padded
        .iter()
        .map(|x| {
            let mut spectra = stft.frames(x);
            for (frame, ln_fc) in spectra.iter_mut().zip(&cutoff) {
                let fc = ln_fc.exp();
                for (b, bin) in frame.iter_mut().enumerate() {
                    let gain = 1.0 / (1.0 + (hz(b) / fc).powi(8)).sqrt();
                    *bin = (bin.0 * gain, bin.1 * gain);
                }
            }
            stft.samples(&spectra, len)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// White noise at `db` under full scale, the same each run.
    fn hiss(len: usize, db: f64) -> Vec<f64> {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let scale = 10f64.powf(db / 20.0) * 3f64.sqrt();
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state as f64 / u64::MAX as f64 * 2.0 - 1.0) * scale
            })
            .collect()
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn the_short_time_transform_gives_back_the_samples() {
        let x = hiss(10_000, -20.0);
        let stft = Stft::new();
        let back = stft.samples(&stft.frames(&x), x.len());
        for (i, (a, b)) in x.iter().zip(&back).enumerate() {
            assert!((a - b).abs() < 1e-9, "sample {i}");
        }
    }

    /// A note held for most of a one-note file is not its noise: read as a take's floor
    /// reads it, the hiss would be the note itself, and cleaning would take its partials.
    #[test]
    fn a_held_one_note_file_s_noise_is_read_on_its_rest() {
        let rate = 35_002;
        let held = rate as usize * 112 / 10;
        let rest = hiss(rate as usize * 6 / 10, -70.0);
        let x: Vec<f64> = (0..held)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                (1..=6)
                    .map(|k| (2.0 * PI * 261.6 * f64::from(k) * t).sin() * 0.2 / f64::from(k))
                    .sum::<f64>()
            })
            .chain(rest)
            .collect();
        let power = |floor: Floor| -> f64 {
            let hiss = Noise::of(&x, rate, floor).hiss.expect("a quiet stretch");
            10.0 * hiss.iter().sum::<f64>().log10()
        };
        let (one_note, take) = (power(Floor::OneNote), power(Floor::Take));
        assert!(
            take - one_note > 40.0,
            "one-note {one_note:.1} dB, take {take:.1} dB"
        );
    }

    /// A one-note file held to its end has no rest to read its noise on: none is found,
    /// and cleaning leaves it exactly as it was, its fundamental and what lies under it
    /// too.
    #[test]
    fn a_one_note_file_with_no_rest_comes_through_cleaning_unchanged() {
        let rate = 35_002;
        let f0 = 261.6;
        let partial =
            |k: u32, t: f64| (2.0 * PI * f0 * f64::from(k) * t).sin() * 0.2 / f64::from(k);
        let noise = hiss(rate as usize * 3, -80.0);
        let x: Vec<f64> = (noise.iter().enumerate())
            .map(|(i, n)| {
                let t = i as f64 / f64::from(rate);
                (1..=6).map(|k| partial(k, t)).sum::<f64>() + n
            })
            .collect();
        let noise = Noise::of(&x, rate, Floor::OneNote);
        assert!(!noise.found(), "no noise found");
        let cleaned = noise.stroke_mono(&x, 0, x.len(), f0);
        assert_eq!(cleaned, x, "nothing filtered");
        assert_eq!(
            noise.stroke_mono(&x, rate as usize, 100, f0),
            x[rate as usize..][..100]
        );
    }

    /// A take with hiss and no hum keeps what lies under its note: a knock at half the
    /// fundamental comes through the strike as recorded.
    #[test]
    fn a_take_with_hiss_and_no_hum_keeps_the_knock_under_its_note() {
        let rate = 35_002;
        let f0 = 1046.5;
        let floor = hiss(rate as usize * 2, -90.0);
        let noise = Noise::measured(rate, None, &floor, &Envelope::of(&floor, rate));
        assert!(noise.found() && noise.hum.is_none());
        let len = rate as usize;
        let x: Vec<f64> = (0..len)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                let knock = (2.0 * PI * 0.5 * f0 * t).sin() * 0.2 * (-t / 0.02).exp();
                let note = (2.0 * PI * f0 * t).sin() * 0.3 * (-t / 0.5).exp();
                knock + note
            })
            .collect();
        let y = noise.stroke_mono(&x, 0, len, f0);
        let under = |v: &[f64]| {
            v[..rate as usize / 20]
                .iter()
                .enumerate()
                .map(|(i, s)| s * (2.0 * PI * 0.5 * f0 * i as f64 / f64::from(rate)).sin())
                .sum::<f64>()
        };
        let kept = under(&y) / under(&x);
        assert!(
            (kept - 1.0).abs() < 0.02,
            "the knock under the note: {kept}"
        );
    }

    /// The offset and rumble the detectors do not read are not the note's: a take with
    /// hiss and no hum loses them, or a dying note would never be heard to end.
    #[test]
    fn a_take_with_hiss_and_no_hum_loses_its_offset() {
        let rate = 35_002;
        let floor = hiss(rate as usize * 2, -80.0);
        let noise = Noise::measured(rate, None, &floor, &Envelope::of(&floor, rate));
        let x: Vec<f64> = (hiss(rate as usize * 4, -80.0).iter().enumerate())
            .map(|(i, n)| {
                let t = i as f64 / f64::from(rate);
                n + 0.01 + (2.0 * PI * 261.6 * t).sin() * 0.3 * 10f64.powf(-t)
            })
            .collect();
        let from = rate as usize * 3;
        let y = noise.stroke_mono(&x, from, rate as usize / 2, 261.6);
        let mean = y.iter().sum::<f64>() / y.len() as f64;
        assert!(mean.abs() < 1e-4, "{mean}");
    }

    /// Hum heard in a file too short to track its frequency is still taken out under the
    /// note.
    #[test]
    fn a_short_file_with_hum_loses_it_under_its_note() {
        let rate = 35_002;
        let f0 = 523.25;
        let hum =
            |t: f64| (2.0 * PI * 50.0 * t).sin() * 0.002 + (2.0 * PI * 150.0 * t).sin() * 0.002;
        let x: Vec<f64> = (hiss(rate as usize * 7 / 2, -90.0).iter().enumerate())
            .map(|(i, n)| {
                let t = i as f64 / f64::from(rate);
                let note = f64::from(u8::from(t < 2.0)) * 0.3 * 10f64.powf(-t);
                n + hum(t) + note * (2.0 * PI * f0 * t).sin()
            })
            .collect();
        let noise = Noise::of(&x, rate, Floor::OneNote);
        let from = rate as usize * 5 / 2;
        let y = noise.stroke_mono(&x, from, rate as usize / 2, f0);
        let under = 20.0 * (rms(&y) / rms(&x[from..][..y.len()])).log10();
        assert!(under < -20.0, "{under:.1} dB of the hum left");
    }

    /// Hum with an even harmonic, 50 and 100 Hz, puts every other 10 ms frame 2 dB over
    /// the one before it. Seconds of it after a one-note file's note has died are still a
    /// rest: the hum is heard, and it and the knock under the note go.
    #[test]
    fn a_one_note_file_resting_on_uneven_hum_loses_the_hum_and_the_knock() {
        let rate = 35_002;
        let f0 = 1046.5;
        let sine = |hz: f64, t: f64| (2.0 * PI * hz * t).sin();
        let x: Vec<f64> = (hiss(rate as usize * 8, -75.0).iter().enumerate())
            .map(|(i, n)| {
                let t = i as f64 / f64::from(rate);
                let note = 0.3 * 10f64.powf(-25.0 * t / 20.0) * sine(f0, t);
                let knock = 0.1 * (-t / 0.05).exp() * sine(0.5 * f0, t);
                let hum: f64 = [1.0, 2.0, 3.0, 5.0]
                    .iter()
                    .map(|k| 0.001 / k * sine(50.0 * k, t))
                    .sum();
                n + note + knock + hum
            })
            .collect();
        let env = Envelope::read(&detect::highpassed(&x, rate), rate, Floor::OneNote);
        assert!(env.rests(), "the hum after the note is its rest");
        let noise = Noise::of(&x, rate, Floor::OneNote);
        assert_eq!(noise.hum.as_ref().map(|hum| hum.mains), Some(50));
        assert!(noise.hiss.is_some());
        let y = noise.stroke_mono(&x, 0, x.len(), f0);
        let level = |v: &[f64], hz: f64, from: f64, to: f64| {
            let (mut re, mut im) = (0.0, 0.0);
            let span = detect::samples(from, rate)..detect::samples(to, rate);
            for (i, s) in v[span].iter().enumerate() {
                let angle = 2.0 * PI * hz * i as f64 / f64::from(rate);
                re += s * angle.cos();
                im += s * angle.sin();
            }
            (re * re + im * im).sqrt()
        };
        let change = |hz: f64, from: f64, to: f64| {
            20.0 * (level(&y, hz, from, to) / level(&x, hz, from, to)).log10()
        };
        let (hum, knock) = (change(50.0, 5.0, 6.0), change(0.5 * f0, 0.0, 0.05));
        assert!(hum < -40.0, "50 Hz changed {hum:.1} dB");
        assert!(knock < -8.0, "the knock changed {knock:.1} dB");
    }

    /// Digital silence is no hiss to take out.
    #[test]
    fn a_take_whose_quiet_is_digital_silence_has_no_hiss() {
        let rate = 35_002;
        for before in [1.0, 0.2] {
            let x: Vec<f64> = (0..rate as usize * 6)
                .map(|i| {
                    let t = i as f64 / f64::from(rate) - before;
                    f64::from(u8::from((0.0..2.0).contains(&t)))
                        * (2.0 * PI * 261.6 * t).sin()
                        * 0.3
                        * 10f64.powf(-t)
                })
                .collect();
            let noise = Noise::of(&x, rate, Floor::Take);
            assert!(!noise.found(), "silence {before} s before and on after");
        }
    }

    /// Where the note stands over the hiss nothing changes; once it has died, the hiss
    /// above it goes, and the note under the cutoff stays.
    #[test]
    fn the_hiss_above_a_dying_note_goes_with_it() {
        let rate = 35_002;
        let f0 = 220.0;
        let floor = hiss(rate as usize * 2, -70.0);
        let noise = Noise::measured(rate, None, &floor, &Envelope::of(&floor, rate));
        let len = rate as usize * 3;
        let noisy = hiss(len, -70.0);
        let x: Vec<f64> = (0..len)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                let partials: f64 = (1..=12)
                    .map(|k| (2.0 * PI * f0 * f64::from(k) * t).sin() * 0.3 / f64::from(k))
                    .sum();
                partials * 10f64.powf(-15.0 * t / 20.0) * f64::from(u8::from(t >= 0.005)) + noisy[i]
            })
            .collect();
        let y = follow(vec![x.clone()], noise.hiss.as_ref().unwrap(), rate, f0).swap_remove(0);
        let highs = |v: &[f64]| {
            let plan = fft::Plan::new(1 << 15);
            let spec = plan.magnitudes(&v[..1 << 15]);
            let from = (8_000.0 / f64::from(rate) * f64::from(1 << 15)) as usize;
            rms(&spec[from..])
        };
        let tail = rate as usize * 2..len;
        assert!(
            20.0 * (highs(&y[tail.clone()]) / highs(&x[tail.clone()])).log10() < -20.0,
            "the hiss over 8 kHz in the tail"
        );
        let strike = 200..2_000;
        let change = 20.0 * (rms(&y[strike.clone()]) / rms(&x[strike])).log10();
        assert!(change.abs() < 0.2, "the strike changed {change} dB");
        let fundamental = |v: &[f64]| {
            v.iter()
                .enumerate()
                .map(|(i, s)| s * (2.0 * PI * f0 * i as f64 / f64::from(rate)).sin())
                .sum::<f64>()
        };
        let kept = fundamental(&y[tail.clone()]) / fundamental(&x[tail]);
        assert!(
            (kept - 1.0).abs() < 0.05,
            "the fundamental in the tail: {kept}"
        );
    }

    /// However long a region runs before its strike, in silence or in hiss, the note
    /// keeps its partials, and the hiss before it is still taken out.
    #[test]
    fn a_note_struck_late_in_its_region_keeps_its_partials() {
        let rate = 35_002;
        let f0 = 130.8;
        let floor = hiss(rate as usize * 2, -80.0);
        let noise = Noise::measured(rate, None, &floor, &Envelope::of(&floor, rate));
        let noisy = hiss(rate as usize * 3, -80.0);
        let region = |lead: usize, before: f64| -> Vec<f64> {
            (noisy.iter().enumerate())
                .map(|(i, n)| match i.checked_sub(lead) {
                    None => n * before,
                    Some(i) => {
                        let t = i as f64 / f64::from(rate);
                        let partials: f64 = (1..=8)
                            .map(|k| (2.0 * PI * f0 * f64::from(k) * t).sin() / f64::from(k))
                            .sum();
                        n + 0.25 * partials * 10f64.powf(-13.0 * t / 20.0)
                    }
                })
                .collect()
        };
        let partials = |x: &[f64], lead: usize| -> Vec<f64> {
            let span = &x[lead + detect::samples(0.1, rate)..][..rate as usize];
            (1..=8)
                .map(|k| {
                    let (re, im) = (span.iter().zip(detect::hann(span.len())).enumerate()).fold(
                        (0.0, 0.0),
                        |(re, im), (i, (v, w))| {
                            let turn = 2.0 * PI * f0 * f64::from(k) * i as f64 / f64::from(rate);
                            (re + v * w * turn.cos(), im + v * w * turn.sin())
                        },
                    );
                    20.0 * f64::hypot(re, im).log10()
                })
                .collect()
        };
        let at_once = partials(&noise.stroke_mono(&region(0, 1.0), 0, noisy.len(), f0), 0);
        for ms in [0, 20, 50, 70, 100, 300] {
            for (before, said) in [(0.0, "silence"), (1.0, "hiss")] {
                let lead = rate as usize * ms / 1000;
                let x = region(lead, before);
                let y = noise.stroke_mono(&x, 0, x.len(), f0);
                let change: Vec<f64> = (partials(&y, lead).iter().zip(&at_once))
                    .map(|(late, at_once)| late - at_once)
                    .collect();
                assert!(
                    change.iter().all(|db| db.abs() < 1.0),
                    "{ms} ms of {said} changed partials 1 to 8 by {change:.1?} dB"
                );
                let clear = lead.saturating_sub(HISS_N);
                if before > 0.0 && clear > 0 {
                    let left = 20.0 * (rms(&y[..clear]) / rms(&x[..clear])).log10();
                    assert!(
                        left < -10.0,
                        "{left:.1} dB of the hiss left before the strike"
                    );
                }
            }
        }
    }

    /// Neither a thump in the pause before a note nor the offset a file starts with is
    /// taken for the strike.
    #[test]
    fn a_thump_or_an_offset_before_a_note_costs_it_no_treble() {
        let rate = 35_002;
        let f0 = 130.8;
        let floor = hiss(rate as usize * 2, -80.0);
        let noise = Noise::measured(rate, None, &floor, &Envelope::of(&floor, rate));
        let fifth = |x: &[f64]| {
            let span = &x[rate as usize / 2..][..rate as usize];
            let (re, im) = (span.iter().zip(detect::hann(span.len())).enumerate()).fold(
                (0.0, 0.0),
                |(re, im), (i, (v, w))| {
                    let turn = 2.0 * PI * f0 * 5.0 * i as f64 / f64::from(rate);
                    (re + v * w * turn.cos(), im + v * w * turn.sin())
                },
            );
            20.0 * f64::hypot(re, im).log10()
        };
        // The peak of a 100 Hz thump 200 ms before the note, the offset, and the note's.
        for (thump, offset, note) in [(0.08, 0.0, 0.25), (0.16, 0.0, 0.25), (0.0, 0.00316, 0.01)] {
            let x: Vec<f64> = (hiss(rate as usize * 2, -80.0).iter().enumerate())
                .map(|(i, n)| {
                    let t = i as f64 / f64::from(rate);
                    let after = |from: f64, x: f64| f64::from(u8::from(t >= from)) * x;
                    let partials: f64 = (1..=8)
                        .map(|k| (2.0 * PI * f0 * f64::from(k) * (t - 0.3)).sin() / f64::from(k))
                        .sum();
                    let knock = (2.0 * PI * 100.0 * (t - 0.1)).sin() * (-(t - 0.1) / 0.03).exp();
                    n + offset
                        + after(0.1, thump * knock)
                        + after(0.3, note * partials * 10f64.powf(-13.0 * (t - 0.3) / 20.0))
                })
                .collect();
            let change = fifth(&noise.stroke_mono(&x, 0, x.len(), f0)) - fifth(&x);
            assert!(
                change.abs() < 1.0,
                "a thump of {thump} and an offset of {offset} changed partial 5 by {change:.1} dB"
            );
        }
    }

    /// How far cleaning brings the hiss over 3 kHz down, in dB, in each of the 4 seconds
    /// of a tone of eight partials with the amplitude `level` gives at each time.
    fn hiss_change(level: impl Fn(f64) -> f64) -> Vec<f64> {
        let rate = 35_002;
        let f0 = 130.8;
        let floor = hiss(rate as usize * 2, -80.0);
        let noise = Noise::measured(rate, None, &floor, &Envelope::of(&floor, rate));
        let x: Vec<f64> = (hiss(rate as usize * 4, -80.0).iter().enumerate())
            .map(|(i, n)| {
                let t = i as f64 / f64::from(rate);
                let partials: f64 = (1..=8)
                    .map(|k| (2.0 * PI * f0 * f64::from(k) * t).sin() / f64::from(k))
                    .sum();
                n + level(t) * partials
            })
            .collect();
        let y = noise.stroke_mono(&x, 0, x.len(), f0);
        let plan = fft::Plan::new(1 << 15);
        let highs = |second: &[f64]| {
            let spec = detect::spectrum(&second[..1 << 15], &plan);
            rms(&spec[(3_000 << 15) / rate as usize..])
        };
        (x.chunks(rate as usize).zip(y.chunks(rate as usize)))
            .map(|(x, y)| 20.0 * (highs(y) / highs(x)).log10())
            .collect()
    }

    /// The cutoff may still rise while a note swells, which leaves a little more hiss
    /// until its peak, here at 1.5 s, than after.
    #[test]
    fn a_swelling_note_keeps_a_little_more_hiss_until_its_peak() {
        let change = hiss_change(|t| {
            0.25 * (t / 1.5).min(1.0) * 10f64.powf(-13.0 * (t - 1.5).max(0.0) / 20.0)
        });
        assert!(
            change[..2].iter().all(|&db| db < -44.0) && change[2..].iter().all(|&db| db < -48.0),
            "the hiss by second changed {change:.1?} dB"
        );
    }

    /// A tremulant's loudest swing can be its last: its strike is still its start, and
    /// its hiss is held down from there.
    #[test]
    fn a_tremulant_loudest_at_its_end_keeps_no_more_hiss() {
        let change =
            hiss_change(|t| 0.1 * 10f64.powf(((2.0 * PI * 5.0 * t).sin() + 0.2 * t) / 20.0));
        assert!(
            change.iter().all(|&db| db < -48.0),
            "the hiss by second changed {change:.1?} dB"
        );
    }
}
