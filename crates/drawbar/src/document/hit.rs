//! The picked hit, close up: its own stretch of the take, zoomed down to 50 ms, with each
//! cut point the file marks for it drawn as a marker over its regions.
//!
//! A marker is dragged to move its cut. While it moves both lanes draw the cut where it
//! is; let go, and the region or loop it belongs to is written to the file's marks, one
//! edit a drag. A marker stops at the cuts either side of it, so a loop never leaves its
//! attack and no region turns inside out.

use std::ops::{Range, RangeInclusive};

use drawbar_format::formats::npno::encode::LayerTag;
use drawbar_format::wav::{self, Audio};
use eframe::egui;

use super::take::{self, Drawn, Hit, Marked, Part, Summary};
use crate::app;

/// The shortest span the lane zooms to, in seconds.
const NARROWEST: f64 = 0.05;

/// The height of the lane.
const HEIGHT: f32 = 160.0;

/// The width of a marker's line and the side of its handle.
const LINE: f32 = 2.0;
const HANDLE: f32 = 10.0;

/// How near a marker the pointer must be to name it, in points.
const NEAR: f32 = 6.0;

/// A cut point of a hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    AttackStart,
    LoopStart,
    LoopEnd,
    /// Where a dying attack's fade to silence starts.
    FadeFrom,
    AttackEnd,
    ReleaseStart,
    ReleaseEnd,
}

impl Cut {
    pub fn name(self) -> &'static str {
        match self {
            Cut::AttackStart => "attack start",
            Cut::LoopStart => "loop start",
            Cut::LoopEnd => "loop end",
            Cut::FadeFrom => "fade from",
            Cut::AttackEnd => "attack end",
            Cut::ReleaseStart => "release start",
            Cut::ReleaseEnd => "release end",
        }
    }

    /// The cut as a set's path names it.
    pub fn slug(self) -> &'static str {
        match self {
            Cut::AttackStart => "attack-start",
            Cut::LoopStart => "loop-start",
            Cut::LoopEnd => "loop-end",
            Cut::FadeFrom => "fade-from",
            Cut::AttackEnd => "attack-end",
            Cut::ReleaseStart => "release-start",
            Cut::ReleaseEnd => "release-end",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Cut> {
        [
            Cut::AttackStart,
            Cut::LoopStart,
            Cut::LoopEnd,
            Cut::FadeFrom,
            Cut::AttackEnd,
            Cut::ReleaseStart,
            Cut::ReleaseEnd,
        ]
        .into_iter()
        .find(|cut| cut.slug() == slug)
    }

    /// Whether the cut ends its span, so a drag from left of two cuts on one frame takes
    /// the one that ends.
    fn ends(self) -> bool {
        matches!(self, Cut::LoopEnd | Cut::AttackEnd | Cut::ReleaseEnd)
    }

    fn ink(self, visuals: &egui::Visuals) -> egui::Color32 {
        match self {
            Cut::AttackStart | Cut::AttackEnd => take::ink(Part::Attack, visuals),
            Cut::LoopStart | Cut::LoopEnd => app::accent(visuals),
            Cut::FadeFrom => take::ink(Part::Fade, visuals),
            Cut::ReleaseStart | Cut::ReleaseEnd => take::ink(Part::Release, visuals),
        }
    }
}

/// A hit's strokes as the file cuts them, each over its frames.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cuts {
    pub name: String,
    /// The attack's label as the file holds it, which a set names the hit by.
    pub label: String,
    pub attack: Option<Range<u32>>,
    pub release: Option<Range<u32>>,
    pub fade: Option<Range<u32>>,
    /// The loop inside the attack, its end the frame after its last.
    pub looped: Option<Range<u32>>,
    /// The take's other loops, likewise, which none of the hit's regions may reach into.
    pub other_loops: Vec<Range<u32>>,
    /// The take's other regions, the hit's release among them, which its loop may not
    /// reach into.
    pub other_regions: Vec<Range<u32>>,
}

impl Cuts {
    pub fn of(marked: &Marked, hit: Hit) -> Cuts {
        let mut cuts = Cuts::default();
        for mark in marked.regions.iter().filter(|mark| mark.hit == Some(hit)) {
            let span = Some(mark.frames.clone());
            match mark.part {
                Part::Attack | Part::Resonance if cuts.attack.is_none() => {
                    cuts.name = mark.text.clone();
                    cuts.label = mark.label.clone();
                    cuts.attack = span;
                }
                Part::Release if cuts.release.is_none() => {
                    // A key-off with no attack beside it, in a WAV of its own, is named
                    // by itself: its cuts and Delete name it so.
                    if cuts.attack.is_none() {
                        cuts.name = mark.text.clone();
                        cuts.label = mark.label.clone();
                    }
                    cuts.release = span;
                }
                Part::Fade if cuts.fade.is_none() => cuts.fade = span,
                _ => {}
            }
        }
        // The loop inside the attack that no other sample's shorter attack holds: where
        // an attack has grown over a neighbor's loop, that loop is still the neighbor's.
        let inside = |found: &Range<u32>, span: &Range<u32>| {
            found.start >= span.start && found.end <= span.end
        };
        cuts.looped = cuts.attack.as_ref().and_then(|attack| {
            let theirs = |found: &Range<u32>| {
                (marked.regions.iter()).any(|mark| {
                    mark.hit.is_some_and(|other| other != hit)
                        && matches!(mark.part, Part::Attack | Part::Resonance)
                        && inside(found, &mark.frames)
                        && mark.frames.len() < attack.len()
                })
            };
            (marked.loops.iter())
                .find(|found| inside(found, attack) && !theirs(found))
                .cloned()
        });
        cuts.other_loops = (marked.loops.iter())
            .filter(|found| Some(*found) != cuts.looped.as_ref())
            .cloned()
            .collect();
        let own = |mark: &take::Mark| {
            mark.hit == Some(hit)
                && (Some(&mark.frames) == cuts.attack.as_ref() && mark.label == cuts.label
                    || mark.part == Part::Fade)
        };
        cuts.other_regions = (marked.regions.iter())
            .filter(|mark| !own(mark))
            .map(|mark| mark.frames.clone())
            .collect();
        cuts
    }

    /// Each cut point and the frame it sits at, in take order.
    pub fn points(&self) -> Vec<(Cut, u32)> {
        let mut points = Vec::new();
        let mut both = |span: &Option<Range<u32>>, from: Cut, to: Cut| {
            if let Some(span) = span {
                points.push((from, span.start));
                points.push((to, span.end));
            }
        };
        both(&self.attack, Cut::AttackStart, Cut::AttackEnd);
        both(&self.looped, Cut::LoopStart, Cut::LoopEnd);
        both(&self.release, Cut::ReleaseStart, Cut::ReleaseEnd);
        if let Some(fade) = &self.fade {
            points.push((Cut::FadeFrom, fade.start));
        }
        points.sort_by_key(|(_, at)| *at);
        points
    }

    /// The frames from the first cut to the last.
    fn extent(&self) -> Option<Range<u32>> {
        let points = self.points();
        Some(points.first()?.1..points.last()?.1)
    }

    /// Where `cut` may sit in a take of `total` frames: between the cuts either side of
    /// it, so each span keeps a frame and the loop two, inside its attack, and short of
    /// the take's other loops and regions, as [`Cuts::clear`] says. `None` where the hit
    /// has no such cut.
    pub fn room(&self, cut: Cut, total: u32) -> Option<RangeInclusive<u32>> {
        let (low, high) = self.held(cut, total)?;
        let (low, high) = self.clear(cut, low, high);
        Some(low..=high.min(total))
    }

