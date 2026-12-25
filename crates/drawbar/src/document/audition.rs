//! A sample heard as the instrument plays it.
//!
//! Its regions are cleaned of the take's hum and hiss as the build cleans them, unless
//! the take is set to build as recorded, shaped from their marks as the build shapes
//! its strokes, and brought
//! to the peak the build brings them to. Then they fade as a library built from rules
//! for the take's kind states: from note-on until the loop, along the loop while the key
//! is held, and away at key-up, where the release starts under the attack at the
//! balance the build plays it at. Those fades are the encoder's rules; how each is known
//! is said where [`encode`] states it.

use std::ops::Range;

use drawbar_format::formats::npno::encode::{self, Kind, Rules};
use drawbar_format::formats::npno::{Bank, Version};
use drawbar_format::formats::nsmp::codec;
use drawbar_format::take::clean::{self, Noise};
use drawbar_format::take::detect::Floor;
use drawbar_format::take::layers;
use drawbar_format::take::sustain;
use drawbar_format::wav::{Audio, Loop};
use eframe::egui;

use super::hit::Cuts;
use super::wav;
use crate::app;
use crate::audio::Player;
use crate::icon::Glyph;
use crate::work;

/// The zones of a WAV document the audition plays on: the held key, the loop's wrap and
/// the release alone. Zone 0 is the document's own Play.
const HELD: usize = 1;
const WRAP: usize = 2;
const RELEASE: usize = 3;

/// The labels of the card's controls.
pub const PLAY_HIT: &str = "Play hit";
pub const LOOP_WRAP: &str = "Loop wrap";
pub const RELEASE_ALONE: &str = "Release";

/// The longest a held key plays, in seconds: a loop fading as slowly as a low grand's
/// would otherwise play on for minutes.
const HOLD_MOST: f64 = 60.0;

/// How far under where it started a fading voice stops, in dB.
const SILENT_DB: f64 = 100.0;

/// How far before the loop's end [`Sounding::wrap`] starts, in seconds.
const WRAP_LEAD: f64 = 1.0;

/// How much of the gap between a sample and its root's loudest layer, in dB, the
/// audition keeps. A rule build plays every layer at its root's loudest's level, and the
/// instrument makes the dynamics from velocity in ways not measured: kept whole, the gap
/// leaves soft layers too quiet to judge, and closed, they sound as loud as the hardest.
///
/// The loudest layer plays at its recorded level, as Play original plays it.
const LAYER_GAP_KEPT: f64 = 0.5;

/// How loud [`Sounding::wrap`] plays the loop's loudest, as a share of the attack's
/// loudest: 15% under it (about 1.4 dB), as an attack can be extreme. Chosen by ear.
const WRAP_OF_ATTACK: f64 = 0.85;

/// How long [`Sounding::wrap`] cycles the loop for, in seconds.
const WRAP_MOST: f64 = 30.0;

/// How far ahead of where the player has got a key-up starts, in seconds: past what the
/// mixer has already taken, so the key-up joins the held sound at one sample, with
/// nothing played twice, which would be heard as a click.
const SPLICE_LEAD: f64 = 0.02;

/// The longest press of Play hit that is a click, in seconds: let go sooner, the
/// key is held on through the whole sample, as [`Sounding::tapped`] says.
const TAP_MOST: f64 = 0.3;

/// A sample's strokes, shaped as the build shapes them, at the level [`Sounding::of`]
/// plays them at, with the fades the instrument plays them under.
#[derive(Clone, Debug)]
pub struct Sounding {
    pub rate: u32,
    pub channels: u16,
    /// The attack as the build writes it, interleaved.
    attack: Vec<f32>,
    /// The loop the attack plays while held, in frames, its end excluded.
    looped: Option<Range<usize>>,
    /// Decibels per second the attack fades by from note-on until its loop, and along
    /// the loop.
    held_fade: f64,
    loop_fade: f64,
    /// The release as the build writes it, at its balance under the attack and faded as
    /// it plays, or none where the sample has no release.
    release: Option<Vec<f32>>,
    /// Whether key-up fades the attack. A key over the kind's damper rings on.
    damped: bool,
    /// Decibels per second key-up fades the attack by, as the build states it.
    key_up_fade: f64,
}

/// `frames`, `channels` interleaved, each multiplied by `gain` in dB at its frame.
fn faded(frames: &mut [f32], channels: usize, gain: impl Fn(usize) -> f64) {
    for (i, frame) in frames.chunks_exact_mut(channels).enumerate() {
        let g = 10f64.powf(gain(i) / 20.0) as f32;
        for v in frame {
            *v *= g;
        }
    }
}

/// The frames of `audio` over `span`, interleaved, cleaned of `noise` as a stroke on
/// `root` where it is given, as the build cuts a region.
fn region(audio: &Audio, span: &Range<u32>, root: u8, noise: Option<&Noise>) -> Vec<f32> {
    let channels = usize::from(audio.channels.max(1));
    match noise {
        Some(noise) => noise.stroke(
            &audio.samples,
            channels,
            span.start as usize,
            span.len(),
            clean::f0(root),
        ),
        None => {
            let at = |frame: u32| (frame as usize * channels).min(audio.samples.len());
            audio.samples[at(span.start)..at(span.end)].to_vec()
        }
    }
}

