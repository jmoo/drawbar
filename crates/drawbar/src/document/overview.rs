//! A session's overview: every WAV of a session side by side in note and layer order,
//! drawn by the take's own lane from an outline of each, so it looks and handles as the
//! take does while holding none of the session's audio.

use std::ops::Range;

use std::collections::BTreeMap;

use drawbar_format::formats::npno::encode::{self, LayerTag};
use drawbar_format::take::folder;
use drawbar_format::take::layers;
use drawbar_format::wav::Audio;
use eframe::egui;

use super::take::{self, Lane, Marked, Source, Summary, View};

pub use super::take::Hit;

/// What a click in the overview picks in the WAV under it: one of its hits, or a frame
/// of it to add one at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Hit(take::Hit),
    Place(u32),
    /// Its first hit, or its last, as stepping into it from the WAV before or after.
    First,
    Last,
}

/// The frames of silence the overview draws after each WAV, at `rate`: a quarter second.
fn gap(rate: u32) -> u32 {
    rate / 4
}

/// A hit as the overview names it: `C4 v00`.
pub fn hit_name((note, layer): Hit) -> String {
    format!(
        "{} {}",
        drawbar_format::note::name(note),
        take::layer(layer)
    )
}

/// One WAV of a session as the overview draws it: its peaks, length and marks, read from it
/// once, its audio then let go.
pub struct Outline {
    pub id: u64,
    pub name: String,
    /// What the outline was read from: its bytes, and the take held over them.
    pub stamp: crate::sessions::Said,
    rate: u32,
    frames: usize,
    summary: Summary,
    marked: Marked,
    /// The level of each attack and release it marks, as [`leveled`] reads them: none
    /// where its marks changed since its audio was read.
    levels: Option<Vec<Level>>,
    /// The hit it was last placed by: where it stays once its marks name none.
    placed: Option<Hit>,
}

impl Outline {
    /// The outline of `audio`, marked as `marked`.
    fn of(
        id: u64,
        name: String,
        stamp: crate::sessions::Said,
        audio: &Audio,
        marked: Marked,
    ) -> Outline {
        Outline {
            id,
            name,
            stamp,
            rate: audio.rate,
            frames: audio.frames(),
            summary: Summary::of(audio),
            levels: Some(leveled(audio, &marked)),
            placed: None,
            marked,
        }
    }

    /// The outline of `entity`'s audio and marks, its bytes read whole once and let go.
    /// None while it is not read yet.
    pub fn read(
        workspace: &crate::workspace::Workspace,
        entity: &crate::workspace::LocalEntity,
    ) -> Option<Result<Outline, String>> {
        if let Some(why) = crate::sessions::not_read(entity) {
            return Some(Err(why));
        }
        if entity.unread() {
            return None;
        }
        let read = || -> Result<Outline, String> {
            let bytes = entity.whole().map_err(|e| e.to_string())?;
            let audio = drawbar_format::wav::read(&bytes).map_err(|e| e.to_string())?;
            let marked = match workspace.take(entity.id) {
                Some((take, _)) => Marked::from_marks(&take.marks),
                None => Marked::of(&bytes)?,
            };
            let stamp = crate::sessions::said_stamp(workspace, entity);
            Ok(Outline::of(
                entity.id,
                entity.name.clone(),
                stamp,
                &audio,
                marked,
            ))
        };
        Some(read())
    }

    /// It marking `marks` over the same audio, read from what `stamp` stands for: each
    /// level kept where a region of `marks` lies where one it leveled lay.
    pub fn remarked(
        self,
        marks: &drawbar_format::wav::Marks,
        stamp: crate::sessions::Said,
    ) -> Outline {
        let marked = Marked::from_marks(marks);
        Outline {
            placed: self.place(),
            levels: self.carried(&marked),
            marked,
            stamp,
            ..self
        }
    }

    /// It read again in place of `was`, the outline shown before it if any: where it marks
    /// no hit, it stays where `was` sat.
    pub fn in_place_of(self, was: Option<&Outline>) -> Outline {
        Outline {
            placed: was.and_then(Outline::place),
            ..self
        }
    }

