//! A piano project's recordings laid end to end as one take, held in memory only, and its
//! marks split back into each recording's own.

use std::ops::Range;

use drawbar_format::wav::{self, Audio, Encoding, Loop, Marks, Region};

use drawbar_format::take::folder::{self, Listed};

use super::take::Marked;

/// The order the long view shows `recordings` in, each its marks and its length in
/// frames, and `names` their names: each recording whole, once, so an edit can reach
/// every frame it holds, in the order [`folder::order`] gives a set's WAVs.
pub fn order(recordings: &[(&Marked, u32)], names: &[&str]) -> Vec<(usize, Range<u32>)> {
    let named = names.len() == recordings.len();
    let listed: Vec<Listed> = (recordings.iter().enumerate())
        .map(|(file, (marked, _))| Listed {
            name: if named { names[file] } else { "" },
            first: (marked.order().into_iter())
                .filter(|hit| marked.extent(*hit).is_some())
                .min_by_key(|(note, layer)| (*note, folder::loudness(*layer))),
        })
        .collect();
    (folder::order(&listed).into_iter())
        .map(|file| (file, 0..recordings[file].1))
        .collect()
}

/// Why recordings of different rates or channel counts cannot be one set, naming the
/// first that differs from the first: each its name, rate and channels.
pub fn mixed(formats: &[(&str, u32, u16)]) -> Option<String> {
    let (first, rate, channels) = formats.first()?;
    let (other, at, with) = formats
        .iter()
        .find(|(_, r, c)| (r, c) != (rate, channels))?;
    let said = |channels: u16| match channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        n => format!("{n} channels"),
    };
    Some(format!(
        "{other} is {at} Hz {}, but {first} is {rate} Hz {}; a set needs one rate and \
         channel count.",
        said(*with),
        said(*channels)
    ))
}

/// One stretch of one recording, as the joined take shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The recording, by its place in the project.
    pub file: usize,
    /// Its frames in the recording.
    pub frames: Range<u32>,
    /// The frame of the joined take it starts at.
    pub at: u32,
}

impl Piece {
    /// The joined take's frames this piece fills.
    pub fn joined(&self) -> Range<u32> {
        self.at..self.at + (self.frames.end - self.frames.start)
    }
}

/// The recordings' pieces laid end to end, `gap` frames of silence after each.
#[derive(Clone, Debug, PartialEq)]
pub struct Joined {
    pub audio: Audio,
    pub marks: Marks,
    pub pieces: Vec<Piece>,
}

/// Lay out `order`, each a recording and a stretch of its frames, one after another with
/// `gap` frames of silence after each. A region or loop of a recording is carried over
/// where it lies wholly inside one of its pieces; one a piece only partly holds is left
/// out of the joined take, but [`split`] keeps it in the recording.
///
/// Refused where the recordings differ in rate or channels, naming the first that does,
/// or a stretch runs past its recording's end.
pub fn join(
    recordings: &[(&Audio, &Marks)],
    order: &[(usize, Range<u32>)],
    gap: u32,
) -> Result<Joined, String> {
    let Some(&(first, _)) = order.first() else {
        return Err("there is nothing to show".to_string());
    };
    let shape = |file: usize| -> Result<(&Audio, &Marks), String> {
        recordings
            .get(file)
            .copied()
            .ok_or_else(|| format!("recording {} is not in the project", file + 1))
    };
    let (lead, _) = shape(first)?;
    let (rate, channels) = (lead.rate, lead.channels);
    let width = usize::from(channels.max(1));
    let mut samples = Vec::new();
    let mut marks = Marks::default();
    let mut pieces = Vec::with_capacity(order.len());
    for (file, frames) in order {
        let (audio, held) = shape(*file)?;
        if (audio.rate, audio.channels) != (rate, channels) {
            return Err(format!(
                "recording {} is {} Hz with {} channels, but recording {} is {} Hz with {}",
                file + 1,
                audio.rate,
                audio.channels,
                first + 1,
                rate,
                channels
            ));
        }
        let length = u32::try_from(audio.frames()).unwrap_or(u32::MAX);
        if frames.start > frames.end || frames.end > length {
            return Err(format!(
                "recording {} has {length} frames, so frames {}..{} are not in it",
                file + 1,
                frames.start,
                frames.end
            ));
        }
        let at = u32::try_from(samples.len() / width)
            .map_err(|_| "the recordings are longer than one take can mark".to_string())?;
        let piece = Piece {
            file: *file,
            frames: frames.clone(),
            at,
        };
        let from = frames.start as usize * width;
        samples.extend_from_slice(&audio.samples[from..frames.end as usize * width]);
        samples.resize(samples.len() + gap as usize * width, 0.0);
        let moved = |frame: u32| frame - frames.start + at;
        for region in held
            .regions
            .iter()
            .filter(|r| within(frames, r.start, r.frames))
        {
            marks.regions.push(Region {
                start: moved(region.start),
                ..region.clone()
            });
        }
        for found in held.loops.iter().filter(|l| inside(frames, l)) {
            marks.loops.push(Loop {
                start: moved(found.start),
                end: moved(found.end),
                ..*found
            });
        }
        pieces.push(piece);
    }
    u32::try_from(samples.len() / width)
        .map_err(|_| "the recordings are longer than one take can mark".to_string())?;
    Ok(Joined {
        audio: Audio {
            rate,
            channels,
            samples,
        },
        marks,
        pieces,
    })
}

