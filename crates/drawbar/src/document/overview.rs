//! A set's overview: every WAV of a set side by side in note and layer order, drawn by
//! the take's own lane from an outline of each, so it looks and handles as the take does
//! while holding none of the set's audio.

use std::ops::Range;

use drawbar_format::take::folder::{self, Listed};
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

/// One WAV of a set as the overview draws it: its peaks, length and marks, read from it
/// once, its audio then let go.
pub struct Outline {
    pub id: u64,
    pub name: String,
    /// The stamp of the bytes the outline was read from.
    pub stamp: u64,
    rate: u32,
    frames: usize,
    summary: Summary,
    marked: Marked,
    /// Whether its held notes decay from note-on, as they do unless its settings say not.
    pub decays: bool,
}

impl Outline {
    /// The outline of `audio`, marked as `marked`.
    fn of(id: u64, name: String, stamp: u64, audio: &Audio, marked: Marked) -> Outline {
        Outline {
            id,
            name,
            stamp,
            rate: audio.rate,
            frames: audio.frames(),
            summary: Summary::of(audio),
            marked,
            decays: true,
        }
    }

    /// The outline of `entity`'s audio and marks, its bytes read whole once and let go.
    /// None while it is not read yet.
    pub fn read(entity: &crate::workspace::LocalEntity) -> Option<Result<Outline, String>> {
        if entity.unread() {
            return None;
        }
        let read = || -> Result<Outline, String> {
            let bytes = entity.whole().map_err(|e| e.to_string())?;
            let audio = drawbar_format::wav::read(&bytes).map_err(|e| e.to_string())?;
            let marked = Marked::of(&bytes)?;
            let settings = drawbar_format::wav::read_settings(&bytes).unwrap_or_default();
            let mut outline =
                Outline::of(entity.id, entity.name.clone(), entity.stamp, &audio, marked);
            outline.decays = settings.decays != Some(false);
            Ok(outline)
        };
        Some(read())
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

    /// What its tile is labeled: the notes it holds, `C4 l00` or `C4 l00, l01`, or its
    /// file name where it marks none, so a WAV left out stands out.
    fn label(&self) -> String {
        let mut by_note: Vec<(u8, Vec<String>)> = Vec::new();
        for (note, layer) in self.marked.order() {
            match by_note.last_mut() {
                Some((last, layers)) if *last == note => layers.push(take::layer(layer)),
                _ => by_note.push((note, vec![take::layer(layer)])),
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
}

/// A set's WAVs laid end to end in note and layer order, a gap after each.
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
        let listed: Vec<Listed> = (outlines.iter())
            .map(|outline| Listed {
                name: &outline.name,
                first: outline.first(),
            })
            .collect();
        let order = folder::order(&listed);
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
        let before = self.view.clone();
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
        let asked = (self.view.picked != before.picked)
            .then_some(self.view.picked)
            .flatten();
        self.view.picked = None;
        match (asked, self.view.place.take()) {
            (Some(hit), _) => (self.marked.extent(hit))
                .and_then(|f| self.at(f.start as usize))
                .map(|id| (id, Pick::Hit(hit))),
            (None, Some(frame)) => {
                (self.tile(frame as usize)).map(|(id, within)| (id, Pick::Place(within)))
            }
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
        Outline::of(id, name.into(), 0, &audio, Marked::from_marks(&marks))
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