    /// Its levels of the regions `marked` holds at the frames it held them, its tags
    /// taken from `marked`: none where `marked` levels a region it did not.
    fn carried(&self, marked: &Marked) -> Option<Vec<Level>> {
        let old = self.levels.as_ref()?;
        let mut levels = Vec::new();
        for mark in &marked.regions {
            let (Some(hit), take::Part::Attack | take::Part::Release) = (mark.hit, mark.part)
            else {
                continue;
            };
            let was = (self.marked.regions.iter())
                .find(|was| was.part == mark.part && was.frames == mark.frames)?;
            let was = was.hit?;
            let level = old
                .iter()
                .find(|level| level.hit == was && level.part == mark.part);
            if let Some(level) = level {
                levels.push(Level { hit, ..*level });
            }
        }
        Some(levels)
    }

    /// Whether the level of each attack and release it marks is known.
    pub fn leveled(&self) -> bool {
        self.levels.is_some()
    }

    /// Its rate and length in frames.
    pub fn audio(&self) -> (u32, usize) {
        (self.rate, self.frames)
    }

    /// Whether it marks a release whose attack it does not, which [`release_unders`]
    /// sets against every WAV's levels.
    pub fn releases_alone(&self) -> bool {
        (self.releases().into_iter()).any(|hit| !self.marked.attacks(hit))
    }

    /// The hits whose attack it marks, in its own order. A hit only its release or fade
    /// stands for here is another WAV's.
    pub fn hits(&self) -> Vec<Hit> {
        let mut hits = self.marked.order();
        hits.retain(|hit| self.marked.attacks(*hit));
        hits
    }

    /// The hits it marks a release of.
    pub fn releases(&self) -> Vec<Hit> {
        self.marked.releases()
    }

    /// Its file name without the folders it sits in.
    pub fn leaf(&self) -> &str {
        self.name.rsplit(['/', '\\']).next().unwrap_or(&self.name)
    }