impl Sounding {
    /// The sample `cuts` marks in `audio`, recorded at `root`, cleaned of `noise` where it
    /// is given, as a library of `rules` plays it, or none where it has no attack. Its
    /// release plays at its recorded balance with its attack where `balanced`, as the
    /// build plays a release recorded with its attack, and otherwise
    /// [`encode::RELEASE_UNDER_ATTACK`] under it.
    ///
    /// Where `cuts` marks no release, `borrowed` is one marked for another hit, in this WAV
    /// or another of the session, cut to its region, with how many decibels under its
    /// attack the build plays it: it plays that far under, and at
    /// key-up as [`Sounding::key_off`] says, unless its rate or channels differ from
    /// `audio`'s.
    ///
    /// Its root's loudest layer, whose recorded peak is `loudest`, plays at its recorded
    /// level, and a softer one [`LAYER_GAP_KEPT`] of its recorded gap under that: easy to
    /// hear, and still softer.
    #[allow(clippy::too_many_arguments)]
    pub fn of(
        audio: &Audio,
        cuts: &Cuts,
        root: u8,
        rules: &Rules,
        noise: Option<&Noise>,
        loudest: f32,
        balanced: bool,
        borrowed: Option<(&Audio, f64)>,
    ) -> Option<Sounding> {
        let channels = usize::from(audio.channels.max(1));
        let span = cuts.attack.as_ref().filter(|span| !span.is_empty())?;
        let raw = region(audio, span, root, noise);
        let sample_loop = cuts
            .looped
            .as_ref()
            .map(|found| Loop::forward(found.start - span.start, found.end - 1 - span.start));
        // A file may mark a fade from outside its attack: it fades from the nearer end.
        let fade = (cuts.fade.as_ref())
            .map(|fade| fade.start.clamp(span.start, span.end - 1) - span.start);
        let (mut attack, held) =
            sustain::shaped(&raw, channels, audio.rate, false, sample_loop, fade);
        let peak = raw.iter().fold(0.0f32, |most, v| most.max(v.abs()));
        let gain_db = match peak > 0.0 {
            true => {
                let own = 20.0 * f64::from(peak).log10();
                let gap = (20.0 * f64::from(loudest.max(peak)).log10() - own).max(0.0);
                (1.0 - LAYER_GAP_KEPT) * gap
            }
            false => 0.0,
        };
        faded(&mut attack, channels, |_| gain_db);
        // How far under the attack a release plays: none where it keeps its recorded
        // balance with it.
        let own = (cuts.release.as_ref())
            .filter(|span| !span.is_empty())
            .map(|span| {
                let fixed = (!balanced).then_some(encode::RELEASE_UNDER_ATTACK);
                (region(audio, span, root, noise), fixed)
            });
        let fits = |other: &Audio| other.rate == audio.rate && other.channels == audio.channels;
        let lent = (borrowed.filter(|(other, _)| fits(other)))
            .filter(|(other, _)| !other.samples.is_empty())
            .map(|(other, under)| (other.samples.clone(), Some(under)));
        let source = own.or(lent);
        let release = source.map(|(raw_release, fixed)| {
            let (mut release, _) =
                sustain::shaped(&raw_release, channels, audio.rate, true, None, None);
            let levels = layers::level(&raw, channels, audio.rate).zip(layers::level(
                &raw_release,
                channels,
                audio.rate,
            ));
            let lift = levels.map_or(0.0, |(attack, release)| {
                let under = fixed.unwrap_or_else(|| encode::release_under(attack - release));
                attack - under - release
            });
            let fading = rules.held_fade(Bank::Release, root);
            let rate = f64::from(audio.rate);
            faded(&mut release, channels, |i| {
                gain_db + lift - fading * i as f64 / rate
            });
            release
        });
        Some(Sounding {
            rate: audio.rate,
            channels: audio.channels.max(1),
            attack,
            looped: held.map(|found| found.start as usize..found.end as usize + 1),
            held_fade: rules.held_fade(Bank::Attack, root),
            loop_fade: rules.loop_fading(root),
            release,
            damped: root <= rules.damper_top,
            key_up_fade: rules.key_up_fade(root),
        })
    }

    /// The take's own rules for a kind of instrument: a format 6 library from rules.
    pub fn rules(kind: Kind) -> Rules {
        Rules::new(Version::V6, kind)
    }

    fn frames(&self) -> usize {
        self.attack.len() / usize::from(self.channels)
    }

    /// The attack while its key is held: faded from note-on until its loop, then the
    /// loop round and round, fading, until it is silent or [`HOLD_MOST`] has played. An
    /// attack without a loop plays to its end.
    pub fn held(&self) -> Vec<f32> {
        let channels = usize::from(self.channels);
        let rate = f64::from(self.rate);
        let most = (HOLD_MOST * rate) as usize;
        let (length, from) = match &self.looped {
            Some(found) if !found.is_empty() => {
                let start_db = self.held_fade * found.start as f64 / rate;
                let left = (SILENT_DB - start_db).max(0.0);
                let looping = match self.loop_fade > 0.0 {
                    true => (left / self.loop_fade * rate) as usize,
                    false => most,
                };
                (
                    (found.start + looping).min(most).max(found.end),
                    Some(found.clone()),
                )
            }
            _ => (self.frames().min(most), None),
        };
        let mut out = Vec::with_capacity(length * channels);
        for i in 0..length {
            let at = match &from {
                Some(found) if i >= found.end => {
                    found.start + (i - found.start) % (found.end - found.start)
                }
                _ => i,
            };
            out.extend_from_slice(&self.attack[at * channels..(at + 1) * channels]);
        }
        let (held_fade, loop_fade) = (self.held_fade, self.loop_fade);
        let start = from.map_or(usize::MAX, |found| found.start);
        faded(&mut out, channels, |i| {
            let t = i as f64 / rate;
            match i < start {
                true => -held_fade * t,
                false => {
                    let s = start as f64 / rate;
                    -held_fade * s - loop_fade * (t - s)
                }
            }
        });
        out
    }

