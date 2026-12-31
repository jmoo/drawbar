//! How an attack sustains while its key is held: a loop, or a fade to silence.
//!
//! [`find`] decides, on the take, as prep places the loop and fade marks. [`even_loop`]
//! and [`fade_out`] shape the stroke's audio from those marks, as the build reads it,
//! so a mark moved in an editor is shaped the same way.

use crate::take::detect::{self, Envelope, FRAME};
use crate::wav::Loop;

/// How [`find`] places a loop or a fade, and how the build shapes them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SustainOptions {
    /// The shortest a loop is, in seconds. 100 ms loops repeated the hiss audibly and
    /// beat against the note. Confirmed on hardware. Loops under half a second bumped
    /// more often, heard on sample sets; not confirmed on hardware.
    pub shortest_loop_seconds: f64,
    /// The longest a loop is, in seconds. Set by hand, with no recorded measurement; not
    /// confirmed on hardware.
    pub longest_loop_seconds: f64,
    /// How far before the latest it may end a loop ends, in seconds. Set by hand, with no
    /// recorded measurement; not confirmed on hardware.
    pub loop_reach_seconds: f64,
    /// How long the crossfade at a loop's end is, in seconds, at most: it reaches back no
    /// further than the strike's settling. 150 ms softened the bump at the join over 30
    /// ms, heard on sample sets; not confirmed on hardware.
    pub crossfade_seconds: f64,
    /// A note that falls within this of the floor before its key-up dies, in dB.
    pub die_margin_db: f64,
    /// How far under its peak a dying note fades, in dB. Vendor dying notes loop on
    /// silence 48 to 63 dB under their peak. Inferred from specimens; not confirmed on
    /// hardware.
    pub tail_depth_db: f64,
    /// How long before it dies a note's decay rate is measured over, in seconds.
    pub tail_fit_seconds: f64,
    /// A loop ends no later than where the note sinks to this over the floor, in dB.
    /// Loops placed in the noise of a dying note clicked, with a 30 ms crossfade.
    /// Confirmed on hardware. 20 dB, with the longer crossfade, was heard as better than
    /// 30 on sample sets; not confirmed on hardware.
    pub loop_snr_db: f64,
    /// The least time from the strike to a loop's search, in seconds.
    pub settle_seconds: f64,
    /// How far a loop stays clear of the damper at the attack's end, in seconds.
    pub damper_seconds: f64,
}

impl Default for SustainOptions {
    fn default() -> SustainOptions {
        SustainOptions {
            shortest_loop_seconds: 0.5,
            longest_loop_seconds: 5.0,
            loop_reach_seconds: 0.25,
            crossfade_seconds: 0.15,
            die_margin_db: 20.0,
            tail_depth_db: 70.0,
            tail_fit_seconds: 0.4,
            loop_snr_db: 20.0,
            settle_seconds: 0.05,
            damper_seconds: 0.15,
        }
    }
}

/// How an attack sustains, in frames from its start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sustain {
    /// A loop over `start..start + len`, whose end matched its start by `score`, the
    /// normalized correlation of the audio before each.
    Loop {
        start: usize,
        len: usize,
        score: f64,
    },
    /// The note dies before its key-up: from `fade` it fades to silence at `end`.
    Dies { fade: usize, end: usize },
    /// The note dies away within its recording, which plays as recorded: no loop and no
    /// fade. See [`plays_whole`].
    Whole,
}

impl Sustain {
    /// The loop as a WAV states it, both ends played, in frames from `at`.
    pub fn sample_loop(&self, at: usize) -> Option<Loop> {
        match *self {
            Sustain::Loop { start, len, .. } => Some(Loop::forward(
                (at + start) as u32,
                (at + start + len - 1) as u32,
            )),
            Sustain::Dies { .. } | Sustain::Whole => None,
        }
    }
}

/// The longest recording of one note that plays whole, in seconds from its strike: a
/// loop in any shorter would start early, where the tone is still changing. Set by hand,
/// with no recorded measurement; not confirmed on hardware.
pub const WHOLE_SECONDS: f64 = 4.0;

/// How far under its loudest a note recorded alone must end to play whole, in dB.
/// Vendor dying notes loop on silence 48 to 63 dB under their peak. Inferred from
/// specimens; not confirmed on hardware.
pub const WHOLE_UNDER_DB: f64 = 50.0;

/// Whether a note recorded alone, `seconds` long, struck at envelope frame `strike` of
/// `db` whose frames are `frame_seconds` long, dies away within its recording: it ends
/// at least [`WHOLE_UNDER_DB`] under its loudest, at most [`WHOLE_SECONDS`] after its
/// strike. Its level at the end is the loudest of its last `END_FRAMES`. Where it also
/// has no rest after it and no key-up, such a note plays whole.
pub fn plays_whole(db: &[f64], strike: usize, frame_seconds: f64, seconds: f64) -> bool {
    let Some(after) = db.get(strike..).filter(|after| !after.is_empty()) else {
        return false;
    };
    let loudest = after.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let last = after.len().saturating_sub(END_FRAMES);
    let end = after[last..]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    seconds - strike as f64 * frame_seconds <= WHOLE_SECONDS && loudest - end >= WHOLE_UNDER_DB
}

/// Envelope frames at a recording's end whose loudest is the level it ends at.
const END_FRAMES: usize = 5;

/// The frame with the most of `db`, the first of several.
fn peak(db: &[f64]) -> usize {
    (0..db.len()).fold(0, |best, i| if db[i] > db[best] { i } else { best })
}

/// The envelope frame of the strike: the first within [`STRUCK_DB`] of the peak.
///
/// ⚠️ Not the peak itself. A steady sound whose level swells and sinks, such as an organ
/// pipe beating or a tremulant, can be loudest anywhere, even at its end; a strike
/// settling there would leave no room for a loop. A struck note's peak is its strike, so
/// for it the two are the same.
fn struck(db: &[f64]) -> usize {
    let Some(top) = db.get(peak(db)) else {
        return 0;
    };
    db.iter().position(|&d| d >= top - STRUCK_DB).unwrap_or(0)
}

