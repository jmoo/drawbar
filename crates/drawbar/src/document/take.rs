//! A take's lane in the WAV document: the waveform with the regions and loops the file
//! marks drawn over it, zoomed and panned in time, and the hit a click picks.
//!
//! A region is read by its label, as `drawbar-cli piano build` reads it: an attack `060-b0-v22`
//! and its release `060-b2-v22` fill the lane, a loop fills it too,
//! and a dying attack's fade `060-b0-v22-fade` fills the lower half of the attack's end. A region labeled otherwise is
//! drawn by its label, so nothing the file marks is hidden.

use std::ops::Range;

use drawbar_format::formats::npno::encode::{parse_stroke_name, LayerTag, Stem, FADE_SUFFIX};
use drawbar_format::formats::npno::Bank;
use drawbar_format::note;
use drawbar_format::wav::{self, Audio};
use eframe::egui;

use crate::app;

/// The shortest span the lane zooms to, in seconds.
const NARROWEST: f64 = 3.0;

/// The height of the lane.
const HEIGHT: f32 = 70.0;

/// The height of the row of times under the lane, and of the scroll bar.
const TICKS: f32 = 14.0;
const SCROLL: f32 = 12.0;

/// The text of a region's label, a time and a legend entry.
pub(super) const SMALL_TEXT: f32 = 10.0;
pub(super) const LEGEND_TEXT: f32 = 11.0;

/// The frames a summary block covers. A view wider than this per column is drawn from
/// the blocks, so the whole take draws without touching each of its samples.
const BLOCK: usize = 256;

/// A lane's peak level in each column, from 0 up.
pub type Lane = Vec<f32>;

/// A hit: the root and layer its strokes are labeled with.
pub type Hit = (u8, LayerTag);

/// What a region of the take is, by its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Attack,
    Resonance,
    Release,
    /// The end of a dying attack, where the build fades it to silence.
    Fade,
    /// A region whose label names no stroke.
    Other,
}

/// A region as the lane draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub frames: Range<u32>,
    pub part: Part,
    pub hit: Option<Hit>,
    /// The label as the file holds it.
    pub label: String,
    /// What the lane writes in it: `C4 v22` on an attack, the label on a region that
    /// names no stroke, and nothing on a release or a fade, which sit under their attack.
    pub text: String,
}

/// A box the take's lane draws: a hit's regions together, or a region that names no
/// stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct Boxed {
    pub frames: Range<u32>,
    pub hit: Option<Hit>,
    pub text: String,
    /// Whether it holds only its hit's release, whose attack is in another recording.
    pub release: bool,
}

/// The regions and loops a take's file marks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marked {
    pub regions: Vec<Mark>,
    /// Each loop's frames, its end the frame after its last, as a region's is.
    pub loops: Vec<Range<u32>>,
}

/// `C4 v22`: a sample as the lane names it.
pub(super) fn named(hit: Hit) -> String {
    format!("{} {}", note::name(hit.0), layer(hit.1))
}

/// `v22` or `l01`, as a lane names the layer.
pub(super) fn layer(tag: LayerTag) -> String {
    match tag {
        LayerTag::Value(value) => format!("v{value:02}"),
        LayerTag::Index(index) => format!("l{index:02}"),
    }
}

/// The number in a layer's name, `22` of `v22`, whichever kind it is.
pub(super) fn layer_number(tag: LayerTag) -> u8 {
    match tag {
        LayerTag::Value(number) | LayerTag::Index(number) => number,
    }
}

/// A hit's note and layer in words: `Note A3 · layer 22 (00 is the loudest)`.
fn hit_told((root, tag): Hit) -> String {
    format!(
        "Note {} · layer {:02} (00 is the loudest)",
        note::name(root),
        layer_number(tag)
    )
}

/// `C4 v22 release`: a release whose attack is in another WAV, as the lane names it.
fn release_named(hit: Hit) -> String {
    format!("{} release", named(hit))
}

/// What a box says on hover: its hit's note and layer, or else its label as the file
/// holds it, which is its text.
fn told(boxed: &Boxed) -> String {
    match boxed.hit {
        Some(hit) if boxed.release => format!("{} · release", hit_told(hit)),
        Some(hit) => hit_told(hit),
        None => boxed.text.clone(),
    }
}

/// The region labeled `label` over `frames`, read as `drawbar-cli piano build` reads it.
pub(super) fn mark(label: &str, frames: Range<u32>) -> Mark {
    let (stroke, fade) = match label.strip_suffix(FADE_SUFFIX) {
        Some(stroke) => (stroke, true),
        None => (label, false),
    };
    let other = || Mark {
        frames: frames.clone(),
        part: Part::Other,
        hit: None,
        label: label.to_string(),
        text: label.to_string(),
    };
    let Some((root, bank, tag)) = parse_stroke_name(stroke, Stem::None) else {
        return other();
    };
    let (part, text) = match (bank, fade) {
        (Bank::Attack, false) => (Part::Attack, format!("{} {}", note::name(root), layer(tag))),
        (Bank::Resonance, false) => (
            Part::Resonance,
            format!("{} {} b1", note::name(root), layer(tag)),
        ),
        (Bank::Release, false) => (Part::Release, String::new()),
        // The build fades an attack or a resonance, and refuses a fade on a release.
        (Bank::Attack | Bank::Resonance, true) => (Part::Fade, String::new()),
        (Bank::Release, true) => return other(),
    };
    Mark {
        frames,
        part,
        hit: Some((root, tag)),
        label: label.to_string(),
        text,
    }
}

impl Marked {
    /// The marks of `bytes`, or why they do not read.
    pub fn of(bytes: &[u8]) -> Result<Marked, String> {
        let marks = wav::read_marks(bytes).map_err(|e| e.to_string())?;
        Ok(Marked::from_marks(&marks))
    }

    /// `marks` as the lanes draw them.
    pub fn from_marks(marks: &wav::Marks) -> Marked {
        Marked {
            regions: marks
                .regions
                .iter()
                .map(|region| {
                    let end = region.start.saturating_add(region.frames);
                    mark(&region.label, region.start..end)
                })
                .collect(),
            loops: marks
                .loops
                .iter()
                .map(|found| found.start..found.end.saturating_add(1))
                .collect(),
        }
    }

    /// What the take holds, for the header: its hits, regions and loops, or that it is
    /// raw, as recorded, with none.
    pub fn stated(&self) -> String {
        if self.regions.is_empty() && self.loops.is_empty() {
            return "raw: no regions".to_string();
        }
        let hits: std::collections::BTreeSet<Hit> =
            self.regions.iter().filter_map(|mark| mark.hit).collect();
        let counted = |n: usize, one: &str| match n {
            1 => format!("1 {one}"),
            _ => format!("{n} {one}s"),
        };
        format!(
            "{} · {} · {}",
            counted(hits.len(), "hit"),
            counted(self.regions.len(), "region"),
            counted(self.loops.len(), "loop")
        )
    }

