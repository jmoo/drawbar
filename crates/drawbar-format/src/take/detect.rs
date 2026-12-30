//! Finding the hits in a take: where each starts, how loud it is, its pitch and its
//! key-up.
//!
//! Everything runs on the take as recorded, after a 15 Hz high-pass, in 10 ms frames
//! of its level. A take is mono here; a stereo one is detected on its channels' mean.

use crate::take::{fft, filter};

/// Seconds per envelope frame.
pub const FRAME: f64 = 0.010;

/// An onset is a rise of this many decibels over the lowest frame of the
/// [`LOOKBACK`] before it.
pub const RISE_DB: f64 = 15.0;
pub const LOOKBACK: f64 = 0.15;

/// Seconds within which two onsets are one hit, the louder.
pub const MIN_GAP: f64 = 1.0;

/// A key-up is a fall of at least this many decibels over [`KEYUP_SPAN`] seconds.
pub const KEYUP_DROP_DB: f64 = 10.0;
pub const KEYUP_SPAN: f64 = 0.2;
/// How far under where it began a key-up in a note recorded alone stays, in dB, and for
/// how long after its fall, in seconds.
pub const KEYUP_STAYS_DOWN_DB: f64 = 6.0;
pub const KEYUP_HELD_DOWN: f64 = 0.5;
/// How far over the floor a key-up in a note recorded alone starts, in dB: a high note
/// that has all but died needs no release.
pub const KEYUP_ALONE_OVER_DB: f64 = 20.0;
/// How far a key-up in a note recorded alone falls over [`KEYUP_SPAN`] at least, in dB, or
/// in proportion over what is left of a file that ends sooner. A piano's fast first decay
/// and a fade a sample set ends its notes with fell 14 dB at most there, and dampers in
/// sample sets 23 dB or more. Measured on sample sets; not confirmed on hardware.
pub const KEYUP_ALONE_DROP_DB: f64 = 20.0;
/// How far under the file's loudest a key-up in a note recorded alone starts at most, in
/// dB. A sample set's closing fade started 48 dB or more under it, and dampers in sample
/// sets 35 to 38 dB. Measured on sample sets; not confirmed on hardware.
pub const KEYUP_ALONE_UNDER_DB: f64 = 45.0;
/// How soon after its fall a note recorded alone comes within [`KEYUP_ALONE_OVER_DB`] of
/// the floor, in seconds, or would at the rate it falls where the file stops sooner. A
/// piano's fast first decay rang on for seconds after, and dampers in sample sets left the
/// note within one. Measured on sample sets; not confirmed on hardware.
pub const KEYUP_ALONE_ENDS: f64 = 1.5;

/// The key-up starts where the level leaves the note's slow decay by this much.
pub const KEYUP_LEAVE_DB: f64 = 3.0;

/// Frames of `seconds`, truncated.
pub(crate) fn frames(seconds: f64) -> usize {
    (seconds / FRAME) as usize
}

/// Samples of `seconds` at `rate`, truncated.
pub(crate) fn samples(seconds: f64, rate: u32) -> usize {
    (seconds * f64::from(rate)) as usize
}

/// The level of a silent frame, in dB under full scale: [`Envelope::of`] adds 1e-9 to
/// each frame's RMS.
pub const SILENT_DB: f64 = -180.0;

/// The level of a take in [`FRAME`]s: each frame's RMS, in dB under full scale.
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope {
    /// Samples per frame.
    pub width: usize,
    pub db: Vec<f64>,
    /// How its noise floor is read.
    pub floor: Floor,
    /// A one-note file's rest, as [`Envelope::read`] found it; none for a take, whose
    /// floor is read on all its frames. [`Envelope::read`] finds it; outside this crate,
    /// [`Envelope::rest`] reads it.
    pub(crate) rest: Option<std::ops::Range<usize>>,
}

/// How an [`Envelope`]'s noise floor is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Floor {
    /// The level 10% of its frames are under: a take of many notes rests between
    /// them for far more than that.
    #[default]
    Take,
    /// The median level of its rest, the quietest [`QUIETEST`] seconds after its note
    /// has died that stay level: a one-note file holds its note for most of its length
    /// and may rest only after the key-up. One with no rest has no floor to read, and
    /// its quietest frame stands in.
    OneNote,
}

/// Seconds of a one-note file's rest its floor is read on, and the least rest it has a
/// floor read on at all.
pub const QUIETEST: f64 = 0.5;

/// A frame under this is digital silence, under the rounding noise of a 24-bit sample,
/// in dB under full scale: a tail faded to nothing is no rest to read noise on.
pub const DIGITAL_SILENCE_DB: f64 = -150.0;

/// A one-note file rests over [`QUIETEST`] seconds whose halves' median levels differ by
/// no more than this, in dB: level, where a note still dying 6 dB a second falls 1.5 dB
/// between them. Chosen, not measured.
pub const LEVEL_DB: f64 = 1.0;