/// How near the peak, in dB, the strike's frame comes. See [`struck`]. Set by hand, with
/// no recorded measurement; not confirmed on hardware.
pub(crate) const STRUCK_DB: f64 = 3.0;

/// Where the fade of a note dying at envelope frame `dies` starts, and in which frame
/// it reaches its depth, if it does: it falls at the rate the note fell over the
/// [`SustainOptions::tail_fit_seconds`] before, at least 1 dB/s, slowing to a third
/// of it.
fn fade_line(db: &[f64], dies: usize, options: &SustainOptions) -> (f64, f64, f64) {
    let top = peak(db);
    let fit = (options.tail_fit_seconds / FRAME) as usize;
    let from = (top + 5).max(dies.saturating_sub(fit));
    let (slope, intercept) = match dies >= from + 5 {
        true => detect::line(from, &db[from..dies]),
        false => (0.0, db[dies.min(db.len() - 1)]),
    };
    let slope = slope.min(-FRAME);
    let start = intercept + slope * dies as f64;
    (start, db[top] - options.tail_depth_db, slope)
}

/// How `attack`, mono at `rate` and playing MIDI `note`, sustains over a take whose
/// floor is `floor_db`.
///
/// A note that falls within [`SustainOptions::die_margin_db`] of the floor before the
/// damper, and would finish its fade before then, dies. A hit with no room for a loop
/// dies too: one too short to hold a loop clear of the damper, or one that sinks under
/// [`SustainOptions::loop_snr_db`] over the floor before a loop fits. It fades to
/// silence before the damper from where it came within the die margin of the floor, or
/// else from halfway between its strike settling and the damper.
///
/// Any other is looped. A loop is a whole number of the note's periods, as read off the
/// audio, from [`SustainOptions::shortest_loop_seconds`] to
/// [`SustainOptions::longest_loop_seconds`]. Its end sits clear of the damper, no later
/// than where the note sinks to [`SustainOptions::loop_snr_db`] over the floor and at
/// most [`SustainOptions::loop_reach_seconds`] before that. Of those, it is the one whose
/// waveform before its end best matches that before its start, with the least step in
/// level at the join and the least lift, starting as late as it can: a later loop
/// repeats a quieter stretch, where its faults are heard less.
pub fn find(
    attack: &[f64],
    rate: u32,
    note: u8,
    floor_db: f64,
    options: &SustainOptions,
) -> Sustain {
    let held = Held::of(attack, rate, floor_db, options);
    if let Some(dies) = held.first_under(options.die_margin_db) {
        let (start, target, slope) = fade_line(&held.env.db, dies, options);
        let n = (2.0 * (target - start) / (slope * 3f64.ln())).ceil() as usize;
        if dies + n <= held.last {
            let w = held.env.width;
            return Sustain::Dies {
                fade: dies * w,
                end: (dies + n.max(1)) * w,
            };
        }
    }
    held.looped(note).unwrap_or_else(|| held.dying())
}

/// Where a fade added by hand to `attack` starts, in frames from its start: where
/// [`find`] fades the note, or, where it loops it, where it would fade a hit too short
/// for a loop.
pub fn find_fade(
    attack: &[f64],
    rate: u32,
    note: u8,
    floor_db: f64,
    options: &SustainOptions,
) -> usize {
    match find(attack, rate, note, floor_db, options) {
        Sustain::Dies { fade, .. } => fade,
        Sustain::Loop { .. } | Sustain::Whole => Held::of(attack, rate, floor_db, options).fade(),
    }
}

/// The loop [`find`] would give `attack` were it held, whether or not the note dies;
/// none where the attack is too short to hold one clear of the damper.
pub fn find_loop(
    attack: &[f64],
    rate: u32,
    note: u8,
    floor_db: f64,
    options: &SustainOptions,
) -> Option<Sustain> {
    Held::of(attack, rate, floor_db, options).looped(note)
}

/// An attack's envelope, and the bounds of where it may sustain.
struct Held<'a> {
    x: &'a [f64],
    rate: u32,
    env: Envelope,
    floor_db: f64,
    options: &'a SustainOptions,
    /// The envelope frame of the strike: see [`struck`].
    top: usize,
    /// The envelope frame the damper's margin starts in.
    last: usize,
    /// The frame a loop's audio stays before, clear of the damper.
    clear: usize,
    /// The frame the strike has settled by.
    settled: usize,
}