    /// Whether it marks `hit`'s attack, which makes the hit its own: a release or a fade
    /// may sit in another WAV of the session.
    pub fn attacks(&self, hit: Hit) -> bool {
        (self.regions.iter()).any(|mark| mark.hit == Some(hit) && mark.part == Part::Attack)
    }

    /// The hits it marks a release of, in take order.
    pub fn releases(&self) -> Vec<Hit> {
        let mut hits: Vec<Hit> = (self.regions.iter())
            .filter(|mark| mark.part == Part::Release)
            .filter_map(|mark| mark.hit)
            .collect();
        hits.dedup();
        hits
    }

    /// Its hits in take order, as the lane boxes them.
    pub fn order(&self) -> Vec<Hit> {
        self.boxes().iter().filter_map(|boxed| boxed.hit).collect()
    }

    /// What the lane draws: a box around each hit's regions, named by its attack, and
    /// one around each region that names no stroke, in take order.
    pub fn boxes(&self) -> Vec<Boxed> {
        self.boxes_within(&[])
    }

    /// As [`Marked::boxes`], of `recordings` laid end to end: a box never reaches from one
    /// into another, so a release in a WAV of its own is boxed apart from its attack, and a
    /// region in none of them is a box of its own.
    fn boxes_within(&self, recordings: &[(Range<u32>, String)]) -> Vec<Boxed> {
        let group = |at: usize, frames: &Range<u32>| match recordings {
            [] => 0,
            _ => (recordings.iter())
                .position(|(span, _)| span.contains(&frames.start))
                .unwrap_or(recordings.len() + at),
        };
        let mut boxes: Vec<(usize, Boxed)> = Vec::new();
        for (at, mark) in self.regions.iter().enumerate() {
            let key = group(at, &mark.frames);
            let held = mark.hit.and_then(|hit| {
                (boxes.iter_mut()).find(|(held, boxed)| *held == key && boxed.hit == Some(hit))
            });
            match held {
                Some((_, boxed)) => {
                    boxed.frames = boxed.frames.start.min(mark.frames.start)
                        ..boxed.frames.end.max(mark.frames.end);
                    if boxed.text.is_empty() {
                        boxed.text = mark.text.clone();
                    }
                }
                None => boxes.push((
                    key,
                    Boxed {
                        frames: mark.frames.clone(),
                        hit: mark.hit,
                        text: mark.text.clone(),
                        release: false,
                    },
                )),
            }
        }
        for (key, boxed) in boxes.iter_mut().filter(|(_, boxed)| boxed.text.is_empty()) {
            let first = (self.regions.iter().enumerate())
                .find(|(at, mark)| {
                    boxed.hit.is_some() && mark.hit == boxed.hit && group(*at, &mark.frames) == *key
                })
                .map(|(_, mark)| mark);
            boxed.release = first.is_some_and(|first| first.part == Part::Release);
            boxed.text = match (first, boxed.hit) {
                (Some(_), Some(hit)) if boxed.release => release_named(hit),
                (Some(first), _) => first.label.clone(),
                (None, _) => String::new(),
            };
        }
        let mut boxes: Vec<Boxed> = boxes.into_iter().map(|(_, boxed)| boxed).collect();
        boxes.sort_by_key(|boxed| boxed.frames.start);
        boxes
    }

    /// The frames from the first of `hit`'s regions to the end of its last.
    pub(super) fn extent(&self, hit: Hit) -> Option<Range<u32>> {
        let mut spans = self
            .regions
            .iter()
            .filter(|mark| mark.hit == Some(hit))
            .map(|mark| mark.frames.clone());
        let first = spans.next()?;
        Some(spans.fold(first, |all, span| {
            all.start.min(span.start)..all.end.max(span.end)
        }))
    }
}

/// The take's peak level in every [`BLOCK`] frames, louder channel taken, read once, so a
/// wide view draws from these and not from every sample.
#[derive(Default)]
pub struct Summary {
    blocks: Vec<f32>,
}

/// The loudest of `samples`, as a level from 0 up.
fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak: f32, s| peak.max(s.abs()))
}

/// The loudest of `peaks`, each a level from 0 up already.
fn peak_of(peaks: &[f32]) -> f32 {
    peaks.iter().copied().fold(0.0, f32::max)
}

impl Summary {
    pub fn of(audio: &Audio) -> Summary {
        let channels = usize::from(audio.channels.max(1));
        Summary {
            blocks: audio.samples.chunks(BLOCK * channels).map(peak).collect(),
        }
    }

    /// The take's loudest peak, which tops its lanes.
    pub fn loudest(&self) -> f32 {
        self.blocks.iter().copied().fold(0.0, f32::max)
    }

    /// The loudest peak of the blocks `frames` falls in, nothing past the take's end.
    pub(super) fn peak_over(&self, frames: Range<usize>) -> f32 {
        let last = (frames.end.max(frames.start + 1) - 1) / BLOCK;
        let blocks = &self.blocks[(frames.start / BLOCK).min(self.blocks.len())..];
        peak_of(&blocks[..(last + 1 - frames.start / BLOCK).min(blocks.len())])
    }
}

/// The take's peak level, louder channel taken, in each of `columns` over `frames`: from
/// the summary where a column spans a block or more, and from the samples where it does
/// not.
///
/// ⚠️ Mono, and the level only: a lane shows how loud the take is where, which is what a
/// cut is placed by, at twice the height a wave drawn about its zero line would have.
pub(super) fn levels(
    audio: &Audio,
    summary: &Summary,
    frames: Range<usize>,
    columns: usize,
) -> Lane {
    let channels = usize::from(audio.channels.max(1));
    let total = audio.samples.len() / channels;
    let frames = frames.start.min(total)..frames.end.min(total);
    let len = frames.len();
    if columns == 0 || len == 0 {
        return Vec::new();
    }
    // ⚠️ In 64-bit: a long take times the column count overflows a 32-bit `usize`, and
    // wasm is a 32-bit target.
    let edge =
        |column: usize| frames.start + (column as u64 * len as u64 / columns as u64) as usize;
    let wide = len / columns >= BLOCK;
    (0..columns)
        .map(|column| {
            let from = edge(column);
            let to = edge(column + 1).max(from + 1).min(total);
            match wide {
                true => {
                    let last = ((to - 1) / BLOCK).min(summary.blocks.len().saturating_sub(1));
                    peak(&summary.blocks[from / BLOCK..=last])
                }
                false => peak(&audio.samples[from * channels..to * channels]),
            }
        })
        .collect()
}