/// A one-note file's rest lies at least this far under its loudest frame, in dB, so its
/// note has died: a held note is as level as a rest. A file of noise alone is as level
/// as a held note, so it has no rest either, and is taken for one. Chosen, not measured.
pub const FALL_DB: f64 = 10.0;

/// No half of [`QUIETEST`] seconds after a one-note file's rest lies this far under it,
/// in dB: a level stretch the note still falls from, a plateau of its release, is not
/// its rest. Chosen, not measured.
pub const LATER_FALL_DB: f64 = 6.0;

/// The least share of a rest's frames that are not digital silence: a tail faded or
/// padded to nothing is no rest to read noise on.
const HEARD_SHARE: f64 = 0.9;

/// The harmonics of its note a one-note file's rest is searched for, and how far, in
/// dB, one stands over the bands beside it to be heard: a slow tail cut before it dies
/// into hiss is as level as a rest, but still sounds its note, and hiss has no pitch.
/// Most of the harmonics under the Nyquist must stand so for the note to be heard,
/// which mains hum on one of them does not make. Chosen, not measured.
pub const REST_HARMONICS: u32 = 4;
pub const TONE_DB: f64 = 6.0;

impl Envelope {
    /// The envelope of `x`, a take at `rate` as [`highpassed`] returns it, its floor read
    /// by `floor`. A one-note file's rest is found here: the quietest [`QUIETEST`]
    /// seconds after its loudest frame whose two halves' medians lie within
    /// [`LEVEL_DB`] of each other, [`FALL_DB`] or more under the loudest frame, mostly
    /// not digital silence, with nothing after it falling [`LATER_FALL_DB`] further, and
    /// holding none of the pitch of its loudest moment, as [`REST_HARMONICS`] says.
    pub fn read(x: &[f64], rate: u32, floor: Floor) -> Envelope {
        let env = Envelope::of(x, rate);
        if floor == Floor::Take {
            return env;
        }
        let loudest = (env.db.iter().enumerate())
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(0, |(at, _)| at * env.width);
        let body = &x[(loudest + samples(0.05, rate)).min(x.len())
            ..(loudest + samples(0.55, rate)).min(x.len())];
        let note = pitch(body, rate, 5_000.0);
        let samples_of = |frames: &std::ops::Range<usize>| {
            &x[(frames.start * env.width).min(x.len())..(frames.end * env.width).min(x.len())]
        };
        // The windows are all as long, so one plan serves them.
        let mut plan: Option<fft::Plan> = None;
        let rest = (env.rests_by_level().into_iter()).find(|window| {
            note.is_none_or(|note| {
                let x = samples_of(window);
                let n = x.len().next_power_of_two().max(1 << 15);
                if plan.as_ref().is_none_or(|plan| plan.size() != n) {
                    plan = Some(fft::Plan::new(n));
                }
                !sounds(x, rate, note, plan.as_ref().expect("made above"))
            })
        });
        Envelope { floor, rest, ..env }
    }

    pub fn of(x: &[f64], rate: u32) -> Envelope {
        let width = samples(FRAME, rate).max(1);
        let db = x
            .chunks_exact(width)
            .map(|frame| {
                let power = frame.iter().map(|v| v * v).sum::<f64>() / width as f64;
                20.0 * (power.sqrt() + 1e-9).log10()
            })
            .collect();
        Envelope {
            width,
            db,
            floor: Floor::Take,
            rest: None,
        }
    }

    /// The noise floor, read as [`Envelope::floor`] says, or a silent frame's for a take
    /// shorter than one frame.
    pub fn floor(&self) -> f64 {
        if self.db.is_empty() {
            return SILENT_DB;
        }
        match self.floor {
            Floor::Take => percentile(&self.db, 10.0),
            Floor::OneNote => match &self.rest {
                Some(rest) => median(&self.heard(rest.clone())),
                None => self.quietest_heard().unwrap_or(SILENT_DB),
            },
        }
    }

    /// A one-note file's rest, in frames, as [`Envelope::read`] found it; none for a
    /// take, or for a file with no rest.
    pub fn rest(&self) -> Option<std::ops::Range<usize>> {
        self.rest.clone()
    }

    /// Whether its floor is read on a rest: a take's always is, and a one-note file's
    /// where it rests at least [`QUIETEST`] seconds.
    pub fn rests(&self) -> bool {
        self.floor == Floor::Take || self.rest.is_some()
    }

    /// The level of its quietest frame that is not digital silence.
    fn quietest_heard(&self) -> Option<f64> {
        self.db
            .iter()
            .copied()
            .filter(|&d| d > DIGITAL_SILENCE_DB)
            .reduce(f64::min)
    }

    /// The levels of the frames over `frames` that are not digital silence.
    fn heard(&self, frames: std::ops::Range<usize>) -> Vec<f64> {
        (self.db[frames].iter().copied())
            .filter(|&d| d > DIGITAL_SILENCE_DB)
            .collect()
    }