    /// What plays once the key `held` sounds is let go `frame` frames in: the rest of the
    /// attack fading away at key-up, unless its key rings on, under the release.
    pub fn let_go(&self, held: &[f32], frame: usize) -> Vec<f32> {
        let channels = usize::from(self.channels);
        let rate = f64::from(self.rate);
        let rest = &held[(frame * channels).min(held.len())..];
        let fading = match self.damped {
            true => ((SILENT_DB / self.key_up_fade * rate) as usize * channels).min(rest.len()),
            false => rest.len(),
        };
        let mut out = rest[..fading].to_vec();
        if self.damped {
            faded(&mut out, channels, |i| -self.key_up_fade * i as f64 / rate);
        }
        if let Some(release) = self.key_off(held, frame) {
            if out.len() < release.len() {
                out.resize(release.len(), 0.0);
            }
            for (v, r) in out.iter_mut().zip(release) {
                *v += r;
            }
        }
        out
    }

    /// Where a click of Play hit lets the key go, in frames: once the loop has gone
    /// round once after the attack's end, so the whole hit, its loop and its release
    /// are heard; at the end of an attack without a loop.
    pub fn tapped(&self) -> usize {
        match &self.looped {
            Some(found) if !found.is_empty() => found.end + (found.end - found.start),
            _ => self.frames(),
        }
    }

    /// The release alone, as Release alone plays it, or none where the sample has none.
    pub fn release(&self) -> Option<&[f32]> {
        self.release.as_deref()
    }

    /// The release as key-up plays it `frame` frames into `held`: [`Sounding::release`]
    /// as far under as the note has fallen by then from its loudest, so a short note's
    /// key-off is loud, a soft one's soft, and a long-held one's hardly heard. Silent
    /// where the note has played out. Release alone plays it whole.
    ///
    /// A key-off follows its note's level at key-up. Confirmed on hardware.
    pub fn key_off(&self, held: &[f32], frame: usize) -> Option<Vec<f32>> {
        let release = self.release.as_ref()?;
        let gain = self.following(held, frame) as f32;
        Some(release.iter().map(|v| v * gain).collect())
    }

    /// How far `held` has fallen `frame` frames in from its loudest, as a factor of at most
    /// 1: the level of the 10 ms before `frame` against `held`'s, each as
    /// [`layers::level`] reads a stroke's. 0 where nothing sounds there.
    fn following(&self, held: &[f32], frame: usize) -> f64 {
        let channels = usize::from(self.channels);
        let frames = held.len() / channels;
        let window = (self.rate as usize / 100).max(1);
        let start = frame.saturating_sub(window).min(frames);
        let end = (start + window).min(frames);
        let level = |frames: &[f32]| layers::level(frames, channels, self.rate);
        match (level(&held[start * channels..end * channels]), level(held)) {
            (Some(now), Some(loudest)) => 10f64.powf((now - loudest) / 20.0).min(1.0),
            _ => 0.0,
        }
    }

    /// The loop's join over and over: from [`WRAP_LEAD`] before the loop's end, but not
    /// before its start, then the loop round for [`WRAP_MOST`], held level so the wrap is
    /// heard and not the fade, and its loudest at [`WRAP_OF_ATTACK`] of the attack's
    /// loudest, however far the note had decayed by then: played as the note plays it, a
    /// loop is often too quiet to judge. Every frame played is the loop's, so one gain
    /// lifts them all and none is louder than the attack. None where the attack does not
    /// loop.
    pub fn wrap(&self) -> Option<Vec<f32>> {
        let found = self.looped.as_ref().filter(|found| !found.is_empty())?;
        let channels = usize::from(self.channels);
        let rate = f64::from(self.rate);
        let from = (found.end.saturating_sub((WRAP_LEAD * rate) as usize)).max(found.start);
        let length = (WRAP_MOST * rate) as usize;
        let mut out = Vec::with_capacity(length * channels);
        for i in 0..length {
            let mut at = from + i;
            if at >= found.end {
                at = found.start + (at - found.start) % (found.end - found.start);
            }
            out.extend_from_slice(&self.attack[at * channels..(at + 1) * channels]);
        }
        let peak = |frames: &[f32]| frames.iter().fold(0.0f32, |most, v| most.max(v.abs()));
        let looped = f64::from(peak(
            &self.attack[found.start * channels..found.end * channels],
        ));
        let attack = f64::from(peak(&self.attack));
        let gain = (WRAP_OF_ATTACK * attack / looped) as f32;
        if gain.is_finite() {
            out.iter_mut().for_each(|v| *v *= gain);
        }
        Some(out)
    }
}

/// The take's audition: the key held on it, and the noise it is cleaned of. Kept across
/// new bytes, as the lanes' views are.
#[derive(Default)]
pub struct Audition {
    /// The sample sounding while its key is down, and what it plays.
    held: Option<(Sounding, Vec<f32>)>,
    /// Whether Play hit is held down.
    pressed: bool,
    /// Whether a control was pressed while the take's noise is still being found, so
    /// the wait is said.
    waiting: bool,
    /// The noise of the audio whose [`print`] this is with its floor read so, found or
    /// being found.
    noise: Option<((u64, Floor), Search)>,
    /// The picked sample made ready to play, and what it was made from: the stamps of the
    /// bytes and of the take held over them, the sample, the kind and whether it is
    /// cleaned and decays.
    pub(super) ready: Option<(Made, Option<Sounding>)>,
}

/// What a ready [`Sounding`] was made from: the bytes and take, hit, kind, cleaning and
/// decay, and the release it borrowed from another WAV, if any, with tenths of a decibel it
/// plays under its attack.
pub(super) type Made = (
    (u64, u64),
    super::take::Hit,
    Kind,
    bool,
    bool,
    Option<((u64, u64, super::take::Hit), i64)>,
);