impl Held<'_> {
    fn of<'a>(x: &'a [f64], rate: u32, floor_db: f64, options: &'a SustainOptions) -> Held<'a> {
        let env = Envelope::of(x, rate);
        let clear = x
            .len()
            .saturating_sub(1 + detect::samples(options.damper_seconds, rate));
        let top = struck(&env.db);
        let last = (clear / env.width).min(env.db.len());
        let settled = top * env.width + detect::samples(options.settle_seconds, rate);
        Held {
            x,
            rate,
            env,
            floor_db,
            options,
            top,
            last,
            clear,
            settled,
        }
    }

    /// The first envelope frame after the strike, before the damper, under `over` dB
    /// over the floor.
    fn first_under(&self, over: f64) -> Option<usize> {
        (self.top..self.last).find(|&i| self.env.db[i] < self.floor_db + over)
    }

    /// How a hit with no room for a loop dies: fading to silence before the damper from
    /// where it came within the die margin of the floor, or else from halfway between
    /// its strike settling and the damper.
    fn dying(&self) -> Sustain {
        let fade = self.fade();
        Sustain::Dies {
            fade,
            end: self.clear.max(fade + 1).min(self.x.len().max(1)),
        }
    }

    /// Where [`Held::dying`] starts its fade.
    fn fade(&self) -> usize {
        let halfway = (self.settled + self.clear) / 2;
        (self.first_under(self.options.die_margin_db))
            .map(|at| at * self.env.width)
            .filter(|&at| at < self.clear)
            .unwrap_or(halfway)
            .max(self.settled)
            .min(self.x.len().saturating_sub(1))
    }

    /// The loop [`find`] places in the attack were it held, whether or not the note
    /// dies; none where it has no room for one, as [`find`] says.
    fn looped(&self, note: u8) -> Option<Sustain> {
        let sr = f64::from(self.rate);
        let nominal = sr / (440.0 * 2f64.powf((f64::from(note) - 69.0) / 12.0));
        let window = (4.0 * nominal).max(MATCH_LEAST_SECONDS * sr) as usize;
        let level = detect::samples(LEVEL_SECONDS, self.rate);
        let crossfade = detect::samples(self.options.crossfade_seconds, self.rate);
        let earliest = self.settled + window.max(level).max(crossfade);
        let weak = self.first_under(self.options.loop_snr_db);
        let latest = weak.map_or(self.clear, |i| i * self.env.width);
        let period = read_period(self.x, latest.min(self.clear), nominal, window, sr);
        let span = |k: usize| (k as f64 * period).round() as usize;
        let shortest = ((self.options.shortest_loop_seconds * sr / period).ceil() as usize).max(1);
        let longest = ((self.options.longest_loop_seconds * sr / period) as usize).max(shortest);
        let latest = latest.min(self.clear);
        if latest < earliest + span(shortest) {
            return None;
        }
        let scorer = Scorer {
            x: self.x,
            env: &self.env,
            sr,
            window,
            level,
            latest,
        };
        let fits = |end: usize, len: usize| end >= earliest + len;
        let step = detect::samples(SEARCH_STEP_SECONDS, self.rate).max(1);
        let k_step = ((SEARCH_STEP_SECONDS * sr / period).round() as usize).max(1);
        let reach = detect::samples(self.options.loop_reach_seconds, self.rate);
        let mut coarse = Vec::new();
        let mut end = latest;
        while fits(end, span(shortest)) && end + reach >= latest {
            for k in (shortest..=longest).step_by(k_step) {
                if !fits(end, span(k)) {
                    break;
                }
                coarse.push((scorer.score(end - span(k), span(k)).0, end, k));
            }
            end -= step;
        }
        coarse.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut best: Option<(f64, usize, usize, f64)> = None;
        for &(_, end, k) in coarse.iter().take(REFINED) {
            let ks = k.saturating_sub(k_step).max(shortest)..=(k + k_step).min(longest);
            let lengths = span(shortest).max(1)..=span(longest);
            for len in ks.flat_map(|k| span(k).saturating_sub(2)..=span(k) + 2) {
                if !fits(end, len) || !lengths.contains(&len) {
                    continue;
                }
                let (total, matched) = scorer.score(end - len, len);
                if best.is_none_or(|b| total > b.0) {
                    best = Some((total, end - len, len, matched));
                }
            }
        }
        best.map(|(_, start, len, score)| Sustain::Loop { start, len, score })
    }
}

/// The least audio compared before a loop's start and end, in seconds; else four of the
/// note's periods. Set by hand, with no recorded measurement; not confirmed on hardware.
const MATCH_LEAST_SECONDS: f64 = 0.04;

/// How much audio before a loop's start and end is leveled, in seconds. Set by hand,
/// with no recorded measurement; not confirmed on hardware.
const LEVEL_SECONDS: f64 = 0.02;

/// How far apart the loop search tries ends and lengths, in seconds, before it refines
/// the best [`REFINED`] of them to the sample. Search settings set by hand, with no
/// recorded measurement.
const SEARCH_STEP_SECONDS: f64 = 0.02;
const REFINED: usize = 8;

// The weights of a loop's score, against the match of its join, 1 at best. Chosen by
// ear on piano, Wurlitzer and organ sets; not confirmed on hardware.
/// What each dB of level step left at the join costs.
const STEP_COST: f64 = 0.03;
/// What each dB the loop's end is lifted by costs: its hiss comes up with it.
const LIFT_COST: f64 = 0.01;
/// What starting at the latest end, rather than at the attack's start, is worth.
const LATE_WORTH: f64 = 0.1;

/// Scores loops in an attack.
struct Scorer<'a> {
    x: &'a [f64],
    env: &'a Envelope,
    sr: f64,
    window: usize,
    level: usize,
    latest: usize,
}

impl Scorer<'_> {
    /// The score of a loop over `start..start + len`, and the normalized correlation of
    /// the audio before its end with that before its start.
    fn score(&self, start: usize, len: usize) -> (f64, f64) {
        let (x, end) = (self.x, start + len);
        let matched = correlation(&x[end - self.window..end], &x[start - self.window..start]);
        let w = self.env.width;
        let (a, b) = (start / w, (end / w).min(self.env.db.len()));
        let falling = match b >= a + 3 {
            true => -detect::line(a, &self.env.db[a..b]).0 / FRAME,
            false => 0.0,
        };
        let lift = falling.max(0.0) * len as f64 / self.sr;
        let step = (rms_db(&x[end - self.level..end]) + lift
            - rms_db(&x[start - self.level..start]))
        .abs();
        let late = start as f64 / self.latest.max(1) as f64;
        let total = matched - STEP_COST * step - LIFT_COST * lift + LATE_WORTH * late;
        (total, matched)
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    dot(a, b) / (dot(a, a) * dot(b, b) + 1e-12).sqrt()
}

fn rms_db(a: &[f64]) -> f64 {
    10.0 * (dot(a, a) / a.len().max(1) as f64 + 1e-20).log10()
}

/// The note's period in samples, read off `x` before `at`, near `nominal`: first over
/// a few periods, enough to span several samples within [`PERIOD_TOLERANCE`] of
/// `nominal` but never half a period, then refined over the lag nearest a quarter-second
/// of those periods. A best match beyond the tolerance, or too little audio before `at`,
/// gives `nominal`.
fn read_period(x: &[f64], at: usize, nominal: f64, window: usize, sr: f64) -> f64 {
    let span = nominal * PERIOD_TOLERANCE;
    // The search reaches a lag past the span: past half a period, it would reach the
    // next multiple of the period.
    let most = ((nominal / 2.0 - 1.0) / span).floor();
    let k = (PERIOD_SPAN_SAMPLES / span).ceil().min(most).max(1.0);
    let Some(one) = best_lag(x, at, window, k * nominal, k * span).map(|lag| lag / k) else {
        return nominal;
    };
    let m = (0.25 * sr / one).round().max(1.0);
    best_lag(x, at, window, m * one, one / 4.0).map_or(one, |lag| lag / m)
}