    /// `low` and `high` for `cut` raised and lowered so that, as the build asks, no loop
    /// reaches into a region that does not hold it: no region of the hit grows into
    /// another loop, and its loop into no other region. A loop or region already reaching
    /// into one is left to its owner to move, so a take the build refuses still edits.
    fn clear(&self, cut: Cut, mut low: u32, mut high: u32) -> (u32, u32) {
        let release_loops = self.other_loops.iter().chain(&self.looped);
        let (span, loops): (_, Vec<&Range<u32>>) = match cut {
            Cut::AttackStart | Cut::AttackEnd => (&self.attack, self.other_loops.iter().collect()),
            Cut::ReleaseStart | Cut::ReleaseEnd => (&self.release, release_loops.collect()),
            Cut::LoopStart | Cut::LoopEnd => (&self.looped, Vec::new()),
            Cut::FadeFrom => (&None, Vec::new()),
        };
        let Some(span) = span else {
            return (low, high);
        };
        // Regions and loops alike over start..end, the end the frame after the last.
        let reaches = |other: &Range<u32>| other.start < span.end && span.start < other.end;
        match cut {
            Cut::AttackStart | Cut::ReleaseStart => {
                for found in loops
                    .iter()
                    .filter(|found| !reaches(found) && found.end <= span.start)
                {
                    low = low.max(found.end);
                }
            }
            Cut::AttackEnd | Cut::ReleaseEnd => {
                for found in loops
                    .iter()
                    .filter(|found| !reaches(found) && found.start >= span.end)
                {
                    high = high.min(found.start);
                }
            }
            Cut::LoopStart => {
                for region in (self.other_regions.iter())
                    .filter(|region| !reaches(region) && region.end <= span.start)
                {
                    low = low.max(region.end);
                }
            }
            Cut::LoopEnd => {
                for region in (self.other_regions.iter())
                    .filter(|region| !reaches(region) && region.start >= span.end)
                {
                    high = high.min(region.start);
                }
            }
            Cut::FadeFrom => {}
        }
        (low, high)
    }

    /// Where `cut` may sit between the hit's own cuts either side of it, as
    /// [`Cuts::room`] says, before the take's other loops and regions are counted.
    fn held(&self, cut: Cut, total: u32) -> Option<(u32, u32)> {
        let attack = self.attack.as_ref();
        let found = self.looped.as_ref();
        let fade = self.fade.as_ref();
        let release = self.release.as_ref();
        let (low, high) = match cut {
            Cut::AttackStart => {
                let attack = attack?;
                let high = [
                    Some(attack.end.saturating_sub(1)),
                    found.map(|found| found.start),
                    fade.map(|fade| fade.start),
                ];
                (0, high.into_iter().flatten().min()?)
            }
            Cut::AttackEnd => {
                let attack = attack?;
                let low = [
                    Some(attack.start + 1),
                    found.map(|found| found.end),
                    fade.map(|fade| fade.start + 1),
                ];
                (low.into_iter().flatten().max()?, total)
            }
            Cut::LoopStart => (attack?.start, found?.end.saturating_sub(2)),
            Cut::LoopEnd => (found?.start + 2, attack?.end),
            Cut::FadeFrom => (attack?.start, fade?.end.saturating_sub(1)),
            Cut::ReleaseStart => (0, release?.end.saturating_sub(1)),
            Cut::ReleaseEnd => (release?.start + 1, total),
        };
        Some((low, high))
    }
}

/// `marks` with `hit`'s `cut` moved to `frame`, in a take of `total` frames: its region,
/// or its loop, and an attack's fade with the attack's end. Refused where the hit has no
/// such cut, or `frame` is not in its [`Cuts::room`].
pub fn moved(
    marks: &wav::Marks,
    hit: Hit,
    cut: Cut,
    frame: u32,
    total: u32,
) -> Result<wav::Marks, String> {
    let marked = Marked::from_marks(marks);
    let cuts = Cuts::of(&marked, hit);
    let room = cuts
        .room(cut, total)
        .ok_or_else(|| format!("{}: {} has no {}", cuts.label, cuts.name, cut.name()))?;
    if !room.contains(&frame) {
        return Err(format!(
            "{} {} at frame {frame}: it sits from {} to {}",
            cuts.name,
            cut.name(),
            room.start(),
            room.end()
        ));
    }
    // The first region of each part, as [`Cuts::of`] takes it; the regions are read in
    // the order the file holds them.
    let first = |parts: &[Part]| {
        marked
            .regions
            .iter()
            .position(|mark| mark.hit == Some(hit) && parts.contains(&mark.part))
    };
    let mut out = marks.clone();
    let start = |region: &mut wav::Region, frame: u32| {
        let end = region.start + region.frames;
        region.start = frame;
        region.frames = end - frame;
    };
    let end = |region: &mut wav::Region, frame: u32| region.frames = frame - region.start;
    let attack = first(&[Part::Attack, Part::Resonance]);
    let fade = first(&[Part::Fade]);
    let release = first(&[Part::Release]);
    match cut {
        Cut::AttackStart => start(&mut out.regions[attack.unwrap()], frame),
        Cut::AttackEnd => {
            end(&mut out.regions[attack.unwrap()], frame);
            if let Some(fade) = fade {
                end(&mut out.regions[fade], frame);
            }
        }
        Cut::FadeFrom => start(&mut out.regions[fade.unwrap()], frame),
        Cut::ReleaseStart => start(&mut out.regions[release.unwrap()], frame),
        Cut::ReleaseEnd => end(&mut out.regions[release.unwrap()], frame),
        Cut::LoopStart | Cut::LoopEnd => {
            let found = cuts.looped.as_ref().unwrap();
            let at = marked.loops.iter().position(|each| each == found).unwrap();
            // ⚠️ A loop's end is its last frame, not the one after.
            match cut {
                Cut::LoopStart => out.loops[at].start = frame,
                _ => out.loops[at].end = frame - 1,
            }
        }
    }
    Ok(out)
}

/// What the hit's lane shows: the hit it was opened on, and the frames in view, or
/// [`VIEW_SECONDS`] from just before the hit, as wide as the last view zoomed to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Close {
    hit: Option<Hit>,
    /// The place clicked where no sample is, where the lane shows one.
    place: Option<u32>,
    span: Option<Range<f64>>,
    /// How many frames wide the view was last zoomed to, kept from one hit to the next.
    width: Option<f64>,
    /// The cut being dragged, and the frame it is at.
    dragging: Option<(Cut, u32)>,
    /// How far from linear toward log the lane's scale is drawn, in steps; kept from one
    /// hit to the next.
    depth: i8,
    /// What the note box and the layer box hold while each is typed in. A slot each, so
    /// clicking from one straight into the other keeps what the first was left holding.
    naming: [Option<String>; 2],
}

/// How wide a hit's lane was last zoomed to, in seconds, and how far toward log its
/// scale is drawn: what a session carries from one WAV's hit to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    seconds: Option<f64>,
    depth: i8,
}

impl Close {
    /// The zoom this lane is at, at `rate` frames a second.
    pub fn zoom_of(&self, rate: f64) -> Zoom {
        let frames = (self.span.as_ref())
            .map(|span| span.end - span.start)
            .or(self.width);
        Zoom {
            seconds: frames.map(|frames| frames / rate.max(1.0)),
            depth: self.depth,
        }
    }

    /// Take on `zoom`, at `rate` frames a second: the next hit shows as wide as it, from
    /// just before the hit.
    pub fn zoom_to(&mut self, zoom: Zoom, rate: f64) {
        if let Some(seconds) = zoom.seconds {
            (self.width, self.span) = (Some(seconds * rate), None);
        }
        self.depth = zoom.depth;
    }

    /// Follow the picked hit to `hit`, its new name, keeping the view.
    pub fn renamed(&mut self, hit: Hit) {
        (self.hit, self.naming) = (Some(hit), Default::default());
    }

    /// Whether the note or the layer box holds what is typed in it.
    pub fn naming(&self) -> bool {
        self.naming.iter().any(Option::is_some)
    }

    /// The cut being dragged on `hit`, and the frame it is at.
    pub fn dragging(&self, hit: Option<Hit>) -> Option<(Cut, u32)> {
        self.dragging.filter(|_| hit.is_some() && hit == self.hit)
    }

    /// The whole hit, with a margin of 50 ms or 10% each side: past the take's ends where
    /// the hit runs to them, so its first and last frames show clear of the edge.
    fn whole(cuts: &Cuts, total: f64, rate: f64) -> Range<f64> {
        let Some(extent) = cuts.extent() else {
            return 0.0..total;
        };
        let (from, to) = (f64::from(extent.start), f64::from(extent.end));
        let margin = ((to - from) * 0.1).max(NARROWEST * rate);
        from - margin..to + margin
    }