/// What a lane is drawn from: a take's audio, or the outlines of a session's WAVs.
pub trait Source {
    /// Its frames per second.
    fn rate(&self) -> u32;
    /// How many frames long it is.
    fn frames(&self) -> usize;
    /// Its loudest peak, which tops the lane.
    fn loudest(&self) -> f32;
    /// Its peak level in each of `columns` over `frames`.
    fn levels(&self, frames: Range<usize>, columns: usize) -> Lane;
}

/// A take's audio and its [`Summary`], as a lane draws them.
pub struct Heard<'a> {
    pub audio: &'a Audio,
    pub summary: &'a Summary,
}

impl Source for Heard<'_> {
    fn rate(&self) -> u32 {
        self.audio.rate
    }

    fn frames(&self) -> usize {
        self.audio.frames()
    }

    fn loudest(&self) -> f32 {
        self.summary.loudest()
    }

    fn levels(&self, frames: Range<usize>, columns: usize) -> Lane {
        levels(self.audio, self.summary, frames, columns)
    }
}

/// The levels last drawn, and the columns and frames they were taken over.
#[derive(Default)]
pub struct Drawn {
    key: Option<(usize, Range<usize>)>,
    lane: Lane,
}

impl Drawn {
    pub(super) fn lane(
        &mut self,
        source: &impl Source,
        frames: Range<usize>,
        columns: usize,
    ) -> &[f32] {
        let key = (columns, frames.clone());
        if self.key.as_ref() != Some(&key) {
            self.lane = source.levels(frames, columns);
            self.key = Some(key);
        }
        &self.lane
    }
}
/// What the operator has asked of the lane: the frames in view and the hit picked. It
/// belongs to the document, not to its bytes, so a gain keeps both.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The frames in view; `None` for the whole take.
    span: Option<Range<f64>>,
    /// The hit picked, by a click on one of its regions.
    pub picked: Option<Hit>,
    /// The frame clicked where no sample is, which the close lane shows and a sample is
    /// added at; none while a sample is picked.
    pub place: Option<u32>,
    /// The frame last clicked, which says which WAV of an overview a click was in.
    pub clicked: Option<u32>,
    /// Where on the scroll bar's thumb it was grabbed, in frames from its start.
    grab: Option<f64>,
    /// How far from linear toward log the lane's scale is drawn, in steps.
    pub depth: i8,
    /// The narrowest span it zooms to, in seconds: [`NARROWEST`] where none is set.
    pub narrowest: Option<f64>,
}

impl View {
    /// The frames in view of a take of `total` frames.
    pub fn shown(&self, total: f64) -> Range<f64> {
        self.span.clone().unwrap_or(0.0..total)
    }

    /// Show `from` to `to`, held to the take and to the narrowest span, of a take of
    /// `total` frames at `rate`.
    fn show(&mut self, from: f64, to: f64, total: f64, rate: f64) {
        let span = held(from, to, total, rate, self.narrowest.unwrap_or(NARROWEST));
        self.span = (span.end - span.start < total).then_some(span);
    }

    /// The hit after the one picked among `hits`, in take order as [`Marked::order`]
    /// gives them, or before it where not `forward`: the first or the last where none
    /// is picked, and none past either end.
    pub fn beside(&self, hits: &[Hit], forward: bool) -> Option<Hit> {
        let mut hits: Vec<Hit> = hits.to_vec();
        if !forward {
            hits.reverse();
        }
        match self.picked {
            None => hits.first().copied(),
            Some(picked) => hits
                .iter()
                .position(|hit| *hit == picked)
                .and_then(|at| hits.get(at + 1).copied()),
        }
    }

    /// Pick `hit` of `marked`, in a take of `total` frames at `rate`, and bring it into
    /// view, centered, where the lane is zoomed and it is not all shown.
    pub fn pick(&mut self, hit: Hit, marked: &Marked, total: f64, rate: f64) {
        self.picked = Some(hit);
        self.place = None;
        let (Some(frames), Some(shown)) = (marked.extent(hit), self.span.clone()) else {
            return;
        };
        let (start, end) = (f64::from(frames.start), f64::from(frames.end));
        if start < shown.start || end > shown.end {
            let half = (shown.end - shown.start) / 2.0;
            let middle = (start + end) / 2.0;
            self.show(middle - half, middle + half, total, rate);
        }
    }

    /// Show `factor` times the span in view, about its middle.
    fn zoom(&mut self, factor: f64, total: f64, rate: f64) {
        let zoomed = zoomed(&self.shown(total), factor);
        self.show(zoomed.start, zoomed.end, total, rate);
    }
}

/// `from` to `to` held to a take of `total` frames at `rate`: inside it, and no
/// narrower than `narrowest` seconds. Both lanes show their spans so.
pub(super) fn held(from: f64, to: f64, total: f64, rate: f64, narrowest: f64) -> Range<f64> {
    let span = (to - from).clamp((narrowest * rate).min(total), total);
    let from = from.clamp(0.0, total - span);
    from..from + span
}

/// `shown` made `factor` times as wide about its middle.
pub(super) fn zoomed(shown: &Range<f64>, factor: f64) -> Range<f64> {
    let middle = (shown.start + shown.end) / 2.0;
    let half = (shown.end - shown.start) * factor / 2.0;
    middle - half..middle + half
}

/// `shown` moved as a drag of `dx` points across a lane `width` points wide moves it.
pub(super) fn panned(shown: &Range<f64>, dx: f32, width: f32) -> Range<f64> {
    let shift = -f64::from(dx / width) * (shown.end - shown.start);
    shown.start + shift..shown.end + shift
}

/// `m:ss`, or `m:ss.s` to `decimals`, rounded first, so a time rounding up to a minute
/// reads as it; none before 0:00.
pub(super) fn clock(seconds: f64, decimals: usize) -> String {
    let scale = 10f64.powi(i32::try_from(decimals).unwrap_or(i32::MAX));
    let steps = (seconds.max(0.0) * scale).round();
    let minutes = (steps / (60.0 * scale)).floor();
    let rest = (steps - minutes * 60.0 * scale) / scale;
    let width = match decimals {
        0 => 2,
        _ => 3 + decimals,
    };
    format!("{minutes:.0}:{rest:0width$.decimals$}")
}

/// The step between times under a lane showing `span` seconds: at most 8 of them.
pub(super) fn step(span: f64) -> f64 {
    const STEPS: [f64; 14] = [
        0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0,
    ];
    STEPS
        .into_iter()
        .find(|step| span / step <= 8.0)
        .unwrap_or(120.0)
}

/// The decimals a time on a lane of `step` seconds needs.
pub(super) fn decimals(step: f64) -> usize {
    match step {
        s if s >= 1.0 => 0,
        s if s >= 0.1 => 1,
        _ => 2,
    }
}

