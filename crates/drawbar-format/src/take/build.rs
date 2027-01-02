//! A take's regions as the strokes a library is built from: each region cleaned, its
//! ends and loop shaped, the take's lowest and highest roots pitched out to reach every
//! key, and each stroke's layer value, gain and release balance. [`prepared`] does it
//! all, so every caller builds a take alike.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{malformed, Result};
use crate::formats::npno::encode::{
    self, parse_stroke_name, Clash, Kind, LayerClash, LayerTag, Recording, Stem, FADE_SUFFIX,
};
use crate::formats::npno::{Bank, Version};
use crate::note;
use crate::take::clean::{self, Noise};
use crate::take::detect::Floor;
use crate::take::layers::{self, TAKE_PEAK_DB};
use crate::take::{plan, resample, sustain};
use crate::wav::{self, Audio, Loop, Marks, Pcm16, Region};

/// One take a build reads.
pub struct Take<'a> {
    /// The name errors give it: its path.
    pub file: &'a str,
    pub audio: &'a Audio,
    pub marks: &'a Marks,
    /// Whether its strokes are cleaned of its hum and hiss, as its editor last said;
    /// raw, they are built as recorded.
    pub clean: bool,
    /// How its noise floor is read before it is cleaned, as prep read it.
    pub floor: Floor,
}

/// A region of a take as a stroke, and what its label says the stroke is.
pub struct Stroke<'a> {
    /// The name of the take it is a region of.
    pub file: &'a str,
    pub take: &'a Audio,
    pub region: &'a Region,
    /// Its frames as the build cleans them, interleaved.
    pub audio: Vec<f32>,
    /// The loop it holds, and the frame its fade starts at, both counted from its start.
    pub sample_loop: Option<Loop>,
    pub fade: Option<u32>,
    /// Semitones it is pitched by, to play a root the take does not hold.
    pub shift: i32,
    pub root: u8,
    pub bank: Bank,
    pub layer: LayerTag,
}

impl Stroke<'_> {
    /// Its region's label, with the shift of a pitched one.
    pub fn name(&self) -> String {
        match self.shift {
            0 => self.region.label.clone(),
            shift => format!("{} {shift:+}", self.region.label),
        }
    }

    /// The stroke as an error names it.
    pub fn whose(&self) -> String {
        format!("{}: region {:?}", self.file, self.region.label)
    }

    /// How loud it is, as [`layers::level`] measures it: none when silent.
    pub fn level(&self) -> Option<f64> {
        layers::level(&self.audio, usize::from(self.take.channels), self.take.rate)
    }

    /// Its loudest sample a library plays, as [`played_peak`] finds it.
    pub fn peak(&self) -> f32 {
        played_peak(
            &self.audio,
            usize::from(self.take.channels.max(1)),
            self.sample_loop,
        )
    }

    /// Its audio shaped, raised by `gain` and dithered to 16 bits, as [`cut`] makes it.
    pub fn pcm(&self, gain: f32) -> Pcm16 {
        cut(
            self.take,
            &self.audio,
            self.bank,
            self.sample_loop,
            self.fade,
            gain,
            dither_seed(self.root, self.bank, self.layer),
        )
    }
}

/// The loudest of `samples`, `channels` interleaved, that a library plays: those up to
/// the end of `sample_loop`, after which nothing is coded, or all where there is none.
pub fn played_peak(samples: &[f32], channels: usize, sample_loop: Option<Loop>) -> f32 {
    let played = match sample_loop {
        Some(held) => &samples[..((held.end as usize + 1) * channels).min(samples.len())],
        None => samples,
    };
    played.iter().fold(0.0, |most, x| f32::max(most, x.abs()))
}

/// `frames`, a region of `take` holding a stroke of `bank`, shaped, raised by `gain`
/// and dithered to 16-bit PCM with the noise `seed` picks, with `sample_loop` counted
/// from its start.
///
/// An attack fades in over 0.3 ms, and a release over 5 ms, fading out over at most
/// 40 ms. A looped region's loop is evened out and crossfaded so its end meets its
/// start. A region that fades from frame `fade` fades to silence at its end and loops
/// on silence after it.
pub fn cut(
    take: &Audio,
    frames: &[f32],
    bank: Bank,
    sample_loop: Option<Loop>,
    fade: Option<u32>,
    gain: f32,
    seed: u64,
) -> Pcm16 {
    let channels = usize::from(take.channels.max(1));
    let (mut shaped, sample_loop) = sustain::shaped(
        frames,
        channels,
        take.rate,
        bank == Bank::Release,
        sample_loop,
        fade,
    );
    for v in &mut shaped {
        *v *= gain;
    }
    Pcm16 {
        rate: take.rate,
        channels: take.channels,
        samples: wav::dithered(&shaped, seed),
        sample_loop,
    }
}

/// The dither noise of a stroke's audio, its own: its root, bank and layer pick it.
pub fn dither_seed(root: u8, bank: Bank, layer: LayerTag) -> u64 {
    let layer = match layer {
        LayerTag::Index(index) => index,
        LayerTag::Value(value) => value,
    };
    u64::from(root) << 16 | u64::from(bank.code()) << 8 | u64::from(layer)
}

/// Sorts strokes by root, bank, layer and name.
fn in_stroke_order(strokes: &mut [Stroke]) {
    strokes.sort_by_key(|s| (s.root, s.bank.code(), s.layer, s.name()));
}

impl<'a> Take<'a> {
    /// The take at `file` as its `settings` say it is built: cleaned unless its editor
    /// set it to raw, its noise floor read as prep read it. Settings stating a value this
    /// version does not know are refused, as the take would not be built as they say.
    pub fn stated(
        file: &'a str,
        audio: &'a Audio,
        marks: &'a Marks,
        settings: &wav::Settings,
    ) -> Result<Take<'a>> {
        if let Some(line) = settings.unknown_value() {
            return malformed(format!(
                "states {line}, which this version does not know how to build"
            ));
        }
        Ok(Take {
            file,
            audio,
            marks,
            clean: settings.clean != Some(false),
            floor: settings.floor.unwrap_or_default(),
        })
    }
}

/// The kind of instrument `takes` state, each a take's name and settings: the one they
/// agree on, or none where none states one. A kind that is none, or two that disagree,
/// are refused.
pub fn stated_kind<'s>(
    takes: impl IntoIterator<Item = (&'s str, &'s wav::Settings)>,
) -> Result<Option<Kind>> {
    let mut stated: Option<(Kind, &str)> = None;
    for (file, settings) in takes {
        let Some(word) = &settings.kind else {
            continue;
        };
        let Some(kind) = Kind::from_word(word) else {
            return malformed(format!(
                "{file}: states kind {word:?}, which is no kind of instrument"
            ));
        };
        match stated {
            Some((first, at)) if first != kind => {
                return malformed(format!(
                    "{at} states kind {}, but {file} states {}",
                    first.word(),
                    kind.word()
                ));
            }
            _ => stated = Some((kind, file)),
        }
    }
    Ok(stated.map(|(kind, _)| kind))
}

/// A take's stroke ready for the encoder: its layer value in the library, the gain
/// that brings it to the take's peak, and how far under its own attack a release
/// plays.
pub struct Prepared<'a> {
    pub stroke: Stroke<'a>,
    pub value: u8,
    pub gain: f32,
    pub under_attack: Option<f64>,
}

impl Prepared<'_> {
    /// The stroke as the encoder takes it, and how many samples resampling clipped.
    pub fn recording(&self) -> Result<(Recording, usize)> {
        let pcm = self.stroke.pcm(self.gain);
        match recording(
            &pcm,
            self.stroke.root,
            self.stroke.bank,
            self.value,
            self.under_attack,
            self.stroke.shift,
        ) {
            Ok(made) => Ok(made),
            Err(e) => malformed(format!("{}: {e}", self.stroke.whose())),
        }
    }
}

/// The strokes of `takes` ready for a `version` library, in stroke order: each take's
/// regions cleaned as it says, given their layer values, and where `leveled`, as a
/// format 6 library from rules is, its lowest and highest roots pitched to reach the
/// keys beyond them, each stroke raised to the take's peak and each release balanced
/// under its attack. A layer value no velocity of `version` selects is refused.
pub fn prepared<'a>(
    takes: &[Take<'a>],
    version: Version,
    leveled: bool,
) -> Result<Vec<Prepared<'a>>> {
    let strokes = strokes(takes, leveled)?;
    let measured: Vec<Measured> = strokes.iter().map(Measured::of).collect();
    let set = settings(&measured, version, leveled)?;
    Ok(strokes
        .into_iter()
        .zip(set)
        .map(|(stroke, set)| Prepared {
            stroke,
            value: set.value,
            gain: set.gain,
            under_attack: set.under_attack,
        })
        .collect())
}