    /// What its tile is labeled: the notes it holds, `C4 l00` or `C4 l00, l01`, a release
    /// whose attack is elsewhere named as its box is (`C4 l00 release`), or its file name
    /// where it marks none, so a WAV left out stands out.
    fn label(&self) -> String {
        let mut by_note: Vec<(u8, Vec<String>)> = Vec::new();
        for boxed in self.marked.boxes() {
            let Some((note, layer)) = boxed.hit else {
                continue;
            };
            let named = match boxed.release {
                true => format!("{} release", take::layer(layer)),
                false => take::layer(layer),
            };
            match by_note.last_mut() {
                Some((last, layers)) if *last == note => layers.push(named),
                _ => by_note.push((note, vec![named])),
            }
        }
        if by_note.is_empty() {
            return self.leaf().to_string();
        }
        (by_note.into_iter())
            .map(|(note, layers)| {
                format!("{} {}", drawbar_format::note::name(note), layers.join(", "))
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Whether its marks name a hit.
    pub fn marks_a_hit(&self) -> bool {
        !self.marked.order().is_empty()
    }

    /// The lowest note its marks name, with that note's loudest layer.
    fn first(&self) -> Option<(u8, drawbar_format::formats::npno::encode::LayerTag)> {
        (self.marked.order().into_iter())
            .filter(|hit| self.marked.extent(*hit).is_some())
            .min_by_key(|(note, layer)| (*note, folder::loudness(*layer)))
    }

    /// The hit it is placed by: the first it marks, or where it marks none, the one it
    /// was last placed by, so deleting a WAV's only hit does not move it.
    fn place(&self) -> Option<Hit> {
        self.first().or(self.placed)
    }
}

/// A session's WAVs laid end to end in note and layer order, a gap after each.
pub struct Overview {
    outlines: Vec<Outline>,
    /// Each outline's frames in the overview, in overview order.
    tiles: Vec<(usize, Range<usize>)>,
    marked: Marked,
    drawn: take::Drawn,
    pub view: View,
}

impl Overview {
    pub fn of(outlines: Vec<Outline>) -> Overview {
        let places: Vec<_> = outlines.iter().map(Outline::place).collect();
        let order = folder::order(&places);
        let gap = outlines.first().map_or(0, |o| gap(o.rate) as usize);
        let (mut tiles, mut at) = (Vec::with_capacity(order.len()), 0);
        let mut marked = Marked::default();
        for wav in order {
            let outline = &outlines[wav];
            let shift = at as u32;
            let moved = |frames: &Range<u32>| frames.start + shift..frames.end + shift;
            for mark in &outline.marked.regions {
                let mut mark = mark.clone();
                mark.frames = moved(&mark.frames);
                marked.regions.push(mark);
            }
            marked.loops.extend(outline.marked.loops.iter().map(moved));
            tiles.push((wav, at..at + outline.frames));
            at += outline.frames + gap;
        }
        Overview {
            outlines,
            tiles,
            marked,
            drawn: take::Drawn::default(),
            view: View::default(),
        }
    }

    /// Every WAV's outline, in the order they were given.
    pub fn outlines(&self) -> &[Outline] {
        &self.outlines
    }

    /// The outlines back, to make the overview again once one changes.
    pub fn into_outlines(self) -> Vec<Outline> {
        self.outlines
    }

    /// The WAVs in overview order, by id.
    pub fn ids(&self) -> Vec<u64> {
        self.tiles
            .iter()
            .map(|(wav, _)| self.outlines[*wav].id)
            .collect()
    }

    /// The tile at `frame`, by its WAV's id, or the nearest before it in a gap.
    #[cfg(test)]
    fn at(&self, frame: usize) -> Option<u64> {
        self.tile(frame).map(|(id, _)| id)
    }

    /// The tile at `frame`, or the nearest before it in a gap: its WAV's id, and `frame`
    /// in that WAV, held to its last.
    fn tile(&self, frame: usize) -> Option<(u64, u32)> {
        let (wav, frames) = (self.tiles.iter())
            .take_while(|(_, frames)| frames.start <= frame)
            .last()?;
        let within = frame.min(frames.end.saturating_sub(1)) - frames.start;
        Some((self.outlines[*wav].id, within as u32))
    }

    /// Draw the overview, the WAV `picked` drawn as it is and the others faded, its hit
    /// `hit` outlined as the take's lane outlines a picked one, and say which WAV a click
    /// picked and what in it.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        picked: Option<u64>,
        hit: Option<take::Hit>,
    ) -> Option<(u64, Pick)> {
        self.view.picked = hit;
        self.view.clicked = None;
        let named: Vec<(Range<u32>, String)> = (self.tiles.iter())
            .map(|(wav, frames)| {
                let outline = &self.outlines[*wav];
                (frames.start as u32..frames.end as u32, outline.label())
            })
            .collect();
        let faded: Vec<Range<u32>> = (self.tiles.iter())
            .filter(|(wav, _)| Some(self.outlines[*wav].id) != picked)
            .map(|(_, frames)| frames.start as u32..frames.end as u32)
            .collect();
        let joined = Joined {
            outlines: &self.outlines,
            tiles: &self.tiles,
        };
        let marked = Ok(self.marked.clone());
        let view = &mut self.view;
        take::ui_faded(
            ui,
            "Overview",
            &joined,
            &mut self.drawn,
            &marked,
            view,
            &named,
            &faded,
        );
        let (asked, place) = (self.view.picked.take(), self.view.place.take());
        let (id, within) = self.tile(self.view.clicked? as usize)?;
        match (asked, place) {
            (Some(asked), _) if (Some(id), Some(asked)) == (picked, hit) => None,
            (Some(asked), _) => Some((id, Pick::Hit(asked))),
            (None, Some(_)) => Some((id, Pick::Place(within))),
            (None, None) => None,
        }
    }
}

/// An overview as its lane draws it.
struct Joined<'a> {
    outlines: &'a [Outline],
    tiles: &'a [(usize, Range<usize>)],
}

impl Source for Joined<'_> {
    fn rate(&self) -> u32 {
        self.outlines.first().map_or(1, |o| o.rate)
    }