/// The ink a part is drawn in.
pub(super) fn ink(part: Part, visuals: &egui::Visuals) -> egui::Color32 {
    match part {
        Part::Attack | Part::Resonance => app::good(visuals),
        Part::Release => app::caption(visuals),
        Part::Fade => app::unlit(visuals),
        Part::Other => app::warn(visuals),
    }
}

/// A legend entry: a swatch and its word.
pub(super) fn legend(ui: &mut egui::Ui, fill: egui::Color32, edge: egui::Color32, word: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(10.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, fill);
    ui.painter().rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, edge),
        egui::StrokeKind::Inside,
    );
    ui.label(egui::RichText::new(word).size(LEGEND_TEXT));
}

/// The labels of the lane's zoom buttons.
pub const ZOOM_IN: &str = "Zoom in";
pub const ZOOM_OUT: &str = "Zoom out";
pub const WHOLE: &str = "Whole file";

/// Draw the take's lane: its caption, legend and zoom, the waveform with the marks over
/// it, the times under it, and a scroll bar while zoomed. `recordings` names the
/// stretches of the lane over it, as an overview names its WAVs.
pub fn ui(
    ui: &mut egui::Ui,
    source: &impl Source,
    drawn: &mut Drawn,
    marked: &Result<Marked, String>,
    view: &mut View,
    recordings: &[(Range<u32>, String)],
) {
    ui_faded(ui, "Take", source, drawn, marked, view, recordings, &[]);
}

/// As [`ui`], captioned `caption`, with the frames of `faded` drawn faded: an
/// overview's WAVs other than the one picked.
#[allow(clippy::too_many_arguments)]
pub(super) fn ui_faded(
    ui: &mut egui::Ui,
    caption: &str,
    source: &impl Source,
    drawn: &mut Drawn,
    marked: &Result<Marked, String>,
    view: &mut View,
    recordings: &[(Range<u32>, String)],
    faded: &[Range<u32>],
) {
    let rate = f64::from(source.rate().max(1));
    let total = source.frames() as f64;
    let none = Marked::default();
    let marks = marked.as_ref().unwrap_or(&none);
    let boxes = marks.boxes_within(recordings);
    let shown = view.shown(total);

    ui.horizontal_wrapped(|ui| {
        ui.label(crate::panel::caps(caption));
        let step = step((shown.end - shown.start) / rate);
        let places = decimals(step);
        ui.label(
            egui::RichText::new(format!(
                "{} – {}",
                clock(shown.start / rate, places),
                clock(shown.end / rate, places)
            ))
            .size(LEGEND_TEXT)
            .color(app::caption(ui.visuals())),
        );
        let visuals = ui.visuals().clone();
        if marked.as_ref().is_ok_and(|marks| marks.regions.is_empty()) {
            ui.label(
                egui::RichText::new("no regions")
                    .size(LEGEND_TEXT)
                    .color(app::caption(&visuals)),
            );
        }
        ui.add_space(8.0);
        if ui.button(ZOOM_IN).clicked() {
            view.zoom(0.5, total, rate);
        }
        if ui
            .add_enabled(view.span.is_some(), egui::Button::new(ZOOM_OUT))
            .clicked()
        {
            view.zoom(2.0, total, rate);
        }
        if ui
            .add_enabled(view.span.is_some(), egui::Button::new(WHOLE))
            .clicked()
        {
            view.span = None;
        }
    });
    if let Err(why) = marked {
        ui.label(
            egui::RichText::new(format!("Its regions do not read: {why}"))
                .color(app::warn(ui.visuals())),
        );
    }

    let shown = view.shown(total);
    let width = lane_width(ui);
    if !recordings.is_empty() {
        names(ui, recordings, marks, &shown, width);
    }
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, HEIGHT), egui::Sense::click_and_drag());
    // The take starts a gutter in from the lane's edge, so a short hit at its very
    // start can be clicked.
    let plot = plotted(rect);
    let span = (shown.end - shown.start).max(1.0);
    let x = |frame: f64| plot.left() + ((frame - shown.start) / span) as f32 * plot.width();
    let frame_at = |at: f32| shown.start + f64::from((at - plot.left()) / plot.width()) * span;
    let under = |at: egui::Pos2| {
        let frame = frame_at(at.x);
        boxes.iter().find(|boxed| {
            f64::from(boxed.frames.start) <= frame && frame < f64::from(boxed.frames.end)
        })
    };
    if response.dragged() && response.drag_delta().x != 0.0 {
        let moved = panned(&shown, response.drag_delta().x, plot.width());
        view.show(moved.start, moved.end, total, rate);
    }
    if response.clicked() {
        if let Some(at) = response.interact_pointer_pos() {
            let frame = frame_at(at.x).clamp(0.0, (total - 1.0).max(0.0)) as u32;
            view.clicked = Some(frame);
            (view.picked, view.place) = match under(at).and_then(|boxed| boxed.hit) {
                Some(hit) => (Some(hit), None),
                None => (None, Some(frame)),
            };
        }
    }
    if let Some(boxed) = response.hover_pos().and_then(under) {
        response.clone().on_hover_text_at_pointer(told(boxed));
    }

    let visuals = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, visuals.extreme_bg_color);
    let shown_boxes: Vec<&Boxed> = boxes
        .iter()
        .filter(|boxed| {
            f64::from(boxed.frames.end) > shown.start && f64::from(boxed.frames.start) < shown.end
        })
        .collect();
    let at = |boxed: &Boxed| {
        let left = x(f64::from(boxed.frames.start));
        let right = x(f64::from(boxed.frames.end)).max(left + 2.0);
        egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(right, rect.bottom()),
        )
    };
    let picked = |boxed: &Boxed| {
        boxed.hit.is_some()
            && boxed.hit == view.picked
            && !(faded.iter()).any(|frames| frames.contains(&boxed.frames.start))
    };
    let part = |boxed: &Boxed| match boxed.hit {
        Some(_) => Part::Attack,
        None => Part::Other,
    };
    for boxed in &shown_boxes {
        let fill = match picked(boxed) {
            true => ink(part(boxed), &visuals).gamma_multiply(0.45),
            false => ink(part(boxed), &visuals).gamma_multiply(0.18),
        };
        painter.rect_filled(at(boxed), 2.0, fill);
    }

    let columns = (plot.width() * ui.ctx().pixels_per_point()).round() as usize;
    let frames = shown.start.floor() as usize..shown.end.ceil() as usize;
    let names = level(
        &painter,
        plot,
        drawn.lane(source, frames, columns),
        source.loudest(),
        view.depth,
    );

    for boxed in &shown_boxes {
        // A picked hit is outlined in the body text color, not the accent: the accent
        // is the loop's.
        let edge = match picked(boxed) {
            true => egui::Stroke::new(3.0_f32, visuals.text_color()),
            false => egui::Stroke::new(1.0_f32, ink(part(boxed), &visuals)),
        };
        let at = at(boxed);
        painter.rect_stroke(at, 2.0, edge, egui::StrokeKind::Inside);
        painter.with_clip_rect(at.intersect(rect)).text(
            at.left_top() + egui::vec2(3.0, 2.0),
            egui::Align2::LEFT_TOP,
            &boxed.text,
            egui::FontId::monospace(SMALL_TEXT),
            visuals.text_color(),
        );
    }
    if let Some(place) = view.place {
        let at = x(f64::from(place));
        if rect.x_range().contains(at) {
            painter.vline(
                at,
                rect.y_range(),
                egui::Stroke::new(2.0_f32, visuals.text_color()),
            );
        }
    }
    for frames in faded {
        let (left, right) = (x(f64::from(frames.start)), x(f64::from(frames.end)));
        if right > rect.left() && left < rect.right() {
            let over = egui::Rect::from_x_y_ranges(left..=right, rect.y_range());
            painter.rect_filled(over, 0.0, visuals.extreme_bg_color.gamma_multiply(0.35));
        }
    }
    scale(&painter, rect, &names);
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );
    depth(ui, rect, &mut view.depth);

    times(ui, plot, shown.clone(), rate);

    if view.span.is_some() {
        scroll(ui, view, total, rate);
    }
}