/// The take's noise, as the search for it goes.
enum Search {
    Running(work::Job<work::FoundNoise>),
    Done(Noise),
    /// The finding died, for the reason held; the take is heard as recorded.
    Lost(String),
}

/// Where cleaning a take has got to.
pub enum Cleaning<'a> {
    /// The take is set to build as recorded.
    Off,
    /// Its noise is being found.
    Finding,
    /// Found, or lost, where the take is heard as recorded.
    Ready(Option<&'a Noise>),
}

/// A print of `audio` that changes when a gain does: its length and a spread of its
/// samples, so what is found in it is found again only for other audio.
pub(super) fn print(audio: &Audio) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    audio.samples.len().hash(&mut hasher);
    for v in audio.samples.iter().step_by(4_099) {
        v.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

impl Audition {
    /// Start finding the noise of `audio`, its floor read by the `clean` floor where
    /// it is cleaned, if it is not already found or being found, and take it once found.
    pub fn follow(&mut self, audio: &Audio, clean: Option<Floor>, ctx: &egui::Context) {
        let Some(floor) = clean else {
            return;
        };
        let at = (print(audio), floor);
        match &mut self.noise {
            Some((held, Search::Running(job))) if *held == at => match job.poll() {
                work::Answer::Running => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250))
                }
                work::Answer::Answered(work::FoundNoise(noise)) => {
                    self.noise = Some((at, Search::Done(noise)))
                }
                work::Answer::Died => {
                    self.noise = Some((at, Search::Lost(job.died("the noise search"))))
                }
            },
            Some((held, _)) if *held == at => {}
            _ => {
                let job = work::hand(ctx, work::FindNoise::of(audio, floor));
                self.noise = Some((at, Search::Running(job)));
            }
        }
    }

    /// How far cleaning `audio` has got, its floor read by the `clean` floor where it
    /// is cleaned.
    pub fn cleaning(&self, audio: &Audio, clean: Option<Floor>) -> Cleaning<'_> {
        let Some(floor) = clean else {
            return Cleaning::Off;
        };
        match &self.noise {
            Some((at, found)) if *at == (print(audio), floor) => match found {
                Search::Running(_) => Cleaning::Finding,
                Search::Done(noise) => Cleaning::Ready(Some(noise)),
                Search::Lost(_) => Cleaning::Ready(None),
            },
            _ => Cleaning::Finding,
        }
    }

    /// Why `audio`, set to be cleaned by the `clean` floor, is heard as recorded: its
    /// noise search died, or found no quiet stretch to measure. None where it is
    /// cleaned, not set to be, or its noise is still being found.
    pub fn uncleaned(&self, audio: &Audio, clean: Option<Floor>) -> Option<String> {
        let floor = clean?;
        match &self.noise {
            Some((at, found)) if *at == (print(audio), floor) => match found {
                Search::Running(_) => None,
                Search::Done(noise) => (!noise.found()).then(|| NO_QUIET.to_string()),
                Search::Lost(why) => Some(why.clone()),
            },
            _ => None,
        }
    }

    /// What the card says under Clean audio once `audio`'s noise is found, set to be
    /// cleaned by the `clean` floor: what cleaning takes out, or why it is heard as
    /// recorded. None where it is not set to be cleaned or is still being found.
    pub fn caption(&self, audio: &Audio, clean: Option<Floor>) -> Option<String> {
        if let Some(why) = self.uncleaned(audio, clean) {
            return Some(not_cleaned(&why));
        }
        let floor = clean?;
        match &self.noise {
            Some((at, Search::Done(noise))) if *at == (print(audio), floor) => {
                Some(cleaned(noise).to_string())
            }
            _ => None,
        }
    }
}

/// What the card asks the player to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Play hit went down: the key is held.
    Hold,
    /// Play hit came up: the key is let go, or, after a click, held on through the
    /// whole sample.
    LetGo,
    /// Stop the hit a click of Play hit is playing.
    Stop,
    /// Start or stop the loop's wrap.
    Wrap,
    /// Start or stop the release alone.
    Release,
    /// Clean the take of its hum and hiss, or build it as recorded.
    Clean(bool),
}

/// The label of the clean toggle.
pub const CLEAN_AUDIO: &str = "Clean audio";

/// The label of the category picker.
pub const CATEGORY: &str = "Category";

/// The category picker: the category the take is heard and built as, `kind`, whose
/// defaults the build applies. The one the operator picks, where it differs.
pub fn category(ui: &mut egui::Ui, kind: Kind) -> Option<Kind> {
    ui.label(CATEGORY);
    let mut chosen = kind;
    egui::ComboBox::from_id_salt("take-category")
        .selected_text(super::piano::kind_name(kind.code()))
        .show_ui(ui, |ui| {
            for each in Kind::ALL {
                ui.selectable_value(&mut chosen, each, super::piano::kind_name(each.code()));
            }
        });
    (chosen != kind).then_some(chosen)
}