    fn frames(&self) -> usize {
        self.tiles.last().map_or(0, |(_, frames)| frames.end)
    }

    fn loudest(&self) -> f32 {
        (self.outlines.iter())
            .map(|outline| outline.summary.loudest())
            .fold(0.0, f32::max)
    }

    fn levels(&self, frames: Range<usize>, columns: usize) -> Lane {
        let len = frames.len();
        if columns == 0 || len == 0 {
            return Vec::new();
        }
        let edge =
            |column: usize| frames.start + (column as u64 * len as u64 / columns as u64) as usize;
        (0..columns)
            .map(|column| {
                let span = edge(column)..edge(column + 1).max(edge(column) + 1);
                (self.tiles.iter())
                    .filter(|(_, tile)| tile.start < span.end && span.start < tile.end)
                    .map(|(wav, tile)| {
                        let from = span.start.max(tile.start) - tile.start;
                        let to = span.end.min(tile.end) - tile.start;
                        self.outlines[*wav].summary.peak_over(from..to)
                    })
                    .fold(0.0, f32::max)
            })
            .collect()
    }
}

/// An attack or release a WAV marks, as [`leveled`] reads it.
#[derive(Clone, Copy, Debug)]
struct Level {
    hit: Hit,
    part: take::Part,
    /// Its level as recorded, in decibels.
    recorded: f64,
    /// How far the build raises it: an attack to the build's peak, as every stroke is,
    /// and a release none, as one in a file of its own keeps its level.
    raised: f64,
}

impl Level {
    /// Its level as the build sets it against the others.
    fn built(&self) -> f64 {
        self.recorded + self.raised
    }
}

/// The level of each attack and release `marked` marks in `audio`. Each is read from its
/// first half second, and an attack's peak from the whole of it.
fn leveled(audio: &Audio, marked: &Marked) -> Vec<Level> {
    let channels = usize::from(audio.channels.max(1));
    let at = |frame: u32| (frame as usize * channels).min(audio.samples.len());
    (marked.regions.iter())
        .filter_map(|mark| {
            let hit = mark.hit?;
            let frames = &audio.samples[at(mark.frames.start)..at(mark.frames.end)];
            let level = match mark.part {
                take::Part::Attack | take::Part::Release => {
                    layers::level(frames, channels, audio.rate)?
                }
                _ => return None,
            };
            let raised = match mark.part {
                take::Part::Attack => {
                    let peak = frames.iter().fold(0.0f32, |most, v| most.max(v.abs()));
                    layers::TAKE_PEAK_DB - 20.0 * f64::from(peak).log10()
                }
                _ => 0.0,
            };
            Some(Level {
                hit,
                part: mark.part,
                recorded: level,
                raised,
            })
        })
        .collect()
}