/// Whether a region of `frames` frames from `start` lies wholly inside `piece`.
fn within(piece: &Range<u32>, start: u32, frames: u32) -> bool {
    start >= piece.start && u64::from(start) + u64::from(frames) <= u64::from(piece.end)
}

fn inside(piece: &Range<u32>, found: &Loop) -> bool {
    found.start >= piece.start && found.end < piece.end
}

/// Each recording's marks once the joined take's are `edited`: what its pieces show
/// replaced by what `edited` marks in them, moved back to the recording's frames, and
/// whatever its pieces do not show kept as `before` holds it. `before` is each
/// recording's marks as [`join`] read them, in project order.
///
/// Refused where a region or loop starts in the gap between two pieces or runs past the
/// end of the piece it starts in, since it would mark audio of two recordings, or
/// silence that is in none.
/// `region` of the long view held to the one recording it is mostly over: a start in the
/// silence before a recording moves to that recording's first frame, and an end past a
/// recording's last frame comes back to it, as a note added at a recording's very start
/// reaches back into the silence. A region over no recording's frames is as it was, to be
/// refused.
fn trimmed(region: &Region, pieces: &[Piece]) -> Region {
    let span = u64::from(region.start)..u64::from(region.start) + u64::from(region.frames);
    let over = |piece: &&Piece| {
        let at = u64::from(piece.joined().start)..u64::from(piece.joined().end);
        span.end
            .min(at.end)
            .saturating_sub(span.start.max(at.start))
    };
    let Some(piece) = pieces.iter().filter(|p| over(p) > 0).max_by_key(over) else {
        return region.clone();
    };
    let at = piece.joined();
    let start = region.start.max(at.start);
    let end = (span.end.min(u64::from(at.end))) as u32;
    Region {
        start,
        frames: end.saturating_sub(start),
        ..region.clone()
    }
}