/// The picked sample's controls, under it beside Play original: the sample played as
/// the instrument will play it, and whether the take is cleaned. Nothing where no
/// attack is picked. `played` says how far the voice on one of the document's
/// zones has played, in seconds, where it sounds.
pub fn controls(
    ui: &mut egui::Ui,
    state: &mut wav::State,
    played: impl Fn(usize) -> Option<f64>,
) -> Option<Ask> {
    let cuts = state.cuts().filter(|cuts| cuts.attack.is_some())?;
    let mut asked = None;
    let clean = state.clean();
    state.prepare();
    let finding = state.audio().is_some_and(|audio| {
        matches!(
            state.audition.cleaning(audio, state.cleaned()),
            Cleaning::Finding
        )
    });
    let said = (state.audio()).and_then(|audio| state.audition.caption(audio, state.cleaned()));
    let audition = &mut state.audition;
    audition.waiting &= finding;
    let accent = app::accent(ui.visuals());
    // Sounding with the key up: a click's whole hit, or a release. Play hit stops
    // it, as Play original and Loop wrap stop theirs.
    let sounding = !audition.pressed && played(HELD).is_some();
    let (label, glyph) = match sounding {
        true => ("Stop", Glyph::X),
        false => (PLAY_HIT, Glyph::Piano),
    };
    let play = super::sample::action_response(ui, label, glyph, accent);
    // ⚠️ The press and let-go are the pointer's own, not the button's: egui stops
    // counting a press held past its click time as on the button, and that let the key
    // go after a second and struck it again.
    let (struck, down) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
    if struck && play.contains_pointer() {
        match (sounding, finding) {
            (true, _) => asked = Some(Ask::Stop),
            (false, true) => audition.waiting = true,
            (false, false) => asked = Some(Ask::Hold),
        }
    } else if audition.pressed && !down {
        asked = Some(Ask::LetGo);
    }
    if audition.pressed {
        // Let go is seen on the next frame: without one, the key-up waits for the
        // pointer to move.
        ui.ctx().request_repaint();
    }
    let rect = play.rect;
    play.on_hover_text(PLAY_HIT_HINT);
    let mut toggle = |label: &str, glyph: Glyph, zone: usize, there: bool| {
        let (label, glyph) = match played(zone).is_some() {
            true => ("Stop", Glyph::X),
            false => (label, glyph),
        };
        ui.add_enabled_ui(there, |ui| super::sample::action(ui, label, glyph, accent))
            .inner
    };
    for (label, glyph, zone, there, ask) in [
        (
            LOOP_WRAP,
            Glyph::RefreshCw,
            WRAP,
            cuts.looped.is_some(),
            Ask::Wrap,
        ),
        (
            RELEASE_ALONE,
            Glyph::Waves,
            RELEASE,
            cuts.release.is_some() || state.borrowed.is_some(),
            Ask::Release,
        ),
    ] {
        if toggle(label, glyph, zone, there) {
            match finding {
                true => state.audition.waiting = true,
                false => asked = Some(ask),
            }
        }
    }
    if state.audition.waiting {
        egui::Area::new(egui::Id::new("take-noise-wait"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.left_bottom() + egui::vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(NOISE_WAIT));
            });
    }
    ui.add_space(8.0);
    let mut cleaned = clean;
    if ui.checkbox(&mut cleaned, CLEAN_AUDIO).changed() {
        asked = Some(Ask::Clean(cleaned));
    }
    let caption = match finding {
        true => Some("finding the take's hum and hiss…".to_string()),
        false => said,
    };
    if let Some(caption) = caption {
        ui.label(
            egui::RichText::new(caption)
                .small()
                .color(app::caption(ui.visuals())),
        );
    }
    asked
}

/// Why a take found no hum or hiss where its noise search found nothing to measure.
pub const NO_QUIET: &str = "no quiet stretch to measure";

/// What the card says under Clean audio where the take is set to be cleaned but is
/// heard as recorded, for the reason `why`.
pub fn not_cleaned(why: &str) -> String {
    format!("hum and hiss not found: {why}; heard as recorded")
}

/// What the card says under Clean audio where the take's `noise` was found: what
/// cleaning takes out. Every take set to be cleaned says what happened to it.
pub fn cleaned(noise: &Noise) -> &'static str {
    match (noise.hum.is_some(), noise.hiss.is_some()) {
        (true, true) => "hum taken out under the note, hiss above it as it dies",
        (true, false) => "hum taken out under the note",
        (false, _) => "hiss taken out above the note as it dies; the sound under it kept",
    }
}

/// What a control pressed while the take's noise is being found says.
pub const NOISE_WAIT: &str = "Generating the noise profile, please wait…";

/// What Play hit does, on hover.
pub const PLAY_HIT_HINT: &str = "As the instrument plays it";

/// The clock `sounding` plays at on the player, against the codec's rate.
fn clock(sounding: &Sounding) -> f32 {
    sounding.rate as f32 / codec::FIELD_RATE as f32
}