/// How many decibels under its root's loudest attack the build plays each release of
/// `outlines`, by hit and WAV id. A release whose WAV marks its attack plays at their
/// recorded balance, as [`encode::release_under`] lifts it. The others share one trim
/// over their recorded levels: the median of them sits [`encode::RELEASE_UNDER_ATTACK`]
/// under, each as much further under as it was recorded further under than that one. A
/// root's loudest attack is its lowest layer's, and a release of a root with no attack
/// has none.
///
/// Read from the recordings before they are cleaned, so near what the build sets, not
/// exactly it.
pub fn release_unders(outlines: &[Outline]) -> Vec<((Hit, u64), f64)> {
    let mut loudest: BTreeMap<u8, (LayerTag, f64)> = BTreeMap::new();
    for outline in outlines {
        for level in outline.levels.iter().flatten() {
            let (root, layer) = level.hit;
            if level.part == take::Part::Attack {
                let held = loudest.entry(root).or_insert((layer, level.built()));
                if layer < held.0 {
                    *held = (layer, level.built());
                }
            }
        }
    }
    let mut balanced = Vec::new();
    let mut gaps: Vec<((Hit, u64), f64)> = Vec::new();
    for outline in outlines {
        let levels = outline.levels.as_deref().unwrap_or_default();
        for release in levels.iter().filter(|l| l.part == take::Part::Release) {
            let at = (release.hit, outline.id);
            let attack =
                (levels.iter()).find(|l| l.hit == release.hit && l.part == take::Part::Attack);
            if outline.marked.attacks(release.hit) {
                if let Some(attack) = attack {
                    let recorded = attack.recorded - release.recorded;
                    balanced.push((at, encode::release_under(recorded)));
                }
            } else if let Some(&(_, reference)) = loudest.get(&release.hit.0) {
                gaps.push((at, reference - release.recorded));
            }
        }
    }
    let median = encode::median(gaps.iter().map(|(_, gap)| *gap).collect()).unwrap_or(0.0);
    (gaps.into_iter())
        .map(|(at, gap)| (at, encode::RELEASE_UNDER_ATTACK + gap - median))
        .chain(balanced)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use drawbar_format::wav::{Marks, Region};

    /// A mono take of `frames` at 1 kHz at `level`, marked as `labels` say, each over the
    /// whole take.
    fn outline(id: u64, name: &str, frames: usize, level: f32, labels: &[&str]) -> Outline {
        let audio = Audio {
            rate: 1000,
            channels: 1,
            samples: vec![level; frames],
        };
        let marks = Marks {
            regions: (labels.iter())
                .map(|label| Region {
                    start: 0,
                    frames: frames as u32,
                    label: label.to_string(),
                })
                .collect(),
            loops: Vec::new(),
        };
        Outline::of(
            id,
            name.into(),
            (0, None),
            &audio,
            Marked::from_marks(&marks),
        )
    }

    /// The median of the releases in WAVs of their own sits 10.5 dB under their roots'
    /// loudest attacks, each as much further under as it was recorded further under: steady
    /// attacks raised to the build's peak, C4's release recorded 13 dB under it and E4's
    /// 33 dB, so 0.5 and 20.5 dB. A release beside its own attack keeps its recorded
    /// balance, here none, and one of a root with no attack plays under none.
    #[test]
    fn releases_in_wavs_of_their_own_sit_under_by_their_recorded_gaps() {
        let peak = 10f32.powf(layers::TAKE_PEAK_DB as f32 / 20.0);
        let outlines = [
            outline(1, "C4.wav", 2000, 0.5, &["060-b0-l00"]),
            outline(2, "C4 soft.wav", 2000, 0.9, &["060-b0-l01"]),
            outline(3, "E4.wav", 2000, 0.25, &["064-b0-l00"]),
            outline(
                4,
                "C4 up.wav",
                2000,
                peak / 10f32.powf(0.65),
                &["060-b2-l00"],
            ),
            outline(
                5,
                "E4 up.wav",
                2000,
                peak / 10f32.powf(1.65),
                &["064-b2-l00"],
            ),
            outline(6, "G4.wav", 2000, 0.1, &["067-b0-l00", "067-b2-l00"]),
            outline(7, "C5 up.wav", 2000, 0.01, &["072-b2-l00"]),
        ];
        let unders = release_unders(&outlines);
        let l00 = LayerTag::Index(0);
        let said: Vec<String> = (unders.iter())
            .map(|((hit, id), under)| format!("{} {id} {under:.2}", hit.0))
            .collect();
        assert_eq!(said, ["60 4 0.50", "64 5 20.50", "67 6 0.00"]);
        assert_eq!(unders[0].0, ((60, l00), 4));
    }

    /// One release far under the others does not move them, as the build's shared trim
    /// follows their median: recorded 13, 15 and 53 dB under, they play 8.5, 10.5 and
    /// 48.5 dB under.
    #[test]
    fn an_outlying_release_in_a_wav_of_its_own_does_not_move_the_others() {
        let peak = 10f32.powf(layers::TAKE_PEAK_DB as f32 / 20.0);
        let under = |db: f32| peak / 10f32.powf(db / 20.0);
        let outlines = [
            outline(1, "C4.wav", 2000, 0.5, &["060-b0-l00"]),
            outline(2, "E4.wav", 2000, 0.5, &["064-b0-l00"]),
            outline(3, "G4.wav", 2000, 0.5, &["067-b0-l00"]),
            outline(4, "C4 up.wav", 2000, under(13.0), &["060-b2-l00"]),
            outline(5, "E4 up.wav", 2000, under(15.0), &["064-b2-l00"]),
            outline(6, "G4 up.wav", 2000, under(53.0), &["067-b2-l00"]),
        ];
        let said: Vec<String> = (release_unders(&outlines).iter())
            .map(|((hit, _), under)| format!("{} {under:.1}", hit.0))
            .collect();
        assert_eq!(said, ["60 8.5", "64 10.5", "67 48.5"]);
    }

    /// A release marked in the WAV that marks its attack sits as far under it as the build
    /// plays it: at their recorded balance, lifted as a quiet key-off is.
    #[test]
    fn a_release_beside_its_attack_sits_under_it_as_the_build_plays_it() {
        use drawbar_format::formats::npno::{Bank, Version};
        use drawbar_format::take::build;
        let rate = 8000u32;
        let loud = |i: u32| match i / rate {
            0 => 0.5,
            1 => 0.01,
            _ => 0.2,
        };
        let audio = Audio {
            rate,
            channels: 1,
            samples: (0..3 * rate)
                .map(|i| loud(i) * (i as f32 * 0.31).sin())
                .collect(),
        };
        let region = |at: u32, label: &str| Region {
            start: at * rate,
            frames: rate,
            label: label.into(),
        };
        let marks = Marks {
            regions: vec![
                region(0, "060-b0-l00"),
                region(1, "060-b2-l00"),
                region(2, "060-b0-l01"),
            ],
            loops: Vec::new(),
        };
        let take = build::Take {
            file: "C4.wav",
            audio: &audio,
            marks: &marks,
            clean: false,
            floor: Default::default(),
        };
        let built = build::prepared(&[take], Version::V6, true).unwrap();
        let release = (built.iter())
            .find(|prepared| prepared.stroke.bank == Bank::Release && prepared.stroke.shift == 0)
            .unwrap();
        let recorded = release.under_attack.expect("the build balances it");
        let outlines = [Outline::of(
            7,
            "C4.wav".into(),
            (0, None),
            &audio,
            Marked::from_marks(&marks),
        )];
        let unders = release_unders(&outlines);
        let hit = (60, LayerTag::Index(0));
        let under = (unders.iter())
            .find(|(at, _)| *at == (hit, 7))
            .map(|(_, under)| *under);
        let built = encode::release_under(recorded);
        assert!(
            under.is_some_and(|under| (under - built).abs() < 1e-9),
            "Play hit sits it {under:?} dB under, the build {built} dB"
        );
    }

    #[test]
    fn wavs_are_shown_by_note_and_labeled_by_the_notes_they_hold() {
        let overview = Overview::of(vec![
            outline(1, "Ivy_D4.wav", 2000, 0.5, &["062-b0-l00"]),
            outline(2, "Ivy_C4.wav", 2000, 0.25, &["060-b0-l00", "060-b0-l01"]),
            outline(3, "Ivy_17.wav", 2000, 0.1, &[]),
        ]);
        assert_eq!(overview.ids(), [2, 1, 3], "by note; the unmarked one last");
        let labels: Vec<String> = overview.outlines().iter().map(Outline::label).collect();
        assert_eq!(labels, ["D4 l00", "C4 l00, l01", "Ivy_17.wav"]);
    }

    #[test]
    fn a_wav_holding_releases_alone_is_labeled_in_its_boxes_words() {
        let overview = Overview::of(vec![
            outline(1, "C4 up.wav", 2000, 0.25, &["060-b2-l00", "noise"]),
            outline(2, "C4 ups.wav", 2000, 0.25, &["060-b2-l00", "060-b2-l01"]),
        ]);
        let named = |at: usize| -> Vec<String> {
            let boxes = overview.outlines()[at].marked.boxes();
            boxes.into_iter().map(|boxed| boxed.text).collect()
        };
        assert!(
            named(0).contains(&"C4 l00 release".to_string()),
            "{:?}",
            named(0)
        );
        assert_eq!(overview.outlines()[0].label(), "C4 l00 release");
        assert_eq!(named(1), ["C4 l00 release", "C4 l01 release"]);
        assert_eq!(
            overview.outlines()[1].label(),
            "C4 l00 release, l01 release"
        );
    }

    /// A release in a WAV of its own has its attack's note and layer, and is still a box of
    /// its own: drawn over its own WAV, named as a release, and picked by a click in it.
    #[test]
    fn a_release_in_a_wav_of_its_own_is_boxed_and_picked_apart_from_its_attack() {
        let mut overview = Overview::of(vec![
            outline(1, "C4.wav", 2000, 0.5, &["060-b0-l00"]),
            outline(2, "C4 up.wav", 2000, 0.25, &["060-b2-l00"]),
        ]);
        let labels: Vec<String> = overview.outlines().iter().map(Outline::label).collect();
        assert_eq!(labels, ["C4 l00", "C4 l00 release"]);
        let hit = (60, LayerTag::Index(0));
        let ctx = crate::testing::context();
        let frame = |overview: &mut Overview, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 400.0),
                )),
                events,
                ..Default::default()
            };
            let mut asked = None;
            let shapes = ctx
                .run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        asked = overview.ui(ui, Some(1), Some(hit));
                    });
                })
                .shapes;
            (asked, shapes)
        };
        let (_, shapes) = frame(&mut overview, Vec::new());
        // The boxes' names are the lane's monospace text; the strip's are over the lane.
        let mut named: Vec<(egui::Pos2, String)> = (shapes.iter())
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((text.pos, text.galley.text().to_string())),
                _ => None,
            })
            .filter(|(_, text)| text.starts_with("C4 l00"))
            .collect();
        named.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        let boxes = named.split_off(2);
        let texts: Vec<&str> = boxes.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(texts, ["C4 l00", "C4 l00 release"]);
        let at = boxes[1].0 + egui::vec2(40.0, 40.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut overview, vec![egui::Event::PointerMoved(at)]);
        frame(&mut overview, vec![button(true)]);
        let (asked, _) = frame(&mut overview, vec![button(false)]);
        assert_eq!(asked, Some((2, Pick::Hit(hit))));
    }

    #[test]
    fn the_lane_is_drawn_from_each_wav_s_peaks_with_silence_between() {
        let overview = Overview::of(vec![
            outline(1, "a.wav", 2048, 0.5, &["060-b0-l00"]),
            outline(2, "b.wav", 2048, 0.25, &["062-b0-l00"]),
        ]);
        let joined = Joined {
            outlines: &overview.outlines,
            tiles: &overview.tiles,
        };
        let gap = gap(1000) as usize;
        assert_eq!(joined.frames(), 2048 + gap + 2048);
        assert_eq!(joined.loudest(), 0.5);
        let lane = joined.levels(0..joined.frames(), joined.frames() / 16);
        assert_eq!(lane.first(), Some(&0.5));
        assert_eq!(lane.last(), Some(&0.25));
        assert!(lane.contains(&0.0), "the gap is silent");
    }

    #[test]
    fn a_click_picks_the_wav_under_it() {
        let overview = Overview::of(vec![
            outline(1, "a.wav", 2000, 0.5, &["060-b0-l00"]),
            outline(2, "b.wav", 2000, 0.25, &["062-b0-l00"]),
        ]);
        let gap = gap(1000) as usize;
        assert_eq!(overview.at(10), Some(1));
        assert_eq!(
            overview.at(2000 + gap / 2),
            Some(1),
            "in a gap, the one before"
        );
        assert_eq!(overview.at(2000 + gap + 10), Some(2));
    }
}