/// How hard each step of a lane's scale bends a level toward log: none, so the first
/// step is linear and shows a sample's shape as it decays, then each step ten times
/// more, so quiet sound such as a key-off stands taller. At the last, a level 90 dB
/// under the take's loudest still stands a twentieth of the lane.
const CURVES: [f32; 6] = [0.0, 1e1, 1e2, 1e3, 1e4, 1e5];

/// What + says, on hover.
pub const DEEPER: &str =
    "Draw the scale more log, so quiet sound stands taller: the scale, not the gain";

/// What − says, on hover.
pub const SHALLOWER: &str = "Draw the scale more linear: the scale, not the gain";

/// The curve a lane drawn `depth` steps from linear bends levels by.
fn curve(depth: i8) -> f32 {
    CURVES[usize::try_from(depth).unwrap_or(0).min(CURVES.len() - 1)]
}

/// The height a peak of `peak` of full scale stands to, of a lane's room, in a take whose
/// loudest peak is `loudest`, drawn `depth` steps from linear: `ln(1 + c·a) / ln(1 + c)`
/// of the level `a` against the loudest, so linear at a curve `c` of none and nearer log
/// as it grows.
fn height(peak: f32, loudest: f32, depth: i8) -> f32 {
    if peak <= 0.0 || loudest <= 0.0 {
        return 0.0;
    }
    let level = (peak / loudest).clamp(0.0, 1.0);
    match curve(depth) {
        0.0 => level,
        c => (c * level).ln_1p() / c.ln_1p(),
    }
}

/// The width of the strip right of a lane that holds its + and −.
pub(super) const GUTTER: f32 = 26.0;

/// The width a lane is drawn at in `ui`, leaving its [`GUTTER`].
pub(super) fn lane_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() - GUTTER).max(64.0)
}

/// The + at the top and − at the bottom of the strip right of a lane drawn in `rect`,
/// marking the top and foot of its scale, which draw it more log and more linear, and
/// the scale it is drawn at between them.
pub(super) fn depth(ui: &mut egui::Ui, rect: egui::Rect, depth: &mut i8) {
    let size = egui::Vec2::splat(18.0);
    let left = rect.right() + (GUTTER - size.x) / 2.0;
    for (top, word, hint, by) in [
        (rect.top(), "+", DEEPER, 1),
        (rect.bottom() - size.y, "−", SHALLOWER, -1),
    ] {
        let at = egui::Rect::from_min_size(egui::pos2(left, top), size);
        let next = *depth + by;
        let pressed = ui
            .scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
                let there = (0..CURVES.len() as i8).contains(&next);
                ui.add_enabled(there, egui::Button::new(word).small())
                    .on_hover_text(hint)
                    .clicked()
            })
            .inner;
        if pressed {
            *depth = next;
        }
    }
    ui.painter().text(
        egui::pos2(rect.right() + GUTTER / 2.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        match *depth {
            0 => "lin".to_string(),
            steps => format!("log\n{steps}"),
        },
        egui::FontId::proportional(LEGEND_TEXT),
        app::caption(ui.visuals()),
    );
}

/// How far in from a lane's left edge its take starts, in points: room for the scale's
/// labels, drawn at the edge, so a hit at the take's very start is seen whole and can be
/// clicked.
const LEAD_IN: f32 = 44.0;

/// Where in a lane drawn in `rect` the take is drawn: all of it but the [`LEAD_IN`].
fn plotted(rect: egui::Rect) -> egui::Rect {
    rect.with_min_x(rect.left() + LEAD_IN.min(rect.width() / 4.0))
}

/// The height of the strip of recording names over a long view's lane, in points.
const NAMES: f32 = 16.0;

/// The names of the recordings a session's long view joins, each over its
/// stretch of the lane `shown`, `width` wide: cut to fit, whole on hover, and in the weak
/// color where the recording marks no hit, so a WAV left out stands out.
fn names(
    ui: &mut egui::Ui,
    recordings: &[(Range<u32>, String)],
    marks: &Marked,
    shown: &Range<f64>,
    width: f32,
) {
    let (strip, response) = ui.allocate_exact_size(egui::vec2(width, NAMES), egui::Sense::hover());
    let strip = plotted(strip);
    let span = (shown.end - shown.start).max(1.0);
    let x = |frame: f64| strip.left() + ((frame - shown.start) / span) as f32 * strip.width();
    let visuals = ui.visuals().clone();
    let painter = ui.painter_at(strip);
    let mut hovered = None;
    for (frames, path) in recordings {
        if f64::from(frames.end) <= shown.start || f64::from(frames.start) >= shown.end {
            continue;
        }
        let cell = egui::Rect::from_min_max(
            egui::pos2(x(f64::from(frames.start)).max(strip.left()), strip.top()),
            egui::pos2(x(f64::from(frames.end)).min(strip.right()), strip.bottom()),
        );
        let marked = (marks.regions.iter())
            .any(|mark| mark.hit.is_some() && frames.contains(&mark.frames.start));
        let ink = match marked {
            true => visuals.text_color(),
            false => visuals.weak_text_color(),
        };
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        painter.vline(
            cell.left(),
            cell.y_range(),
            egui::Stroke::new(1.0_f32, app::unlit(&visuals)),
        );
        painter
            .with_clip_rect(cell.shrink2(egui::vec2(2.0, 0.0)))
            .text(
                cell.left_center() + egui::vec2(3.0, 0.0),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(SMALL_TEXT),
                ink,
            );
        if response.hover_pos().is_some_and(|at| cell.contains(at)) {
            hovered = Some(name.to_string());
        }
    }
    if let Some(name) = hovered {
        response.on_hover_text_at_pointer(name);
    }
}