    pub fn shown(&self, cuts: &Cuts, total: f64, rate: f64) -> Range<f64> {
        let start = cuts.extent().map_or(0, |extent| extent.start);
        self.span
            .clone()
            .unwrap_or_else(|| self.from(start, total, rate))
    }

    /// The view from [`PLACE_BEFORE`] before `at`, as wide as the last view zoomed to, or
    /// [`VIEW_SECONDS`]: the same scale whatever the take's length, a short one with
    /// white space after it, and a hit at the take's start with white space before it.
    fn from(&self, at: u32, _total: f64, rate: f64) -> Range<f64> {
        let width = self.width.unwrap_or(VIEW_SECONDS * rate);
        let from = f64::from(at) - PLACE_BEFORE * rate;
        from..from + width
    }

    /// Show `from` to `to`: no narrower than the narrowest span, and dragged no further
    /// than a quarter of the view past either end of the take, so its ends can be
    /// worked on clear of the lane's edges.
    fn show(&mut self, from: f64, to: f64, total: f64, rate: f64) {
        self.span = Some(held_open(from, to, total, rate));
    }

    /// What the lane shows about `place`, clicked where no sample is: the frames in
    /// view, or the view from just before it.
    pub fn about(&self, place: u32, total: f64, rate: f64) -> Range<f64> {
        self.span
            .clone()
            .unwrap_or_else(|| self.from(place, total, rate))
    }

    fn zoom(&mut self, factor: f64, cuts: &Cuts, total: f64, rate: f64) {
        let shown = self.shown(cuts, total, rate);
        self.zoom_shown(factor, shown, total, rate);
    }

    fn zoom_shown(&mut self, factor: f64, shown: Range<f64>, total: f64, rate: f64) {
        let zoomed = take::zoomed(&shown, factor);
        self.show(zoomed.start, zoomed.end, total, rate);
    }

    /// Show the loop, with half its length each side, and at least 20 ms.
    fn fit_loop(&mut self, cuts: &Cuts, total: f64, rate: f64) {
        if let Some(found) = &cuts.looped {
            let (from, to) = (f64::from(found.start), f64::from(found.end));
            let margin = ((to - from) * 0.5).max(0.02 * rate);
            self.show(from - margin, to + margin, total, rate);
        }
    }
}

/// `from` to `to` held as the hit's lane holds its view: at least [`NARROWEST`] wide,
/// and starting no more than a quarter of the view before the take, nor ending more
/// than a quarter after it.
fn held_open(from: f64, to: f64, total: f64, rate: f64) -> Range<f64> {
    let span = (to - from).max(NARROWEST * rate);
    let slack = span / 4.0;
    let latest = (total + slack - span).max(-slack);
    let from = from.clamp(-slack, latest);
    from..from + span
}

/// The part of `rect`, showing frames `shown`, that holds the take's frames, and those
/// frames: a view running past either end of the take shows white space there.
fn within(rect: egui::Rect, shown: &Range<f64>, total: f64) -> Option<(egui::Rect, Range<usize>)> {
    let span = (shown.end - shown.start).max(1.0);
    let (from, to) = (shown.start.max(0.0), shown.end.min(total));
    if to <= from {
        return None;
    }
    let x = |frame: f64| rect.left() + ((frame - shown.start) / span) as f32 * rect.width();
    let part = egui::Rect::from_x_y_ranges(x(from)..=x(to), rect.y_range());
    Some((part, from.floor() as usize..to.ceil() as usize))
}

/// The take's levels drawn over the part of `rect` that holds its frames, and the scale's
/// marks, as [`take::level`] gives them.
#[allow(clippy::too_many_arguments)]
fn level_within(
    painter: &egui::Painter,
    rect: egui::Rect,
    shown: &Range<f64>,
    total: f64,
    pixels: f32,
    drawn: &mut Drawn,
    heard: &take::Heard<'_>,
    depth: i8,
) -> Vec<(f32, String)> {
    let Some((part, frames)) = within(rect, shown, total) else {
        return Vec::new();
    };
    // ⚠️ On whole pixels: where the take starts or ends inside the lane, its edge falls
    // between pixels, and columns off the pixel grid let the background show through as
    // a light stripe that crawls as the view is dragged.
    let snap = |x: f32| (x * pixels).round() / pixels;
    let part = egui::Rect::from_x_y_ranges(snap(part.left())..=snap(part.right()), part.y_range());
    let columns = (part.width() * pixels).round() as usize;
    let lane = drawn.lane(heard, frames, columns);
    take::level(painter, part, lane, heard.summary.loudest(), depth)
}

/// The label of the button that shows the loop, and of the one that shows the whole hit.
pub const LOOP: &str = "Loop";
pub const WHOLE: &str = "Whole hit";

/// How far a dragged loop cut looks for a zero crossing to snap to, in seconds: a
/// period of the lowest piano note.
const SNAP: f64 = 0.04;

/// Where a loop's `cut` dragged to `frame` snaps to: the nearest frame within [`SNAP`]
/// and `room` where the take rises through zero. A loop's start cut is its first frame
/// and its end cut the frame after its last, so both sit on a rise and the join is
/// smooth. `frame` where there is none, or for any other cut. Alt held drops it where
/// it is.
pub fn snapped(audio: &Audio, cut: Cut, frame: u32, room: &RangeInclusive<u32>) -> u32 {
    if !matches!(cut, Cut::LoopStart | Cut::LoopEnd) {
        return frame;
    }
    let channels = usize::from(audio.channels.max(1));
    let total = audio.samples.len() / channels;
    let level = |at: usize| -> f32 {
        audio.samples[at * channels..(at + 1) * channels]
            .iter()
            .sum()
    };
    let rises = |at: u32| {
        let at = at as usize;
        at >= 1 && at < total && level(at - 1) < 0.0 && level(at) >= 0.0
    };
    let reach = (SNAP * f64::from(audio.rate.max(1))) as u32;
    (0..=reach)
        .flat_map(|off| [frame.checked_sub(off), frame.checked_add(off)])
        .flatten()
        .find(|at| room.contains(at) && rises(*at))
        .unwrap_or(frame)
}

/// A part of a hit the close lane's Add and Delete menus add or delete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    /// A whole hit: its attack, and on adding, a release.
    Hit,
    Loop,
    /// The attack's fade to silence, which the build gives a hit with no loop.
    Fade,
    Release,
}

/// What the close lane's Add and Delete menus asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    Add(Piece),
    Delete(Piece),
    /// Rename the picked sample to this note and layer.
    Rename(Hit),
}

/// What the note box says, on hover.
pub const NOTE_HINT: &str = "The hit's note, such as C4";

/// What the layer box says, on hover.
pub const LAYER_HINT: &str = "The hit's layer: 00 is the loudest";

/// `hit`, where a stroke label can name it.
fn nameable(hit: Hit) -> Option<Hit> {
    (take::mark(&super::adding::attack_label(hit), 0..0).hit == Some(hit)).then_some(hit)
}

/// What `hit` becomes with the note `text`, as the note box reads it.
pub fn noted(hit: Hit, text: &str) -> Result<Hit, String> {
    let bad = || "write a note, such as C4".to_string();
    let root = drawbar_format::note::parse(text.trim()).map_err(|_| bad())?;
    nameable((root, hit.1)).ok_or_else(bad)
}

/// What `hit` becomes with the note and layer boxes' `naming`, each as typed where it is
/// typed: one name, so a note and a layer that each clash alone may be changed together.
pub fn typed(hit: Hit, naming: &[Option<String>; 2]) -> Result<Hit, String> {
    let noted_hit = match &naming[0] {
        Some(text) => noted(hit, text)?,
        None => hit,
    };
    match &naming[1] {
        Some(text) => layered(noted_hit, text),
        None => Ok(noted_hit),
    }
}