/// How many samples either side of the nominal lag the first read of a period spans at
/// least, where half a period allows. Set by hand, with no recorded measurement.
const PERIOD_SPAN_SAMPLES: f64 = 4.0;

/// The lag within `half` of `around` at which the `window` of `x` before `at` best
/// matches the audio that lag before it, to a fraction of a sample, searched one lag
/// past either edge. None where the best lies beyond `half`, or the audio before `at`
/// is too short.
fn best_lag(x: &[f64], at: usize, window: usize, around: f64, half: f64) -> Option<f64> {
    let low = ((around - half).floor() as usize).saturating_sub(1).max(1);
    let high = (around + half).ceil() as usize + 1;
    if at > x.len() || at < high + window {
        return None;
    }
    let scores: Vec<f64> = (low..=high)
        .map(|lag| correlation(&x[at - window..at], &x[at - lag - window..at - lag]))
        .collect();
    let i = (0..scores.len()).fold(0, |b, i| if scores[i] > scores[b] { i } else { b });
    if i == 0 || i + 1 == scores.len() {
        return None;
    }
    let (l, c, r) = (scores[i - 1], scores[i], scores[i + 1]);
    let bend = l - 2.0 * c + r;
    let offset = match bend.abs() > 1e-12 {
        true => 0.5 * (l - r) / bend,
        false => 0.0,
    };
    let lag = (low + i) as f64 + offset;
    ((lag - around).abs() <= half).then_some(lag)
}

/// How far a period read off the audio may stray from the note's own. Set by hand, with
/// no recorded measurement; not confirmed on hardware.
const PERIOD_TOLERANCE: f64 = 0.03;

/// The 10 ms envelope of `frames`, `channels` interleaved, on their mean.
fn envelope(frames: &[f32], channels: usize, rate: u32) -> Envelope {
    let mono: Vec<f64> = frames
        .chunks_exact(channels)
        .map(|frame| frame.iter().map(|&v| f64::from(v)).sum::<f64>() / channels as f64)
        .collect();
    Envelope::of(&mono, rate)
}

/// Shapes a held stroke's loop over `frames`, `channels` interleaved at `rate`, so its
/// end meets its start: the decay across the loop is evened out, and its last
/// [`SustainOptions::crossfade_seconds`] are crossfaded, on a raised cosine, into the
/// audio before its start, but no further back than where the strike has settled, or
/// 30 ms where that is less.
pub fn even_loop(
    frames: &mut [f32],
    channels: usize,
    rate: u32,
    sample_loop: &Loop,
    options: &SustainOptions,
) {
    let (start, end) = (sample_loop.start as usize, sample_loop.end as usize + 1);
    let env = envelope(&frames[..end * channels], channels, rate);
    let (a, b) = (start / env.width, (end / env.width).min(env.db.len()));
    let falling = match b >= a + 3 {
        true => -detect::line(a, &env.db[a..b]).0 / FRAME,
        false => 0.0,
    };
    let sr = f64::from(rate);
    for i in start..end {
        let lift = 10f64.powf(falling.max(0.0) * (i - start) as f64 / sr / 20.0) as f32;
        for v in &mut frames[i * channels..(i + 1) * channels] {
            *v *= lift;
        }
    }
    let len = end - start;
    let settled = struck(&env.db) * env.width + detect::samples(options.settle_seconds, rate);
    let least = detect::samples(LEAST_CROSSFADE_SECONDS, rate).min(start);
    let xf = detect::samples(options.crossfade_seconds, rate)
        .min(len / 2)
        .min(start.saturating_sub(settled).max(least));
    for k in 0..xf {
        let ramp = match xf {
            1 => 0.0,
            _ => 0.5 - 0.5 * (std::f64::consts::PI * k as f64 / (xf - 1) as f64).cos(),
        } as f32;
        let (to, from) = (end - xf + k, start - xf + k);
        for c in 0..channels {
            let before = frames[from * channels + c];
            let v = &mut frames[to * channels + c];
            *v = *v * (1.0 - ramp) + before * ramp;
        }
    }
}

/// How far back a loop's crossfade reaches at least, in seconds, where the audio before
/// the loop allows, though the strike has not settled by then. Set by hand, with no
/// recorded measurement; not confirmed on hardware.
const LEAST_CROSSFADE_SECONDS: f64 = 0.03;

/// How long an attack's fade in is, in seconds: enough to start it from silence without
/// softening the strike.
pub const ATTACK_FADE_IN: f64 = 0.0003;

/// How long a release's fade in is, in seconds.
pub const RELEASE_FADE_IN: f64 = 0.005;

/// The longest a release's fade out is, in seconds, and at most half the release. A
/// key-off ends where it reaches the floor, and a longer tail ran on into hum and hiss.
pub const RELEASE_FADE_OUT: f64 = 0.04;

/// Fades `frames`, `channels` interleaved at `rate`, in over their first `fade_in`
/// seconds and out over their last `fade_out`, on a raised cosine.
pub fn fade_edges(frames: &mut [f32], channels: usize, rate: u32, fade_in: f64, fade_out: f64) {
    let total = frames.len() / channels;
    let ramp = |k: usize, n: usize| match n {
        1 => 0.0,
        _ => 0.5 - 0.5 * (std::f64::consts::PI * k as f64 / (n - 1) as f64).cos(),
    } as f32;
    let n_in = detect::samples(fade_in, rate).min(total);
    for k in 0..n_in {
        for v in &mut frames[k * channels..(k + 1) * channels] {
            *v *= ramp(k, n_in);
        }
    }
    let n_out = detect::samples(fade_out, rate).min(total);
    for k in 0..n_out {
        let i = total - n_out + k;
        for v in &mut frames[i * channels..(i + 1) * channels] {
            *v *= 1.0 - ramp(k, n_out);
        }
    }
}