/// The least room between two of a lane's named levels, in points.
const LINES_APART: f32 = 14.0;

/// The take's level across `rect` in the body text color, rising from a baseline along
/// its bottom on a scale `depth` steps from linear, topped by the take's `loudest` peak,
/// with a line at levels of full scale every 6 dB, as many as have room, so a scale more
/// log is not taken for a gain. Gives each line's height and name, which the caller
/// draws with [`scale`] once everything else in the lane is drawn.
pub(super) fn level(
    painter: &egui::Painter,
    rect: egui::Rect,
    lane: &[f32],
    loudest: f32,
    depth: i8,
) -> Vec<(f32, String)> {
    let visuals = painter.ctx().style().visuals.clone();
    let ink = visuals.text_color();
    let base = rect.bottom() - 1.0;
    painter.hline(
        rect.x_range(),
        base,
        egui::Stroke::new(1.0_f32, app::unlit(&visuals)),
    );
    if lane.is_empty() {
        return Vec::new();
    }
    let column = (rect.width() / lane.len() as f32).max(1.0);
    let room = rect.height() - 2.0;
    for (i, peak) in lane.iter().enumerate() {
        let left = rect.left() + rect.width() * i as f32 / lane.len() as f32;
        let top = base - height(*peak, loudest, depth) * room;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(left, top.min(base - 1.0)),
                egui::pos2(left + column, base),
            ),
            0.0,
            ink,
        );
    }
    if loudest <= 0.0 {
        return Vec::new();
    }
    let mut names = Vec::new();
    let top_db = 20.0 * loudest.log10();
    let caption = app::caption(&visuals);
    let mut line = (top_db / 6.0).floor() * 6.0;
    let mut last = rect.top() + LEGEND_TEXT - LINES_APART;
    while line > top_db - 140.0 {
        let y = base - height(10f32.powf(line / 20.0), loudest, depth) * room;
        line -= 6.0;
        if y - last < LINES_APART {
            continue;
        }
        if base - y < LINES_APART {
            break;
        }
        last = y;
        painter.hline(
            rect.x_range(),
            y,
            egui::Stroke::new(1.0_f32, caption.gamma_multiply(0.35)),
        );
        names.push((y, format!("{:.0} dB", line + 6.0)));
    }
    names
}

/// The names of a lane's levels, as [`level`] gave them, at its left edge, each on a
/// plate of the lane's own background.
///
/// ⚠️ Drawn last: a region's name scrolled to the lane's left edge would otherwise be
/// drawn over them.
pub(super) fn scale(painter: &egui::Painter, rect: egui::Rect, names: &[(f32, String)]) {
    let visuals = painter.ctx().style().visuals.clone();
    let caption = app::caption(&visuals);
    for (y, name) in names {
        let galley = painter.layout_no_wrap(
            name.clone(),
            egui::FontId::proportional(LEGEND_TEXT),
            caption,
        );
        let at = egui::pos2(rect.left() + 3.0, y - 1.0 - galley.size().y);
        painter.rect_filled(
            egui::Rect::from_min_size(at, galley.size()).expand(1.0),
            2.0,
            visuals.extreme_bg_color,
        );
        painter.galley(at, galley, caption);
    }
}
/// The row of times under a lane drawn in `rect` over `shown` frames at `rate`.
pub(super) fn times(ui: &mut egui::Ui, rect: egui::Rect, shown: Range<f64>, rate: f64) {
    let (row, _) = ui.allocate_exact_size(egui::vec2(rect.width(), TICKS), egui::Sense::hover());
    let span = (shown.end - shown.start).max(1.0);
    let x = |frame: f64| rect.left() + ((frame - shown.start) / span) as f32 * rect.width();
    let step = step(span / rate);
    let places = decimals(step);
    // A view running before the take shows white space there, and no time before 0:00.
    let mut tick = (shown.start.max(0.0) / rate / step).ceil() * step;
    while tick * rate <= shown.end {
        ui.painter().text(
            egui::pos2(x(tick * rate), row.top()),
            egui::Align2::CENTER_TOP,
            clock(tick, places),
            egui::FontId::proportional(SMALL_TEXT),
            app::caption(ui.visuals()),
        );
        tick += step;
    }
}