/// Whether renaming `hit` to `to` would give a note layers named both by index and by
/// value, which the build refuses, where the layers it joins are all named the other way.
fn mixes(marks: &Marked, hit: Hit, to: Hit) -> bool {
    let indexed = |hit: Hit| matches!(hit.1, LayerTag::Index(_));
    if (to.0, indexed(to)) == (hit.0, indexed(hit)) || !marks.attacks(hit) {
        return false;
    }
    let mut joined = (marks.regions.iter())
        .filter(|mark| mark.part == Part::Attack)
        .filter_map(|mark| mark.hit)
        .filter(|each| each.0 == to.0 && *each != hit)
        .peekable();
    joined.peek().is_some() && joined.all(|each| indexed(each) != indexed(to))
}

/// What `hit` becomes with the layer `text`, as the layer box reads it: a number such as
/// 00, of `hit`'s layer kind unless one `v` or `l` before it names the kind.
pub fn layered(hit: Hit, text: &str) -> Result<Hit, String> {
    let bad = || "write a layer number, such as 00, v00 or l00".to_string();
    let text = text.trim();
    let (kind, digits): (fn(u8) -> LayerTag, &str) = match (
        text.strip_prefix(['v', 'V']),
        text.strip_prefix(['l', 'L']),
        hit.1,
    ) {
        (Some(digits), _, _) => (LayerTag::Value, digits),
        (_, Some(digits), _) => (LayerTag::Index, digits),
        (None, None, LayerTag::Value(_)) => (LayerTag::Value, text),
        (None, None, LayerTag::Index(_)) => (LayerTag::Index, text),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(bad());
    }
    let number = digits.parse::<u8>().map_err(|_| bad())?;
    nameable((hit.0, kind(number))).ok_or_else(bad)
}

/// The labels of the close lane's menus and their items.
pub const ADD: &str = "Add";
pub const DELETE: &str = "Delete";
pub const HIT: &str = "Hit";
pub const LOOP_ITEM: &str = "Loop";
pub const FADE_ITEM: &str = "Fade";
pub const RELEASE: &str = "Release";

/// What Add ▸ Release says, on hover, where none is picked and the take marks hits: a
/// key-off of a whole WAV is for a WAV that holds only it.
pub const KEYOFF_MARKED: &str = "Pick a hit to add its release";

/// What Add ▸ Release says, on hover, where none is picked and the WAV's name states no
/// note.
pub const KEYOFF_UNNAMED: &str =
    "Name the WAV for its note, such as 077-b2-v00.wav, to add it as a key-off";

/// What Add ▸ Note says, on hover, while a sample is picked.
const HIT_WHERE: &str = "Click where the take marks no hit to add one there";

/// What Add ▸ Loop says, on hover, on a hit with a fade: a hit loops or fades, not both.
pub const LOOP_NOT_FADE: &str = "Remove fade to add loop";

/// What Add ▸ Fade says, on hover, on a hit with a loop.
pub const FADE_NOT_LOOP: &str = "Remove loop to add fade";

/// How much of the take the close lane shows about a place: from before it to after,
/// in seconds.
const PLACE_BEFORE: f64 = 0.5;

/// How long the hit's lane shows from just before a hit or a place until zoomed, in
/// seconds: a badly cut hit still shows what is around it.
const VIEW_SECONDS: f64 = 10.0;

/// The Add and Delete menus, for the sample `cuts` describes in a take of `total`
/// frames, or for a place where none is picked: there Add ▸ Release adds `keyoff`, the
/// whole WAV as the key-off its name gives, or says why not.
fn menus(
    ui: &mut egui::Ui,
    cuts: Option<&Cuts>,
    total: f64,
    keyoff: Result<Hit, &str>,
    wanted: &mut Option<Wanted>,
) {
    let attack = cuts.is_some_and(|cuts| cuts.attack.is_some());
    let looped = cuts.is_some_and(|cuts| cuts.looped.is_some());
    // The build loops no sample that fades to silence.
    let faded = cuts.is_some_and(|cuts| cuts.fade.is_some());
    let release = cuts.is_some_and(|cuts| cuts.release.is_some());
    // An attack that runs to the take's end leaves no audio for a key-off.
    let room_after = cuts
        .and_then(|cuts| cuts.attack.as_ref())
        .is_some_and(|attack| f64::from(attack.end) < total);
    let picked = cuts.is_some();
    let whole = !picked && keyoff.is_ok();
    let items = |ui: &mut egui::Ui,
                 items: [(&str, Piece, bool); 4],
                 made: fn(Piece) -> Wanted,
                 wanted: &mut Option<Wanted>| {
        for (word, piece, there) in items {
            let item = ui.add_enabled(there, egui::Button::new(word));
            let item = match (piece, picked, made(piece)) {
                (Piece::Hit, true, Wanted::Add(_)) => item.on_disabled_hover_text(HIT_WHERE),
                (Piece::Release, false, Wanted::Add(_)) => match keyoff {
                    Ok(hit) => item.on_hover_text(format!(
                        "The whole WAV, as {}'s key-off",
                        drawbar_format::note::name(hit.0)
                    )),
                    Err(why) => item.on_disabled_hover_text(why),
                },
                (Piece::Loop, _, Wanted::Add(_)) if attack && faded => {
                    item.on_disabled_hover_text(LOOP_NOT_FADE)
                }
                (Piece::Fade, _, Wanted::Add(_)) if attack && looped => {
                    item.on_disabled_hover_text(FADE_NOT_LOOP)
                }
                _ => item,
            };
            if item.clicked() {
                *wanted = Some(made(piece));
                ui.close();
            }
        }
    };
    crate::menu::button(ui, ADD, |ui| {
        items(
            ui,
            [
                (HIT, Piece::Hit, !picked),
                (LOOP_ITEM, Piece::Loop, attack && !looped && !faded),
                (FADE_ITEM, Piece::Fade, attack && !faded && !looped),
                (
                    RELEASE,
                    Piece::Release,
                    (attack && !release && room_after) || whole,
                ),
            ],
            Wanted::Add,
            wanted,
        );
    });
    ui.add_enabled_ui(picked, |ui| {
        crate::menu::button(ui, DELETE, |ui| {
            items(
                ui,
                [
                    (HIT, Piece::Hit, attack),
                    (LOOP_ITEM, Piece::Loop, looped),
                    (FADE_ITEM, Piece::Fade, faded),
                    (RELEASE, Piece::Release, release),
                ],
                Wanted::Delete,
                wanted,
            );
        });
    });
}

/// The close lane about a place clicked where no sample is: the take from
/// [`PLACE_BEFORE`] before it, [`VIEW_SECONDS`] long, the place marked, and the menus
/// to add a sample there.
#[allow(clippy::too_many_arguments)]
fn placed(
    ui: &mut egui::Ui,
    audio: &Audio,
    summary: &Summary,
    drawn: &mut Drawn,
    place: u32,
    close: &mut Close,
    keyoff: Result<Hit, &str>,
    wanted: &mut Option<Wanted>,
) {
    let rate = f64::from(audio.rate.max(1));
    let channels = usize::from(audio.channels.max(1));
    let total = (audio.samples.len() / channels) as f64;
    let at = f64::from(place);
    ui.horizontal_wrapped(|ui| {
        ui.label(crate::panel::caps("Hit"));
        ui.label(
            egui::RichText::new(format!(
                "none at {}: Add ▸ Hit marks one",
                take::clock(at / rate, 2)
            ))
            .size(take::LEGEND_TEXT)
            .color(app::caption(ui.visuals())),
        );
    });
    // The same row as over a picked sample, so the zoom stays where it was.
    ui.horizontal(|ui| {
        let shown = close.about(place, total, rate);
        if ui.button(take::ZOOM_IN).clicked() {
            close.zoom_shown(0.5, shown.clone(), total, rate);
        }
        if ui.button(take::ZOOM_OUT).clicked() {
            close.zoom_shown(2.0, shown, total, rate);
        }
        ui.add_enabled(false, egui::Button::new(LOOP));
        if ui
            .add_enabled(close.span.is_some(), egui::Button::new(WHOLE))
            .clicked()
        {
            close.span = None;
        }
        ui.add_space(8.0);
        menus(ui, None, total, keyoff, wanted);
    });
    let width = take::lane_width(ui);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, HEIGHT), egui::Sense::click_and_drag());
    let shown = close.about(place, total, rate);
    if response.dragged() && response.drag_delta().x != 0.0 {
        let moved = take::panned(&shown, response.drag_delta().x, rect.width());
        close.show(moved.start, moved.end, total, rate);
    }
    let shown = close.about(place, total, rate);
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals().clone();
    let pixels = ui.ctx().pixels_per_point();
    let heard = take::Heard { audio, summary };
    let names = level_within(
        &painter,
        rect,
        &shown,
        total,
        pixels,
        drawn,
        &heard,
        close.depth,
    );
    let span = (shown.end - shown.start).max(1.0);
    painter.vline(
        rect.left() + ((at - shown.start) / span) as f32 * rect.width(),
        rect.y_range(),
        egui::Stroke::new(2.0_f32, visuals.text_color()),
    );
    take::scale(&painter, rect, &names);
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );
    take::depth(ui, rect, &mut close.depth);
    take::times(ui, rect, shown, rate);
}