/// `frames`, a region of `channels` interleaved at `rate`, shaped as the build shapes a
/// stroke from its marks, with the loop it then plays, counted from its start.
///
/// An attack fades in over [`ATTACK_FADE_IN`], and a `release` over [`RELEASE_FADE_IN`],
/// fading out over at most [`RELEASE_FADE_OUT`] and half its length. A looped region's
/// loop is evened out and crossfaded ([`even_loop`]). A region that fades from frame
/// `fade` fades to silence and loops on silence after it ([`fade_out`]).
pub fn shaped(
    frames: &[f32],
    channels: usize,
    rate: u32,
    release: bool,
    sample_loop: Option<Loop>,
    fade: Option<u32>,
) -> (Vec<f32>, Option<Loop>) {
    let options = SustainOptions::default();
    let mut shaped = frames.to_vec();
    let (edge_in, edge_out) = match release {
        true => (
            RELEASE_FADE_IN,
            RELEASE_FADE_OUT.min((frames.len() / channels) as f64 / f64::from(rate) / 2.0),
        ),
        false => (ATTACK_FADE_IN, 0.0),
    };
    fade_edges(&mut shaped, channels, rate, edge_in, edge_out);
    match (&sample_loop, fade) {
        (Some(held), _) => {
            even_loop(&mut shaped, channels, rate, held, &options);
            (shaped, sample_loop)
        }
        (None, Some(fade)) => {
            let (faded, silent) = fade_out(&shaped, channels, rate, fade as usize, &options);
            (faded, Some(silent))
        }
        (None, None) => (shaped, None),
    }
}

/// How long the silence a dying stroke loops on is, in seconds.
const SILENT_LOOP: f64 = 0.1;