/// Do what the card asked, on document `id`'s zones of `player`.
pub fn hear(ask: Ask, state: &mut wav::State, player: &mut Player, id: u64) -> Result<(), String> {
    let sounding = |state: &wav::State| state.audition.ready.as_ref()?.1.clone();
    match ask {
        Ask::Clean(_) => {}
        Ask::Stop => {
            (state.audition.held, state.audition.pressed) = (None, false);
            player.silence((id, HELD));
        }
        Ask::Hold => {
            let Some(sounding) = sounding(state) else {
                return Ok(());
            };
            state.audition.pressed = true;
            let held = sounding.held();
            player.play((id, HELD), &held, sounding.channels, clock(&sounding))?;
            state.audition.held = Some((sounding, held));
        }
        Ask::LetGo => {
            state.audition.pressed = false;
            let Some((sounding, held)) = state.audition.held.take() else {
                return Ok(());
            };
            let rate = f64::from(sounding.rate);
            let Some(seconds) = player.played((id, HELD)) else {
                // A held attack that does not loop has played out: its key-off plays at the
                // level the attack ended on.
                if let Some(release) =
                    sounding.key_off(&held, held.len() / usize::from(sounding.channels))
                {
                    player.play((id, HELD), &release, sounding.channels, clock(&sounding))?;
                }
                return Ok(());
            };
            let now = (seconds * rate) as usize;
            let up = match seconds < TAP_MOST {
                // A click: the key stays down through the whole sample, then goes up.
                true => sounding.tapped().max(now),
                false => now + (SPLICE_LEAD * rate) as usize,
            };
            let after = sounding.let_go(&held, up);
            if after.is_empty() {
                return Ok(());
            }
            let spliced = player.splice(
                (id, HELD),
                up as f64 / rate,
                &after,
                sounding.channels,
                clock(&sounding),
            )?;
            if !spliced {
                player.play((id, HELD), &after, sounding.channels, clock(&sounding))?;
            }
        }
        Ask::Wrap | Ask::Release => {
            // The held key's voice is the player's only one: this takes its place.
            (state.audition.held, state.audition.pressed) = (None, false);
            let zone = match ask {
                Ask::Wrap => WRAP,
                _ => RELEASE,
            };
            if player.sounds((id, zone)) {
                player.silence((id, zone));
                return Ok(());
            }
            let Some(sounding) = sounding(state) else {
                return Ok(());
            };
            let frames = match ask {
                Ask::Wrap => sounding.wrap(),
                _ => sounding.release().map(<[f32]>::to_vec),
            };
            if let Some(frames) = frames {
                player.play((id, zone), &frames, sounding.channels, clock(&sounding))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 35_002;

    /// A mono tone at `hz`, `seconds` long, at `level` of full scale.
    fn tone(hz: f64, seconds: f64, level: f32) -> Vec<f32> {
        (0..(seconds * f64::from(RATE)) as usize)
            .map(|i| level * (std::f64::consts::TAU * hz * i as f64 / f64::from(RATE)).sin() as f32)
            .collect()
    }

    /// A take holding a 2 s attack of a 100 Hz tone looping over its last half second,
    /// and a quieter release after it.
    fn take() -> (Audio, Cuts) {
        let mut samples = tone(100.0, 2.0, 0.5);
        samples.extend(tone(100.0, 0.5, 0.01));
        let second = RATE;
        let cuts = Cuts {
            attack: Some(0..2 * second),
            looped: Some(3 * second / 2..2 * second),
            release: Some(2 * second..5 * second / 2),
            ..Cuts::default()
        };
        let audio = Audio {
            rate: RATE,
            channels: 1,
            samples,
        };
        (audio, cuts)
    }

    fn peak(frames: &[f32]) -> f32 {
        frames.iter().fold(0.0, |most, v| most.max(v.abs()))
    }

    fn db(v: f32) -> f64 {
        20.0 * f64::from(v).log10()
    }

    #[test]
    fn a_take_heard_as_recorded_though_set_to_be_cleaned_says_why() {
        let (audio, _) = take();
        let at = (print(&audio), Floor::OneNote);
        let found = |hiss: Option<Vec<f64>>| {
            Search::Done(Noise {
                rate: RATE,
                hum: None,
                hiss,
            })
        };
        let mut audition = Audition {
            noise: Some((at, found(None))),
            ..Default::default()
        };
        let why = audition.uncleaned(&audio, Some(Floor::OneNote));
        assert_eq!(why.as_deref(), Some(NO_QUIET), "nothing quiet to measure");
        assert_eq!(
            audition.uncleaned(&audio, None),
            None,
            "not set to be cleaned"
        );
        assert_eq!(
            audition.uncleaned(&audio, Some(Floor::Take)),
            None,
            "another floor's search is not this one's"
        );
        assert_eq!(
            audition.caption(&audio, Some(Floor::OneNote)),
            Some(not_cleaned(NO_QUIET))
        );
        audition.noise = Some((at, found(Some(vec![1e-9; 4]))));
        assert_eq!(audition.uncleaned(&audio, Some(Floor::OneNote)), None);
        assert_eq!(
            audition.caption(&audio, Some(Floor::OneNote)).as_deref(),
            Some("hiss taken out above the note as it dies; the sound under it kept"),
            "a cleaned take says so too"
        );
        assert_eq!(audition.caption(&audio, None), None);
        let died = "the noise search stopped: out of memory".to_string();
        audition.noise = Some((at, Search::Lost(died.clone())));
        assert_eq!(audition.uncleaned(&audio, Some(Floor::OneNote)), Some(died));
        assert_eq!(
            not_cleaned(NO_QUIET),
            "hum and hiss not found: no quiet stretch to measure; heard as recorded"
        );
    }

    #[test]
    fn a_note_s_loudest_layer_plays_as_recorded_and_fades_along_its_loop() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap();
        let held = sounding.held();
        let second = RATE as usize;
        assert!((db(peak(&held[..second / 10])) - db(0.5)).abs() < 0.1);
        assert!(held.len() > 4 * second, "the loop plays on past the attack");
        let at = |s: usize| db(peak(&held[s * second..s * second + second / 10]));
        let fell = at(3) - at(4);
        let expected = rules.loop_fading(60);
        assert!((fell - expected).abs() < 0.2, "{fell} vs {expected}");
    }

    /// ⚠️ With "Don't decay long notes", a held note keeps its recording's own decay and
    /// its loop holds its level, as the library built so plays it.
    #[test]
    fn a_note_that_does_not_decay_holds_its_level_along_its_loop() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer).decaying(false);
        let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap();
        let held = sounding.held();
        let second = RATE as usize;
        let at = |s: usize| db(peak(&held[s * second..s * second + second / 10]));
        assert!((at(3) - at(4)).abs() < 0.2, "{} vs {}", at(3), at(4));
        assert!(Sounding::rules(encode::Kind::Wurlitzer).loop_fading(60) > 0.2);
    }

    /// A hit whose take marks no release plays the one another WAV of its session lends, at
    /// the gap the build's trims give it, and at key-up as far under as its note has
    /// fallen; one of another rate is not used.
    #[test]
    fn a_release_from_another_wav_plays_under_its_trims_gap() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let at = |frame: u32| frame as usize;
        let span = cuts.release.clone().unwrap();
        let lent = Audio {
            rate: RATE,
            channels: 1,
            samples: audio.samples[at(span.start)..at(span.end)].to_vec(),
        };
        let bare = Cuts {
            release: None,
            ..cuts.clone()
        };
        let of = |lent: Option<(&Audio, f64)>| {
            Sounding::of(&audio, &bare, 60, &rules, None, 0.0, true, lent)
        };
        assert!(of(None).unwrap().release().is_none(), "none of its own");
        let under = encode::RELEASE_UNDER_ATTACK;
        let borrowed = of(Some((&lent, under))).unwrap();
        let alone = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, false, None).unwrap();
        assert_eq!(
            borrowed.release(),
            alone.release(),
            "Release alone plays it at the trims' gap"
        );
        let level = |frames: &[f32]| layers::level(frames, 1, RATE).unwrap();
        let held = borrowed.held();
        let early = borrowed.key_off(&held, RATE as usize / 10).unwrap();
        let dropped = level(borrowed.release().unwrap()) - level(&early);
        assert!(
            dropped.abs() < 0.5,
            "a short note's key-off plays whole: {dropped} dB under"
        );
        assert!(
            borrowed.let_go(&[], 0).iter().all(|&v| v == 0.0),
            "a note that has played out leaves no key-off"
        );
        let level = |sounding: &Sounding| level(sounding.release().unwrap());
        let other_rate = Audio {
            rate: RATE / 2,
            ..lent.clone()
        };
        assert!(of(Some((&other_rate, under))).unwrap().release().is_none());

        // One the build plays further under, as it does a release recorded quieter than
        // the session's others, plays that much further under here too.
        let quieter = of(Some((&lent, under + 6.0))).unwrap();
        let lower = level(&borrowed) - level(&quieter);
        assert!((lower - 6.0).abs() < 0.01, "{lower} dB lower");
    }

    /// A 2 s note falling 12 dB a second, looped over a half second.
    fn decaying(looped: Range<u32>) -> (Audio, Cuts) {
        let samples = (tone(100.0, 2.0, 0.8).into_iter().enumerate())
            .map(|(i, v)| v * 10f32.powf(-12.0 * i as f32 / RATE as f32 / 20.0))
            .collect();
        let cuts = Cuts {
            attack: Some(0..2 * RATE),
            looped: Some(looped),
            ..Cuts::default()
        };
        let audio = Audio {
            rate: RATE,
            channels: 1,
            samples,
        };
        (audio, cuts)
    }

    /// Loop wrap lifts a loop deep in a decaying note to 15% under the attack's loudest,
    /// 20·log10(1/0.85) = 1.41 dB, and nothing it plays is louder: not when the lead-in
    /// would reach back before the loop, nor when it would reach the strike.
    #[test]
    fn loop_wrap_plays_the_loop_just_under_the_attack() {
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        for looped in [3 * RATE / 2..2 * RATE, 2 * RATE / 5..9 * RATE / 10] {
            let (audio, cuts) = decaying(looped.clone());
            let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap();
            let attack = peak(&sounding.attack);
            let wrap = sounding.wrap().unwrap();
            let gap = db(attack) - db(peak(&wrap));
            assert!(
                (gap - 1.41).abs() < 0.05,
                "{looped:?}: {gap} dB under the attack"
            );
        }
    }

    /// Don't decay long notes changes how Play hit holds a note, and not what Loop wrap
    /// plays.
    #[test]
    fn decay_is_heard_in_the_held_note_and_not_in_the_wrap() {
        let (audio, cuts) = decaying(3 * RATE / 2..2 * RATE);
        let sounding = |decays: bool| {
            let rules = Sounding::rules(encode::Kind::Grand).decaying(decays);
            Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap()
        };
        let (decaying, held) = (sounding(true), sounding(false));
        assert!(decaying.held() != held.held(), "Play hit differs");
        assert_eq!(decaying.wrap(), held.wrap(), "Loop wrap does not");
    }

    /// A silent loop, whose lift would be 0/0, is played as silence, not as NaN.
    #[test]
    fn loop_wrap_over_silence_plays_silence() {
        let (mut audio, cuts) = decaying(3 * RATE / 2..2 * RATE);
        audio.samples.fill(0.0);
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap();
        let wrap = sounding.wrap().unwrap();
        assert!(
            wrap.iter().all(|&v| v == 0.0),
            "{:?}",
            wrap.iter().find(|v| **v != 0.0)
        );
    }

    #[test]
    fn key_up_fades_the_attack_away_and_plays_the_release_at_its_balance() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap();
        let held = sounding.held();
        let after = sounding.let_go(&held, RATE as usize);
        let release = sounding.release().unwrap();
        let key_off = sounding.key_off(&held, RATE as usize).unwrap();
        let tail = RATE as usize / 5;
        assert_eq!(
            after[tail..release.len()],
            key_off[tail..],
            "the attack is gone"
        );
        let (attack_db, release_db) = (
            layers::level(&held, 1, RATE).unwrap(),
            layers::level(release, 1, RATE).unwrap(),
        );
        let recorded = 20.0 * (0.5f64 / 0.01).log10();
        let under = encode::release_under(recorded);
        assert!(
            (attack_db - release_db - under).abs() < 0.5,
            "{} under, the build plays it {under} under",
            attack_db - release_db
        );

        // ⚠️ A release in a file of its own has no known balance with its attack, and
        // plays as the build plays such a release.
        let alone = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, false, None).unwrap();
        let release_db = layers::level(alone.release().unwrap(), 1, RATE).unwrap();
        let under = encode::RELEASE_UNDER_ATTACK;
        assert!(
            (attack_db - release_db - under).abs() < 0.5,
            "{} under, the build plays it {under} under",
            attack_db - release_db
        );
    }

    /// A key-off plays as far under as its note has fallen at key-up: the later the key
    /// is let go on a dying note, the quieter it is, by the note's own fall.
    #[test]
    fn a_key_off_follows_its_note_s_level_at_key_up() {
        let second = RATE as usize;
        let mut samples: Vec<f32> = tone(100.0, 2.0, 0.5)
            .iter()
            .enumerate()
            .map(|(i, v)| v * 10f32.powf(-10.0 * i as f32 / RATE as f32 / 20.0))
            .collect();
        samples.extend(tone(100.0, 0.5, 0.01));
        let audio = Audio {
            rate: RATE,
            channels: 1,
            samples,
        };
        let cuts = Cuts {
            attack: Some(0..2 * RATE),
            release: Some(2 * RATE..5 * RATE / 2),
            ..Cuts::default()
        };
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap();
        let held = sounding.held();
        let level = |frames: &[f32]| layers::level(frames, 1, RATE).unwrap();
        let rms = |at: usize| {
            let w = &held[at - second / 100..at];
            (w.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / w.len() as f64).sqrt()
        };
        let (early, late) = (second / 10, 3 * second / 2);
        let fallen = 20.0 * (rms(early) / rms(late)).log10();
        assert!(fallen > 10.0, "the note falls {fallen} dB");
        let off = |at: usize| level(&sounding.key_off(&held, at).unwrap());
        let quieter = off(early) - off(late);
        assert!(
            (quieter - fallen).abs() < 0.5,
            "key-off {quieter} dB quieter, the note fell {fallen} dB"
        );
        let whole = level(sounding.release().unwrap());
        let under = whole - off(late);
        let from_loudest = level(&held) - 20.0 * rms(late).log10();
        assert!(
            (under - from_loudest).abs() < 0.5,
            "a late key-off plays {under} dB under the release, the note fell {from_loudest} dB"
        );
    }

    /// Key-up takes a note away at the rate the build states for its kind and root: 100 dB
    /// at 40 dB in 31.6 ms is 79.0 ms for a clavinet, and in 263.9 ms is 659.8 ms for an
    /// upright's lowest key.
    #[test]
    fn key_up_fades_at_the_rate_its_kind_and_root_are_built_with() {
        let (audio, cuts) = take();
        let bare = Cuts {
            release: None,
            ..cuts
        };
        let faded_for = |kind: encode::Kind, root: u8| {
            let rules = Sounding::rules(kind);
            let sounding =
                Sounding::of(&audio, &bare, root, &rules, None, 0.0, true, None).unwrap();
            let held = sounding.held();
            sounding.let_go(&held, RATE as usize / 10).len()
        };
        let ms = |frames: usize| frames as f64 * 1000.0 / f64::from(RATE);
        assert!((ms(faded_for(encode::Kind::Clavinet, 60)) - 79.0).abs() < 0.5);
        assert!((ms(faded_for(encode::Kind::Upright, 21)) - 659.8).abs() < 0.5);
    }

    /// A fade a file marks from outside its attack plays, from the attack's nearer end.
    #[test]
    fn a_fade_from_outside_its_attack_plays() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let second = RATE;
        for fade in [0..2 * second, 3 * second..4 * second] {
            let cuts = Cuts {
                attack: Some(second..2 * second),
                looped: None,
                fade: Some(fade),
                ..cuts.clone()
            };
            assert!(Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).is_some());
        }
    }

    #[test]
    fn a_key_over_the_damper_rings_on_at_key_up() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let sounding = Sounding::of(
            &audio,
            &cuts,
            rules.damper_top + 1,
            &rules,
            None,
            0.0,
            true,
            None,
        )
        .unwrap();
        let held = sounding.held();
        let after = sounding.let_go(&held, RATE as usize);
        assert_eq!(after.len(), held.len() - RATE as usize);
    }

    #[test]
    fn the_wrap_cycles_the_loop_at_one_level() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let wrap = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None)
            .unwrap()
            .wrap()
            .unwrap();
        let second = RATE as usize;
        let at = |s: usize| peak(&wrap[s * second..s * second + second / 10]);
        assert!((db(at(1)) - db(at(20))).abs() < 0.1);
        let none = Cuts {
            looped: None,
            ..take().1
        };
        assert!(
            Sounding::of(&audio, &none, 60, &rules, None, 0.0, true, None)
                .unwrap()
                .wrap()
                .is_none()
        );
    }

    /// A layer recorded 12 dB under its root's loudest plays 6 dB under it.
    #[test]
    fn a_softer_layer_keeps_half_its_gap_to_the_loudest() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let louder = 0.5 * 10f32.powf(12.0 / 20.0);
        let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, louder, true, None).unwrap();
        let held = sounding.held();
        let start = db(peak(&held[..RATE as usize / 10]));
        assert!((start - (db(louder) - 6.0)).abs() < 0.1, "{start}");
    }

    /// A click holds the key through the attack and once round the loop; without a
    /// loop, to the attack's end.
    #[test]
    fn a_click_lets_the_key_go_once_the_loop_has_gone_round() {
        let (audio, cuts) = take();
        let rules = Sounding::rules(encode::Kind::Wurlitzer);
        let sounding = Sounding::of(&audio, &cuts, 60, &rules, None, 0.0, true, None).unwrap();
        let found = sounding.looped.clone().unwrap();
        assert_eq!(sounding.tapped(), 2 * found.end - found.start);
        assert!(
            sounding.tapped() <= sounding.held().len(),
            "within what is held"
        );
        let none = Cuts {
            looped: None,
            ..take().1
        };
        let sounding = Sounding::of(&audio, &none, 60, &rules, None, 0.0, true, None).unwrap();
        assert_eq!(sounding.tapped(), sounding.frames());
    }
}