    /// The levels of each two neighboring frames of `frames` together, but for those
    /// with digital silence. A frame is half a cycle of 50 Hz, whose even harmonics put
    /// every other frame of a steady hum over the one before: two together are level.
    fn heard_in_pairs(&self, frames: std::ops::Range<usize>) -> Vec<f64> {
        (self.db[frames].windows(2))
            .filter(|pair| pair.iter().all(|&d| d > DIGITAL_SILENCE_DB))
            .map(|pair| {
                let power = |d: f64| 10f64.powf(d / 10.0);
                10.0 * ((power(pair[0]) + power(pair[1])) / 2.0).log10()
            })
            .collect()
    }

    /// The stretches its rest may be by level, quietest first, by the rule
    /// [`Envelope::read`] states. Medians, so a fade, a click or the filter's
    /// ringing into zero padding moves none of it.
    fn rests_by_level(&self) -> Vec<std::ops::Range<usize>> {
        let span = frames(QUIETEST).max(2);
        let (loudest_at, loudest) =
            (self.db.iter().copied().enumerate()).fold((0, f64::NEG_INFINITY), |most, (i, d)| {
                match d > most.1 {
                    true => (i, d),
                    false => most,
                }
            });
        let step = (span / 5).max(1);
        // The median of each half span from each step after the loudest frame, so how far
        // the file falls after a window is read once.
        let halves: Vec<(usize, f64)> = (loudest_at..self.db.len().saturating_sub(span / 2))
            .step_by(step)
            .filter_map(|at| {
                let heard = self.heard_in_pairs(at..at + span / 2);
                (!heard.is_empty()).then(|| (at, median(&heard)))
            })
            .collect();
        let falls_after = |window: &std::ops::Range<usize>, level: f64| {
            (halves.iter()).any(|&(at, half)| at >= window.end && half < level - LATER_FALL_DB)
        };
        let mut level_ones: Vec<(f64, std::ops::Range<usize>)> = Vec::new();
        let mut from = loudest_at;
        while from + span <= self.db.len() {
            let window = from..from + span;
            from += step;
            let heard = self.heard(window.clone());
            let (first, second) = (
                self.heard_in_pairs(window.start..window.start + span / 2),
                self.heard_in_pairs(window.start + span / 2..window.end),
            );
            if (heard.len() as f64) < HEARD_SHARE * span as f64
                || first.is_empty()
                || second.is_empty()
            {
                continue;
            }
            let level = median(&heard);
            let paired = median(&self.heard_in_pairs(window.clone()));
            let flat = (median(&first) - median(&second)).abs() <= LEVEL_DB;
            if flat && level <= loudest - FALL_DB && !falls_after(&window, paired) {
                level_ones.push((level, window));
            }
        }
        // Stable, so of two as quiet the earlier comes first.
        level_ones.sort_by(|a, b| a.0.total_cmp(&b.0));
        level_ones.into_iter().map(|(_, window)| window).collect()
    }
}

/// Whether `x`, a stretch of a take at `rate`, still sounds the note `midi`: most of
/// its first [`REST_HARMONICS`] harmonics under the Nyquist peak [`TONE_DB`] over the
/// loudest of the bands either side of them, each as wide as the band the harmonic is
/// searched in: the 1.5% [`pitch`] searches, and never narrower than the window's main
/// lobe, which spreads a low note's harmonic over more than 1.5% of it.
///
/// # Panics
///
/// If `plan` is shorter than `x`.
fn sounds(x: &[f64], rate: u32, midi: f64, plan: &fft::Plan) -> bool {
    let n = plan.size();
    assert!(x.len() <= n, "a plan as long as the stretch");
    let spec = spectrum(x, plan);
    let df = f64::from(rate) / n as f64;
    // A Hann window's main lobe reaches two bins of its own length either side.
    let lobe = 2.0 * f64::from(rate) / x.len().max(1) as f64;
    let peak = |from: f64, to: f64| {
        let (from, to) = (
            (from / df) as usize,
            ((to / df) as usize).min(spec.len() - 1),
        );
        spec[from.min(to)..=to].iter().copied().fold(0.0, f64::max)
    };
    let f0 = 440.0 * 2f64.powf((midi - 69.0) / 12.0);
    let top = (f64::from(rate) / 2.0 / 1.05).min(5_000.0);
    let harmonics: Vec<f64> = (1..=REST_HARMONICS)
        .map(|h| f64::from(h) * f0)
        .filter(|&g| g * 1.045 <= top)
        .collect();
    let over = 10f64.powf(TONE_DB / 20.0);
    let standing = (harmonics.iter())
        .filter(|&&g| {
            let half = (g * 0.015).max(lobe).max(2.0 * df);
            let beside = peak(g - 3.0 * half, g - half).max(peak(g + half, g + 3.0 * half));
            peak(g - half, g + half) > over * beside
        })
        .count();
    2 * standing > harmonics.len()
}

/// The `p`th percentile of `values`, interpolated between the nearest two.
///
/// # Panics
///
/// If `values` is empty.
pub fn percentile(values: &[f64], p: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = p / 100.0 * (sorted.len() - 1) as f64;
    let below = at.floor() as usize;
    let above = (below + 1).min(sorted.len() - 1);
    sorted[below] + (sorted[above] - sorted[below]) * (at - below as f64)
}

