//! A take's marks and settings held apart from its audio, as an edit over the bytes they
//! are laid into once something needs them.

use serde::{Deserialize, Serialize};

use super::*;

/// Every region, loop and setting a WAV holds after an edit of its marks and settings,
/// whatever its bytes mark and state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(into = "Kept", try_from = "Kept")]
pub struct Take {
    pub marks: wav::Marks,
    pub settings: wav::Settings,
    /// The bytes the take lay over before a change of the audio replaced them, carried by
    /// that change's undo step to put back under it.
    pub ground: Ground,
}

/// Bytes the undo step of an edit carries to put back under it: no part of what the edit
/// is, so edits compare equal whatever they carry, and none is kept across a quit.
#[derive(Clone, Default)]
pub struct Ground(pub Option<Bytes>);

impl PartialEq for Ground {
    fn eq(&self, _: &Ground) -> bool {
        true
    }
}

impl Eq for Ground {}

impl std::fmt::Debug for Ground {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(bytes) => write!(f, "Ground({} bytes)", bytes.len()),
            None => f.write_str("Ground(none)"),
        }
    }
}

impl Take {
    pub fn new(marks: wav::Marks, settings: wav::Settings) -> Take {
        Take {
            marks,
            settings,
            ground: Ground::default(),
        }
    }

    /// What `bytes` mark and state.
    pub fn of(bytes: &[u8]) -> Result<Take, String> {
        let error = |e: drawbar_format::error::Error| e.to_string();
        let head = wav::Head::of(bytes).map_err(error)?;
        Ok(Take::new(
            head.marks().map_err(error)?,
            head.settings().map_err(error)?,
        ))
    }

    /// `ground` with these marks and settings in place of its own. See [`Take::over`].
    pub fn lay(&self, ground: &[u8]) -> Result<Vec<u8>, String> {
        let head = wav::Head::of(ground).map_err(|e| e.to_string())?;
        Ok(self.over(&head)?.write(ground))
    }

    /// The chunks of a WAV whose chunks are `head`, marking and stating these: its
    /// settings written where they differ, then its marks where they differ, and every
    /// other chunk as it was.
    pub fn over<'a>(&self, head: &wav::Head<'a>) -> Result<wav::Head<'a>, String> {
        let error = |e: drawbar_format::error::Error| e.to_string();
        let mut out = match head.settings().map_err(error)? == self.settings {
            true => head.clone(),
            false => head.with_settings(&self.settings).map_err(error)?,
        };
        if head.marks().map_err(error)? != self.marks {
            out = out.with_marks(&self.marks).map_err(error)?;
        }
        Ok(out)
    }

    /// About how many bytes it holds.
    pub fn size(&self) -> usize {
        let labels: usize = (self.marks.regions.iter())
            .map(|region| region.label.len())
            .sum();
        let others: usize = self.settings.others.iter().map(String::len).sum();
        let ground = self.ground.0.as_ref().map_or(0, |bytes| bytes.len());
        std::mem::size_of::<Take>()
            + ground
            + self.marks.regions.len() * std::mem::size_of::<wav::Region>()
            + self.marks.loops.len() * std::mem::size_of::<wav::Loop>()
            + labels
            + others
    }
}

/// A [`Take`] as a working copy keeps it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    /// `(start, frames, label)`.
    regions: Vec<(u32, u32, String)>,
    /// `(start, end, play, fraction, plays)`, `play` as `smpl` stores it.
    loops: Vec<(u32, u32, u32, u32, u32)>,
    /// The `npno` chunk's lines.
    settings: String,
}

impl From<Take> for Kept {
    fn from(take: Take) -> Kept {
        let regions = take.marks.regions.into_iter();
        let loops = take.marks.loops.iter().map(|found| {
            let play = match found.play {
                wav::Play::Forward => 0,
                wav::Play::Alternating => 1,
                wav::Play::Backward => 2,
                wav::Play::Other(play) => play,
            };
            (found.start, found.end, play, found.fraction, found.plays)
        });
        Kept {
            regions: regions.map(|r| (r.start, r.frames, r.label)).collect(),
            loops: loops.collect(),
            settings: take.settings.lines(),
        }
    }
}

impl TryFrom<Kept> for Take {
    type Error = String;

    fn try_from(kept: Kept) -> Result<Take, String> {
        let settings = wav::Settings::parse(&kept.settings).map_err(|e| e.to_string())?;
        let regions = kept.regions.into_iter();
        let loops = kept
            .loops
            .into_iter()
            .map(|(start, end, play, fraction, plays)| {
                let play = match play {
                    0 => wav::Play::Forward,
                    1 => wav::Play::Alternating,
                    2 => wav::Play::Backward,
                    play => wav::Play::Other(play),
                };
                wav::Loop {
                    start,
                    end,
                    play,
                    fraction,
                    plays,
                }
            });
        Ok(Take::new(
            wav::Marks {
                regions: (regions.map(|(start, frames, label)| wav::Region {
                    start,
                    frames,
                    label,
                }))
                .collect(),
                loops: loops.collect(),
            },
            settings,
        ))
    }
}