pub fn split(edited: &Marks, pieces: &[Piece], before: &[Marks]) -> Result<Vec<Marks>, String> {
    let mut out: Vec<Marks> = before
        .iter()
        .enumerate()
        .map(|(file, marks)| {
            let shown: Vec<&Range<u32>> = (pieces.iter())
                .filter(|piece| piece.file == file)
                .map(|piece| &piece.frames)
                .collect();
            Marks {
                regions: (marks.regions.iter())
                    .filter(|r| !shown.iter().any(|p| within(p, r.start, r.frames)))
                    .cloned()
                    .collect(),
                loops: (marks.loops.iter())
                    .filter(|l| !shown.iter().any(|p| inside(p, l)))
                    .cloned()
                    .collect(),
            }
        })
        .collect();
    let holding = |start: u32, last: u64, what: &str| -> Result<&Piece, String> {
        let piece = (pieces.iter())
            .find(|piece| piece.joined().contains(&start))
            .ok_or_else(|| format!("{what} starts between two recordings"))?;
        match last < u64::from(piece.joined().end) {
            true => Ok(piece),
            false => Err(format!("{what} runs past the end of its recording")),
        }
    };
    for region in &edited.regions {
        let region = &trimmed(region, pieces);
        let last = (u64::from(region.start) + u64::from(region.frames)).saturating_sub(1);
        let what = format!("region {}", region.label);
        let piece = holding(region.start, last, &what)?;
        let marks = out
            .get_mut(piece.file)
            .ok_or_else(|| format!("recording {} is not in the project", piece.file + 1))?;
        marks.regions.push(Region {
            start: region.start - piece.at + piece.frames.start,
            ..region.clone()
        });
    }
    for found in &edited.loops {
        let piece = holding(found.start, u64::from(found.end), "a loop")?;
        let back = |frame: u32| frame - piece.at + piece.frames.start;
        let marks = out
            .get_mut(piece.file)
            .ok_or_else(|| format!("recording {} is not in the project", piece.file + 1))?;
        marks.loops.push(Loop {
            start: back(found.start),
            end: back(found.end),
            ..*found
        });
    }
    for marks in &mut out {
        marks.regions.sort_by_key(|r| r.start);
        marks.loops.sort_by_key(|l| l.start);
    }
    Ok(out)
}

/// A piano project's recordings as the long view opens them: the joined take as the bytes
/// of a WAV, which only the take editor reads and nothing writes to a file, and where its
/// pieces came from.
pub struct Long {
    pub bytes: Vec<u8>,
    pub pieces: Vec<Piece>,
    /// Each recording's marks as read, which [`back`] measures an edit against.
    pub marks: Vec<Marks>,
}

/// The frames of silence after each piece of the long view, at `rate`: a quarter second.
pub fn gap(rate: u32) -> u32 {
    rate / 4
}

/// `recordings`, each a WAV's bytes, joined in `shown`, the order a project keeps, or
/// where it keeps none in [`order`], each whole, with a gap of a quarter second, as a
/// 32-bit float WAV so no recording's samples are rounded.
///
/// Refused, naming the recording, where one does not read or the recordings differ in
/// rate or channels. `names` are the recordings' names, which [`order`] reads.
pub fn open(
    recordings: &[&[u8]],
    names: &[&str],
    shown: &[(usize, Range<u32>)],
) -> Result<Long, String> {
    let mut audio = Vec::with_capacity(recordings.len());
    let mut marks = Vec::with_capacity(recordings.len());
    for (at, bytes) in recordings.iter().enumerate() {
        let read =
            |e: drawbar_format::error::Error| format!("recording {} did not read: {e}", at + 1);
        audio.push(wav::read(bytes).map_err(read)?);
        marks.push(wav::read_marks(bytes).map_err(read)?);
    }
    let marked: Vec<Marked> = marks.iter().map(Marked::from_marks).collect();
    let mut sized = Vec::with_capacity(recordings.len());
    for (at, (marked, audio)) in marked.iter().zip(&audio).enumerate() {
        let frames = u32::try_from(audio.frames())
            .map_err(|_| format!("recording {} is longer than a cue can mark", at + 1))?;
        sized.push((marked, frames));
    }
    let formats: Vec<(&str, u32, u16)> = (audio.iter().enumerate())
        .map(|(at, audio)| {
            (
                names.get(at).copied().unwrap_or("?"),
                audio.rate,
                audio.channels,
            )
        })
        .collect();
    if let Some(why) = mixed(&formats) {
        return Err(why);
    }
    let rate = audio.first().map_or(0, |audio| audio.rate);
    let shown = match shown {
        [] => order(&sized, names),
        kept => kept.to_vec(),
    };
    let held: Vec<(&Audio, &Marks)> = audio.iter().zip(&marks).collect();
    let joined = join(&held, &shown, gap(rate))?;
    let written = wav::write(&joined.audio, Encoding::Float { bits: 32 })
        .and_then(|bytes| wav::with_marks(&bytes, &joined.marks))
        .map_err(|e| e.to_string())?;
    Ok(Long {
        bytes: written,
        pieces: joined.pieces,
        marks,
    })
}