/// A stroke as the build measures it before it is cut: which it is, and its peak and
/// level as cleaned, and pitched where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    /// The name of the take it is a region of.
    pub file: String,
    pub label: String,
    /// Semitones it is pitched by.
    pub shift: i32,
    pub root: u8,
    pub bank: Bank,
    pub layer: LayerTag,
    pub peak: f32,
    pub level: Option<f64>,
}

impl Measured {
    pub fn of(stroke: &Stroke) -> Measured {
        Measured {
            file: stroke.file.to_string(),
            label: stroke.region.label.clone(),
            shift: stroke.shift,
            root: stroke.root,
            bank: stroke.bank,
            layer: stroke.layer,
            peak: stroke.peak(),
            level: stroke.level(),
        }
    }

    fn whose(&self) -> String {
        format!("{}: region {:?}", self.file, self.label)
    }
}

/// How a stroke is built: its layer value in the library, the gain its audio is raised
/// by, and how far under its own attack a release plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    pub value: u8,
    pub gain: f32,
    pub under_attack: Option<f64>,
}

/// How each of a set's strokes, `measured`, is built in a `version` library, in their
/// order, as [`prepared`] builds them. A layer value no velocity of `version` selects
/// is refused.
pub fn settings(measured: &[Measured], version: Version, leveled: bool) -> Result<Vec<Setting>> {
    let named: Vec<(u8, Bank, LayerTag)> = (measured.iter())
        .map(|stroke| (stroke.root, stroke.bank, stroke.layer))
        .collect();
    let values = match encode::layer_values(&named, version) {
        Ok(values) => values,
        Err(clash) => return malformed(clash_said(&clash)),
    };
    let highest = version.highest_played_layer();
    if let Some((stroke, value)) = measured.iter().zip(&values).find(|(_, &v)| v > highest) {
        return malformed(format!(
            "{}: no velocity selects layer value {value}; {highest} is the largest a key \
             of a format {} library ever sounds",
            stroke.whose(),
            version.number()
        ));
    }
    let balances = release_balance(measured, &values, leveled);
    let gains = gains(measured, leveled, &balances);
    Ok((values.into_iter().zip(gains).zip(balances))
        .map(|((value, gain), under_attack)| Setting {
            value,
            gain,
            under_attack,
        })
        .collect())
}

/// The roots of a set whose strokes are pitched, each with the root it is pitched to,
/// where the set's `roots` are built `leveled`: its lowest root down and its highest up,
/// toward the keys they do not reach, by at most an octave.
pub fn pitches(roots: &BTreeSet<u8>, leveled: bool) -> Vec<(u8, u8)> {
    let (Some(&lowest), Some(&highest), true) = (roots.first(), roots.last(), leveled) else {
        return Vec::new();
    };
    let mut wanted = Vec::new();
    if lowest > KEYS.0 + 12 {
        let to = (KEYS.0 + 12).max(lowest.saturating_sub(MOST_PITCHED as u8));
        wanted.push((lowest, to));
    }
    if highest < KEYS.1 - 1 {
        let to = (KEYS.1 - 1).min(highest + MOST_PITCHED as u8);
        wanted.push((highest, to));
    }
    wanted
}

/// The strokes of one take of a set, cleaned of `noise`, and those of the roots
/// `pitches` names pitched too, each measured: the first of a build's two reads of each
/// take, which [`settings`] reads.
pub fn measured(take: &Take, noise: Option<&Noise>, pitches: &[(u8, u8)]) -> Result<Vec<Measured>> {
    let mut out = Vec::new();
    each_stroke(take, noise, pitches, |stroke| {
        out.push(Measured::of(&stroke));
        Ok(())
    })?;
    Ok(out)
}

/// The recordings of one take of a set, cleaned of `noise`, each stroke built as `set`
/// says of it, by its label and shift, and handed to `each` as soon as it is cut, before
/// the next is: the second of a build's two reads of each take. Answers how many samples
/// resampling clipped.
pub fn recordings(
    take: &Take,
    noise: Option<&Noise>,
    pitches: &[(u8, u8)],
    set: impl Fn(&str, i32) -> Option<Setting>,
    mut each: impl FnMut(Recording) -> Result<()>,
) -> Result<usize> {
    let mut clipped = 0;
    each_stroke(take, noise, pitches, |stroke| {
        let Some(setting) = set(&stroke.region.label, stroke.shift) else {
            return malformed(format!("{}: not measured", stroke.whose()));
        };
        let prepared = Prepared {
            stroke,
            value: setting.value,
            gain: setting.gain,
            under_attack: setting.under_attack,
        };
        let (recording, cut) = prepared.recording()?;
        clipped += cut;
        each(recording)
    })?;
    Ok(clipped)
}

/// Hand `f` each stroke of `take`, cleaned of `noise`, and after each of a root
/// `pitches` names its pitched copy: one at a time, so only one stroke's audio is held.
fn each_stroke<'a>(
    take: &Take<'a>,
    noise: Option<&Noise>,
    pitches: &[(u8, u8)],
    mut f: impl FnMut(Stroke<'a>) -> Result<()>,
) -> Result<()> {
    let channels = usize::from(take.audio.channels.max(1));
    let total = take.audio.samples.len() / channels;
    let mut cuts = cuts(take.file, take.marks, total)?;
    cuts.sort_by_key(|cut| {
        (
            cut.root,
            cut.bank.code(),
            cut.layer,
            cut.region.label.clone(),
        )
    });
    for cut in cuts {
        let stroke = region_stroke(take.file, take.audio, cut, noise);
        let pitched = pitched(std::slice::from_ref(&stroke), pitches)?;
        f(stroke)?;
        for stroke in pitched {
            f(stroke)?;
        }
    }
    Ok(())
}

/// The noise a take is cleaned of, unless its editor set it to raw: measured once, and
/// handed to [`measured`] and [`recordings`].
pub fn noise(take: &Take) -> Option<Noise> {
    take.clean
        .then(|| Noise::of(&plan::mono(take.audio), take.audio.rate, take.floor))
}

/// Why the build refuses the layer names of `clash`'s root and bank.
pub fn clash_said(clash: &LayerClash) -> String {
    let what = format!("root {} {}", note::name(clash.root), clash.bank.name());
    match clash.how {
        Clash::BothForms => format!(
            "{what} names some of its layers by index (l..) and some by value \
             (v..); all layers of one root and bank must use the same form"
        ),
        Clash::Twice => format!("{what} names one of its layers twice"),
    }
}

/// `pcm`, a stroke of `root` and `bank` at layer value `value`, as the encoder takes
/// it: resampled to the instrument's rate with its loop, released `under_attack` its
/// attack, and pitched `shift` semitones from its recording. Also how many samples
/// resampling clipped.
pub fn recording(
    pcm: &Pcm16,
    root: u8,
    bank: Bank,
    value: u8,
    under_attack: Option<f64>,
    shift: i32,
) -> Result<(Recording, usize)> {
    let audio = encode::resample(
        &pcm.samples,
        usize::from(pcm.channels),
        pcm.rate,
        pcm.sample_loop,
    )?;
    Ok((
        Recording {
            root,
            bank,
            layer: value,
            channels: audio.channels,
            sustain: audio.sustain,
            under_attack,
            shift,
        },
        audio.clipped,
    ))
}

/// The strokes of `takes`, in stroke order: each take's regions, cleaned unless its
/// editor set it to raw, and, where `leveled`, its lowest and highest roots pitched to
/// reach the keys beyond them, as [`pitched_roots`] says.
fn strokes<'a>(takes: &[Take<'a>], leveled: bool) -> Result<Vec<Stroke<'a>>> {
    let mut out = Vec::new();
    for take in takes {
        out.extend(region_strokes(
            take.file,
            take.audio,
            take.marks,
            noise(take).as_ref(),
        )?);
    }
    if leveled {
        let pitched = pitched_roots(&out)?;
        out.extend(pitched);
    }
    in_stroke_order(&mut out);
    Ok(out)
}

/// A region of a take as the build cuts a stroke from it, before any audio is read:
/// what its label says the stroke is, the loop it holds and the frame its fade starts
/// at, both counted from its start.
#[derive(Clone, Debug, PartialEq)]
pub struct Cut<'a> {
    pub region: &'a Region,
    pub sample_loop: Option<Loop>,
    pub fade: Option<u32>,
    pub root: u8,
    pub bank: Bank,
    pub layer: LayerTag,
}