pub(crate) fn median(values: &[f64]) -> f64 {
    percentile(values, 50.0)
}

/// `x` with the rumble and offset under 15 Hz taken out, as the detectors read it.
pub fn highpassed(x: &[f64], rate: u32) -> Vec<f64> {
    filter::run(&filter::highpass(2, 15.0, rate), x)
}

/// The frames where hits start.
///
/// An onset rises [`RISE_DB`] over the [`LOOKBACK`] before it and is still 15 dB over
/// the floor 100 ms later, which a click is not. Of onsets closer than [`MIN_GAP`], the
/// loudest wins. Only the first frame of a rise counts, since the frames after it pass
/// too and would place the onset late.
///
/// A one-note file whose level comes within [`RISE_DB`] of its loudest in its first
/// [`LOOKBACK`] starts with a hit there: a sample set's files are cut at or just before
/// the strike, with too little before it to rise from. Where it rests, that start
/// stands [`RISE_DB`] over its rest too, so a file of noise alone has none. A take of
/// many notes does not.
pub fn onsets(env: &Envelope) -> Vec<usize> {
    let db = &env.db;
    let floor = env.floor();
    let (back, gap, hold) = (frames(LOOKBACK), frames(MIN_GAP), frames(0.1));
    let mut found: Vec<(usize, f64)> = Vec::new();
    if env.floor == Floor::OneNote {
        let loudest = db.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let over = match env.rests() {
            true => floor + RISE_DB,
            false => DIGITAL_SILENCE_DB,
        };
        let start = db[..back.min(db.len())]
            .iter()
            .position(|&d| d > over && d >= loudest - RISE_DB);
        if let Some(start) = start {
            let to = (start + hold).min(db.len());
            let level = db[start..to]
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            found.push((start, level));
        }
    }
    let mut rising = false;
    for i in back..db.len().saturating_sub(hold) {
        let was = rising;
        let lowest = db[i - back..i]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        rising = db[i] - lowest >= RISE_DB;
        if rising && !was && db[i + hold] > floor + 15.0 {
            let loudest = db[i..i + hold]
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            match found.last_mut() {
                Some(last) if i - last.0 < gap => {
                    if loudest > last.1 {
                        *last = (i, loudest);
                    }
                }
                _ => found.push((i, loudest)),
            }
        }
    }
    found.into_iter().map(|(i, _)| i).collect()
}

/// A symmetric Hann window of `len` points.
pub(crate) fn hann(len: usize) -> Vec<f64> {
    if len == 1 {
        return vec![1.0];
    }
    let span = (len - 1) as f64;
    (0..len)
        .map(|n| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / span).cos())
        .collect()
}

/// The magnitude of each bin of `x`, Hann-windowed and padded with zeros to the size of
/// `plan`.
pub(crate) fn spectrum(x: &[f64], plan: &fft::Plan) -> Vec<f64> {
    let windowed: Vec<f64> = x.iter().zip(hann(x.len())).map(|(v, w)| v * w).collect();
    plan.magnitudes(&windowed)
}

/// The fundamental of `x`, as a MIDI note with a fraction, or none in silence.
///
/// The strongest peak from 80 Hz to `top_hz` is some harmonic of it. Each candidate,
/// the peak over 1 to 8, down to 25 Hz, scores the mean of its harmonics' peaks up to
/// `top_hz`, and the highest candidate within 70% of the best score wins: a soft note's
/// noise would otherwise pull it an octave down. Mains hum fooled a harmonic-product
/// estimate on soft treble notes.
pub fn pitch(x: &[f64], rate: u32, top_hz: f64) -> Option<f64> {
    // No harmonic is searched for over the Nyquist frequency, with room for its window.
    let top_hz = top_hz.min(f64::from(rate) / 2.0 / 1.015);
    if x.is_empty() || top_hz <= 80.0 {
        return None;
    }
    let n = (1usize << 18).max(x.len().next_power_of_two());
    let spec = spectrum(x, &fft::Plan::new(n));
    let df = f64::from(rate) / n as f64;
    let lo = (80.0 / df) as usize;
    let hi = ((top_hz / df) as usize).min(spec.len());
    let strongest = (lo..hi).fold(lo, |best, i| if spec[i] > spec[best] { i } else { best });
    if spec[strongest] == 0.0 {
        return None;
    }
    let peak = strongest as f64 * df;
    let score = |f: f64| {
        let harmonics: Vec<f64> = (1..=8)
            .map(|h| f64::from(h) * f)
            .filter(|&g| g <= top_hz.max(f))
            .collect();
        harmonics
            .iter()
            .map(|g| {
                let from = (g * 0.985 / df) as usize;
                let to = ((g * 1.015 / df) as usize).min(spec.len() - 1);
                spec[from..=to].iter().copied().fold(0.0, f64::max)
            })
            .sum::<f64>()
            / harmonics.len() as f64
    };
    let candidates: Vec<f64> = (1..=8)
        .map(|k| peak / f64::from(k))
        .filter(|&f| f >= 25.0)
        .collect();
    let scores: Vec<f64> = candidates.iter().map(|&f| score(f)).collect();
    let best = scores.iter().copied().fold(0.0, f64::max);
    let f = candidates
        .iter()
        .zip(&scores)
        .find(|(_, &s)| s >= 0.7 * best)
        .map(|(&f, _)| f)?;
    Some(69.0 + 12.0 * (f / 440.0).log2())
}