/// What the long view's `edited` bytes make of the recordings whose marks were
/// `before`: every recording's marks now, and the bytes of each whose marks changed,
/// by its place, with only its marks rewritten. `bytes_of` is asked only for those, so
/// a set of hundreds is not read whole for one moved cut. Every recording's audio and
/// other chunks stay as they are.
#[allow(clippy::type_complexity)]
pub fn back(
    edited: &[u8],
    pieces: &[Piece],
    before: &[Marks],
    mut bytes_of: impl FnMut(usize) -> Result<Vec<u8>, String>,
) -> Result<(Vec<Marks>, Vec<(usize, Vec<u8>)>), String> {
    let error = |e: drawbar_format::error::Error| e.to_string();
    let now = wav::read_marks(edited).map_err(error)?;
    let after = split(&now, pieces, before)?;
    let mut written = Vec::new();
    for (at, (before, after)) in before.iter().zip(&after).enumerate() {
        if before != after {
            let bytes = bytes_of(at)?;
            written.push((at, wav::with_marks(&bytes, after).map_err(error)?));
        }
    }
    Ok((after, written))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono recording at 1000 Hz of `frames` frames, each sample its frame number.
    fn counting(frames: u32, from: f32) -> Audio {
        Audio {
            rate: 1000,
            channels: 1,
            samples: (0..frames).map(|i| from + i as f32).collect(),
        }
    }

    fn region(start: u32, frames: u32, label: &str) -> Region {
        Region {
            start,
            frames,
            label: label.to_string(),
        }
    }

    fn two() -> (Vec<Audio>, Vec<Marks>) {
        let audio = vec![counting(100, 0.0), counting(80, 1000.0)];
        let marks = vec![
            Marks {
                regions: vec![region(10, 40, "060-b0-v00"), region(60, 20, "060-b2-v00")],
                loops: vec![Loop::forward(20, 40)],
            },
            Marks {
                regions: vec![region(5, 30, "060-b0-v50"), region(70, 5, "outside")],
                loops: Vec::new(),
            },
        ];
        (audio, marks)
    }

    fn joined(audio: &[Audio], marks: &[Marks], order: &[(usize, Range<u32>)]) -> Joined {
        let held: Vec<(&Audio, &Marks)> = audio.iter().zip(marks).collect();
        join(&held, order, 10).expect("joins")
    }

    #[test]
    fn pieces_are_laid_end_to_end_with_a_gap_and_their_marks_moved() {
        let (audio, marks) = two();
        let take = joined(&audio, &marks, &[(1, 0..50), (0, 0..100)]);
        assert_eq!(take.audio.frames(), 50 + 10 + 100 + 10);
        assert_eq!(
            take.audio.samples[0], 1000.0,
            "the second recording comes first"
        );
        assert_eq!(take.audio.samples[55], 0.0, "silence between pieces");
        assert_eq!(take.audio.samples[60 + 7], 7.0);
        assert_eq!(take.pieces[1].at, 60);
        let starts: Vec<(u32, &str)> = (take.marks.regions.iter())
            .map(|r| (r.start, r.label.as_str()))
            .collect();
        assert_eq!(
            starts,
            [(5, "060-b0-v50"), (70, "060-b0-v00"), (120, "060-b2-v00")],
            "a region its piece does not hold is not shown"
        );
        assert_eq!(take.marks.loops, [Loop::forward(80, 100)]);
    }

    #[test]
    fn unedited_marks_split_back_to_what_each_recording_held() {
        let (audio, marks) = two();
        for order in [
            vec![(1, 0..50), (0, 0..100)],
            vec![(0, 5..90), (1, 0..80)],
            vec![(0, 0..55), (0, 55..100), (1, 0..40)],
        ] {
            let take = joined(&audio, &marks, &order);
            let back = split(&take.marks, &take.pieces, &marks).expect("splits");
            assert_eq!(back, marks, "{order:?}");
        }
    }

    #[test]
    fn a_moved_cut_lands_in_its_own_recording() {
        let (audio, marks) = two();
        let take = joined(&audio, &marks, &[(1, 0..50), (0, 0..100)]);
        let mut edited = take.marks.clone();
        edited.regions[1].frames = 45;
        edited.loops[0].end = 101;
        let back = split(&edited, &take.pieces, &marks).expect("splits");
        assert_eq!(back[0].regions[0], region(10, 45, "060-b0-v00"));
        assert_eq!(back[0].loops, [Loop::forward(20, 41)]);
        assert_eq!(back[1], marks[1], "the other recording is unchanged");
    }

    /// ⚠️ A region reaching into the silence between two recordings is held to the one
    /// it is mostly over, as a note added at a recording's very start reaches back before
    /// it; only a region over no recording's frames is refused.
    #[test]
    fn a_region_into_the_gap_is_held_to_its_recording_and_one_in_it_is_refused() {
        let (audio, marks) = two();
        let take = joined(&audio, &marks, &[(1, 0..50), (0, 0..100)]);
        let (first, second) = (take.pieces[0].joined(), take.pieces[1].joined());
        let label = take.marks.regions[0].label.clone();
        let mut edited = take.marks.clone();
        edited.regions[0].frames = second.start - edited.regions[0].start + 5;
        let back = split(&edited, &take.pieces, &marks).expect("held to its recording");
        let held = (back[1].regions.iter()).find(|r| r.label == label).unwrap();
        assert_eq!(
            held.start + held.frames,
            50,
            "ends at its recording's last frame"
        );

        let mut edited = take.marks.clone();
        edited.regions[0] = region(second.start - 3, 20, "060-b0-v50");
        let back = split(&edited, &take.pieces, &marks).expect("held to its recording");
        let held = (back[0].regions.iter())
            .find(|r| r.label == "060-b0-v50")
            .unwrap();
        assert_eq!(
            (held.start, held.frames),
            (0, 17),
            "starts at its recording's first frame"
        );

        let mut edited = take.marks.clone();
        edited.regions[0] = region(first.end + 1, 2, "060-b0-v50");
        let why = split(&edited, &take.pieces, &marks).unwrap_err();
        assert!(why.contains("between two recordings"), "{why}");
    }

    #[test]
    fn recordings_of_another_rate_or_width_are_refused() {
        let (mut audio, marks) = two();
        audio[1].rate = 48_000;
        let held: Vec<(&Audio, &Marks)> = audio.iter().zip(&marks).collect();
        let why = join(&held, &[(0, 0..10), (1, 0..10)], 0).unwrap_err();
        assert!(why.contains("recording 2 is 48000 Hz"), "{why}");
        let why = join(&held, &[(0, 0..101)], 0).unwrap_err();
        assert!(why.contains("not in it"), "{why}");
        assert!(join(&held, &[], 0).is_err());
    }

    fn marked(regions: &[(u32, u32, &str)]) -> Marked {
        Marked::from_marks(&Marks {
            regions: (regions.iter())
                .map(|(start, frames, label)| region(*start, *frames, label))
                .collect(),
            loops: Vec::new(),
        })
    }

    /// ⚠️ Every recording is shown whole, once, so an edit reaches every frame of it: a
    /// take's hits stay together, the take placed by its lowest note's loudest hit.
    #[test]
    fn each_recording_is_shown_whole_by_its_lowest_note_and_unmarked_files_go_last() {
        // A take of two strikes, then two one-note files, then one nothing marks.
        let take = marked(&[
            (100, 50, "062-b0-v00"),
            (150, 20, "062-b2-v00"),
            (300, 50, "060-b0-v50"),
        ]);
        let soft = marked(&[(10, 40, "060-b0-v90")]);
        let loud = marked(&[(10, 40, "060-b0-v00")]);
        let none = marked(&[]);
        let recordings = [(&take, 400), (&soft, 60), (&loud, 60), (&none, 70)];
        let shown = order(&recordings, &[]);
        assert_eq!(
            shown,
            [(2, 0..60), (0, 0..400), (1, 0..60), (3, 0..70)],
            "the loud C4, the take (its C4 at v50, its D4 with it), the soft C4, then the \
             unmarked one; each whole"
        );
    }

    /// ⚠️ A recording no hit was found in still sits where its name puts it, when the set
    /// is named in sequence: by the note it names, or after the one numbered before it.
    #[test]
    fn a_recording_with_no_hit_sits_where_its_name_puts_it() {
        let c3 = marked(&[(10, 40, "048-b0-v00")]);
        let none = marked(&[]);
        let e3 = marked(&[(10, 40, "052-b0-v00")]);
        let recordings = [(&e3, 60), (&none, 70), (&c3, 60)];
        let numbered = |names: &[&str]| -> Vec<usize> {
            (order(&recordings, names).into_iter())
                .map(|(file, _)| file)
                .collect()
        };
        assert_eq!(
            numbered(&["Grand-E3.wav", "Grand-D3.wav", "Grand-C3.wav"]),
            [2, 1, 0],
            "C3, the unmarked D3, then E3"
        );
        assert_eq!(
            numbered(&["Grand-03.wav", "Grand-02.wav", "Grand-01.wav"]),
            [2, 1, 0],
            "after 01, the one numbered before it"
        );
        assert_eq!(
            numbered(&[
                "Organ_070_rr1.wav",
                "Organ_067_rr1.wav",
                "Organ_064_rr1.wav"
            ]),
            [2, 1, 0],
            "the number that changes, not a round robin's _rr1 at the end"
        );
        assert_eq!(
            numbered(&["Grand-03.wav", "Grand-00.wav", "Grand-01.wav"]),
            [1, 2, 0],
            "first, where none is numbered before it"
        );
        assert_eq!(
            numbered(&["Grand-E3.wav", "Grand-02.wav", "Grand-C3.wav"]),
            [2, 0, 1],
            "names that mix notes and numbers are not trusted: it goes last"
        );
        assert_eq!(numbered(&[]), [2, 0, 1], "no names: last");
    }

    #[test]
    fn a_set_of_mixed_rates_or_channels_is_refused_by_name() {
        assert_eq!(
            mixed(&[("Grand-01.wav", 48_000, 1), ("Grand-02.wav", 44_100, 2)]).as_deref(),
            Some(
                "Grand-02.wav is 44100 Hz stereo, but Grand-01.wav is 48000 Hz mono; a set \
                 needs one rate and channel count."
            )
        );
        assert_eq!(mixed(&[("a.wav", 44_100, 2), ("b.wav", 44_100, 2)]), None);
    }

    /// ⚠️ An edit may reach any frame a recording holds: a release dragged to its last
    /// frame lands in it, where a view of each hit with a margin refused it.
    #[test]
    fn an_edit_reaches_the_last_frame_of_its_recording() {
        let (audio, marks) = two();
        let held: Vec<Marked> = marks.iter().map(Marked::from_marks).collect();
        let recordings: Vec<(&Marked, u32)> = (held.iter())
            .zip(&audio)
            .map(|(m, a)| (m, a.frames() as u32))
            .collect();
        let shown = order(&recordings, &[]);
        let take = joined(&audio, &marks, &shown);
        let piece = take.pieces.iter().find(|p| p.file == 0).expect("shown");
        let length = audio[0].frames() as u32;
        assert_eq!(piece.frames, 0..length, "the whole recording");
        let mut edited = take.marks.clone();
        let label = marks[0].regions[0].label.clone();
        let region = (edited.regions.iter_mut())
            .find(|r| r.label == label && r.start >= piece.at && r.start < piece.joined().end)
            .expect("its region");
        region.frames = piece.joined().end - region.start;
        let back = split(&edited, &take.pieces, &marks).expect("lands in its recording");
        let moved = &back[0].regions[0];
        assert_eq!(moved.start + moved.frames, length, "to its last frame");
    }

    #[test]
    fn ordered_pieces_join_and_split_back_unchanged() {
        let (audio, marks) = two();
        let held: Vec<Marked> = marks.iter().map(Marked::from_marks).collect();
        let recordings: Vec<(&Marked, u32)> = (held.iter())
            .zip(&audio)
            .map(|(m, a)| (m, a.frames() as u32))
            .collect();
        let shown = order(&recordings, &[]);
        let take = joined(&audio, &marks, &shown);
        let back = split(&take.marks, &take.pieces, &marks).expect("splits");
        assert_eq!(back, marks);
    }

    #[test]
    fn stereo_frames_move_as_frames() {
        let audio = vec![Audio {
            rate: 1000,
            channels: 2,
            samples: (0..40).map(|i| i as f32).collect(),
        }];
        let marks = vec![Marks::default()];
        let take = joined(&audio, &marks, &[(0, 10..20), (0, 0..5)]);
        assert_eq!(take.audio.frames(), 10 + 10 + 5 + 10);
        assert_eq!(&take.audio.samples[..2], &[20.0, 21.0]);
        assert_eq!(&take.audio.samples[40..42], &[0.0, 1.0]);
    }

    /// A recording as a 16-bit WAV's bytes, its samples small steps so none clips.
    fn file(audio: &Audio, marks: &Marks) -> Vec<u8> {
        let quiet = Audio {
            samples: audio.samples.iter().map(|s| s / 4096.0).collect(),
            ..audio.clone()
        };
        let bytes = wav::write(&quiet, Encoding::Int { bits: 16 }).unwrap();
        wav::with_marks(&bytes, marks).unwrap()
    }

    #[test]
    fn a_long_view_opened_and_left_unedited_writes_back_nothing() {
        let (audio, marks) = two();
        let files: Vec<Vec<u8>> = audio.iter().zip(&marks).map(|(a, m)| file(a, m)).collect();
        let held: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
        let long = open(&held, &[], &[]).expect("opens");
        let read = wav::read(&long.bytes).unwrap();
        assert_eq!(read.rate, 1000);
        assert_eq!(long.pieces.len(), 2, "one piece per hit");
        let asked = std::cell::Cell::new(0);
        let fetch = |at: usize| {
            asked.set(asked.get() + 1);
            Ok(files[at].clone())
        };
        let (after, written) = back(&long.bytes, &long.pieces, &long.marks, fetch).unwrap();
        assert_eq!((after, written), (marks, vec![]));
        assert_eq!(asked.get(), 0, "no recording is read for an edit of none");
    }

    #[test]
    fn a_long_view_edit_rewrites_only_its_recording_s_marks() {
        let (audio, marks) = two();
        let files: Vec<Vec<u8>> = audio.iter().zip(&marks).map(|(a, m)| file(a, m)).collect();
        let held: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
        let long = open(&held, &[], &[]).expect("opens");
        let mut edited = wav::read_marks(&long.bytes).unwrap();
        let moved = (edited.regions.iter_mut())
            .find(|region| region.label == "060-b0-v50")
            .expect("shown");
        moved.start += 2;
        moved.frames -= 2;
        let bytes = wav::with_marks(&long.bytes, &edited).unwrap();
        let fetch = |at: usize| Ok(files[at].clone());
        let (_, out) = back(&bytes, &long.pieces, &long.marks, fetch).expect("splits");
        assert_eq!(out.len(), 1, "only the second recording");
        let (at, second) = &out[0];
        assert_eq!(*at, 1);
        let now = wav::read_marks(second).unwrap();
        assert_eq!(now.regions[0], region(7, 28, "060-b0-v50"));
        assert_eq!(now.regions[1], marks[1].regions[1]);
        let layout = |bytes: &[u8]| wav::layout(bytes).unwrap();
        assert_eq!(
            second[layout(second).data],
            files[1][layout(&files[1]).data],
            "the audio is the recording's own"
        );
    }

    #[test]
    fn a_kept_order_is_shown_as_it_was_kept() {
        let (audio, marks) = two();
        let files: Vec<Vec<u8>> = audio.iter().zip(&marks).map(|(a, m)| file(a, m)).collect();
        let held: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
        let long = open(&held, &[], &[(1, 0..80), (0, 0..100)]).expect("opens");
        let at: Vec<(usize, Range<u32>)> = (long.pieces.iter())
            .map(|piece| (piece.file, piece.frames.clone()))
            .collect();
        assert_eq!(at, vec![(1, 0..80), (0, 0..100)]);
    }

    #[test]
    fn a_recording_that_does_not_read_is_named() {
        let (audio, marks) = two();
        let good = file(&audio[0], &marks[0]);
        let why = open(&[&good, b"RIFF nonsense"], &[], &[])
            .err()
            .expect("refused");
        assert!(why.starts_with("recording 2 did not read"), "{why}");
    }
}