/// The strokes `marks` cuts from a take of `total` frames, named `file`, in the order
/// it holds them, each fade folded into the stroke it fades: every check a build makes
/// on a take's marks before it reads its audio, so an editor can make them on each edit.
///
/// Refused where a region is no stroke or runs past the audio, a loop crosses a
/// region's end or lies in no region or two, a fade does not end with the stroke it
/// fades or fades a release, a looped stroke or one faded already, a root and bank name
/// their layers both by index and by value or one layer twice, or no region is a stroke
/// at all.
pub fn cuts<'a>(file: &str, marks: &'a Marks, total: usize) -> Result<Vec<Cut<'a>>> {
    let named = |e: &dyn std::fmt::Display| format!("{file}: {e}");
    let mut out: Vec<Cut> = Vec::new();
    let mut fades = Vec::new();
    let regions = match marks.regions_with_loops() {
        Ok(regions) => regions,
        Err(e) => return malformed(named(&e)),
    };
    for (region, sample_loop) in regions {
        if let Some(stroke) = region.label.strip_suffix(FADE_SUFFIX) {
            fades.push((stroke, region));
            continue;
        }
        let Some((root, bank, layer)) =
            parse_stroke_name(&region.label, Stem::None).filter(|_| region.frames > 0)
        else {
            return malformed(named(&format!(
                "region {:?} at frame {} is no stroke: a region here must span frames \
                 and be labeled as a stroke's WAV is named, as in 060-b0-l00",
                region.label, region.start
            )));
        };
        if u64::from(region.start) + u64::from(region.frames) > total as u64 {
            return malformed(named(&format!(
                "region {:?} runs to frame {}, past the audio's end at frame {total}",
                region.label,
                u64::from(region.start) + u64::from(region.frames)
            )));
        }
        out.push(Cut {
            region,
            sample_loop,
            fade: None,
            root,
            bank,
            layer,
        });
    }
    for (stroke, fade) in fades {
        let refuse = |why: &str| named(&format!("region {:?} {why}", fade.label));
        let Some(owner) = out.iter_mut().find(|cut| cut.region.label == stroke) else {
            return malformed(refuse(&format!(
                "fades no stroke: no region is labeled {stroke:?}"
            )));
        };
        let end = |r: &Region| u64::from(r.start) + u64::from(r.frames);
        if fade.start < owner.region.start || end(fade) != end(owner.region) {
            return malformed(refuse(&format!(
                "must lie within {stroke:?} and end with it, where the fade reaches silence"
            )));
        }
        if owner.bank == Bank::Release || owner.sample_loop.is_some() || owner.fade.is_some() {
            return malformed(refuse(&format!(
                "fades {stroke:?}, which is a release, loops, or fades already; only an \
                 attack or resonance that does not loop fades"
            )));
        }
        owner.fade = Some(fade.start - owner.region.start);
    }
    if out.is_empty() {
        return malformed(named(&"no region to build a library from"));
    }
    let layers: Vec<(u8, Bank, LayerTag)> = (out.iter())
        .map(|cut| (cut.root, cut.bank, cut.layer))
        .collect();
    // A clash is found before any value is spread, so the version does not matter.
    if let Err(clash) = encode::layer_values(&layers, Version::V6) {
        return malformed(named(&clash_said(&clash)));
    }
    Ok(out)
}

/// The regions of `take`, named `file`, as [`cuts`] reads them, in stroke order, each
/// cleaned of the take's `noise` by its root's pitch, or as recorded where there is none.
fn region_strokes<'a>(
    file: &'a str,
    take: &'a Audio,
    marks: &'a Marks,
    noise: Option<&Noise>,
) -> Result<Vec<Stroke<'a>>> {
    let channels = usize::from(take.channels.max(1));
    let total = take.samples.len() / channels;
    let mut out: Vec<Stroke> = (cuts(file, marks, total)?.into_iter())
        .map(|cut| region_stroke(file, take, cut, noise))
        .collect();
    in_stroke_order(&mut out);
    Ok(out)
}

/// The region `cut` of `take`, named `file`, as a stroke, cleaned of `noise` by its
/// root's pitch, or as recorded where there is none.
fn region_stroke<'a>(
    file: &'a str,
    take: &'a Audio,
    cut: Cut<'a>,
    noise: Option<&Noise>,
) -> Stroke<'a> {
    let channels = usize::from(take.channels.max(1));
    let region = cut.region;
    let audio = match noise {
        Some(noise) => noise.stroke(
            &take.samples,
            channels,
            region.start as usize,
            region.frames as usize,
            clean::f0(cut.root),
        ),
        None => {
            let at = |frame: u32| (frame as usize * channels).min(take.samples.len());
            take.samples[at(region.start)..at(region.start + region.frames)].to_vec()
        }
    };
    Stroke {
        file,
        take,
        region,
        audio,
        sample_loop: cut.sample_loop,
        fade: cut.fade,
        shift: 0,
        root: cut.root,
        bank: cut.bank,
        layer: cut.layer,
    }
}

/// The gain each stroke's audio is raised or lowered by before it is rounded to 16
/// bits, in the order `strokes` came in.
///
/// A format 6 library built from rules plays each stroke at the level of its root's
/// loudest layer, whatever the stroke's own level, and each root at its loudest layer's
/// audio level. So every region of a take is brought to one peak: a soft layer keeps
/// its detail above the 16-bit steps, and a root recorded quieter plays as loud as the
/// others. Kept at their recorded levels instead, a take's treble roots sounded dead.
/// Confirmed on hardware. In any other library a stroke plays at its own level, so
/// nothing changes.
///
/// The releases whose `balances` with their attack are not known, as releases in files
/// of their own are, share one gain instead: the one that brings the loudest of them to
/// the peak, so their audio keeps its recorded balance. Not compared by ear.
fn gains(strokes: &[Measured], leveled: bool, balances: &[Option<f64>]) -> Vec<f32> {
    let peaks: Vec<(Bank, f32)> = (strokes.iter())
        .map(|stroke| (stroke.bank, stroke.peak))
        .collect();
    peak_gains(&peaks, leveled, balances)
}

/// The gain each stroke is raised or lowered by, as a take's regions are, for strokes
/// given by their bank and loudest sample, `peaks`, as a folder of one WAV per stroke
/// gives them. `balances` holds one entry per stroke.
pub fn peak_gains(peaks: &[(Bank, f32)], leveled: bool, balances: &[Option<f64>]) -> Vec<f32> {
    let target = 10f32.powf(TAKE_PEAK_DB as f32 / 20.0);
    let raise = |peak: f32| match leveled && peak > 0.0 {
        true => target / peak,
        false => 1.0,
    };
    let shares = |at: usize| {
        let (bank, peak) = peaks[at];
        bank == Bank::Release && balances[at].is_none() && peak > 0.0
    };
    let peaks: Vec<f32> = peaks.iter().map(|&(_, peak)| peak).collect();
    let loudest = (0..peaks.len())
        .filter(|&at| shares(at))
        .map(|at| peaks[at])
        .reduce(f32::max);
    (0..peaks.len())
        .map(|at| match (shares(at), loudest) {
            (true, Some(loudest)) => raise(loudest),
            _ => raise(peaks[at]),
        })
        .collect()
}

/// The lowest and highest keys a take's roots are pitched out toward: the instrument's
/// 88.
const KEYS: (u8, u8) = (21, 108);

/// The furthest a root is pitched to play keys its take does not reach, in semitones.
const MOST_PITCHED: i32 = 12;

/// Extra roots that reach the keys a take's lowest and highest roots do not, each the
/// strokes of that root pitched, for a format 6 library built from rules.
///
/// A root plays from 12 semitones under it to one over, and a key past them is silent.
/// The lowest root's strokes are pitched down to the root that reaches [`KEYS`]' lowest,
/// and the highest's up to the one that reaches its highest, by at most
/// [`MOST_PITCHED`] semitones.
fn pitched_roots<'a>(strokes: &[Stroke<'a>]) -> Result<Vec<Stroke<'a>>> {
    let roots: BTreeSet<u8> = strokes.iter().map(|stroke| stroke.root).collect();
    pitched(strokes, &pitches(&roots, true))
}