/// One hit of a take.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Its place in the take, counting from 1.
    pub number: usize,
    /// The frame it starts in.
    pub onset: usize,
    /// The frame the next hit starts in, or the take's end.
    pub next: usize,
    /// The loudest frame of its first 100 ms, in dB under full scale.
    pub level_db: f64,
    /// Its fundamental as a MIDI note with a fraction, over 50 to 550 ms in.
    pub pitch: Option<f64>,
}

/// The hits of `x`, a take as [`highpassed`] returns it, with `env` its envelope.
pub fn hits(x: &[f64], rate: u32, env: &Envelope) -> Vec<Hit> {
    let starts = onsets(env);
    starts
        .iter()
        .enumerate()
        .map(|(k, &onset)| {
            let next = starts.get(k + 1).copied().unwrap_or(env.db.len());
            let at = onset * env.width;
            let body = &x
                [(at + samples(0.05, rate)).min(x.len())..(at + samples(0.55, rate)).min(x.len())];
            let early = &env.db[onset..(onset + frames(0.1)).min(env.db.len())];
            Hit {
                number: k + 1,
                onset,
                next,
                level_db: early.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                pitch: pitch(body, rate, 5_000.0),
            }
        })
        .collect()
}

/// The slope and intercept of the least-squares line through `(x, values[x - from])`.
pub(crate) fn line(from: usize, values: &[f64]) -> (f64, f64) {
    let n = values.len() as f64;
    let xs = (0..values.len()).map(|i| (from + i) as f64);
    let mean_x = xs.clone().sum::<f64>() / n;
    let mean_y = values.iter().sum::<f64>() / n;
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for (x, y) in xs.zip(values) {
        sxy += (x - mean_x) * (y - mean_y);
        sxx += (x - mean_x) * (x - mean_x);
    }
    let slope = sxy / sxx;
    (slope, mean_y - slope * mean_x)
}

/// The frame a key is released in, searched over `start..stop`, or none.
///
/// The steepest [`KEYUP_SPAN`] fall of at least [`KEYUP_DROP_DB`] that starts while
/// the note is 15 dB over the take's floor, then the first window that falls within
/// 3 dB as steeply: on a steady fall every window is about as steep. That window can
/// start after the damper's thump, so the key-up is where the level leaves the note's
/// slow decay before it.
pub fn keyup(env: &Envelope, start: usize, stop: usize) -> Option<usize> {
    let starts = start..stop.saturating_sub(frames(KEYUP_SPAN));
    keyup_where(env, starts, stop.saturating_sub(1), |_, _| true)
}

/// The frame a key is released in, as [`keyup`] finds it, in a note recorded alone,
/// which may ring on into the floor with no key-up at all: the fall must also be twice as
/// steep as the note's fall over the [`KEYUP_SPAN`] before it, fall at least
/// [`KEYUP_ALONE_DROP_DB`], and stay [`KEYUP_STAYS_DOWN_DB`] under where it began for
/// [`KEYUP_HELD_DOWN`] after; and it must start within [`KEYUP_ALONE_UNDER_DB`] of the
/// file's loudest and leave the note near the floor within [`KEYUP_ALONE_ENDS`]. A beating
/// note's dip comes back up, a high note falls into the floor as steeply as it began, a
/// piano's fast first decay falls too little and rings on, and a sample set's closing fade
/// falls too little and too far under the note. A fall closer to `stop` than
/// [`KEYUP_SPAN`] is measured over what is left before it, so a note trimmed soon after
/// its damper keeps its key-up. Heard on sample sets; not confirmed on hardware.
pub fn damped_keyup(env: &Envelope, start: usize, stop: usize) -> Option<usize> {
    let db = &env.db;
    let span = frames(KEYUP_SPAN);
    let floor = env.floor();
    let last = stop.min(db.len()).saturating_sub(1);
    // From the file's start: the search starts after the strike.
    let loudest = (db.iter().take(last + 1).copied()).fold(f64::NEG_INFINITY, f64::max);
    keyup_where(env, start..last, last, |i, end| {
        let Some(before) = i.checked_sub(span).map(|b| db[b] - db[i]) else {
            return false;
        };
        let drop = db[i] - db[end];
        let least = KEYUP_ALONE_DROP_DB * (end - i) as f64 / span as f64;
        let mut after = end..(i + span + frames(KEYUP_HELD_DOWN)).min(db.len());
        // Where the file stops before the note must have ended, its fall so far is taken on
        // to then.
        let ends = end + frames(KEYUP_ALONE_ENDS);
        let seen = ends.min(db.len() - 1);
        let reached = db[i] - (db[i] - db[seen]) * (ends - i) as f64 / (seen - i) as f64;
        let ended = reached < floor + KEYUP_ALONE_OVER_DB
            || (end..=seen).any(|k| db[k] < floor + KEYUP_ALONE_OVER_DB);
        db[i] > floor + KEYUP_ALONE_OVER_DB
            && db[i] >= loudest - KEYUP_ALONE_UNDER_DB
            && ended
            && drop >= least
            && drop >= 2.0 * before
            && after.all(|k| db[k] < db[i] - KEYUP_STAYS_DOWN_DB)
    })
}