/// The scroll bar under a zoomed lane: drag its thumb, or click beside it to page.
fn scroll(ui: &mut egui::Ui, view: &mut View, total: f64, rate: f64) {
    let width = lane_width(ui);
    let (bar, response) =
        ui.allocate_exact_size(egui::vec2(width, SCROLL), egui::Sense::click_and_drag());
    let shown = view.shown(total);
    let span = shown.end - shown.start;
    let at = |frame: f64| bar.left() + (frame / total) as f32 * bar.width();
    let frame_at = |x: f32| f64::from((x - bar.left()) / bar.width()) * total;
    let left = at(shown.start);
    let thumb = egui::Rect::from_min_max(
        egui::pos2(left, bar.top() + 2.0),
        egui::pos2(at(shown.end).max(left + 24.0), bar.bottom() - 2.0),
    );
    if let Some(pointer) = response.interact_pointer_pos() {
        let frame = frame_at(pointer.x);
        if response.drag_started() || response.clicked() {
            view.grab = (shown.start..=shown.end)
                .contains(&frame)
                .then_some(frame - shown.start);
            if view.grab.is_none() {
                let page = match frame < shown.start {
                    true => -span,
                    false => span,
                };
                view.show(shown.start + page, shown.end + page, total, rate);
            }
        } else if let (true, Some(grab)) = (response.dragged(), view.grab) {
            view.show(frame - grab, frame - grab + span, total, rate);
        }
    }
    if response.drag_stopped() {
        view.grab = None;
    }
    let visuals = ui.visuals();
    ui.painter().rect_filled(bar, 6.0, visuals.faint_bg_color);
    ui.painter().rect_stroke(
        bar,
        6.0,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .rect_filled(thumb, 4.0, visuals.widgets.hovered.bg_stroke.color);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lane's span stays inside the take and no narrower than its least, zooms about
    /// its middle, and moves with a drag.
    #[test]
    fn a_lane_s_span_is_held_zoomed_and_panned() {
        let rate = 1000.0;
        assert_eq!(held(-50.0, 1000.0, 10_000.0, rate, 3.0), 0.0..3000.0);
        assert_eq!(held(9000.0, 9500.0, 10_000.0, rate, 3.0), 7000.0..10_000.0);
        assert_eq!(held(0.0, 20.0, 10_000.0, rate, 0.05), 0.0..50.0);
        assert_eq!(held(0.0, 20_000.0, 10_000.0, rate, 3.0), 0.0..10_000.0);
        assert_eq!(zoomed(&(1000.0..2000.0), 0.5), 1250.0..1750.0);
        assert_eq!(panned(&(1000.0..2000.0), -50.0, 100.0), 1500.0..2500.0);
    }

    fn frames(mark: &Mark) -> (Part, Option<Hit>, &str) {
        (mark.part, mark.hit, mark.text.as_str())
    }

    #[test]
    fn a_region_is_read_by_its_label_as_the_build_reads_it() {
        let c4 = Some((60, LayerTag::Value(22)));
        assert_eq!(
            frames(&mark("060-b0-v22", 0..10)),
            (Part::Attack, c4, "C4 v22")
        );
        assert_eq!(frames(&mark("060-b2-v22", 0..10)), (Part::Release, c4, ""));
        assert_eq!(
            frames(&mark("060-b0-v22-fade", 0..10)),
            (Part::Fade, c4, "")
        );
        assert_eq!(
            frames(&mark("061-b1-l00", 0..10)),
            (
                Part::Resonance,
                Some((61, LayerTag::Index(0))),
                "C#4 l00 b1"
            )
        );
        for other in [
            "take start",
            "060-b2-v22-fade",
            "060-b0",
            "Grand-060-b0-v22",
        ] {
            assert_eq!(
                frames(&mark(other, 0..10)),
                (Part::Other, None, other),
                "{other}"
            );
        }
    }

    #[test]
    fn regions_in_no_recording_are_boxed_one_by_one() {
        let marked = Marked {
            regions: vec![
                mark("060-b0-l00", 50..60),
                mark("062-b0-l00", 120..130),
                mark("060-b0-l00", 250..260),
            ],
            loops: Vec::new(),
        };
        let recordings = [(0..40, "C4.wav".into()), (100..200, "D4.wav".into())];
        let spans: Vec<Range<u32>> = (marked.boxes_within(&recordings).into_iter())
            .map(|boxed| boxed.frames)
            .collect();
        assert_eq!(spans, [50..60, 120..130, 250..260]);
    }

    #[test]
    fn a_hit_s_hover_says_its_note_and_layer() {
        let boxed = Boxed {
            frames: 0..10,
            hit: Some((57, LayerTag::Value(22))),
            text: "A3 v22".into(),
            release: false,
        };
        assert_eq!(told(&boxed), "Note A3 · layer 22 (00 is the loudest)");
        let other = Boxed {
            frames: 0..10,
            hit: None,
            text: "take start".into(),
            release: false,
        };
        assert_eq!(told(&other), "take start");
        let indexed = Boxed {
            hit: Some((61, LayerTag::Index(1))),
            text: "C#4 l01 b1".into(),
            ..other
        };
        assert_eq!(told(&indexed), "Note C#4 · layer 01 (00 is the loudest)");
        let release = Boxed {
            text: "C#4 l01 release".into(),
            release: true,
            ..indexed
        };
        assert_eq!(
            told(&release),
            "Note C#4 · layer 01 (00 is the loudest) · release"
        );
    }

    #[test]
    fn a_take_s_marks_read_from_its_file_with_each_loop_s_end_included() {
        let audio = Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.0; 1000],
        };
        let bytes = wav::write(&audio, wav::Encoding::Int { bits: 24 }).unwrap();
        let marks = wav::Marks {
            regions: vec![
                wav::Region {
                    start: 100,
                    frames: 400,
                    label: "060-b0-v22".into(),
                },
                wav::Region {
                    start: 500,
                    frames: 200,
                    label: "060-b2-v22".into(),
                },
            ],
            loops: vec![wav::Loop::forward(300, 399)],
        };
        let marked = Marked::of(&wav::with_marks(&bytes, &marks).unwrap()).unwrap();
        assert_eq!(marked.regions[0].frames, 100..500);
        assert_eq!(marked.regions[1].part, Part::Release);
        assert_eq!(marked.loops, vec![300..400]);
        assert_eq!(
            marked.extent((60, LayerTag::Value(22))),
            Some(100..700),
            "a hit spans its attack and release"
        );
        assert_eq!(Marked::of(&bytes).unwrap(), Marked::default());
    }

    #[test]
    fn the_view_zooms_about_its_middle_and_stays_within_the_take() {
        let (rate, total) = (1000.0, 100_000.0);
        let mut view = View::default();
        assert_eq!(view.shown(total), 0.0..total);
        view.zoom(0.5, total, rate);
        assert_eq!(view.shown(total), 25_000.0..75_000.0);
        for _ in 0..10 {
            view.zoom(0.5, total, rate);
        }
        let shown = view.shown(total);
        assert_eq!(
            shown.end - shown.start,
            NARROWEST * rate,
            "no narrower than 3 s"
        );
        view.show(-5000.0, 5000.0, total, rate);
        assert_eq!(view.shown(total), 0.0..10_000.0, "held at the start");
        view.show(99_000.0, 109_000.0, total, rate);
        assert_eq!(view.shown(total), 90_000.0..total, "held at the end");
        view.zoom(64.0, total, rate);
        assert_eq!(
            view.span, None,
            "zoomed out past the take is the whole take"
        );
    }

    /// ⚠️ The names of the lane's levels are drawn after the regions' names, on a plate,
    /// so a region scrolled to the lane's left edge never writes over them.
    #[test]
    fn the_level_names_are_drawn_over_the_region_names() {
        let samples: Vec<f32> = (0..44_100)
            .map(|i| 0.5 * (i as f32 * 0.06).sin() * (-(i as f32) / 20_000.0).exp())
            .collect();
        let audio = Audio {
            rate: 44_100,
            channels: 1,
            samples,
        };
        let marks = Marked::from_marks(&wav::Marks {
            regions: vec![wav::Region {
                start: 0,
                frames: 30_000,
                label: "060-b0-v00".into(),
            }],
            loops: Vec::new(),
        });
        let boxed = marks.boxes()[0].text.clone();
        let summary = Summary::of(&audio);
        let mut drawn = Drawn::default();
        let mut view = View::default();
        let output = crate::testing::run(
            &crate::testing::context(),
            egui::RawInput::default(),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |inner| {
                    ui(
                        inner,
                        &Heard {
                            audio: &audio,
                            summary: &summary,
                        },
                        &mut drawn,
                        &Ok(marks.clone()),
                        &mut view,
                        &[],
                    );
                });
            },
        );
        let said = crate::testing::words(&output);
        let region = said
            .iter()
            .position(|word| *word == boxed)
            .expect("its name");
        let first_level = (said.iter())
            .position(|word| word.ends_with(" dB"))
            .expect("a level is named");
        assert!(first_level > region, "{said:?}");
    }

    /// ⚠️ A long view names each recording over its stretch, so a WAV left unmarked can be
    /// found: its name in the weak color.
    #[test]
    fn a_long_view_names_its_recordings_over_the_lane() {
        let samples: Vec<f32> = (0..44_100).map(|i| 0.5 * (i as f32 * 0.06).sin()).collect();
        let audio = Audio {
            rate: 44_100,
            channels: 1,
            samples,
        };
        let marks = Marked::from_marks(&wav::Marks {
            regions: vec![wav::Region {
                start: 0,
                frames: 20_000,
                label: "060-b0-v00".into(),
            }],
            loops: Vec::new(),
        });
        let recordings = vec![
            (0..22_000, "Grand/Grand-01.wav".to_string()),
            (22_000..44_100, "Grand/Grand-02.wav".to_string()),
        ];
        let summary = Summary::of(&audio);
        let (mut drawn, mut view) = (Drawn::default(), View::default());
        let output = crate::testing::run(
            &crate::testing::context(),
            egui::RawInput::default(),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |inner| {
                    ui(
                        inner,
                        &Heard {
                            audio: &audio,
                            summary: &summary,
                        },
                        &mut drawn,
                        &Ok(marks.clone()),
                        &mut view,
                        &recordings,
                    );
                });
            },
        );
        let painted = crate::testing::painted(&output);
        let ink = |name: &str| {
            (painted.iter())
                .find(|word| word.text == name)
                .unwrap_or_else(|| panic!("{name} is painted"))
                .ink
        };
        let visuals = crate::testing::context().style().visuals.clone();
        assert_eq!(ink("Grand-01.wav"), visuals.text_color(), "it marks a hit");
        assert_eq!(
            ink("Grand-02.wav"),
            visuals.weak_text_color(),
            "left unmarked"
        );
    }

    #[test]
    fn a_wide_view_draws_from_the_summary_as_the_samples_would() {
        let samples: Vec<f32> = (0..BLOCK * 64 * 2)
            .map(|i| ((i * 7919) % 2001) as f32 / 1000.0 - 1.0)
            .collect();
        let audio = Audio {
            rate: 44_100,
            channels: 2,
            samples,
        };
        let frames = 0..BLOCK * 64;
        // 8 blocks a column: the summary's path.
        let wide = levels(&audio, &Summary::of(&audio), frames.clone(), 8);
        let direct = levels(&audio, &Summary::default(), frames, BLOCK * 64);
        for (column, level) in wide.iter().enumerate() {
            let span = &direct[column * BLOCK * 8..(column + 1) * BLOCK * 8];
            assert_eq!(
                *level,
                span.iter().copied().fold(0.0, f32::max),
                "column {column}"
            );
        }
    }

    #[test]
    fn a_lane_starts_linear_and_bends_toward_log() {
        let loudest = 0.5;
        let down = |db: f32| loudest * 10f32.powf(-db / 20.0);
        assert_eq!(height(loudest, loudest, 0), 1.0);
        assert!(
            (height(loudest / 2.0, loudest, 0) - 0.5).abs() < 1e-6,
            "linear: half the level stands half"
        );
        assert_eq!(height(0.0, loudest, 3), 0.0);
        assert_eq!(height(0.5, 0.0, 3), 0.0, "a silent take draws nothing");
        let key_off = down(60.0);
        let heights: Vec<f32> = (0..CURVES.len() as i8)
            .map(|depth| height(key_off, loudest, depth))
            .collect();
        assert!(
            heights.windows(2).all(|pair| pair[1] > pair[0]),
            "each step stands quiet sound taller: {heights:?}"
        );
        assert!(heights[0] < 0.01 && heights[5] > 0.35, "{heights:?}");
        for depth in 0..CURVES.len() as i8 {
            assert_eq!(height(loudest, loudest, depth), 1.0, "the loudest tops it");
        }
    }

    #[test]
    fn a_lane_s_level_is_the_louder_channel_s_peak() {
        let audio = Audio {
            rate: 44_100,
            channels: 2,
            samples: vec![0.25, -0.5, -0.75, 0.125],
        };
        assert_eq!(levels(&audio, &Summary::default(), 0..2, 2), [0.5, 0.75]);
    }

    #[test]
    fn the_lane_boxes_each_hit_s_regions_together() {
        let marked = Marked {
            regions: vec![
                mark("060-b0-v22", 100..500),
                mark("060-b2-v22", 495..700),
                mark("intro", 0..50),
                mark("067-b0-v00", 800..1200),
                mark("067-b0-v00-fade", 1000..1200),
                mark("072-b2-v00", 1300..1400),
            ],
            loops: Vec::new(),
        };
        let boxes = marked.boxes();
        let drawn: Vec<(Range<u32>, &str)> = boxes
            .iter()
            .map(|boxed| (boxed.frames.clone(), boxed.text.as_str()))
            .collect();
        assert_eq!(
            drawn,
            [
                (0..50, "intro"),
                (100..700, "C4 v22"),
                (800..1200, "G4 v00"),
                (1300..1400, "C5 v00 release"),
            ]
        );
    }
    /// The arrows step through the samples in take order, past regions that name none,
    /// and bring a sample out of view into it.
    #[test]
    fn the_arrows_pick_the_samples_either_side_and_follow_them() {
        let marked = Marked {
            regions: vec![
                mark("intro", 0..50),
                mark("060-b0-v22", 100..500),
                mark("067-b0-v00", 300_000..301_000),
            ],
            loops: Vec::new(),
        };
        let (total, rate) = (400_000.0, 44_100.0);
        let mut view = View::default();
        let first = view.beside(&marked.order(), true).unwrap();
        let last = view.beside(&marked.order(), false).unwrap();
        assert_ne!(first, last, "none picked: → the first, ← the last");
        view.show(0.0, 150_000.0, total, rate);
        view.pick(first, &marked, total, rate);
        assert_eq!(view.span, Some(0.0..150_000.0), "in view: the lane stays");
        assert_eq!(
            view.beside(&marked.order(), false),
            None,
            "nothing before the first"
        );
        let second = view.beside(&marked.order(), true).unwrap();
        view.pick(second, &marked, total, rate);
        let shown = view.shown(total);
        assert!(
            shown.start <= 300_000.0 && 301_000.0 <= shown.end,
            "{shown:?}"
        );
        assert_eq!(
            view.beside(&marked.order(), true),
            None,
            "nothing after the last"
        );
    }

    #[test]
    fn times_read_in_minutes_and_seconds_to_the_step() {
        assert_eq!(clock(522.282, 0), "8:42");
        assert_eq!(clock(65.24, 1), "1:05.2");
        assert_eq!(clock(3.0, 2), "0:03.00");
        assert_eq!(clock(-0.001, 1), "0:00.0", "a start a hair before zero");
        assert_eq!(clock(59.96, 1), "1:00.0", "rounded up into the next minute");
        assert_eq!(step(522.0), 120.0);
        assert_eq!(step(3.0), 0.5);
    }
}