/// The strokes of each root of `pitches` among `strokes`, pitched to the root it names,
/// each as it plays: past its loop's end, its loop again from the start.
fn pitched<'a>(strokes: &[Stroke<'a>], pitches: &[(u8, u8)]) -> Result<Vec<Stroke<'a>>> {
    let mut out = Vec::new();
    for &(from, to) in pitches {
        let shift = i32::from(to) - i32::from(from);
        for stroke in strokes.iter().filter(|stroke| stroke.root == from) {
            let take = stroke.take;
            let channels = usize::from(take.channels.max(1));
            let before = stroke.audio.len() / channels;
            let samples = match stroke.sample_loop {
                Some(held) => held.playing_on(&stroke.audio, channels, before),
                None => stroke.audio.clone(),
            };
            let pitched = match resample::pitched(
                &Audio {
                    rate: take.rate,
                    channels: take.channels,
                    samples,
                },
                shift,
            ) {
                Ok(pitched) => pitched,
                Err(e) => return malformed(format!("{}: {e}", stroke.whose())),
            };
            let frames = pitched.frames() as u32;
            let scale = |at: u32| {
                ((f64::from(at) * f64::from(frames) / before as f64).round() as u32).min(frames)
            };
            out.push(Stroke {
                file: stroke.file,
                take,
                region: stroke.region,
                audio: pitched.samples,
                sample_loop: stroke.sample_loop.map(|found| {
                    let start = scale(found.start).min(frames.saturating_sub(1));
                    // A loop's end is its last frame: the one before the frame after it.
                    let end = scale(found.end + 1).saturating_sub(1).max(start);
                    Loop {
                        start,
                        end,
                        ..found
                    }
                }),
                fade: stroke.fade.map(scale),
                shift,
                root: to,
                bank: stroke.bank,
                layer: stroke.layer,
            });
        }
    }
    Ok(out)
}