/// What the name box says of `hit` where another WAV of the session, `wav`, marks it.
fn already(hit: Hit, wav: &str) -> String {
    format!("{} already exists in “{wav}”", take::named(hit))
}

/// Draw the picked hit's lane: its caption, legend, zoom and menus, the waveform with
/// its regions and cut points over it, and the times under it. Where none is picked, the
/// take about the place clicked, or a prompt where the take marks samples and none is
/// clicked.
///
/// `marked` holds the cut being dragged where it is now. The cut and the frame it was let
/// go at, once a drag ends, and what the menus asked. `elsewhere` are the hits whose
/// attacks the session's other WAVs mark, with the WAV marking each: the name box refuses
/// them, and says so where the picked hit's attack is marked here too. `keyoff` is the
/// key-off the whole WAV would be, where none is picked, or why it can be none.
#[allow(clippy::too_many_arguments)]
pub fn ui(
    ui: &mut egui::Ui,
    audio: &Audio,
    summary: &Summary,
    drawn: &mut Drawn,
    marked: &Result<Marked, String>,
    picked: Option<Hit>,
    place: Option<u32>,
    close: &mut Close,
    elsewhere: &[(Hit, String)],
    keyoff: Result<Hit, &str>,
) -> (Option<(Cut, u32)>, Option<Wanted>) {
    let mut wanted = None;
    let Ok(marks) = marked else {
        return (None, None);
    };
    let place = place.filter(|_| picked.is_none());
    if close.hit != picked || close.place != place {
        let width = (close.span.as_ref())
            .map(|span| span.end - span.start)
            .or(close.width);
        *close = Close {
            hit: picked,
            place,
            width,
            depth: close.depth,
            ..Close::default()
        };
    }
    let Some(hit) = picked else {
        match place {
            Some(place) => placed(ui, audio, summary, drawn, place, close, keyoff, &mut wanted),
            None if marks.regions.is_empty() => {}
            None => {
                ui.horizontal(|ui| {
                    ui.label(crate::panel::caps("Hit"));
                    ui.label(
                        egui::RichText::new("(select from the WAV, above)")
                            .size(take::LEGEND_TEXT)
                            .color(app::caption(ui.visuals())),
                    );
                });
            }
        }
        return (None, wanted);
    };
    let rate = f64::from(audio.rate.max(1));
    let channels = usize::from(audio.channels.max(1));
    let total = (audio.samples.len() / channels) as f64;
    let cuts = Cuts::of(marks, hit);
    let shown = close.shown(&cuts, total, rate);

    ui.horizontal_wrapped(|ui| {
        ui.label(crate::panel::caps("Hit"));
        // The note and layer boxes, read as one name: the sample is renamed when one is
        // left with a name that is free, unless by Escape. A name refused stays typed in
        // both, so the other part can be changed to free it.
        let free = |to: Hit| {
            let taken = to != hit && marks.regions.iter().any(|mark| mark.hit == Some(to));
            if taken {
                return Err(format!("the take already marks {}", take::named(to)));
            }
            if let Some((_, wav)) = elsewhere.iter().find(|(each, _)| *each == to && to != hit) {
                return Err(already(to, wav));
            }
            match mixes(marks, hit, to) {
                true => Err(format!(
                    "{} would mix l and v layers",
                    drawbar_format::note::name(to.0)
                )),
                false => Ok(to),
            }
        };
        // Whether either box is being typed in, though drawbar's window is behind another.
        let mut in_use = false;
        let mut why_refused = None;
        let boxes: [(&str, String, f32, &str); 2] = [
            ("Note", drawbar_format::note::name(hit.0), 40.0, NOTE_HINT),
            (
                "Layer",
                format!("{:02}", take::layer_number(hit.1)),
                28.0,
                LAYER_HINT,
            ),
        ];
        for (at, (caption, shown, width, hint)) in boxes.into_iter().enumerate() {
            ui.label(caption);
            let mut text = close.naming[at].clone().unwrap_or(shown);
            // The name both boxes spell, with this one as typed.
            let spelled = |text: &str| {
                let mut naming = close.naming.clone();
                naming[at] = Some(text.to_string());
                typed(hit, &naming).and_then(free)
            };
            let refused = close.naming[at].is_some() && spelled(&text).is_err();
            let mut edit = egui::TextEdit::singleline(&mut text)
                .font(egui::TextStyle::Monospace)
                .desired_width(width);
            if refused {
                edit = edit.text_color(app::bad(ui.visuals()));
            }
            let response = ui.add(edit);
            // ⚠️ Read after the box takes this frame's keys: Enter typed with the last
            // character commits that character too.
            let read = spelled(&text);
            let response = match &read {
                Ok(_) => response.on_hover_text(hint),
                Err(why) => response.on_hover_text(why),
            };
            in_use |= ui.memory(|memory| memory.has_focus(response.id)) || response.lost_focus();
            if response.has_focus() || response.lost_focus() {
                close.naming[at] = Some(text);
            }
            if let (Some(_), Err(why)) = (&close.naming[at], &read) {
                why_refused = Some(why.clone());
            }
            if response.lost_focus() {
                let escaped = ui.input(|input| input.key_pressed(egui::Key::Escape));
                match (escaped, read) {
                    (true, _) => close.naming = Default::default(),
                    (false, Ok(to)) => {
                        if to != hit {
                            wanted = Some(Wanted::Rename(to));
                        }
                        close.naming = Default::default();
                    }
                    // Left typed, so the other box can free the name.
                    (false, Err(_)) => {}
                }
            }
        }
        // A refused name left typed goes once it is free, as nothing takes it then and it
        // would read as the hit's own, and at Escape.
        if !in_use {
            let escaped = ui.input(|input| input.key_pressed(egui::Key::Escape));
            if escaped || typed(hit, &close.naming).and_then(free).is_ok() {
                close.naming = Default::default();
            }
        }
        // Said beside the boxes, not only on hover, so a name that is refused says why.
        let bad = app::bad(ui.visuals());
        let clash = (elsewhere.iter())
            .find(|(each, _)| *each == hit)
            .filter(|_| marks.attacks(hit));
        match (why_refused, clash) {
            (Some(why), _) => {
                ui.label(egui::RichText::new(why).size(take::LEGEND_TEXT).color(bad));
            }
            (None, Some((_, wav))) => {
                let said = format!("{}: rename one of them", already(hit, wav));
                ui.label(egui::RichText::new(said).size(take::LEGEND_TEXT).color(bad));
            }
            (None, None) => {}
        }
        let places = take::decimals(take::step((shown.end - shown.start) / rate)) + 1;
        ui.label(
            egui::RichText::new(format!(
                "{} – {}",
                take::clock(shown.start / rate, places),
                take::clock(shown.end / rate, places)
            ))
            .size(take::LEGEND_TEXT)
            .color(app::caption(ui.visuals())),
        );
        let visuals = ui.visuals().clone();
        let spans = [
            (cuts.attack.is_some(), Part::Attack, "attack"),
            (cuts.release.is_some(), Part::Release, "release"),
            (cuts.fade.is_some(), Part::Fade, "fade out"),
        ];
        for (_, part, word) in spans.into_iter().filter(|(held, ..)| *held) {
            let edge = take::ink(part, &visuals);
            take::legend(ui, edge.gamma_multiply(0.18), edge, word);
        }
        if cuts.looped.is_some() {
            let edge = app::accent(&visuals);
            take::legend(ui, edge.gamma_multiply(0.18), edge, "loop");
        }
    });
    // The zoom, Add and Delete have a row of their own: beside the legend they
    // wrapped.
    ui.horizontal(|ui| {
        if ui.button(take::ZOOM_IN).clicked() {
            close.zoom(0.5, &cuts, total, rate);
        }
        if ui.button(take::ZOOM_OUT).clicked() {
            close.zoom(2.0, &cuts, total, rate);
        }
        if ui
            .add_enabled(cuts.looped.is_some(), egui::Button::new(LOOP))
            .clicked()
        {
            close.fit_loop(&cuts, total, rate);
        }
        let whole = Close::whole(&cuts, total, rate);
        if ui
            .add_enabled(
                close.shown(&cuts, total, rate) != whole,
                egui::Button::new(WHOLE),
            )
            .clicked()
        {
            close.span = Some(whole);
        }
        ui.add_space(8.0);
        menus(ui, Some(&cuts), total, keyoff, &mut wanted);
    });

    let shown = close.shown(&cuts, total, rate);
    let width = take::lane_width(ui);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, HEIGHT), egui::Sense::click_and_drag());
    let span = (shown.end - shown.start).max(1.0);
    let x = |frame: f64| rect.left() + ((frame - shown.start) / span) as f32 * rect.width();
    let frame_at = |at: f32| shown.start + f64::from((at - rect.left()) / rect.width()) * span;
    let points = cuts.points();
    // The marker nearest `at`, within reach; of two on one frame, the one that ends its
    // span when `at` is left of them, and the one that starts it when right.
    let near = |at: egui::Pos2| {
        points
            .iter()
            .map(|&(cut, frame)| (cut, frame, x(f64::from(frame)) - at.x))
            .filter(|(.., off)| off.abs() <= NEAR)
            .min_by(|a, b| {
                let side = |(cut, _, off): &(Cut, u32, f32)| cut.ends() != (*off > 0.0);
                a.2.abs().total_cmp(&b.2.abs()).then(side(a).cmp(&side(b)))
            })
            .map(|(cut, frame, _)| (cut, frame))
    };
    // A take read holds no more frames than a u32 counts, as the WAV document asks.
    let frames = total as u32;
    if response.drag_started() {
        let pressed = ui.input(|input| input.pointer.press_origin());
        close.dragging = pressed.and_then(near);
        // ⚠️ The view holds still under a drag: the whole hit's extent moves with the
        // cut, and the view would move with it.
        if close.dragging.is_some() {
            close.span = Some(shown.clone());
        }
    }
    let mut dropped = None;
    if response.dragged() {
        match (close.dragging, response.interact_pointer_pos()) {
            (Some((cut, _)), Some(pointer)) => {
                if let Some(room) = cuts.room(cut, frames) {
                    let frame = frame_at(pointer.x).round().max(0.0) as u32;
                    let frame = frame.max(*room.start()).min(*room.end());
                    let frame = match ui.input(|input| input.modifiers.alt) {
                        true => frame,
                        false => snapped(audio, cut, frame, &room),
                    };
                    close.dragging = Some((cut, frame));
                }
            }
            (None, _) if response.drag_delta().x != 0.0 => {
                let moved = take::panned(&shown, response.drag_delta().x, rect.width());
                close.show(moved.start, moved.end, total, rate);
            }
            _ => {}
        }
    }
    if response.drag_stopped() {
        dropped = close.dragging.take();
    }
    let held = close
        .dragging
        .or_else(|| response.hover_pos().and_then(near));
    if let Some((cut, frame)) = held {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        let said = format!("{} {}", cut.name(), take::clock(f64::from(frame) / rate, 3));
        response.clone().on_hover_text_at_pointer(said);
    }

    let visuals = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, visuals.extreme_bg_color);
    let spanned = |span: &Range<u32>, top: f32, ink: egui::Color32| {
        let left = x(f64::from(span.start));
        let right = x(f64::from(span.end)).max(left + 2.0);
        let at = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, rect.bottom()));
        painter.rect_filled(at, 0.0, ink.gamma_multiply(0.18));
    };
    if let Some(attack) = &cuts.attack {
        spanned(attack, rect.top(), take::ink(Part::Attack, &visuals));
    }
    // The loop fills the lower half, so the attack it sits in shows over it.
    if let Some(found) = &cuts.looped {
        spanned(found, rect.center().y, app::accent(&visuals));
    }
    if let Some(release) = &cuts.release {
        spanned(release, rect.top(), take::ink(Part::Release, &visuals));
    }
    if let Some(fade) = &cuts.fade {
        spanned(fade, rect.center().y, take::ink(Part::Fade, &visuals));
    }

    let pixels = ui.ctx().pixels_per_point();
    let heard = take::Heard { audio, summary };
    let names = level_within(
        &painter,
        rect,
        &shown,
        total,
        pixels,
        drawn,
        &heard,
        close.depth,
    );

    for (cut, frame) in &points {
        let at = x(f64::from(*frame));
        let ink = cut.ink(&visuals);
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(at - LINE / 2.0, rect.top()),
                egui::pos2(at + LINE / 2.0, rect.bottom()),
            ),
            0.0,
            ink,
        );
        painter.rect_filled(
            egui::Rect::from_center_size(
                egui::pos2(at, rect.bottom() - 4.0 - HANDLE / 2.0),
                egui::Vec2::splat(HANDLE),
            ),
            3.0,
            ink,
        );
    }
    take::scale(&painter, rect, &names);
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );
    take::depth(ui, rect, &mut close.depth);
    take::times(ui, rect, shown, rate);
    (dropped, wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hit's view keeps its width past the take's ends, where white space shows, and
    /// is dragged no further than a quarter of itself before or after the take.
    #[test]
    fn the_hit_view_runs_a_little_past_the_take_s_ends() {
        let (total, rate) = (1000.0, 1000.0);
        assert_eq!(
            held_open(-100.0, 900.0, total, rate),
            -100.0..900.0,
            "white space before"
        );
        assert_eq!(
            held_open(-600.0, 400.0, total, rate),
            -250.0..750.0,
            "a quarter at most"
        );
        assert_eq!(
            held_open(900.0, 1900.0, total, rate),
            250.0..1250.0,
            "a quarter after"
        );
        let short = held_open(0.0, 10_000.0, total, rate);
        assert_eq!(
            short.end - short.start,
            10_000.0,
            "a short take keeps the scale"
        );

        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 10.0));
        let (part, frames) = within(rect, &(-250.0..750.0), total).unwrap();
        assert_eq!(
            (part.left(), part.right()),
            (25.0, 100.0),
            "the take starts a quarter in"
        );
        assert_eq!(frames, 0..750);
        assert!(
            within(rect, &(1000.0..2000.0), total).is_none(),
            "nothing of the take"
        );
    }

    /// A dragged loop cut snaps to where the take rises through zero: its start onto
    /// the rise, its end cut too, so its last frame is the one before the rise; any
    /// other cut stays put.
    #[test]
    fn a_loop_cut_snaps_to_a_rising_zero_crossing() {
        // A 100 Hz square at 1000 frames a second: rises at 10, 20, 30...
        let audio = Audio {
            rate: 1000,
            channels: 1,
            samples: (0..100)
                .map(|i| if i % 10 < 5 { 0.5 } else { -0.5 })
                .collect(),
        };
        let room = 0..=99;
        assert_eq!(snapped(&audio, Cut::LoopStart, 22, &room), 20);
        assert_eq!(snapped(&audio, Cut::LoopEnd, 22, &room), 20);
        let marks = wav::Marks {
            regions: vec![wav::Region {
                start: 0,
                frames: 100,
                label: "060-b0-v22".into(),
            }],
            loops: vec![wav::Loop::forward(10, 39)],
        };
        let end = moved(&marks, (60, LayerTag::Value(22)), Cut::LoopEnd, 20, 100).unwrap();
        assert_eq!(
            end.loops[0].end, 19,
            "the loop's last frame is the one before the rise"
        );
        assert_eq!(snapped(&audio, Cut::AttackEnd, 22, &room), 22);
        assert_eq!(
            snapped(&audio, Cut::LoopStart, 22, &(21..=29)),
            22,
            "none in room"
        );
    }
    use drawbar_format::formats::npno::encode::LayerTag;

    fn marked() -> Marked {
        let region = |start: u32, end: u32, label: &str| take::mark(label, start..end);
        Marked {
            regions: vec![
                region(1000, 9000, "060-b0-v22"),
                region(9000, 9500, "060-b2-v22"),
                region(20_000, 30_000, "067-b0-v00"),
                region(26_000, 30_000, "067-b0-v00-fade"),
            ],
            loops: vec![5000..7000, 25_000..25_100],
        }
    }

    #[test]
    fn the_note_and_layer_boxes_each_rename_half_of_a_hit() {
        let hit = (60, LayerTag::Value(22));
        assert_eq!(layered(hit, "l03"), Ok((60, LayerTag::Index(3))));
        assert_eq!(
            layered((60, LayerTag::Index(1)), "V20"),
            Ok((60, LayerTag::Value(20)))
        );
        for refused in ["vv05", "lv05", "v+5", "+5", "v", "5x", "256"] {
            assert!(layered(hit, refused).is_err(), "{refused}");
        }
        assert_eq!(noted(hit, "A2"), Ok((45, LayerTag::Value(22))));
        assert_eq!(noted(hit, " c#4 "), Ok((61, LayerTag::Value(22))));
        assert!(noted(hit, "v22").is_err());
        assert!(noted(hit, "").is_err());
        assert_eq!(layered(hit, "05"), Ok((60, LayerTag::Value(5))));
        assert_eq!(layered(hit, "v7"), Ok((60, LayerTag::Value(7))));
        assert_eq!(
            layered((61, LayerTag::Index(1)), "0"),
            Ok((61, LayerTag::Index(0)))
        );
        assert!(layered(hit, "A2").is_err());
        assert!(layered(hit, "").is_err());
    }

    /// The two boxes spell one name, so a note and a layer that each clash on their own
    /// can be changed together: C4 v00 to A7 v80 though A7 v00 and C4 v80 are taken.
    #[test]
    fn the_note_and_layer_boxes_are_read_as_one_name() {
        let hit = (60, LayerTag::Value(0));
        let typed_as = |note: Option<&str>, layer: Option<&str>| {
            typed(hit, &[note.map(str::to_string), layer.map(str::to_string)])
        };
        assert_eq!(typed_as(None, None), Ok(hit));
        assert_eq!(typed_as(Some("A7"), None), Ok((105, LayerTag::Value(0))));
        assert_eq!(typed_as(None, Some("80")), Ok((60, LayerTag::Value(80))));
        assert_eq!(
            typed_as(Some("A7"), Some("80")),
            Ok((105, LayerTag::Value(80)))
        );
        assert_eq!(
            typed_as(Some("A7"), Some("l04")),
            Ok((105, LayerTag::Index(4)))
        );
        assert!(typed_as(Some("H9"), Some("80")).is_err());
        assert!(typed_as(Some("A7"), Some("x")).is_err());
    }

    #[test]
    fn a_hit_s_cuts_are_its_regions_and_the_loop_in_its_attack() {
        let c4 = Cuts::of(&marked(), (60, LayerTag::Value(22)));
        assert_eq!(c4.name, "C4 v22");
        assert_eq!(c4.looped, Some(5000..7000));
        assert_eq!(
            c4.points(),
            [
                (Cut::AttackStart, 1000),
                (Cut::LoopStart, 5000),
                (Cut::LoopEnd, 7000),
                (Cut::AttackEnd, 9000),
                (Cut::ReleaseStart, 9000),
                (Cut::ReleaseEnd, 9500),
            ]
        );
        let g4 = Cuts::of(&marked(), (67, LayerTag::Value(0)));
        assert_eq!(g4.release, None);
        assert_eq!(g4.fade, Some(26_000..30_000));
        assert!(g4.points().contains(&(Cut::FadeFrom, 26_000)));
        assert_eq!(Cuts::of(&marked(), (61, LayerTag::Value(0))).points(), []);
    }

    /// `marked()` as the file holds it.
    fn marks() -> wav::Marks {
        let region = |start: u32, end: u32, label: &str| wav::Region {
            start,
            frames: end - start,
            label: label.into(),
        };
        let looped = |start: u32, end: u32| wav::Loop::forward(start, end - 1);
        wav::Marks {
            regions: vec![
                region(1000, 9000, "060-b0-v22"),
                region(9000, 9500, "060-b2-v22"),
                region(20_000, 30_000, "067-b0-v00"),
                region(26_000, 30_000, "067-b0-v00-fade"),
            ],
            loops: vec![looped(5000, 7000), looped(25_000, 25_100)],
        }
    }

    #[test]
    fn a_cut_stops_at_the_cuts_either_side_of_it() {
        let c4 = Cuts::of(&marked(), (60, LayerTag::Value(22)));
        let total = 100_000;
        assert_eq!(c4.room(Cut::AttackStart, total), Some(0..=5000));
        assert_eq!(c4.room(Cut::LoopStart, total), Some(1000..=6998));
        assert_eq!(c4.room(Cut::LoopEnd, total), Some(5002..=9000));
        assert_eq!(
            c4.room(Cut::AttackEnd, total),
            Some(7000..=25_000),
            "short of G4's loop"
        );
        assert_eq!(
            c4.room(Cut::ReleaseStart, total),
            Some(7000..=9499),
            "clear of its own attack's loop"
        );
        assert_eq!(c4.room(Cut::ReleaseEnd, total), Some(9001..=25_000));
        assert_eq!(c4.room(Cut::FadeFrom, total), None, "C4 v22 has no fade");
        let g4 = Cuts::of(&marked(), (67, LayerTag::Value(0)));
        assert_eq!(
            g4.room(Cut::AttackEnd, total),
            Some(26_001..=total),
            "past its fade's start, and its loop's end"
        );
        assert_eq!(g4.room(Cut::FadeFrom, total), Some(20_000..=29_999));
    }

    /// An attack grown over a neighbor's loop does not take it for its own: the loop is
    /// the shorter attack's, which holds it as it was marked.
    #[test]
    fn a_neighbor_s_loop_stays_the_neighbor_s() {
        let region = |start: u32, end: u32, label: &str| take::mark(label, start..end);
        let marked = Marked {
            regions: vec![
                region(1000, 9000, "060-b0-v22"),
                region(3000, 20_000, "062-b0-v22"),
            ],
            loops: std::iter::once(5000..7000).collect(),
        };
        let c4 = Cuts::of(&marked, (60, LayerTag::Value(22)));
        let d4 = Cuts::of(&marked, (62, LayerTag::Value(22)));
        assert_eq!(c4.looped, Some(5000..7000));
        assert_eq!(d4.looped, None, "not D4's, whose attack only grew over it");
        assert!(
            d4.room(Cut::LoopStart, 100_000).is_none(),
            "so D4 has no loop to drag"
        );
    }

    /// No cut reaches into a loop another region holds, nor a loop into another region,
    /// as the build refuses a loop crossing a region's end or lying in two.
    #[test]
    fn a_cut_stops_short_of_the_take_s_other_loops_and_regions() {
        let region = |start: u32, end: u32, label: &str| take::mark(label, start..end);
        let marked = Marked {
            regions: vec![
                region(1000, 9000, "060-b0-v22"),
                region(9000, 9500, "060-b2-v22"),
                region(12_000, 20_000, "062-b0-v22"),
                region(20_000, 21_000, "062-b2-v22"),
            ],
            loops: vec![5000..7000, 15_000..16_000],
        };
        let total = 100_000;
        let c4 = Cuts::of(&marked, (60, LayerTag::Value(22)));
        let d4 = Cuts::of(&marked, (62, LayerTag::Value(22)));
        assert_eq!(c4.room(Cut::AttackEnd, total), Some(7000..=15_000));
        assert_eq!(c4.room(Cut::ReleaseEnd, total), Some(9001..=15_000));
        assert_eq!(d4.room(Cut::AttackStart, total), Some(7000..=15_000));
        assert_eq!(d4.room(Cut::ReleaseStart, total), Some(16_000..=20_999));
        assert_eq!(
            d4.room(Cut::LoopStart, total),
            Some(12_000..=15_998),
            "C4's key-off ends before D4's attack starts"
        );
        // D4's loop moved down past C4's key-off is stopped at its end.
        let early = Marked {
            regions: vec![
                region(1000, 9000, "060-b0-v22"),
                region(9000, 9500, "060-b2-v22"),
                region(8000, 20_000, "062-b0-v22"),
            ],
            loops: vec![5000..7000, 15_000..16_000],
        };
        let d4 = Cuts::of(&early, (62, LayerTag::Value(22)));
        assert_eq!(d4.room(Cut::LoopStart, total), Some(9500..=15_998));
        // A loop already reaching into another region is left to move.
        let crossed = Marked {
            regions: vec![
                region(1000, 9000, "060-b0-v22"),
                region(6000, 9500, "060-b2-v22"),
            ],
            loops: std::iter::once(5000..7000).collect(),
        };
        let c4 = Cuts::of(&crossed, (60, LayerTag::Value(22)));
        assert_eq!(c4.room(Cut::ReleaseStart, total), Some(0..=9499));
    }

    #[test]
    fn a_moved_cut_moves_its_region_or_loop_and_nothing_else() {
        let c4 = (60, LayerTag::Value(22));
        let g4 = (67, LayerTag::Value(0));
        let at = |marks: &wav::Marks, i: usize| {
            let region = &marks.regions[i];
            (region.start, region.start + region.frames)
        };
        let moved = |hit, cut, frame| super::moved(&marks(), hit, cut, frame, 100_000).unwrap();

        let out = moved(c4, Cut::AttackStart, 800);
        assert_eq!(at(&out, 0), (800, 9000));
        assert_eq!(out.regions[1..], marks().regions[1..]);
        assert_eq!(out.loops, marks().loops);

        let out = moved(c4, Cut::LoopEnd, 8000);
        assert_eq!((out.loops[0].start, out.loops[0].end), (5000, 7999));
        assert_eq!(out.regions, marks().regions);

        let out = moved(c4, Cut::ReleaseStart, 8900);
        assert_eq!(at(&out, 1), (8900, 9500));

        let out = moved(g4, Cut::AttackEnd, 31_000);
        assert_eq!(at(&out, 2), (20_000, 31_000));
        assert_eq!(
            at(&out, 3),
            (26_000, 31_000),
            "the fade ends with its attack"
        );

        let out = moved(g4, Cut::FadeFrom, 27_000);
        assert_eq!(at(&out, 3), (27_000, 30_000));
        assert_eq!(at(&out, 2), (20_000, 30_000));

        let past = super::moved(&marks(), c4, Cut::LoopStart, 7500, 100_000);
        assert!(
            past.unwrap_err().contains("loop start"),
            "past the loop's end"
        );
        assert!(super::moved(&marks(), c4, Cut::FadeFrom, 5000, 100_000).is_err());
    }

    #[test]
    fn a_cut_names_itself_in_a_set_s_path() {
        for cut in [
            Cut::AttackStart,
            Cut::LoopStart,
            Cut::LoopEnd,
            Cut::FadeFrom,
            Cut::AttackEnd,
            Cut::ReleaseStart,
            Cut::ReleaseEnd,
        ] {
            assert_eq!(Cut::from_slug(cut.slug()), Some(cut));
        }
        assert_eq!(Cut::from_slug("attack"), None);
    }

    #[test]
    fn the_hit_shows_ten_seconds_from_just_before_it_and_zooms_to_50_ms() {
        let (rate, total) = (1000.0, 100_000.0);
        let cuts = Cuts::of(&marked(), (60, LayerTag::Value(22)));
        let mut close = Close::default();
        // The cuts start at 1000: half a second before, then 10 s.
        assert_eq!(close.shown(&cuts, total, rate), 500.0..10_500.0);
        // 8.5 s of cuts: 10% is 850 frames each side.
        assert_eq!(Close::whole(&cuts, total, rate), 150.0..10_350.0);
        for _ in 0..20 {
            close.zoom(0.5, &cuts, total, rate);
        }
        let shown = close.shown(&cuts, total, rate);
        assert_eq!(shown.end - shown.start, NARROWEST * rate);
        close.fit_loop(&cuts, total, rate);
        assert_eq!(close.shown(&cuts, total, rate), 4000.0..8000.0);
    }

    /// A short, badly cut hit is not zoomed into when picked: the next hit shows as wide
    /// as the last view was zoomed to.
    #[test]
    fn picking_another_hit_keeps_the_view_s_width() {
        let (rate, total) = (1000.0, 100_000.0);
        let cuts = Cuts::of(&marked(), (60, LayerTag::Value(22)));
        let mut close = Close::default();
        close.zoom(0.5, &cuts, total, rate);
        let width = close.shown(&cuts, total, rate);
        let width = width.end - width.start;
        let next = Close {
            width: Some(width),
            ..Close::default()
        };
        let shown = next.shown(&cuts, total, rate);
        assert_eq!((shown.start, shown.end - shown.start), (500.0, width));
    }

    /// A session's next WAV shows its hit as wide as the last WAV's lane was zoomed to,
    /// in seconds, whatever either's rate, and on the same scale.
    #[test]
    fn a_zoom_carries_to_another_wav_s_hit() {
        let cuts = Cuts::of(&marked(), (60, LayerTag::Value(22)));
        let mut close = Close {
            depth: 2,
            ..Close::default()
        };
        close.zoom(0.5, &cuts, 100_000.0, 1000.0);
        let zoom = close.zoom_of(1000.0);
        let mut next = Close::default();
        next.zoom_to(zoom, 2000.0);
        let shown = next.shown(&cuts, 200_000.0, 2000.0);
        assert_eq!(shown.end - shown.start, VIEW_SECONDS * 2000.0 * 0.5);
        assert_eq!(next.depth, 2);
        let mut untouched = Close::default();
        untouched.zoom_to(Close::default().zoom_of(1000.0), 1000.0);
        assert_eq!(
            untouched,
            Close::default(),
            "no zoom yet leaves the default"
        );
    }

    /// With the take's start inside the lane, between two pixels, the level's columns
    /// still sit on whole pixels, so no light stripe shows between them.
    #[test]
    fn the_levels_sit_on_whole_pixels_where_the_take_starts_inside_the_lane() {
        let rate = 44_100u32;
        let frames = rate as usize * 20;
        let audio = Audio {
            rate,
            channels: 1,
            samples: (0..frames).map(|i| 0.5 * (i as f32 * 0.05).sin()).collect(),
        };
        let summary = Summary::of(&audio);
        for pixels in [1.0f32, 1.5, 2.0] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(pixels);
            let mut drawn = Drawn::default();
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(800.0, 100.0));
                    let shown = -0.4123 * f64::from(rate)..1.5877 * f64::from(rate);
                    let heard = take::Heard {
                        audio: &audio,
                        summary: &summary,
                    };
                    let painter = ui.painter_at(rect);
                    level_within(
                        &painter,
                        rect,
                        &shown,
                        frames as f64,
                        pixels,
                        &mut drawn,
                        &heard,
                        0,
                    );
                });
            });
            let ink = ctx.style().visuals.text_color();
            let lefts: Vec<f32> = (out.shapes.iter())
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(shape) if shape.fill == ink => Some(shape.rect.left()),
                    _ => None,
                })
                .collect();
            assert!(lefts.len() > 500, "{} columns", lefts.len());
            let off = (lefts.iter())
                .filter(|left| (*left * pixels - (*left * pixels).round()).abs() > 0.01)
                .count();
            assert_eq!(
                off, 0,
                "columns off the pixel grid at {pixels} pixels a point"
            );
        }
    }
}