/// A dying stroke: `frames`, `channels` interleaved at `rate`, fading from frame `fade`
/// to silence at their end, then silence to loop on, with that loop.
///
/// The fade follows the note's own decay rate, slowing to a third of it, down to
/// [`SustainOptions::tail_depth_db`] under its peak. It only ever lowers the audio,
/// taking the noise down with the line. A straight line in dB was heard as a fade that
/// stops. Confirmed on hardware. The last 10 ms fade to zero.
pub fn fade_out(
    frames: &[f32],
    channels: usize,
    rate: u32,
    fade: usize,
    options: &SustainOptions,
) -> (Vec<f32>, Loop) {
    let env = envelope(frames, channels, rate);
    let w = env.width;
    let total = frames.len() / channels;
    let mut out = frames.to_vec();
    let dies = (fade / w).min(env.db.len().saturating_sub(1));
    let n = (total / w).saturating_sub(dies).max(1);
    if !env.db.is_empty() {
        let (start, target, _) = fade_line(&env.db, dies, options);
        let power: Vec<f64> = env.db.iter().map(|d| 10f64.powf(d / 10.0)).collect();
        let heard = |i: usize| {
            let i = i.min(power.len() - 1);
            let sum: f64 = (i.saturating_sub(2)..=(i + 2).min(power.len() - 1))
                .map(|j| power[j])
                .sum();
            10.0 * (sum / 5.0).log10()
        };
        let gains: Vec<f64> = (0..=n)
            .map(|k| {
                let line =
                    start + (target - start) * (2.0 * k as f64 / n as f64).ln_1p() / 3f64.ln();
                (line - heard(dies + k)).min(0.0)
            })
            .collect();
        for i in dies * w..total {
            let at = (i as f64 / w as f64 - 0.5 - dies as f64).clamp(0.0, n as f64);
            let k = (at.floor() as usize).min(n - 1);
            let g = gains[k] + (gains[k + 1] - gains[k]) * (at - k as f64);
            let g = 10f64.powf(g / 20.0) as f32;
            for v in &mut out[i * channels..(i + 1) * channels] {
                *v *= g;
            }
        }
    }
    let tail = detect::samples(0.01, rate).min(total);
    for k in 0..tail {
        let g = match tail {
            1 => 0.0,
            _ => 0.5 + 0.5 * (std::f64::consts::PI * k as f64 / (tail - 1) as f64).cos(),
        } as f32;
        let i = total - tail + k;
        for v in &mut out[i * channels..(i + 1) * channels] {
            *v *= g;
        }
    }
    let silent = detect::samples(SILENT_LOOP, rate);
    out.resize((total + silent + 64) * channels, 0.0);
    let sample_loop = Loop::forward((total + 32) as u32, (total + 32 + silent - 1) as u32);
    (out, sample_loop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// Frames of 1/64 s, exact in binary, so that 256 of them are 4 s to the bit.
    #[test]
    fn a_note_plays_whole_only_where_it_ends_50_db_under_within_4_s() {
        let frame = 1.0 / 64.0;
        // From 0 dB at its strike straight down to `end_db`, where it stays for its last
        // END_FRAMES.
        let note = |frames: usize, end_db: f64| -> Vec<f64> {
            let fall = frames - END_FRAMES;
            (0..frames)
                .map(|i| end_db * (i as f64 / fall as f64).min(1.0))
                .collect()
        };
        let whole = |db: &[f64], strike| plays_whole(db, strike, frame, db.len() as f64 * frame);
        assert!(whole(&note(256, -50.0), 0), "50 dB in 4 s");
        assert!(!whole(&note(257, -50.0), 0), "one frame over 4 s");
        assert!(
            !plays_whole(&note(256, -50.0), 0, frame, 4.0 + frame / 2.0),
            "half a frame over 4 s, past its last whole frame"
        );
        assert!(!whole(&note(256, -49.9), 0), "49.9 dB down");

        let struck_late = [vec![0.0; 44], note(256, -60.0)].concat();
        assert!(whole(&struck_late, 44), "4 s from its strike");
        assert!(!whole(&struck_late, 43), "4 s and a frame");
        assert!(!whole(&struck_late, struck_late.len()), "struck at its end");

        let mut flick = note(64, -60.0);
        let at = flick.len() - END_FRAMES;
        flick[at] = -49.0;
        assert!(!whole(&flick, 0), "49 dB down within its last frames");
        let last = flick.len() - 1;
        flick[at] = -60.0;
        flick[last] = -49.0;
        assert!(!whole(&flick, 0), "49 dB down at its last frame");
    }

    /// A tone at MIDI `note`, `seconds` long, falling `db_per_s` from `peak_db`, over
    /// noise at `noise_db`.
    fn tone(
        rate: u32,
        note: u8,
        seconds: f64,
        peak_db: f64,
        db_per_s: f64,
        noise_db: f64,
    ) -> Vec<f64> {
        let f = 440.0 * 2f64.powf((f64::from(note) - 69.0) / 12.0);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        (0..(seconds * f64::from(rate)) as usize)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let noise = ((seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 1.7;
                let level =
                    10f64.powf((peak_db - db_per_s * t) / 20.0) * (1.0 - (-400.0 * t).exp());
                level * (TAU * f * t).sin() + 10f64.powf(noise_db / 20.0) * noise
            })
            .collect()
    }

    /// A slowly decaying note loops about half a second, a whole number of its periods,
    /// ending clear of the damper, and matches well.
    #[test]
    fn a_sustaining_note_loops_half_a_second_of_whole_periods() {
        let rate = 35_002;
        let x = tone(rate, 57, 4.0, -12.0, 3.0, -100.0);
        let Sustain::Loop { start, len, score } =
            find(&x, rate, 57, -100.0, &SustainOptions::default())
        else {
            panic!("a sustaining note loops");
        };
        let period = f64::from(rate) / 220.0;
        let cycles = len as f64 / period;
        assert!((cycles - 110.0).abs() < 1.0, "{cycles} periods");
        assert!(start + len <= x.len() - 5_250, "clear of the damper");
        assert!(start + len > x.len() - 5_300, "as late as it may be");
        assert!(score > 0.99, "match {score}");
    }

    /// Two strings a hertz apart beat once a second, so the level swings across any
    /// stretch of a few periods. The loop is at least half a second long, and its end
    /// meets its start in waveform and in level.
    #[test]
    fn a_beating_note_loops_where_its_level_meets_itself() {
        let rate = 35_002;
        let x: Vec<f64> = (0..8 * rate as usize)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                let rise = 1.0 - (-400.0 * t).exp();
                0.1 * rise * ((TAU * 220.0 * t).sin() + (TAU * 221.0 * t).sin())
            })
            .collect();
        let options = SustainOptions::default();
        let found = find(&x, rate, 57, -100.0, &options);
        let Sustain::Loop { start, len, score } = found else {
            panic!("loops: {found:?}");
        };
        let seconds = len as f64 / f64::from(rate);
        assert!(
            (options.shortest_loop_seconds..=options.longest_loop_seconds).contains(&seconds),
            "{seconds:.3} s long"
        );
        let before = |at: usize| rms_db(&x[at - 700..at]);
        let step = before(start + len) - before(start);
        assert!(step.abs() < 1.0, "{step:.2} dB step at the join");
        assert!(score > 0.99, "match {score}");
    }

    /// A staccato hit loops clear of its strike, or not at all: a loop starts no sooner
    /// than the strike's settling and the whole crossfade after it, 50 + 150 ms. A 0.8 s
    /// hit has no room for a half-second loop after that, clear of its damper.
    #[test]
    fn a_staccato_hit_loops_clear_of_its_strike_and_crossfade() {
        let rate = 35_002;
        let options = SustainOptions::default();
        let x = tone(rate, 57, 0.8, -12.0, 3.0, -100.0);
        let found = find(&x, rate, 57, -100.0, &options);
        if let Sustain::Loop { start, .. } = found {
            let after = start as f64 / f64::from(rate);
            assert!(after >= 0.2, "loops {after:.3} s after its strike");
        }
    }

    /// However long the note, a loop is at most 5 s, and ends within a quarter-second of
    /// the latest it may: 150 ms before the attack's end.
    #[test]
    fn a_long_steady_note_loops_at_most_five_seconds_near_its_end() {
        let rate = 35_002;
        let options = SustainOptions::default();
        let x = tone(rate, 57, 20.0, -12.0, 0.0, -100.0);
        let Sustain::Loop { start, len, .. } = find(&x, rate, 57, -100.0, &options) else {
            panic!("loops");
        };
        let seconds = |frames: usize| frames as f64 / f64::from(rate);
        assert!(seconds(len) <= 5.0, "{:.3} s long", seconds(len));
        let short = seconds(x.len() - (start + len));
        assert!(
            (0.15..=0.15 + 0.25 + 0.001).contains(&short),
            "ends {short:.3} s short"
        );
    }

    /// The crossfade blends a loop's last 150 ms into the audio before its start, and no
    /// more; where the loop starts sooner after the strike, it reaches back only to the
    /// strike's settling, 50 ms after it, and the strike is not blended in. A loop
    /// starting before the strike has settled still blends 30 ms, or all the audio before
    /// it where there is less: 40 ms after a strike, or 30 ms after a peak. The
    /// audio before the loop is as loud as the loop and of the other sign, so a blended
    /// frame shows.
    #[test]
    fn the_crossfade_is_150_ms_and_never_reaches_the_strike() {
        let rate = 35_002;
        let options = SustainOptions::default();
        let ms = |ms: usize| ms * rate as usize / 1000;
        let blended_with_peak_at = |peak: usize, start: usize, end: usize| {
            let mut y = vec![-0.25f32; ms(2_100)];
            y[start..].fill(0.25);
            y[peak..peak + ms(10)].fill(1.0);
            let sample_loop = Loop::forward(start as u32, end as u32 - 1);
            even_loop(&mut y, 1, rate, &sample_loop, &options);
            let unchanged = (0..end)
                .rev()
                .find(|&i| (y[i] - 0.25).abs() < 1e-7)
                .unwrap();
            (
                end - 1 - unchanged,
                y[start..end].iter().fold(0.0f32, |m, v| m.max(*v)),
            )
        };
        let blended = |start: usize, end: usize| blended_with_peak_at(0, start, end);
        let (late, _) = blended(ms(1_000), ms(2_000));
        assert!(late.abs_diff(ms(150)) <= 10, "{late} frames blended");
        let (early, loudest) = blended(ms(100), ms(700));
        assert!(early.abs_diff(ms(50)) <= 10, "{early} frames blended");
        assert!(loudest <= 0.25 + 1e-6, "the strike blended in: {loudest}");
        let (unsettled, _) = blended(ms(40), ms(700));
        assert!(
            unsettled.abs_diff(ms(30)) <= 10,
            "{unsettled} frames blended"
        );
        let (swelling, _) = blended_with_peak_at(ms(270), ms(300), ms(700));
        assert!(swelling.abs_diff(ms(30)) <= 10, "{swelling} frames blended");
    }

    /// A steady sound swelling 1.5 dB to its end, as an organ pipe can, loops: its strike
    /// is where it first comes within 3 dB of its peak, not the peak itself.
    #[test]
    fn a_steady_note_loudest_at_its_end_still_loops() {
        let rate = 35_002;
        let x = tone(rate, 36, 6.0, -14.0, -0.25, -100.0);
        let found = find(&x, rate, 36, -100.0, &SustainOptions::default());
        let Sustain::Loop { len, score, .. } = found else {
            panic!("loops: {found:?}");
        };
        assert!(len as f64 / f64::from(rate) >= 0.5, "{len}");
        assert!(score > 0.9, "match {score}");
    }

    /// A sine at `hz`, `seconds` long at `rate`, rising from silence over its first
    /// milliseconds and falling 1 dB a second, so it peaks at its strike.
    fn sine(rate: u32, hz: f64, seconds: f64) -> Vec<f64> {
        (0..(seconds * f64::from(rate)) as usize)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                let level = 0.25 * (1.0 - (-400.0 * t).exp()) * 10f64.powf(-t / 20.0);
                level * (TAU * hz * t).sin()
            })
            .collect()
    }

    /// A note 25 cents sharp or flat, from A2 to C6, and C8 38 cents sharp, has its own
    /// period read off the audio, not the nominal one nor one a whole period off over a
    /// quarter-second.
    #[test]
    fn a_detuned_note_s_period_is_read_off_its_audio() {
        let rate = 35_002;
        for (note, cents) in [
            (60u8, 25.0),
            (60, -25.0),
            (45, 25.0),
            (45, -25.0),
            (72, 25.0),
            (72, -25.0),
            (84, 25.0),
            (84, -25.0),
            (108, 38.0),
        ] {
            let hz = 440.0 * 2f64.powf((f64::from(note) - 69.0 + cents / 100.0) / 12.0);
            let nominal = f64::from(rate) / (440.0 * 2f64.powf((f64::from(note) - 69.0) / 12.0));
            let x = sine(rate, hz, 2.0);
            let window = (4.0 * nominal).max(MATCH_LEAST_SECONDS * f64::from(rate)) as usize;
            let read = read_period(&x, x.len(), nominal, window, f64::from(rate));
            let truth = f64::from(rate) / hz;
            assert!(
                (read / truth - 1.0).abs() < 2e-4,
                "{note} {cents:+} cents: read {read:.3}, is {truth:.3}"
            );
        }
    }

    /// A detuned note looped over a length that is no multiple of a quarter-second still
    /// loops over whole periods of its own pitch, so its join matches.
    #[test]
    fn a_detuned_note_loops_over_whole_periods_at_any_length() {
        let rate = 35_002;
        let options = SustainOptions {
            shortest_loop_seconds: 0.6,
            longest_loop_seconds: 0.6,
            ..SustainOptions::default()
        };
        for (note, cents) in [(60u8, 25.0), (45, -25.0)] {
            let hz = 440.0 * 2f64.powf((f64::from(note) - 69.0 + cents / 100.0) / 12.0);
            let x = sine(rate, hz, 4.0);
            let Sustain::Loop { len, score, .. } = find(&x, rate, note, -100.0, &options) else {
                panic!("{note} {cents:+}: loops");
            };
            let periods = len as f64 * hz / f64::from(rate);
            assert!(
                (periods - periods.round()).abs() < 0.05,
                "{note} {cents:+}: {periods} periods"
            );
            assert!(score > 0.99, "{note} {cents:+}: match {score}");
        }
    }

    /// Silence, and a note that sinks under 20 dB over the floor before a loop fits, fade
    /// instead of looping in the noise.
    #[test]
    fn a_note_sinking_into_the_floor_before_a_loop_fits_fades() {
        let rate = 35_002;
        let options = SustainOptions::default();
        let silence = vec![0.0; 3 * rate as usize];
        let found = find(&silence, rate, 60, -180.0, &options);
        assert!(matches!(found, Sustain::Dies { .. }), "silence: {found:?}");
        let sinking = tone(rate, 60, 2.0, -15.0, 40.0, -50.0);
        let found = find(&sinking, rate, 60, -50.0, &options);
        assert!(matches!(found, Sustain::Dies { .. }), "sinking: {found:?}");
    }

    /// A loop is never shorter than the shortest a loop may be, nor empty, whatever the
    /// rate: half a second at 44.1 and 48 kHz, and at least a frame where none is set.
    #[test]
    fn a_loop_is_never_shorter_than_the_shortest_nor_empty() {
        for rate in [44_100, 48_000] {
            let x = sine(rate, 440.0, 4.0);
            let Sustain::Loop { len, .. } = find(&x, rate, 69, -100.0, &SustainOptions::default())
            else {
                panic!("{rate} Hz: loops");
            };
            assert!(len >= rate as usize / 2, "{rate} Hz: {len} frames");
        }
        let options = SustainOptions {
            shortest_loop_seconds: 0.0,
            ..SustainOptions::default()
        };
        let x = sine(8_000, 4186.0, 2.0);
        if let Sustain::Loop { len, .. } = find(&x, 8_000, 108, -100.0, &options) {
            assert!(len > 0, "an empty loop");
        }
    }

    /// A note that falls into the floor long before its key-up dies, and its fade
    /// starts where it came within 20 dB of the floor.
    #[test]
    fn a_note_that_dies_before_its_key_up_fades() {
        let rate = 35_002;
        let x = tone(rate, 84, 6.0, -12.0, 40.0, -80.0);
        let found = find(&x, rate, 84, -80.0, &SustainOptions::default());
        let Sustain::Dies { fade, end } = found else {
            panic!("dies: {found:?}");
        };
        let fade_s = fade as f64 / f64::from(rate);
        assert!((fade_s - 1.2).abs() < 0.1, "fades from {fade_s:.2} s");
        assert!(end > fade && end < x.len(), "{end}");
    }

    /// A note that dies still has a loop to place by hand: at least half a second,
    /// ending before it sinks to 20 dB over the floor.
    #[test]
    fn a_dying_note_has_a_loop_before_it_sinks_into_the_floor() {
        let rate = 35_002;
        let x = tone(rate, 84, 6.0, -12.0, 40.0, -80.0);
        let found = find_loop(&x, rate, 84, -80.0, &SustainOptions::default());
        let Some(Sustain::Loop { start, len, .. }) = found else {
            panic!("loops: {found:?}");
        };
        let (end_s, len_s) = (
            (start + len) as f64 / f64::from(rate),
            len as f64 / f64::from(rate),
        );
        assert!(end_s <= 1.21, "ends at {end_s:.2} s");
        assert!(len_s >= 0.5, "{len_s:.2} s long");
    }

    /// A hit too short to hold a loop clear of its damper fades instead, to silence before
    /// the damper. 0.4 s of a note still sounding, settled 0.05 s after its strike and
    /// clear of the damper at 0.25 s, fades from halfway between, near 0.15 s.
    #[test]
    fn a_hit_too_short_for_a_loop_clear_of_its_damper_fades() {
        let rate = 35_002;
        let options = SustainOptions::default();
        for seconds in [0.4, 0.15, 0.001] {
            let x = tone(rate, 57, seconds, -12.0, 3.0, -100.0);
            let found = find(&x, rate, 57, -100.0, &options);
            let Sustain::Dies { fade, end } = found else {
                panic!("{seconds} s: {found:?}");
            };
            assert!(fade < end && end <= x.len(), "{seconds} s: {found:?}");
            if seconds == 0.4 {
                let clear = x.len() - detect::samples(options.damper_seconds, rate);
                assert!(end < clear, "{found:?}");
                let fade_s = fade as f64 / f64::from(rate);
                assert!((0.13..0.17).contains(&fade_s), "fades from {fade_s:.3} s");
            }
        }
    }

    /// Evened out, the loop's last frames before its end are as loud as its first, and
    /// the crossfade leaves the frame before the end equal to the one before the start.
    #[test]
    fn an_evened_loop_meets_its_start() {
        let rate = 35_002;
        let x: Vec<f32> = tone(rate, 57, 3.0, -12.0, 6.0, -120.0)
            .iter()
            .map(|&v| v as f32)
            .collect();
        let options = SustainOptions::default();
        let Sustain::Loop { start, len, .. } = find(
            &x.iter().map(|&v| f64::from(v)).collect::<Vec<_>>(),
            rate,
            57,
            -120.0,
            &options,
        ) else {
            panic!("loops");
        };
        let sample_loop = Sustain::Loop {
            start,
            len,
            score: 1.0,
        }
        .sample_loop(0)
        .unwrap();
        let mut y = x.clone();
        even_loop(&mut y, 1, rate, &sample_loop, &options);
        let level = |s: &[f32]| {
            10.0 * (s.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / s.len() as f64).log10()
        };
        let w = 3_500;
        let (head, tail) = (
            level(&y[start..start + w]),
            level(&y[start + len - w..start + len]),
        );
        assert!(
            (head - tail).abs() < 0.3,
            "head {head:.2} dB, tail {tail:.2} dB"
        );
        let before = level(&x[start + len - w..start + len]);
        assert!(tail - before > 2.5, "lifted {:.2} dB", tail - before);
        assert_eq!(y[start + len - 1], x[start - 1]);
        assert_eq!(y[..start], x[..start]);
    }

    /// A release fades in over 5 ms and out over 40 ms, from and to silence, and is
    /// untouched between.
    #[test]
    fn a_release_fades_in_and_out_at_its_edges() {
        let rate = 35_002;
        let mut x = vec![0.5f32; 2 * 10_000];
        fade_edges(&mut x, 2, rate, RELEASE_FADE_IN, RELEASE_FADE_OUT);
        assert_eq!((x[0], x[1]), (0.0, 0.0));
        assert_eq!(x[2 * 175], 0.5);
        assert_eq!(x[2 * 174], 0.5, "the in-fade's last frame is whole");
        assert!(x[2 * 100] < 0.5);
        assert_eq!(x[2 * (10_000 - 1_400) - 1], 0.5);
        assert!(x[2 * (10_000 - 1_400) + 2] < 0.5);
        assert_eq!(x[2 * 10_000 - 1], 0.0);
    }

    /// A dying stroke fades to silence at its end, never louder than it was, then
    /// loops on 100 ms of silence.
    #[test]
    fn a_dying_stroke_fades_to_silence_and_loops_on_it() {
        let rate = 35_002;
        let x: Vec<f64> = tone(rate, 84, 6.0, -12.0, 40.0, -80.0);
        let options = SustainOptions::default();
        let Sustain::Dies { fade, end } = find(&x, rate, 84, -80.0, &options) else {
            panic!("dies");
        };
        let frames: Vec<f32> = x[..end].iter().map(|&v| v as f32).collect();
        let (y, sample_loop) = fade_out(&frames, 1, rate, fade, &options);
        assert_eq!(y.len(), end + 3_500 + 64);
        assert_eq!(sample_loop.start as usize, end + 32);
        assert_eq!((sample_loop.end - sample_loop.start + 1) as usize, 3_500);
        assert!(y[end..].iter().all(|&v| v == 0.0));
        assert!(y[end - 1].abs() < 1e-9);
        assert_eq!(y[..fade], frames[..fade]);
        assert!(y
            .iter()
            .zip(&frames)
            .all(|(a, b)| a.abs() <= b.abs() + 1e-9));
        let tail = &y[end - 1_400..end - 350];
        let peak = tail.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(
            20.0 * f64::from(peak).log10() < -60.0,
            "near its depth: {peak}"
        );
    }
}