/// How far under its own attack each release region was recorded, in the order
/// `strokes` came in, with `values` their layer values: under the attack region of its
/// root at its layer value in the same file. None for every other stroke, for a release
/// with no such attack, and unless `leveled`, as [`gains`] says.
///
/// One recording holds both strokes, so their balance is the instrument's: a format 6
/// library from rules plays the release at it, lifted as quiet key-offs need. A release
/// in a file of its own may have been leveled apart from its attack, so its balance is
/// not known.
fn release_balance(strokes: &[Measured], values: &[u8], leveled: bool) -> Vec<Option<f64>> {
    let attacks: BTreeMap<(u8, u8, &str), f64> = strokes
        .iter()
        .zip(values)
        .filter(|(stroke, _)| stroke.bank == Bank::Attack)
        .filter_map(|(stroke, &value)| {
            Some(((stroke.root, value, stroke.file.as_str()), stroke.level?))
        })
        .collect();
    strokes
        .iter()
        .zip(values)
        .map(|(stroke, &value)| match (leveled, stroke.bank) {
            (true, Bank::Release) => {
                Some(attacks.get(&(stroke.root, value, stroke.file.as_str()))? - stroke.level?)
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::npno;
    use crate::formats::predictor::DIFFERENCE;
    use std::f64::consts::TAU;

    /// A root's attack region, `frames` frames of a tone, with a loop ending on its last
    /// frame and a fade from its middle.
    fn region_stroke<'a>(take: &'a Audio, region: &'a Region, root: u8) -> Stroke<'a> {
        let frames = region.frames;
        Stroke {
            file: "take.wav",
            take,
            region,
            audio: take.samples.clone(),
            sample_loop: Some(Loop::forward(frames / 2, frames - 1)),
            fade: Some(frames / 2),
            shift: 0,
            root,
            bank: Bank::Attack,
            layer: LayerTag::Index(0),
        }
    }

    /// A take of a tone at `root`, its attack and release regions at layer `l00`, and a
    /// softer attack at `l01`, after a quiet start.
    fn tone_take(root: u8) -> (Audio, Marks) {
        let rate = 35_002u32;
        let f = 440.0 * 2f32.powf((f32::from(root) - 69.0) / 12.0);
        let samples = (0..rate * 3)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let loud = if i < rate / 2 {
                    0.0
                } else if i < 2 * rate {
                    0.5
                } else {
                    0.1
                };
                loud * (std::f32::consts::TAU * f * t).sin() + 1e-4 * ((i * 7919) % 13) as f32
            })
            .collect();
        let region = |start: u32, frames: u32, label: String| Region {
            start,
            frames,
            label,
        };
        let marks = Marks {
            regions: vec![
                region(rate / 2, rate, format!("{root:03}-b0-l00")),
                region(3 * rate / 2, rate / 4, format!("{root:03}-b2-l00")),
                region(2 * rate, rate / 2, format!("{root:03}-b0-l01")),
            ],
            loops: Vec::new(),
        };
        (
            Audio {
                rate,
                channels: 1,
                samples,
            },
            marks,
        )
    }

    /// Built a take at a time, measured first and then cut, a set's recordings are
    /// those [`prepared`] makes of every take at once, pitched roots included.
    #[test]
    fn a_set_built_a_take_at_a_time_is_the_set_built_whole() {
        let held = [tone_take(60), tone_take(64)];
        let takes: Vec<Take> = (held.iter().enumerate())
            .map(|(i, (audio, marks))| Take {
                file: ["a.wav", "b.wav"][i],
                audio,
                marks,
                clean: i == 0,
                floor: Floor::Take,
            })
            .collect();
        let whole: Vec<Recording> = (prepared(&takes, Version::V6, true).unwrap().iter())
            .map(|prepared| prepared.recording().unwrap().0)
            .collect();

        let roots: BTreeSet<u8> = (held.iter())
            .flat_map(|(audio, marks)| {
                cuts("", marks, audio.frames())
                    .unwrap()
                    .into_iter()
                    .map(|cut| cut.root)
            })
            .collect();
        let pitches = pitches(&roots, true);
        let noises: Vec<Option<Noise>> = takes.iter().map(noise).collect();
        let measured: Vec<Measured> = (takes.iter().zip(&noises))
            .flat_map(|(take, noise)| measured(take, noise.as_ref(), &pitches).unwrap())
            .collect();
        let set = settings(&measured, Version::V6, true).unwrap();
        let find = |file: &str, label: &str, shift: i32| {
            (measured.iter().zip(&set))
                .find(|(m, _)| m.file == file && m.label == label && m.shift == shift)
                .map(|(_, set)| *set)
        };
        let mut streamed: Vec<Recording> = Vec::new();
        for (take, noise) in takes.iter().zip(&noises) {
            let set = |label: &str, shift: i32| find(take.file, label, shift);
            recordings(take, noise.as_ref(), &pitches, set, |recording| {
                streamed.push(recording);
                Ok(())
            })
            .unwrap();
        }
        let key = |r: &Recording| (r.root, r.bank.code(), r.layer);
        let mut whole = whole;
        whole.sort_by_key(key);
        streamed.sort_by_key(key);
        assert_eq!(whole.len(), 12, "6 strokes and 6 pitched");
        assert_eq!(streamed.len(), whole.len());
        for (a, b) in whole.iter().zip(&streamed) {
            assert_eq!(key(a), key(b));
            assert_eq!(a.channels, b.channels, "{:?}", key(a));
            assert_eq!(
                a.sustain.map(|l| (l.start(), l.length())),
                b.sustain.map(|l| (l.start(), l.length()))
            );
            assert_eq!(
                a.under_attack.map(f64::to_bits),
                b.under_attack.map(f64::to_bits)
            );
            assert_eq!(a.shift, b.shift);
        }
    }

    /// A release recorded 20 dB under its attack in one file is balanced at that gap;
    /// the same release in a file of its own has no known balance.
    #[test]
    fn a_release_is_balanced_only_against_the_attack_in_its_own_file() {
        let take = Audio {
            rate: 35_002,
            channels: 1,
            samples: (0..35_002).map(|i| (i as f32 / 20.0).sin() / 2.0).collect(),
        };
        let region = Region {
            start: 0,
            frames: 35_002,
            label: "060-b0-l00".into(),
        };
        let attack = region_stroke(&take, &region, 60);
        let release = |file: &'static str| Stroke {
            file,
            bank: Bank::Release,
            sample_loop: None,
            fade: None,
            audio: take.samples.iter().map(|v| v / 10.0).collect(),
            ..region_stroke(&take, &region, 60)
        };
        let (same, own) = (release("take.wav"), release("060-b2-l00.wav"));
        let measured: Vec<Measured> = [&attack, &same, &own].map(Measured::of).into();
        let balances = release_balance(&measured, &[0, 0, 0], true);
        let under = balances[1].expect("a release beside its attack is balanced");
        assert!((under - 20.0).abs() < 0.5, "{under} dB under its attack");
        assert_eq!(balances[2], None, "a release in a file of its own");
    }

    #[test]
    fn a_pitched_root_keeps_its_loop_inside_its_frames_and_reaches_the_keys() {
        for frames in [99u32, 100, 101, 1001] {
            let take = Audio {
                rate: 35_002,
                channels: 1,
                samples: (0..frames).map(|i| (i as f32 / 20.0).sin() / 2.0).collect(),
            };
            let region = Region {
                start: 0,
                frames,
                label: "060-b0-l00".into(),
            };
            let pitched = pitched_roots(&[region_stroke(&take, &region, 60)]).unwrap();
            let roots: Vec<(u8, i32)> = pitched.iter().map(|s| (s.root, s.shift)).collect();
            assert_eq!(roots, [(48, -12), (72, 12)], "{frames} frames");
            for stroke in &pitched {
                let (Some(found), Some(fade)) = (stroke.sample_loop, stroke.fade) else {
                    panic!("the loop and fade are kept");
                };
                let len = stroke.audio.len() as u32;
                assert!(
                    found.start <= found.end && found.end < len && fade <= len,
                    "{frames} frames pitched to {}: loop {found:?}, fade {fade}, {len} frames",
                    stroke.root
                );
            }
        }
    }

    #[test]
    fn no_root_is_pitched_where_the_take_reaches_the_keys_or_holds_none() {
        assert!(pitched_roots(&[]).unwrap().is_empty());
        let take = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.0; 100],
        };
        let low = Region {
            start: 0,
            frames: 100,
            label: "033-b0-l00".into(),
        };
        let high = Region {
            label: "107-b0-l00".into(),
            ..low.clone()
        };
        let strokes = [
            region_stroke(&take, &low, 33),
            region_stroke(&take, &high, 107),
        ];
        assert!(pitched_roots(&strokes).unwrap().is_empty());
    }

    /// Leveled, every stroke is brought to the take's one peak, a silent one left as it
    /// is; otherwise each keeps its level.
    #[test]
    fn leveled_strokes_are_brought_to_one_peak() {
        let take = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.0; 100],
        };
        let region = Region {
            start: 0,
            frames: 100,
            label: "060-b0-l00".into(),
        };
        let at = |peak: f32| Stroke {
            audio: vec![0.0, -peak, peak / 2.0],
            ..region_stroke(&take, &region, 60)
        };
        let strokes = [at(0.5), at(0.05), at(0.0)];
        let refs: Vec<Measured> = strokes.iter().map(Measured::of).collect();
        let target = 10f32.powf(TAKE_PEAK_DB as f32 / 20.0);
        let raised = gains(&refs, true, &[None; 3]);
        assert!((raised[0] * 0.5 - target).abs() < 1e-6, "{raised:?}");
        assert!((raised[1] * 0.05 - target).abs() < 1e-6, "{raised:?}");
        assert_eq!(raised[2], 1.0, "silence is not raised");
        assert_eq!(gains(&refs, false, &[None; 3]), [1.0; 3]);
    }

    /// The audio after a stroke's loop end is never coded, so a click there does not set
    /// its peak.
    #[test]
    fn a_stroke_peaks_on_the_audio_a_library_plays() {
        let take = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.0; 100],
        };
        let region = Region {
            start: 0,
            frames: 100,
            label: "060-b0-l00".into(),
        };
        let clicked = |sample_loop| Stroke {
            audio: vec![0.0, -0.1, 0.05, 1.0],
            sample_loop,
            fade: None,
            ..region_stroke(&take, &region, 60)
        };
        assert_eq!(clicked(Some(Loop::forward(1, 2))).peak(), 0.1);
        assert_eq!(clicked(None).peak(), 1.0, "unlooped, it plays to its end");
    }

    /// Each frame `audio` codes in blocks of `block_bytes`: its difference order, and its
    /// residual in each of `channels`.
    fn coded(audio: &[u8], block_bytes: usize, channels: usize) -> Vec<(usize, Vec<i64>)> {
        let mut out = Vec::new();
        for block in audio.chunks_exact(block_bytes) {
            let (width, order) = (block[1] & 0x1f, usize::from(block[1] >> 5));
            let bit = |at: usize| {
                let word = &block[2 + at / 16 * 2..][..2];
                i64::from(u16::from_be_bytes([word[0], word[1]]) >> (at % 16) & 1)
            };
            let wide = usize::from(width);
            let residual = |at: usize| {
                let bits: i64 = (0..wide).map(|b| bit(at * wide + b) << b).sum();
                bits - (bit(at * wide + wide - 1) << wide)
            };
            let owned =
                npno::codec::block_frames(width, block_bytes, channels) - npno::codec::OVERLAP;
            out.extend((0..owned).map(|frame| {
                let each = (0..channels).map(|c| residual(frame * channels + c));
                (order, each.collect())
            }));
        }
        out
    }

    /// Channel `c` of `frames` of `coded`, played in that order after the four frames
    /// `before` them, oldest first: each predicted from the ones played before it.
    fn decoded(
        coded: &[(usize, Vec<i64>)],
        c: usize,
        before: [i64; 4],
        frames: impl Iterator<Item = usize>,
    ) -> Vec<i64> {
        let mut lane = before.to_vec();
        for (order, residuals) in frames.map(|frame| &coded[frame]) {
            let predicted: i64 = (DIFFERENCE[*order][1..].iter())
                .zip(lane.iter().rev())
                .map(|(by, x)| by * x)
                .sum();
            lane.push(residuals[c] - predicted);
        }
        lane.split_off(4)
    }

    /// Blocks packed and decoded by hand from the codec's documentation.
    #[test]
    fn hand_packed_blocks_decode_to_their_frames() {
        // Mono, first differences 4 bits wide: 1, 2, -1, -8 and 7, 0, 3, -3, each word's
        // first field lowest. 72 fields fit 36 bytes, and the block owns 72 - 64 = 8.
        let mut block = vec![0u8; 38];
        block[..6].copy_from_slice(&[0x00, 0x24, 0x8f, 0x21, 0xd3, 0x07]);
        let mono = coded(&block, 38, 1);
        assert_eq!(mono.len(), 8);
        // Round frames 4 to 7 again, the first is predicted from the last one played.
        assert_eq!(
            decoded(&mono, 0, [0, 0, 0, 100], (0..8).chain(4..8)),
            [101, 103, 102, 94, 101, 101, 104, 101, 108, 108, 111, 108]
        );

        // Stereo, second differences 5 bits wide: 1, 2, 3 left and -1, -2, -16 right, by
        // turns. The fourth field spans both words. 67 frames fit 84 bytes: 3 are owned.
        let mut block = vec![0u8; 86];
        block[..6].copy_from_slice(&[0x00, 0x45, 0x0b, 0xe1, 0x20, 0x3f]);
        let stereo = coded(&block, 86, 2);
        assert_eq!(stereo.len(), 3);
        assert_eq!(decoded(&stereo, 0, [0, 0, 10, 20], 0..3), [31, 44, 60]);
        assert_eq!(decoded(&stereo, 1, [0; 4], 0..3), [-1, -4, -23]);
    }

    fn library(recording: &Recording) -> npno::Library<'static> {
        encode::build(
            &encode::Rules::new(Version::V6, encode::Kind::Grand),
            &encode::Options::new("Held"),
            std::slice::from_ref(recording),
        )
        .unwrap()
    }

    /// The loop of `recording`, and each channel a held note plays of it: its stroke as
    /// coded in a library, decoded up to the loop's end and then the loop `passes` times.
    fn held(recording: &Recording, passes: usize) -> (npno::Loop, Vec<Vec<i64>>) {
        let library = library(recording);
        let stroke = &library.strokes()[0];
        let channels = usize::from(library.channels());
        let coded = coded(stroke.audio(), library.block_bytes(), channels);
        let found = stroke.sustain().unwrap();
        let (start, end) = (found.start() as usize, found.end() as usize);
        let lanes = (0..channels)
            .map(|c| {
                // The record states the four frames before the first.
                let seed = |i: usize| {
                    let at = &stroke.record()[0x0c + c * 8 + i * 2..][..2];
                    i64::from(i16::from_be_bytes([at[0], at[1]]))
                };
                let again = (0..passes).flat_map(|_| start..end);
                decoded(&coded, c, std::array::from_fn(seed), (0..end).chain(again))
            })
            .collect();
        (found, lanes)
    }

    fn made(pcm: &Pcm16) -> Recording {
        recording(pcm, 84, Bank::Attack, 0, None, 0).unwrap().0
    }

    /// The amplitude of the C6 sines [`looped_tone`] makes.
    const LOUD: f64 = 16_000.0;

    /// A C6 sine at `rate` with a seamless loop of `length` frames from frame 10,000,
    /// whole cycles of it, and `after` more frames once the loop ends. Also its cycles
    /// per second.
    fn looped_tone(rate: u32, length: u32, after: u32) -> (Pcm16, f64) {
        let cycles = (1046.5 * f64::from(length) / f64::from(rate))
            .round()
            .max(1.0);
        let pitch = cycles / f64::from(length);
        let start = 10_000;
        let pcm = Pcm16 {
            rate,
            channels: 1,
            samples: (0..start + length + after)
                .map(|i| (LOUD * (TAU * pitch * f64::from(i)).sin()).round() as i16)
                .collect(),
            sample_loop: Some(Loop::forward(start, start + length - 1)),
        };
        (pcm, pitch * f64::from(rate))
    }

    /// What a held sine of `hertz` does wrong over ten passes of its loop or more, as
    /// played from a library.
    ///
    /// Its amplitude is read against a sine of `hertz` over the first 1,000 frames of the
    /// loop, and its pitch off how far its phase drifts from that sine in 4,000 frames. The
    /// seam is the most any frame within 20 of one misses the one the two before it lead
    /// to, in decibels under the sine. A sine rounded to 16 bits alone misses by up to 2
    /// counts of 16,000: 78 dB.
    fn seam(pcm: &Pcm16, hertz: f64) -> std::result::Result<String, String> {
        let (found, lanes) = held(&made(pcm), 10 + 20_000 / pcm_loop(pcm));
        let lane: Vec<f64> = lanes[0].iter().map(|&v| v as f64).collect();
        let turn = TAU * hertz / f64::from(npno::codec::RATE);
        let (start, length) = (found.start() as usize, found.length() as usize);
        let against = |from: usize| {
            let (re, im) = (from..from + 1_000).fold((0.0, 0.0), |(re, im), i| {
                let window = 1.0 - (TAU * (i - from) as f64 / 1_000.0).cos();
                let (sin, cos) = (turn * i as f64).sin_cos();
                (re + window * lane[i] * cos, im + window * lane[i] * sin)
            });
            (re.hypot(im) * 2.0 / 1_000.0, (-im).atan2(re))
        };
        let (loud, first) = against(start);
        // The turn nearest `near` that the phase has drifted by, `after` frames on.
        let drifted = |after: usize, near: f64| {
            let drift = against(start + after).1 - first;
            drift + ((near - drift) / TAU).round() * TAU
        };
        let drift = drifted(4_000, drifted(200, 0.0) * 20.0);
        let played = turn + drift / 4_000.0;
        let cents = 1200.0 * (played / turn).log2();
        let miss = (start + length..lane.len())
            .step_by(length)
            .flat_map(|seam| seam.saturating_sub(20)..(seam + 20).min(lane.len()))
            .map(|i| (lane[i] - 2.0 * played.cos() * lane[i - 1] + lane[i - 2]).abs())
            .fold(0.0, f64::max);
        let under = 20.0 * (LOUD / miss).log10();
        let said = format!("{under:.1} dB under, {cents:.2} cents off, {loud:.0} loud");
        match under >= 60.0 && cents.abs() < 0.5 && (loud / LOUD - 1.0).abs() < 0.01 {
            true => Ok(said),
            false => Err(said),
        }
    }

    fn pcm_loop(pcm: &Pcm16) -> usize {
        let held = pcm.sample_loop.unwrap();
        (held.end - held.start + 1) as usize
    }

    #[test]
    fn a_seamless_loop_stays_seamless_and_in_tune_from_any_rate() {
        let mut wrong = Vec::new();
        for rate in [22_050, 35_002, 44_100, 48_000, 96_000] {
            for length in [12_007, 24_001, 30_011] {
                for after in [0, 5_000] {
                    let (pcm, hertz) = looped_tone(rate, length, after);
                    if let Err(how) = seam(&pcm, hertz) {
                        wrong.push(format!("{rate} Hz, {length} looped, {after} after: {how}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A loop too short to hold a whole number of frames at the instrument's rate near its
    /// own pitch.
    #[test]
    fn a_loop_of_one_cycle_stays_seamless_and_in_tune() {
        let mut wrong = Vec::new();
        for (rate, length) in [(44_100, 42), (48_000, 46), (48_000, 367), (96_000, 92)] {
            for after in [0, 5_000] {
                let (pcm, hertz) = looped_tone(rate, length, after);
                if let Err(how) = seam(&pcm, hertz) {
                    wrong.push(format!("{rate} Hz, {length} looped, {after} after: {how}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    fn static_noise(frames: u32, channels: u16) -> Vec<i16> {
        let mut state = 1u32;
        let next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 16) as i16) / 4
        };
        std::iter::repeat_with(next)
            .take(frames as usize * usize::from(channels))
            .collect()
    }

    /// `samples` at `rate`, looping over `length` frames from `start`.
    fn looping(rate: u32, channels: u16, samples: &[i16], start: u32, length: u32) -> Pcm16 {
        Pcm16 {
            rate,
            channels,
            samples: samples.to_vec(),
            sample_loop: Some(Loop::forward(start, start + length - 1)),
        }
    }

    /// Whatever audio a loop holds and whatever comes before it, a held note plays the
    /// loop's passes as if the WAV had them written out. The WAV that does loops over
    /// three times as many as a library stores, at the same ratio, so its first pass comes
    /// after those compared.
    #[test]
    fn a_held_loop_plays_as_its_passes_written_out() {
        let impulse = |frames: u32, channels: u16| -> Vec<i16> {
            let mut samples = vec![0; frames as usize * usize::from(channels)];
            let at = (frames as usize).saturating_sub(10) * usize::from(channels);
            samples[at] = 16_000;
            // A library refuses a stroke silent over its first half second.
            if let Some(early) = samples.get_mut(100 * usize::from(channels)) {
                *early = 16_000;
            }
            samples
        };
        let constant = |frames: u32, channels: u16| -> Vec<i16> {
            vec![16_000; frames as usize * usize::from(channels)]
        };
        // Each long loop is within a tenth of a frame of a whole number of the
        // instrument's, or three passes of it would not resample at one pass's ratio.
        let long = [
            (44_100, 3_000),
            (44_100, 22_050),
            (48_000, 24_000),
            (96_000, 48_000),
            (22_050, 11_025),
            (35_002, 3_000),
        ];
        let short = [22_050, 35_002, 44_100, 48_000, 96_000]
            .into_iter()
            .flat_map(|rate| (1..8).map(move |length| (rate, length)));
        let mut wrong = Vec::new();
        for (rate, length) in long.into_iter().chain(short) {
            for (start, channels) in [(0, 1u16), (0, 2), (1_000, 1), (1_000, 2)] {
                for (what, samples) in [
                    ("impulse", impulse(start + length, channels)),
                    ("noise", static_noise(start + length, channels)),
                    ("constant", constant(start + length, channels)),
                ] {
                    let mut samples = samples;
                    // Not resampled, a loop the library does not repeat must be seamless.
                    if rate == npno::codec::RATE && length >= 8 {
                        let wide = usize::from(channels);
                        let Some(before) = (start as usize).checked_sub(4) else {
                            continue;
                        };
                        let end = samples.len() - 4 * wide;
                        samples.copy_within(end.., before * wide);
                    }
                    let pcm = looping(rate, channels, &samples, start, length);
                    let (one, played) = held(&made(&pcm), 2);
                    let passes = (f64::from(one.length()) * f64::from(rate)
                        / f64::from(npno::codec::RATE)
                        / f64::from(length))
                    .round() as u32;
                    let mut written = samples.clone();
                    for _ in 1..3 * passes {
                        written
                            .extend_from_slice(&samples[start as usize * usize::from(channels)..]);
                    }
                    let pcm = looping(rate, channels, &written, start, 3 * passes * length);
                    let (three, straight) = held(&made(&pcm), 0);
                    assert_eq!(three.length(), 3 * one.length(), "{rate} Hz, {length}");
                    // The written loop's own last four frames are the encoder's.
                    let miss = (played.iter().zip(&straight))
                        .flat_map(|(a, b)| a.iter().zip(&b[..b.len() - 4]))
                        .map(|(a, b)| (a - b).abs())
                        .max();
                    if miss != Some(0) || straight[0].iter().all(|&v| v == 0) {
                        wrong.push(format!(
                            "{rate} Hz, {length} looped from {start}, {channels} channel(s) \
                             of {what}: {miss:?} counts"
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_one_frame_loop_at_the_instrument_s_rate_holds_its_level() {
        let (_, played) = held(&made(&looping(35_002, 1, &[16_000], 0, 1)), 3);
        assert!(played[0].len() > 24);
        assert_eq!(played[0], vec![16_000; played[0].len()]);
    }

    /// At the instrument's rate a loop of eight frames or more is coded as it stands, its
    /// last four frames replaced by the four before it, seamless or not. Each CRC-32 is of
    /// the coded audio, then the loop's start and length, big-endian. Their origin is a
    /// build whose resampler read no loops.
    #[test]
    fn a_loop_at_the_instrument_s_rate_is_coded_as_it_stands() {
        let mut wrong = Vec::new();
        for (channels, start, length, after, expected) in [
            (1u16, 0, 8, 0, 0x894f_9a8a),
            (1u16, 1000, 8, 0, 0x091b_2fd6),
            (1u16, 1000, 9, 500, 0xc5e0_9422),
            (1u16, 1000, 3000, 0, 0xe2c8_4725),
            (1u16, 1000, 30000, 5000, 0x9260_323e),
            (2u16, 2, 8, 0, 0x1732_7e54),
            (2u16, 1000, 3000, 500, 0x6b62_03f5),
            (2u16, 1000, 30000, 0, 0x99f0_9f7a),
        ] {
            let samples = static_noise(start + length + after, channels);
            let library = library(&made(&looping(35_002, channels, &samples, start, length)));
            let stroke = &library.strokes()[0];
            let found = stroke.sustain().unwrap();
            let mut bytes = stroke.audio().to_vec();
            bytes.extend_from_slice(&found.start().to_be_bytes());
            bytes.extend_from_slice(&found.length().to_be_bytes());
            let crc = crate::crc::crc32(&bytes);
            if crc != expected {
                wrong.push(format!(
                    "({channels}, {start}, {length}, {after}, {crc:#010x}),"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_pitched_root_s_loop_stays_seamless_from_any_rate() {
        let mut wrong = Vec::new();
        for (rate, after) in [35_002, 44_100, 48_000, 96_000]
            .into_iter()
            .flat_map(|rate| [(rate, 0), (rate, 5_000)])
        {
            let (pcm, hertz) = looped_tone(rate, 30_011, after);
            let take = Audio {
                rate,
                channels: 1,
                samples: (pcm.samples.iter())
                    .map(|&v| f32::from(v) / 32_768.0)
                    .collect(),
            };
            let region = Region {
                start: 0,
                frames: take.samples.len() as u32,
                label: "084-b0-l00".into(),
            };
            let stroke = Stroke {
                sample_loop: pcm.sample_loop,
                fade: None,
                ..region_stroke(&take, &region, 84)
            };
            for made in pitched(&[stroke], &[(84, 72), (84, 91), (84, 96)]).unwrap() {
                let hertz = hertz * 2f64.powf(f64::from(made.shift) / 12.0);
                if let Err(how) = seam(&made.pcm(1.0), hertz) {
                    wrong.push(format!("{rate} Hz, {:+}, {after} after: {how}", made.shift));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A take's stroke resampled to the instrument's rate codes the same audio whatever
    /// its take holds after its loop end, however loud, and counts none of it clipped.
    #[test]
    fn a_click_past_a_stroke_s_loop_end_reaches_nothing_a_library_codes() {
        let take = Audio {
            rate: 44_100,
            channels: 1,
            samples: (0..9_000)
                .map(|i| (i as f32 * 0.037).sin() * 0.04)
                .collect(),
        };
        let region = Region {
            start: 0,
            frames: 9_000,
            label: "060-b0-l00".into(),
        };
        let made = |click: bool| {
            let mut audio = take.samples.clone();
            if click {
                audio[7_000..7_003].fill(1.0);
            }
            let stroke = Stroke {
                audio,
                sample_loop: Some(Loop::forward(5_000, 6_999)),
                fade: None,
                ..region_stroke(&take, &region, 60)
            };
            let gain = 0.9 / stroke.peak();
            let prepared = Prepared {
                stroke,
                value: 0,
                gain,
                under_attack: None,
            };
            let (recording, clipped) = prepared.recording().unwrap();
            let end = recording.sustain.unwrap().end() as usize;
            (recording.channels[0][..end].to_vec(), clipped)
        };
        let (clean, clicked) = (made(false), made(true));
        let moved: Vec<_> = (clean.0.iter().zip(&clicked.0))
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .filter(|&moved| moved != 0)
            .collect();
        assert_eq!(
            moved, [0; 0],
            "how far each coded sample the click changed moved"
        );
        assert_eq!(clicked.1, 0, "resampled samples counted clipped");
    }

    /// Pitched either way, a stroke's played audio and peak are the same whatever its take
    /// holds after its loop end, and its loop ends no later than the source's does.
    #[test]
    fn a_click_past_a_stroke_s_loop_end_reaches_nothing_of_its_pitched_root() {
        let take = Audio {
            rate: 44_100,
            channels: 1,
            samples: (0..9_000)
                .map(|i| (i as f32 * 0.037).sin() * 0.04)
                .collect(),
        };
        let region = Region {
            start: 0,
            frames: 9_000,
            label: "060-b0-l00".into(),
        };
        let held = Loop::forward(5_000, 6_999);
        for to in [72u8, 48] {
            let made = |click: bool| {
                let mut audio = take.samples.clone();
                if click {
                    audio[7_000..7_003].fill(1.0);
                }
                let stroke = Stroke {
                    audio,
                    sample_loop: Some(held),
                    fade: None,
                    ..region_stroke(&take, &region, 60)
                };
                pitched(&[stroke], &[(60, to)]).unwrap().remove(0)
            };
            let (clean, clicked) = (made(false), made(true));
            let found = clicked.sample_loop.unwrap();
            let ratio = clicked.audio.len() as f64 / take.samples.len() as f64;
            assert!(
                f64::from(found.end + 1) <= f64::from(held.end + 1) * ratio,
                "pitched to {to}: loop {found:?} ends past the source's at {held:?}"
            );
            let played = found.end as usize + 1;
            assert_eq!(
                clean.audio[..played],
                clicked.audio[..played],
                "pitched to {to}: the click reached its played audio"
            );
            assert_eq!(clean.peak(), clicked.peak(), "pitched to {to}: its peak");
        }
    }

    /// Releases whose balance with their attack is not known share the gain that brings
    /// the loudest of them to the peak, so they keep their recorded levels against each
    /// other; a release whose balance is known, and an attack, are each brought to the
    /// peak alone.
    #[test]
    fn releases_of_unknown_balance_share_one_gain() {
        let take = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.0; 100],
        };
        let region = Region {
            start: 0,
            frames: 100,
            label: "060-b0-l00".into(),
        };
        let at = |peak: f32, bank: Bank| Stroke {
            audio: vec![0.0, -peak, peak / 2.0],
            bank,
            ..region_stroke(&take, &region, 60)
        };
        let strokes = [
            at(0.05, Bank::Attack),
            at(0.2, Bank::Release),
            at(0.02, Bank::Release),
            at(0.01, Bank::Release),
            at(0.0, Bank::Release),
        ];
        let refs: Vec<Measured> = strokes.iter().map(Measured::of).collect();
        let target = 10f32.powf(TAKE_PEAK_DB as f32 / 20.0);
        let balances = [None, None, None, Some(20.0), None];
        let raised = gains(&refs, true, &balances);
        assert!(
            (raised[0] * 0.05 - target).abs() < 1e-6,
            "an attack alone: {raised:?}"
        );
        assert!(
            (raised[1] * 0.2 - target).abs() < 1e-6,
            "the loudest: {raised:?}"
        );
        assert_eq!(raised[2], raised[1], "a quieter one shares it");
        assert!(
            (raised[3] * 0.01 - target).abs() < 1e-6,
            "balanced, alone: {raised:?}"
        );
        assert_eq!(raised[4], 1.0, "silence is not raised");
        assert_eq!(gains(&refs, false, &balances), [1.0; 5]);
    }

    /// Two key-ups in WAVs of their own, recorded 20 dB apart, are coded 20 dB apart and
    /// state one trim.
    #[test]
    fn releases_in_files_of_their_own_keep_their_balance_at_one_trim() {
        let tone = |amplitude: f32| Audio {
            rate: 35_002,
            channels: 1,
            samples: (0..40_000)
                .map(|i| amplitude * (i as f32 / 20.0).sin())
                .collect(),
        };
        let marks = |labels: &[&str]| Marks {
            regions: (labels.iter().enumerate())
                .map(|(at, label)| Region {
                    start: at as u32 * 20_000,
                    frames: 20_000,
                    label: (*label).into(),
                })
                .collect(),
            loops: Vec::new(),
        };
        let (attacks, loud, soft) = (tone(0.5), tone(0.1), tone(0.01));
        let attack_marks = marks(&["060-b0-l00", "064-b0-l00"]);
        let (loud_marks, soft_marks) = (marks(&["060-b2-l00"]), marks(&["064-b2-l00"]));
        let raw = wav::Settings {
            clean: Some(false),
            ..wav::Settings::default()
        };
        let takes = [
            Take::stated("attacks.wav", &attacks, &attack_marks, &raw).unwrap(),
            Take::stated("060 up.wav", &loud, &loud_marks, &raw).unwrap(),
            Take::stated("064 up.wav", &soft, &soft_marks, &raw).unwrap(),
        ];
        let prepared = prepared(&takes, Version::V6, true).unwrap();
        let recordings: Vec<Recording> = (prepared.iter())
            .map(|stroke| stroke.recording().unwrap().0)
            .collect();
        let peak = |root: u8| {
            let recording = (recordings.iter())
                .find(|r| r.root == root && r.bank == Bank::Release)
                .unwrap();
            let most = recording.channels[0].iter().map(|v| v.unsigned_abs()).max();
            20.0 * f64::from(most.unwrap()).log10()
        };
        let apart = peak(60) - peak(64);
        assert!((apart - 20.0).abs() < 0.1, "coded {apart} dB apart");
        let library = encode::build(
            &encode::Rules::new(Version::V6, encode::Kind::Harpsichord),
            &encode::Options::new("Up"),
            &recordings,
        )
        .unwrap();
        let trims: BTreeSet<i16> = (library.strokes().iter())
            .filter(|stroke| stroke.bank() == Some(Bank::Release))
            .map(|stroke| stroke.trim())
            .collect();
        assert_eq!(trims.len(), 1, "release trims {trims:?}");
    }

    /// A release is balanced under the attack of its root at its layer value, and only
    /// where leveled.
    #[test]
    fn a_release_is_balanced_under_its_own_attack() {
        let take = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.0; 35_002],
        };
        let region = Region {
            start: 0,
            frames: 35_002,
            label: "060-b0-l00".into(),
        };
        let steady = |level: f32, bank: Bank| Stroke {
            audio: vec![level; 35_002],
            bank,
            ..region_stroke(&take, &region, 60)
        };
        let strokes = [
            steady(0.5, Bank::Attack),
            steady(0.05, Bank::Release),
            steady(0.05, Bank::Release),
        ];
        let refs: Vec<Measured> = strokes.iter().map(Measured::of).collect();
        let balance = release_balance(&refs, &[0, 0, 40], true);
        assert_eq!(balance[0], None, "an attack");
        assert!((balance[1].unwrap() - 20.0).abs() < 0.01, "{balance:?}");
        assert_eq!(balance[2], None, "no attack at its layer value");
        assert_eq!(release_balance(&refs, &[0, 0, 40], false), [None; 3]);
    }

    #[test]
    fn takes_state_the_kind_they_agree_on() {
        let says = |kind: Option<&str>| wav::Settings {
            kind: kind.map(str::to_string),
            ..wav::Settings::default()
        };
        let (grand, wurli, none) = (says(Some("grand")), says(Some("wurlitzer")), says(None));
        let kind = |takes: &[(&str, &wav::Settings)]| stated_kind(takes.iter().copied());
        assert_eq!(kind(&[("a", &none)]).unwrap(), None);
        assert_eq!(
            kind(&[("a", &grand), ("b", &none), ("c", &grand)]).unwrap(),
            Some(Kind::Grand)
        );
        let err = kind(&[("a", &grand), ("b", &wurli)]).unwrap_err();
        assert!(
            err.to_string().contains("a states kind grand, but b"),
            "{err}"
        );
        let err = kind(&[("a", &says(Some("kazoo")))]).unwrap_err();
        assert!(err.to_string().contains("no kind of instrument"), "{err}");
    }

    #[test]
    fn a_take_stating_a_value_this_version_does_not_know_is_not_built() {
        let audio = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.1; 1_000],
        };
        let marks = Marks::default();
        let stated = |lines: &str| {
            let settings = wav::Settings::parse(lines).unwrap();
            Take::stated("take.wav", &audio, &marks, &settings).map(|_| ())
        };
        for line in [
            "floor=loud",
            "clean=light",
            "decays=slow",
            "shape=per-pedal",
        ] {
            let err = stated(line).unwrap_err().to_string();
            assert!(err.contains(line), "{err}");
        }
        assert!(stated("tempo=fast\nfloor=one-note").is_ok());
    }

    /// A take whose regions name one layer twice is refused before anything is built.
    #[test]
    fn a_layer_named_twice_is_refused() {
        let take = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.1; 1_000],
        };
        let marks = Marks {
            regions: vec![
                Region {
                    start: 0,
                    frames: 400,
                    label: "060-b0-v00".into(),
                },
                Region {
                    start: 500,
                    frames: 400,
                    label: "060-b0-v00".into(),
                },
            ],
            loops: Vec::new(),
        };
        let takes = [Take::stated(
            "take.wav",
            &take,
            &marks,
            &wav::Settings {
                clean: Some(false),
                ..wav::Settings::default()
            },
        )
        .unwrap()];
        let err = prepared(&takes, Version::V6, true).err().expect("refused");
        assert!(err.to_string().contains("twice"), "{err}");
    }

    #[test]
    fn a_take_s_cuts_are_refused_as_its_build_refuses_them() {
        let region = |start, frames, label: &str| Region {
            start,
            frames,
            label: label.into(),
        };
        // An attack over 1000..9000 looping 5000..7000, and its key-off after.
        let good = Marks {
            regions: vec![
                region(1000, 8000, "060-b0-v22"),
                region(9000, 2000, "060-b2-v22"),
            ],
            loops: vec![Loop::forward(5000, 7000)],
        };
        let cut = cuts("take.wav", &good, 20_000).expect("builds");
        assert_eq!(cut.len(), 2);
        assert_eq!(
            cut[0].sample_loop.map(|l| (l.start, l.end)),
            Some((4000, 6000))
        );
        let refused = |marks: &Marks, why: &str| {
            let err = cuts("take.wav", marks, 20_000).expect_err("refused");
            assert!(err.to_string().contains(why), "{err}");
        };
        let mut crossed = good.clone();
        crossed.regions[1] = region(6000, 5000, "060-b2-v22");
        refused(&crossed, "crosses an end");
        let mut twice = good.clone();
        twice.regions[1] = region(4000, 7000, "060-b2-v22");
        refused(&twice, "more than one");
        let mut faded = good.clone();
        faded.regions.push(region(8000, 1000, "060-b0-v22-fade"));
        // The whole message, so a lost line join cannot open a gap in it again.
        refused(
            &faded,
            "fades \"060-b0-v22\", which is a release, loops, or fades already; only an \
             attack or resonance that does not loop fades",
        );
        refused(
            &Marks {
                regions: vec![region(1000, 30_000, "060-b0-v22")],
                loops: Vec::new(),
            },
            "past the audio's end",
        );
        // A layer named by index beside one named by value, as a rename can leave it,
        // and one layer named twice.
        let mut mixed = good.clone();
        mixed.regions.push(region(12_000, 2000, "060-b0-l01"));
        refused(&mixed, "some by value");
        let mut again = good.clone();
        again.regions.push(region(12_000, 2000, "060-b0-v22"));
        refused(&again, "names one of its layers twice");
    }

    /// Any WAV's cue chunk can reach the build: a region past the audio is refused, not
    /// read out of bounds, cleaned or not.
    #[test]
    fn a_region_past_the_audio_s_end_is_refused() {
        let take = Audio {
            rate: 35_002,
            channels: 2,
            samples: vec![0.0; 200],
        };
        let noise = Noise::of(&plan::mono(&take), take.rate, Floor::Take);
        for (start, frames) in [(50, 51), (u32::MAX, 2)] {
            let marks = Marks {
                regions: vec![Region {
                    start,
                    frames,
                    label: "060-b0-l00".into(),
                }],
                loops: Vec::new(),
            };
            for cleaned in [None, Some(&noise)] {
                let err = region_strokes("take.wav", &take, &marks, cleaned)
                    .err()
                    .expect("refused");
                assert!(err.to_string().contains("past the audio's end"), "{err}");
            }
        }
    }
}