/// The key-up among falls starting over `starts`, each fall at `i` measured to `end`,
/// the frame [`KEYUP_SPAN`] after it or `last`, whichever is first; `accept(i, end)`
/// decides whether a fall may be one.
fn keyup_where(
    env: &Envelope,
    starts: std::ops::Range<usize>,
    last: usize,
    accept: impl Fn(usize, usize) -> bool,
) -> Option<usize> {
    let db = &env.db;
    let span = frames(KEYUP_SPAN);
    let floor = env.floor();
    let end = |i: usize| (i + span).min(last);
    let fall = |i: usize| db[i] - db[end(i)];
    let fits = |i: usize| db[i] > floor + 15.0 && accept(i, end(i));
    let mut best = KEYUP_DROP_DB;
    let mut at = None;
    let start = starts.start;
    for i in starts {
        if fall(i) >= best && fits(i) {
            (best, at) = (fall(i), Some(i));
        }
    }
    let mut at = at?;
    if let Some(first) = (start..at).find(|&i| fall(i) >= best - 3.0 && fits(i)) {
        at = first;
    }
    Some(keyup_onset(db, start, at, span))
}

/// Where the fall at `at` leaves the slow decay fitted over 0.4 to 0.15 s before it:
/// the first frame up to the window's end off that line by [`KEYUP_LEAVE_DB`] for
/// three frames running, taken back to where a line through the fall crosses it. A
/// thump that goes up keeps the frame it left at.
fn keyup_onset(db: &[f64], start: usize, at: usize, span: usize) -> usize {
    let (Some(a), Some(b)) = (at.checked_sub(frames(0.4)), at.checked_sub(frames(0.15))) else {
        return at;
    };
    if a < start || b - a < 5 {
        return at;
    }
    let (slope, icept) = line(a, &db[a..b]);
    let e = (at + span).min(db.len() - 1);
    let off: Vec<bool> = (b..=e)
        .map(|i| (db[i] - (slope * i as f64 + icept)).abs() > KEYUP_LEAVE_DB)
        .collect();
    let Some(j) = (0..off.len().saturating_sub(2))
        .find(|&i| off[i] && off[i + 1] && off[i + 2])
        .map(|i| b + i)
    else {
        return at;
    };
    let fall = &db[j..(j + 8).min(db.len())];
    if fall.len() < 2 {
        return j;
    }
    let (fslope, ficept) = line(j, fall);
    if fslope >= slope - 0.1 {
        return j;
    }
    let cross = (icept - ficept) / (fslope - slope);
    (j as f64).min((b as f64).max(cross)).round_ties_even() as usize
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A one-note test file at `rate`: `seconds` of the MIDI note `midi` of six partials
    /// dying `db_per_s` from -10 dB, then `rest` seconds of the -110 dB hiss under it
    /// alone.
    pub(crate) fn dying(rate: u32, midi: f64, seconds: f64, db_per_s: f64, rest: f64) -> Vec<f64> {
        let hiss = take(rate, seconds + rest, &[], -110.0);
        let f0 = 440.0 * 2f64.powf((midi - 69.0) / 12.0);
        (hiss.iter().enumerate())
            .map(|(i, n)| {
                let t = i as f64 / f64::from(rate);
                let level = match t < seconds {
                    true => 0.3 * 10f64.powf(-db_per_s * t / 20.0),
                    false => 0.0,
                };
                let w = 2.0 * std::f64::consts::PI * f0 * t;
                let tone: f64 = (1..=6)
                    .map(|k| (f64::from(k) * w).sin() / f64::from(k))
                    .sum();
                level * tone + n
            })
            .collect()
    }

    /// A test take: `notes` of (start s, MIDI note, peak dB, key-up s), each a decaying
    /// tone with three partials that the key-up damps within 50 ms, over hiss at
    /// `floor_db`.
    pub(crate) fn take(
        rate: u32,
        seconds: f64,
        notes: &[(f64, f64, f64, f64)],
        floor_db: f64,
    ) -> Vec<f64> {
        let n = samples(seconds, rate);
        let mut x = vec![0.0; n];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let amp = 10f64.powf(floor_db / 20.0) * 3f64.sqrt();
        for v in &mut x {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *v = amp * ((seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0);
        }
        for &(start, note, peak_db, up) in notes {
            let f = 440.0 * 2f64.powf((note - 69.0) / 12.0);
            let peak = 10f64.powf(peak_db / 20.0);
            let from = samples(start, rate);
            for (i, v) in x.iter_mut().enumerate().skip(from) {
                let t = (i - from) as f64 / f64::from(rate);
                let damp = if t < up - start {
                    1.0
                } else {
                    (-(t - (up - start)) * 90.0).exp()
                };
                let env = (-t * 0.7).exp() * damp * (1.0 - (-t * 2_000.0).exp());
                if env < 1e-7 && t > up - start {
                    break;
                }
                let w = 2.0 * std::f64::consts::PI * f * t;
                *v += peak * env * (0.7 * w.sin() + 0.2 * (2.0 * w).sin() + 0.1 * (3.0 * w).sin());
            }
        }
        x
    }

    #[test]
    fn a_one_note_file_s_floor_is_its_quietest_half_second() {
        // a held organ note, its key-off, and 0.6 s of rest: under 10% of the frames
        let db: Vec<f64> = [
            vec![-33.0; 1100],
            (0..20).map(|i| -33.0 - 3.0 * f64::from(i)).collect(),
            vec![-95.0; 60],
        ]
        .concat();
        // Levels alone, with no audio to hear a pitch in: the quietest level stretch.
        let read = |db: Vec<f64>, floor: Floor| {
            let env = Envelope {
                width: 441,
                db,
                floor,
                rest: None,
            };
            let rest = match floor {
                Floor::Take => None,
                Floor::OneNote => env.rests_by_level().into_iter().next(),
            };
            Envelope { rest, ..env }
        };
        let take = read(db.clone(), Floor::Take);
        assert!(take.floor() > -40.0, "{}", take.floor());
        let one = read(db, Floor::OneNote);
        assert!((one.floor() + 95.0).abs() < 1e-9, "{}", one.floor());
        let short = read(vec![-60.0, -70.0], Floor::OneNote);
        assert!(!short.rests());
        assert_eq!(short.floor(), -70.0, "no rest: its quietest frame");
        let faded = read(
            [vec![-33.0; 300], vec![SILENT_DB; 100]].concat(),
            Floor::OneNote,
        );
        assert!(!faded.rests(), "digital silence is no rest");
        assert_eq!(faded.floor(), -33.0);
    }

    /// A note still dying when its file ends sounds its pitch to the end: its tail,
    /// level within [`LEVEL_DB`] and far under the strike, is no rest, on the lowest
    /// notes as on the middle ones. Hiss after a note that has died is. Notes of six
    /// partials over -110 dB hiss.
    #[test]
    fn a_slow_tail_still_sounding_its_note_is_no_rest() {
        let rate = 35_002;
        for midi in [21.0, 24.0, 36.0, 40.0, 43.0, 60.0, 84.0] {
            for db_per_s in [1.0, 2.0, 4.0] {
                let x = highpassed(&dying(rate, midi, 12.0, db_per_s, 0.0), rate);
                let env = Envelope::read(&x, rate, Floor::OneNote);
                assert!(
                    !env.rests(),
                    "{midi} at {db_per_s} dB/s: rest {:?}",
                    env.rest()
                );
            }
        }
        let x = highpassed(&dying(rate, 36.0, 60.0, 0.5, 0.0), rate);
        let env = Envelope::read(&x, rate, Floor::OneNote);
        assert!(
            !env.rests(),
            "a C2 dying 0.5 dB/s for 60 s: rest {:?}",
            env.rest()
        );
        for midi in [21.0, 60.0, 108.0] {
            let x = highpassed(&dying(rate, midi, 3.0, 2.0, 2.0), rate);
            let env = Envelope::read(&x, rate, Floor::OneNote);
            assert!(env.rests(), "{midi}: the hiss after the note is its rest");
            assert!((env.floor() + 110.0).abs() < 3.0, "{midi}: {}", env.floor());
        }
    }

    #[test]
    fn a_percentile_interpolates_between_its_neighbors() {
        assert_eq!(percentile(&[4.0, 1.0, 3.0, 2.0], 50.0), 2.5);
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 10.0), 1.4);
    }

    /// A top over the file's Nyquist frequency is searched only up to it: an 880 Hz note
    /// in an 8 kHz WAV, asked for to 5 kHz, is still found.
    #[test]
    fn a_pitch_is_found_in_a_low_rate_file_asked_for_past_its_nyquist() {
        let rate = 8_000;
        let x = take(rate, 1.0, &[(0.0, 81.0, -12.0, 1.0)], -110.0);
        let found = pitch(&x[..samples(0.5, rate)], rate, 5_000.0).expect("a pitch");
        assert!((found - 81.0).abs() < 0.2, "{found}");
        assert_eq!(pitch(&x, 100, 5_000.0), None, "no band to search");
    }

    #[test]
    fn hits_are_found_where_they_start_with_their_pitch_and_level() {
        let rate = 35_002;
        let notes = [
            (1.0, 48.0, -12.0, 3.0),
            (4.0, 55.0, -30.0, 5.5),
            (7.0, 67.0, -20.0, 8.2),
        ];
        let x = highpassed(&take(rate, 10.0, &notes, -80.0), rate);
        let env = Envelope::of(&x, rate);
        let found = hits(&x, rate, &env);
        assert_eq!(found.len(), 3, "{found:?}");
        for (hit, &(start, note, peak_db, _)) in found.iter().zip(&notes) {
            assert!((hit.onset as f64 * FRAME - start).abs() <= 0.02, "{hit:?}");
            assert!((hit.pitch.unwrap() - note).abs() < 0.2, "{hit:?}");
            let against = (hit.level_db - found[0].level_db) - (peak_db - notes[0].2);
            assert!(against.abs() < 1.0, "{hit:?}");
        }
        assert_eq!(found[0].next, found[1].onset);
    }

    #[test]
    fn a_click_is_not_a_hit() {
        let rate = 35_002;
        let mut x = take(rate, 4.0, &[(2.0, 60.0, -15.0, 3.5)], -80.0);
        for v in &mut x[samples(0.8, rate)..samples(0.802, rate)] {
            *v += 0.5;
        }
        let x = highpassed(&x, rate);
        let found = hits(&x, rate, &Envelope::of(&x, rate));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!((found[0].onset as f64 * FRAME - 2.0).abs() <= 0.02);
    }

    /// Interference that jumps 40 dB from frame to frame is as level, two frames
    /// together, as a rest, but the file falls further after it: its rest is the steady
    /// hum that follows.
    #[test]
    fn a_rest_after_jumping_interference_is_still_the_rest() {
        let mut env = Envelope::of(&[], 1000);
        (env.width, env.floor) = (10, Floor::OneNote);
        env.db = vec![-10.0; 100];
        env.db.extend((0..150).flat_map(|_| [-50.0, -89.2]));
        env.db.extend([-60.8; 800]);
        let rest = env.rests_by_level().into_iter().next().expect("a rest");
        assert!(rest.start >= 380, "{rest:?}");
    }

    #[test]
    fn a_key_up_is_found_where_the_damper_starts() {
        let rate = 35_002;
        let x = highpassed(&take(rate, 6.0, &[(0.5, 57.0, -12.0, 3.37)], -80.0), rate);
        let env = Envelope::of(&x, rate);
        let at = keyup(&env, frames(0.8), env.db.len()).unwrap();
        assert!((at as f64 * FRAME - 3.37).abs() <= 0.03, "{at}");
    }

    /// An envelope of 10 ms frames, then a floor of -80 dB the searches stop short of.
    fn levels(db: Vec<f64>) -> Envelope {
        let mut env = Envelope::of(&[], 1000);
        (env.width, env.db) = (10, db);
        env.db.extend(std::iter::repeat_n(-80.0, 500));
        env
    }

    /// In a note recorded alone, a damper's fall that stays down is a key-up; a beating
    /// note's dip that comes back, a high note that falls into the floor as steeply as it
    /// began, a piano's fast first decay, a sample set's closing fade far under the note,
    /// and a fall that leaves the note ringing are not, though [`keyup`] takes them all.
    #[test]
    fn a_note_recorded_alone_has_a_key_up_only_where_a_damper_fell() {
        let steady = |n: usize, db: f64| std::iter::repeat_n(db, n);
        let damped = levels(steady(100, -30.0).chain(steady(100, -60.0)).collect());
        let dip = levels(
            (steady(100, -30.0)
                .chain(steady(20, -45.0))
                .chain(steady(100, -31.0)))
            .collect(),
        );
        let falling = levels((0..200).map(|i| -20.0 - 0.6 * f64::from(i)).collect());
        // A piano's fast first decay: 14 dB in 0.2 s, then a slow one.
        let first_decay = levels(
            (steady(50, -20.0).chain((0..20).map(|i| -20.0 - 0.7 * f64::from(i))))
                .chain((0..130).map(|i| -34.0 - 0.05 * f64::from(i)))
                .collect(),
        );
        // A fade a sample set closes its note with, 51 dB under the note's loudest.
        let closing = levels(
            (steady(10, -4.0).chain(steady(110, -55.0)))
                .chain(steady(180, -90.0))
                .collect(),
        );
        // A fall that leaves the note ringing well over the floor.
        let rings_on = levels(steady(100, -30.0).chain(steady(300, -52.0)).collect());
        let empty = levels(Vec::new());
        let nothing = Envelope {
            db: Vec::new(),
            ..empty
        };
        assert_eq!(damped_keyup(&nothing, 0, 0), None, "no frames");
        for (what, env, found) in [
            ("damper", &damped, true),
            ("dip", &dip, false),
            ("steady fall", &falling, false),
            ("first decay", &first_decay, false),
            ("closing fade", &closing, false),
            ("rings on", &rings_on, false),
        ] {
            assert!(keyup(env, 0, 200).is_some(), "{what}: any fall");
            assert_eq!(damped_keyup(env, 0, 200).is_some(), found, "{what}");
        }
    }
}
