use super::*;

#[test]
fn a_wav_too_large_for_the_browser_says_its_size_and_where_to_open_it() {
    assert_eq!(too_large(WEB_MOST_BYTES, WEB_MOST_BYTES), None);
    assert_eq!(too_large(104 * MB + MB / 2, WEB_MOST_BYTES), None);
    assert_eq!(
        too_large(138_193_000, WEB_MOST_BYTES).as_deref(),
        Some(
            "131 MB: too large for the browser, which opens WAVs of up to 120 MB; open it in the \
             desktop app"
        )
    );
    let just = too_large(120 * MB + MB / 2, WEB_MOST_BYTES).unwrap();
    assert!(just.starts_with("120.5 MB:"), "{just}");
}

fn mono(samples: &[i16]) -> Vec<u8> {
    wav::mono_pcm16(samples, 44_100).unwrap()
}

/// A mono WAV of `encoding` holding `samples`, given on that encoding's own scale
/// (integers for PCM, -1.0..1.0 for float).
fn mono_as(encoding: Encoding, samples: &[f64]) -> Vec<u8> {
    let full = match encoding {
        Encoding::Int { bits } => (1i64 << (bits - 1)) as f64,
        Encoding::Float { .. } => 1.0,
    };
    let audio = Audio {
        rate: 44_100,
        channels: 1,
        samples: samples.iter().map(|s| (s / full) as f32).collect(),
    };
    wav::write(&audio, encoding).unwrap()
}

/// Every integer sample of a PCM WAV, on its own scale.
fn ints_of(bytes: &[u8]) -> Vec<i32> {
    let layout = wav::layout(bytes).unwrap();
    let Encoding::Int { bits } = layout.format.encoding else {
        panic!("not PCM");
    };
    wav::int_samples(bytes, layout.data, bits)
        .unwrap()
        .collect()
}

fn gained(bytes: &[u8], db: &str) -> Result<Vec<u8>, String> {
    apply(bytes, bytes, &[(GAIN.to_string(), db.to_string())]).map(|(out, _)| out)
}

/// Samples clipped scaling `bytes` by `db`.
fn clipped_samples(bytes: &[u8], db: f64) -> usize {
    let layout = wav::layout(bytes).unwrap();
    let mut data = bytes[layout.data].to_vec();
    wav::scale(&mut data, layout.format.encoding, factor(db).unwrap()).unwrap()
}

/// A library holding `bytes` as a saved WAV, and its id.
fn library(bytes: &[u8]) -> (crate::workspace::Workspace, u64) {
    let mut log = crate::log::Log::default();
    let mut workspace = crate::workspace::Workspace::new(crate::testing::context());
    let origin = crate::workspace::Origin::Fresh;
    let id = workspace.ingest("hit.wav".into(), origin, bytes.to_vec(), &mut log);
    (workspace, id)
}

/// The document's state on `bytes`, as it opens on them.
fn opened(bytes: &[u8]) -> State {
    let (workspace, id) = library(bytes);
    State::new(workspace.get(id).unwrap(), None)
}

/// Put `bytes` in the working copy of `id`, unsaved.
fn edited(workspace: &mut crate::workspace::Workspace, id: u64, bytes: Vec<u8>) {
    workspace.replace_bytes(
        id,
        bytes,
        crate::workspace::Cause::User,
        &mut crate::log::Log::default(),
    );
    assert!(workspace.get(id).unwrap().is_unsaved());
}

/// A 16-bit take of decaying 440 Hz notes, one every 2 s from 0.5 s, peaking at each
/// of `peaks` (of full scale) in turn.
fn take(peaks: &[f64]) -> Vec<u8> {
    let rate = 44_100.0;
    let mut samples = vec![0.0; (rate * (0.5 + 2.0 * peaks.len() as f64)) as usize];
    for (k, peak) in peaks.iter().enumerate() {
        let from = (rate * (0.5 + 2.0 * k as f64)) as usize;
        for (i, sample) in samples[from..from + rate as usize].iter_mut().enumerate() {
            let t = i as f64 / rate;
            *sample = peak * (std::f64::consts::TAU * 440.0 * t).sin() * (-t / 0.3).exp();
        }
    }
    let samples: Vec<f64> = samples.iter().map(|s| (s * 32_767.0).round()).collect();
    mono_as(Encoding::Int { bits: 16 }, &samples)
}

#[test]
fn six_db_doubles_a_quiet_sample() {
    let out = gained(&mono(&[1000, -1000, 0]), "6").unwrap();
    let samples = wav::read_pcm16(&out).unwrap().samples;
    // 10^(6/20) = 1.995, so 1000 becomes 1995.
    assert_eq!(samples, [1995, -1995, 0]);
}

#[test]
fn a_gain_clips_at_the_range_of_16_bits() {
    let bytes = mono(&[20_000, -20_000, 100, i16::MIN]);
    assert_eq!(
        wav::read_pcm16(&gained(&bytes, "6.0").unwrap())
            .unwrap()
            .samples,
        [i16::MAX, i16::MIN, 200, i16::MIN]
    );
    assert_eq!(clipped_samples(&bytes, 6.0), 3);
}

#[test]
fn a_second_gain_replaces_the_first_instead_of_stacking_on_it() {
    let bytes = mono(&[1000, 20_000]);
    let twelve = gained(&bytes, "12").unwrap();
    let sets = [
        (GAIN.to_string(), "10".to_string()),
        (GAIN.to_string(), "12".to_string()),
    ];
    let (out, db) = apply(&bytes, &bytes, &sets).unwrap();
    assert_eq!(db, Some(12.0));
    assert!(out == twelve, "10 then 12 dB is 12 dB in all");
    let (back, _) = apply(&bytes, &bytes, &[(GAIN.to_string(), "0".to_string())]).unwrap();
    assert!(
        back == bytes,
        "0 dB is the original, clipping and all undone"
    );
}

#[test]
fn a_gain_changes_only_the_samples_of_the_data_chunk() {
    let mut bytes = mono(&[1000, 2000]);
    let list: &[u8] = b"LIST\x04\x00\x00\x00abcd";
    bytes.splice(36..36, list.iter().copied());
    let size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) + list.len() as u32;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    let data = wav::layout(&bytes).unwrap().data;

    let out = gained(&bytes, "-6").unwrap();
    assert_eq!(out.len(), bytes.len());
    let changed: Vec<usize> = (0..bytes.len())
        .filter(|at| out[*at] != bytes[*at])
        .collect();
    assert!(!changed.is_empty());
    assert!(
        changed.iter().all(|at| data.contains(at)),
        "bytes outside {data:?} changed: {changed:?}"
    );
}

#[test]
fn a_gain_the_control_does_not_offer_is_refused() {
    let bytes = mono(&[1000]);
    assert!(gained(&bytes, "25").unwrap_err().contains("runs from"));
    assert!(gained(&bytes, "NaN").is_err());
    assert!(gained(&bytes, "loud").unwrap_err().contains("not a number"));
    let other = apply(&bytes, &bytes, &[("name".to_string(), "x".to_string())]);
    assert!(other.unwrap_err().contains("its cuts"));
}

#[test]
fn a_wav_that_does_not_read_takes_no_gain() {
    let mut bytes = mono(&[1000]);
    bytes[34] = 12;
    assert!(gained(&bytes, "6").unwrap_err().contains("12-bit"));
}

#[test]
fn a_gain_keeps_a_24_bit_file_24_bit_and_clips_at_its_own_range() {
    let top = 8_388_607;
    let bytes = mono_as(
        Encoding::Int { bits: 24 },
        &[1000.0, -1000.0, 5_000_000.0, -8_388_608.0, 1.0],
    );
    let out = gained(&bytes, "6").unwrap();
    assert_eq!(out.len(), bytes.len());
    assert_eq!(
        wav::layout(&out).unwrap().format.encoding,
        Encoding::Int { bits: 24 }
    );
    // 10^(6/20) = 1.995: below 16 bits' step the low sample still keeps its own
    // value, 1 becoming 2, where rounding to 16 bits would have made it 0.
    assert_eq!(ints_of(&out), [1995, -1995, top, -8_388_608, 2]);
    assert_eq!(clipped_samples(&bytes, 6.0), 2);
}

#[test]
fn a_gain_scales_every_integer_width_in_its_own_encoding() {
    for bits in [8, 16, 24, 32] {
        let encoding = Encoding::Int { bits };
        let bytes = mono_as(encoding, &[-50.0, 0.0, 50.0]);
        let out = gained(&bytes, "6").unwrap();
        assert_eq!(wav::layout(&out).unwrap().format.encoding, encoding);
        assert_eq!(ints_of(&out), [-100, 0, 100], "{bits}-bit");
        assert_eq!(clipped_samples(&bytes, 6.0), 0, "{bits}-bit");
    }
}

#[test]
fn a_gain_on_a_float_file_stays_float_and_clips_nothing() {
    for bits in [32, 64] {
        let encoding = Encoding::Float { bits };
        let bytes = mono_as(encoding, &[0.25, -0.75, 0.0]);
        let out = gained(&bytes, "6").unwrap();
        assert_eq!(wav::layout(&out).unwrap().format.encoding, encoding);
        let samples = wav::read(&out).unwrap().samples;
        let factor = 10f32.powf(0.3);
        for (got, was) in samples.iter().zip([0.25f32, -0.75, 0.0]) {
            assert!((got - was * factor).abs() < 1e-6, "{bits}: {got} vs {was}");
        }
        // -0.75 at +6 dB is past full scale: float keeps it.
        assert!(samples[1] < -1.0);
        assert_eq!(clipped_samples(&bytes, 6.0), 0);
        assert_eq!(opened(&bytes).clipping(24.0), Ok(None));
    }
}

#[test]
fn a_24_bit_and_a_float_file_read_as_float_for_the_waveform_and_player() {
    for encoding in [Encoding::Int { bits: 24 }, Encoding::Float { bits: 32 }] {
        let full = match encoding {
            Encoding::Int { .. } => 8_388_608.0,
            Encoding::Float { .. } => 1.0,
        };
        let bytes = mono_as(encoding, &[0.5 * full, -0.25 * full]);
        let state = opened(&bytes);
        assert_eq!(state.audio().unwrap().samples, [0.5, -0.25], "{encoding:?}");
    }
}

#[test]
fn the_clipping_a_gain_would_cause_is_counted_in_strikes() {
    let state = opened(&take(&[0.9, 0.3, 0.05]));
    assert_eq!(state.notes.peaks.len(), 3);
    assert_eq!(state.clipping(0.0), Ok(None));
    assert_eq!(state.clipping(-12.0), Ok(None));
    // 0.9 x 1.995 is past full scale; 0.3 x 3.98 is too; 0.05 x 15.85 is not.
    assert_eq!(state.clipping(6.0), Ok(Some("1 of 3 hits clips".into())));
    assert_eq!(state.clipping(12.0), Ok(Some("2 of 3 hits clip".into())));
    assert_eq!(state.clipping(24.0), Ok(Some("2 of 3 hits clip".into())));
    assert!(state.clipping(25.0).is_err());
}

#[test]
fn a_note_clips_exactly_where_one_of_its_samples_does() {
    let bytes = take(&[0.9, 0.3, 0.05]);
    let state = opened(&bytes);
    let layout = wav::layout(&bytes).unwrap();
    let rate = 44_100;
    for tenths in (0..=240).step_by(5) {
        let db = f64::from(tenths) / 10.0;
        // Each note on its own, at 0.5 + 2k s.
        let mut clipped = 0;
        for k in 0..3 {
            let from = layout.data.start + 2 * (rate / 2 + 2 * rate * k);
            let mut note = bytes[from..from + 2 * rate].to_vec();
            let encoding = layout.format.encoding;
            clipped +=
                usize::from(wav::scale(&mut note, encoding, factor(db).unwrap()).unwrap() > 0);
        }
        assert_eq!(state.notes.clipped(factor(db).unwrap()), clipped, "{db} dB");
    }
}

#[test]
fn a_wav_closed_with_an_unsaved_gain_opens_on_that_gain() {
    let saved = take(&[0.9, 0.3, 0.05]);
    let (mut workspace, id) = library(&saved);
    for db in ["4.0", "-7.5", "12.0"] {
        edited(&mut workspace, id, gained(&saved, db).unwrap());
        let state = State::new(workspace.get(id).unwrap(), None);
        assert_eq!(state.gain, db.parse::<f64>().unwrap(), "{db}");
        assert!(
            state.original() == &saved[..],
            "{db}: gains start from the saved file"
        );
        assert_eq!(
            state.clipping(state.gain),
            opened(&saved).clipping(state.gain),
            "{db}"
        );
    }
    let state = State::new(workspace.get(id).unwrap(), None);
    assert_eq!(state.clipping(12.0), Ok(Some("2 of 3 hits clip".into())));
}

/// A gain is found again whatever order the edits around it moved the file's chunks
/// into: a category set, then a gain, then a moved cut.
#[test]
fn an_unsaved_gain_among_other_edits_opens_on_that_gain() {
    let saved = marked_take(&[0.9, 0.3]);
    let (mut workspace, id) = library(&saved);
    let set = |path: &str, value: &str| [(path.to_string(), value.to_string())];
    let (kinded, _) = apply(&saved, &saved, &set(KIND, "upright")).unwrap();
    let (gained, _) = apply(&saved, &kinded, &set(GAIN, "3.0")).unwrap();
    let (moved, _) = apply(&saved, &gained, &[cut(hit::Cut::AttackEnd, 51_000)]).unwrap();
    edited(&mut workspace, id, moved);
    let state = State::new(workspace.get(id).unwrap(), None);
    assert_eq!(state.gain, 3.0);
    assert!(
        state.original() == &saved[..],
        "gains start from the saved file"
    );
}

#[test]
fn a_working_copy_that_is_no_gain_of_the_saved_file_is_its_own_original() {
    let saved = take(&[0.9, 0.3, 0.05]);
    let (mut workspace, id) = library(&saved);
    let other = take(&[0.5, 0.5, 0.5]);
    edited(&mut workspace, id, other.clone());
    let state = State::new(workspace.get(id).unwrap(), None);
    assert_eq!(state.gain, 0.0);
    assert!(state.original() == &other[..]);
}

#[test]
fn saving_a_gain_makes_the_saved_file_the_new_original() {
    let saved = take(&[0.9, 0.3, 0.05]);
    let (mut workspace, id) = library(&saved);
    let mut state = State::new(workspace.get(id).unwrap(), None);
    let (out, db) = apply(
        state.original(),
        state.original(),
        &[(GAIN.to_string(), "6.0".into())],
    )
    .unwrap();
    edited(&mut workspace, id, out.clone());
    state.made(workspace.get(id).unwrap().stamp, db.unwrap());
    state.follow(workspace.get(id).unwrap(), None);
    assert_eq!(state.gain, 6.0);

    workspace.mark_saved(id);
    state.follow(workspace.get(id).unwrap(), None);
    assert_eq!(state.gain, 0.0);
    assert!(state.original() == &out[..]);
}

/// A moved cut keeps the audio already read: only the marks are read again, and a
/// gain reads the audio anew.
#[test]
fn a_moved_cut_keeps_the_audio_read() {
    let saved = marked_take(&[0.5, 0.3]);
    let (mut workspace, id) = library(&saved);
    let mut state = State::new(workspace.get(id).unwrap(), None);
    let before = state.audio().unwrap().samples.as_ptr();
    let peak = |state: &State| {
        (state.audio().unwrap().samples.iter()).fold(0f32, |most, v| most.max(v.abs()))
    };
    let was = peak(&state);
    let (out, _) = apply(&saved, &saved, &[cut(hit::Cut::AttackEnd, 51_000)]).unwrap();
    edited(&mut workspace, id, out);
    state.made(workspace.get(id).unwrap().stamp, 0.0);
    state.follow(workspace.get(id).unwrap(), None);
    assert_eq!(
        state.audio().unwrap().samples.as_ptr(),
        before,
        "not decoded again"
    );
    let attack = state.read.marks.as_ref().unwrap().regions[0].frames;
    assert_eq!(attack, 51_000 - 22_050, "the marks are the new ones");

    let (out, db) = apply(&saved, &saved, &[(GAIN.to_string(), "3.0".into())]).unwrap();
    edited(&mut workspace, id, out);
    state.made(workspace.get(id).unwrap().stamp, db.unwrap());
    state.follow(workspace.get(id).unwrap(), None);
    let louder = 20.0 * (peak(&state) / was).log10();
    assert!((louder - 3.0).abs() < 0.1, "a gain reads anew: {louder} dB");
}

/// A save of moved cuts alone makes the saved file the original too, so the next
/// gain starts from it.
#[test]
fn saving_moved_cuts_makes_the_saved_file_the_new_original() {
    let saved = marked_take(&[0.9, 0.3]);
    let (mut workspace, id) = library(&saved);
    let mut state = State::new(workspace.get(id).unwrap(), None);
    let (out, _) = apply(&saved, &saved, &[cut(hit::Cut::AttackEnd, 51_000)]).unwrap();
    edited(&mut workspace, id, out.clone());
    state.follow(workspace.get(id).unwrap(), None);
    assert!(
        state.original() == &saved[..],
        "unsaved, the original stays"
    );

    workspace.mark_saved(id);
    state.follow(workspace.get(id).unwrap(), None);
    assert!(
        state.original() == &out[..],
        "saved, the saved file is the original"
    );
}

/// `take(peaks)` with an attack and release marked on its first note, and a loop.
fn marked_take(peaks: &[f64]) -> Vec<u8> {
    let region = |start: u32, frames: u32, label: &str| wav::Region {
        start,
        frames,
        label: label.into(),
    };
    let marks = wav::Marks {
        regions: vec![
            region(22_050, 30_000, "069-b0-v22"),
            region(52_050, 4000, "069-b2-v22"),
        ],
        loops: vec![wav::Loop::forward(40_000, 41_999)],
    };
    wav::with_marks(&take(peaks), &marks).unwrap()
}

/// In a session, Play hit and Loop wrap play the picked hit decaying as the session's row
/// says, in place of what the take states, and make it ready again when the row changes.
#[test]
fn a_sessions_decay_plays_in_place_of_what_the_take_states() {
    let unclean = wav::Settings {
        clean: Some(false),
        ..wav::Settings::default()
    };
    let bytes = wav::with_settings(&marked_take(&[0.5]), &unclean).unwrap();
    let mut state = opened(&bytes);
    state.pick_first();
    let decays = |state: &mut State| {
        state.prepare();
        state.audition.ready.as_ref().map(|(made, _)| made.4)
    };
    assert_eq!(decays(&mut state), Some(true), "the take states none");
    state.session_decays = Some(false);
    assert_eq!(decays(&mut state), Some(false), "as the session's row says");
}

fn cut(cut: hit::Cut, frame: u32) -> (String, String) {
    (cut_path("069-b0-v22", cut), frame.to_string())
}

#[test]
fn a_moved_cut_is_written_to_the_marks_and_changes_no_sample() {
    let bytes = marked_take(&[0.9, 0.3]);
    let sets = [
        cut(hit::Cut::AttackEnd, 51_000),
        cut(hit::Cut::LoopStart, 39_000),
    ];
    let (out, db) = apply(&bytes, &bytes, &sets).unwrap();
    assert_eq!(db, None);
    let marks = wav::read_marks(&out).unwrap();
    assert_eq!(marks.regions[0].frames, 51_000 - 22_050);
    assert_eq!((marks.loops[0].start, marks.loops[0].end), (39_000, 41_999));
    assert_eq!(
        marks.regions[1],
        wav::read_marks(&bytes).unwrap().regions[1]
    );
    let data = wav::layout(&bytes).unwrap().data;
    assert!(out[wav::layout(&out).unwrap().data] == bytes[data]);

    let past = apply(&bytes, &bytes, &[cut(hit::Cut::LoopEnd, 60_000)]);
    assert!(
        past.unwrap_err().contains("loop end"),
        "past the attack's end"
    );
    let none = (format!("{CUT}070-b0-v22/attack-end"), "100".to_string());
    assert!(apply(&bytes, &bytes, &[none]).is_err(), "no such hit");
}

/// A hit, release and loop are added and deleted in the marks, the audio
/// untouched, and each is named for Undo.
#[test]
fn pieces_are_added_and_deleted_in_the_marks() {
    let bytes = marked_take(&[0.9, 0.3]);
    let set = |path: String, value: &str| (path, value.to_string());
    let sets = [
        set(format!("{ADDED}071-b0-v00"), "60000..70000"),
        set(format!("{ADDED}071-b2-v00"), "70000..72000"),
        set(format!("{LOOPED}071-b0-v00"), "64000..65000"),
    ];
    let (out, _) = apply(&bytes, &bytes, &sets).unwrap();
    let marks = wav::read_marks(&out).unwrap();
    assert_eq!(marks.regions.len(), 4);
    assert!(marks
        .loops
        .iter()
        .any(|found| (found.start, found.end) == (64_000, 64_999)));
    let data = wav::layout(&bytes).unwrap().data;
    assert!(out[wav::layout(&out).unwrap().data] == bytes[data]);

    let twice = apply(&out, &out, &[set(format!("{ADDED}071-b0-v00"), "1..2")]);
    assert!(twice.is_err(), "a label the take marks already");
    let outside = apply(&out, &out, &[set(format!("{LOOPED}069-b0-v22"), "10..20")]);
    assert!(outside.is_err(), "a loop outside its attack");

    let delete = |piece: &str| set(format!("{DELETED}069-b0-v22/{piece}"), "");
    let (keyless, _) = apply(&out, &out, &[delete("release")]).unwrap();
    let marks = wav::read_marks(&keyless).unwrap();
    assert!(!marks
        .regions
        .iter()
        .any(|region| region.label == "069-b2-v22"));
    assert_eq!(marks.loops.len(), 2);
    let (loopless, _) = apply(&out, &out, &[delete("loop")]).unwrap();
    assert_eq!(wav::read_marks(&loopless).unwrap().loops.len(), 1);
    let (gone, _) = apply(&out, &out, &[delete("hit")]).unwrap();
    let marks = wav::read_marks(&gone).unwrap();
    assert!(marks
        .regions
        .iter()
        .all(|region| !region.label.starts_with("069")));
    assert_eq!(marks.loops.len(), 1, "the other hit's loop stays");
}

/// A fade is added to a hit with no loop and deleted again, leaving its attack.
#[test]
fn a_fade_is_added_and_deleted_in_the_marks() {
    let bytes = marked_take(&[0.9, 0.3]);
    let set = |path: String, value: &str| (path, value.to_string());
    let sets = [
        set(format!("{ADDED}071-b0-v00"), "60000..70000"),
        set(format!("{ADDED}071-b0-v00-fade"), "66000..70000"),
    ];
    let (out, _) = apply(&bytes, &bytes, &sets).unwrap();
    let labels = |bytes: &[u8]| {
        let marks = wav::read_marks(bytes).unwrap();
        marks
            .regions
            .into_iter()
            .map(|r| r.label)
            .collect::<Vec<_>>()
    };
    assert!(labels(&out).contains(&"071-b0-v00-fade".to_string()));
    let delete = set(format!("{DELETED}071-b0-v00/fade"), "");
    let (faceless, _) = apply(&out, &out, &[delete]).unwrap();
    let left = labels(&faceless);
    assert!(
        !left.contains(&"071-b0-v00-fade".to_string()),
        "the fade is gone"
    );
    assert!(left.contains(&"071-b0-v00".to_string()), "its attack stays");
}

/// What the edits leave the build accepts, as its own check of a take's marks says,
/// and an edit after which the build would refuse the take is refused when made.
#[test]
fn an_edit_the_build_would_refuse_is_refused() {
    let bytes = marked_take(&[0.9, 0.3]);
    let set = |path: String, value: &str| (path, value.to_string());
    let builds = |bytes: &[u8]| {
        let frames = wav::layout(bytes).unwrap().frames();
        let marks = wav::read_marks(bytes).unwrap();
        drawbar_format::take::build::cuts("take.wav", &marks, frames).map(|cuts| cuts.len())
    };
    let (out, _) = apply(
        &bytes,
        &bytes,
        &[
            set(format!("{ADDED}071-b0-v00"), "60000..70000"),
            set(format!("{ADDED}071-b2-v00"), "70000..72000"),
            set(format!("{LOOPED}071-b0-v00"), "64000..65000"),
            cut(hit::Cut::AttackEnd, 51_000),
        ],
    )
    .unwrap();
    assert_eq!(builds(&out).unwrap(), 4);

    // A release over the loop of its own attack, a fade on a looped attack.
    let refused = [
        set(format!("{ADDED}069-b2-v30"), "41000..52000"),
        set(format!("{ADDED}071-b0-v00-fade"), "68000..70000"),
    ];
    for edit in refused {
        let why = apply(&out, &out, std::slice::from_ref(&edit)).unwrap_err();
        assert!(why.starts_with("Will not build: "), "{why}");
    }

    // A take the build refuses already still edits, so it can be mended.
    let broken = apply(&out, &out, &[set(format!("{ADDED}nonsense"), "100..200")]);
    assert!(broken.is_err(), "no stroke");
    // A loop crossing the key-off's start, mended by moving the key-off to hold it.
    let mut marks = wav::read_marks(&out).unwrap();
    marks.loops.push(wav::Loop::forward(51_500, 53_000));
    let crossing = wav::with_marks(&out, &marks).unwrap();
    assert!(builds(&crossing).is_err());
    let (mended, _) = apply(&crossing, &crossing, &[cut(hit::Cut::ReleaseStart, 51_000)]).unwrap();
    assert!(builds(&mended).is_ok());
}

#[test]
fn the_last_hit_deletes_leaving_the_take_unmarked() {
    let delete = [(format!("{DELETED}069-b0-v22/hit"), String::new())];
    let unmarked = |bytes: &[u8]| {
        let (out, _) = apply(bytes, bytes, &delete).unwrap();
        wav::read_marks(&out).unwrap()
    };
    let bytes = marked_take(&[0.9, 0.3]);
    assert_eq!(unmarked(&bytes), wav::Marks::default());

    let mut marks = wav::read_marks(&bytes).unwrap();
    marks.regions.push(wav::Region {
        start: 60_000,
        frames: 10_000,
        label: "069-b1-v22".into(),
    });
    marks.loops.push(wav::Loop::forward(62_000, 65_999));
    let resonant = wav::with_marks(&bytes, &marks).unwrap();
    assert_eq!(
        unmarked(&resonant),
        wav::Marks::default(),
        "a looped resonance"
    );
}

#[test]
fn an_edit_leaving_a_loop_or_region_but_no_stroke_is_refused() {
    let bytes = marked_take(&[0.9, 0.3]);
    let set = |path: String, value: &str| (path, value.to_string());
    let stray = [
        set(format!("{DELETED}069-b0-v22/hit"), ""),
        set(format!("{ADDED}nonsense"), "100..200"),
    ];
    let why = apply(&bytes, &bytes, &stray).unwrap_err();
    assert!(why.starts_with("Will not build: "), "{why}");
    let looped = [set(DETECTED.to_string(), "loop 100 200")];
    let why = apply(&bytes, &bytes, &looped).unwrap_err();
    assert!(why.starts_with("Will not build: "), "{why}");
}

#[test]
fn a_looped_release_deletes_with_its_loop() {
    let bytes = marked_take(&[0.9, 0.3]);
    let mut marks = wav::read_marks(&bytes).unwrap();
    marks.loops.push(wav::Loop::forward(53_000, 54_999));
    let looped = wav::with_marks(&bytes, &marks).unwrap();
    let delete = [(format!("{DELETED}069-b0-v22/release"), String::new())];
    let (out, _) = apply(&looped, &looped, &delete).unwrap();
    let left = wav::read_marks(&out).unwrap();
    assert_eq!(left.regions.len(), 1, "{left:?}");
    assert_eq!(
        left.loops,
        wav::read_marks(&bytes).unwrap().loops,
        "the attack's loop stays"
    );
}

/// A rename relabels every region of the hit, keeps its loop, and refuses a name
/// the take marks already or one whose layer form the note's other layers do not share.
#[test]
fn a_hit_is_renamed_every_region_of_it() {
    let bytes = marked_take(&[0.9, 0.3]);
    let rename = |to: &str| [(format!("{RENAMED}069-b0-v22"), to.to_string())];
    let (out, _) = apply(&bytes, &bytes, &rename("071-b0-v30")).unwrap();
    let marks = wav::read_marks(&out).unwrap();
    let labels: Vec<&str> = marks
        .regions
        .iter()
        .map(|region| region.label.as_str())
        .collect();
    assert_eq!(labels, ["071-b0-v30", "071-b2-v30"]);
    assert_eq!(marks.loops.len(), 1);
    let added = [(format!("{ADDED}071-b0-v30"), "60000..70000".to_string())];
    let (both, _) = apply(&bytes, &bytes, &added).unwrap();
    assert!(apply(&both, &both, &rename("071-b0-v30")).is_err());
    // A name by index beside the note's layer named by value, which the build refuses.
    let why = apply(&both, &both, &rename("071-b0-l01")).unwrap_err();
    assert!(why.starts_with("Will not build: "), "{why}");
    assert!(why.contains("some by value"), "{why}");
}

#[test]
fn a_note_mixing_layer_kinds_is_mended_in_the_layer_box() {
    use drawbar_format::formats::npno::encode::LayerTag;
    let bytes = marked_take(&[0.9, 0.3]);
    let mut marks = wav::read_marks(&bytes).unwrap();
    for (start, label) in [(60_000, "071-b0-v30"), (66_000, "071-b0-l01")] {
        marks.regions.push(wav::Region {
            start,
            frames: 4000,
            label: label.into(),
        });
    }
    let mixed = wav::with_marks(&bytes, &marks).unwrap();
    let to = hit::layered((71, LayerTag::Index(1)), "v20").unwrap();
    assert_eq!(to, (71, LayerTag::Value(20)));
    let rename = [(format!("{RENAMED}071-b0-l01"), "071-b0-v20".to_string())];
    let (mended, _) = apply(&mixed, &mixed, &rename).unwrap();
    let frames = wav::layout(&mended).unwrap().frames();
    let marks = wav::read_marks(&mended).unwrap();
    assert!(drawbar_format::take::build::cuts("take.wav", &marks, frames).is_ok());
}

/// A refused add or rename puts the pick back where it was, so it names no hit the take
/// does not mark; with no menu edit this frame, a refusal leaves the pick alone.
#[test]
fn a_refused_edit_puts_the_pick_back() {
    use drawbar_format::formats::npno::encode::LayerTag;
    let mut state = opened(&marked_take(&[0.9, 0.3]));
    let was = Some((69, LayerTag::Value(22)));
    state.view.picked = was;
    state.before_edit = Some((state.view.clone(), state.close.clone()));
    state.view.picked = Some((71, LayerTag::Index(1)));
    state.refused();
    assert_eq!(state.view.picked, was);
    state.view.picked = None;
    state.refused();
    assert_eq!(state.view.picked, None, "nothing to put back");
}

/// A resonance hit's fade is renamed with it, and keeps its bank, so the build
/// still finds the stroke it fades.
#[test]
fn a_resonance_hit_s_fade_is_renamed_with_it() {
    let region = |start: u32, frames: u32, label: &str| wav::Region {
        start,
        frames,
        label: label.into(),
    };
    let marks = wav::Marks {
        regions: vec![
            region(22_050, 30_000, "057-b1-v22"),
            region(40_000, 12_050, "057-b1-v22-fade"),
        ],
        loops: Vec::new(),
    };
    let bytes = wav::with_marks(&take(&[0.9, 0.3]), &marks).unwrap();
    let sets = [(format!("{RENAMED}057-b1-v22"), "058-b0-v22".to_string())];
    let (out, _) = apply(&bytes, &bytes, &sets).unwrap();
    let marks = wav::read_marks(&out).unwrap();
    let labels: Vec<&str> = marks.regions.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(labels, ["058-b1-v22", "058-b1-v22-fade"]);
    let frames = wav::layout(&out).unwrap().frames();
    assert!(drawbar_format::take::build::cuts("take.wav", &marks, frames).is_ok());
}

#[test]
fn a_gain_keeps_the_cuts_moved_before_it() {
    let saved = marked_take(&[0.9, 0.3]);
    let (moved, _) = apply(&saved, &saved, &[cut(hit::Cut::ReleaseEnd, 58_000)]).unwrap();
    let (out, db) = apply(&saved, &moved, &[(GAIN.to_string(), "-6.0".into())]).unwrap();
    assert_eq!(db, Some(-6.0));
    assert_eq!(
        wav::read_marks(&out).unwrap(),
        wav::read_marks(&moved).unwrap()
    );
    assert!(
        wav::read(&out).unwrap().samples
            == wav::read(&gained(&saved, "-6.0").unwrap()).unwrap().samples
    );

    // Closed unsaved and opened again: the gain is found, and the saved file is still
    // what it is applied to.
    let (mut workspace, id) = library(&saved);
    edited(&mut workspace, id, out);
    let state = State::new(workspace.get(id).unwrap(), None);
    assert_eq!(state.gain, -6.0);
    assert!(state.original() == &saved[..]);
}

#[test]
fn a_file_with_no_onset_is_one_note() {
    let state = opened(&mono(&[20_000, -20_000, 100]));
    assert_eq!(state.notes.peaks, [(-20_000, 20_000)]);
    assert_eq!(state.clipping(6.0), Ok(Some("it clips".into())));
}

#[test]
fn the_header_states_the_rate_channels_format_and_length() {
    let stated = |bytes: &[u8]| facts(&wav::layout(bytes).unwrap());
    assert_eq!(
        stated(&mono(&[0; 44_100])),
        "44100 Hz · mono · 16-bit · 1.000 s"
    );
    let stereo = wav::write(
        &Audio {
            rate: 48_000,
            channels: 2,
            samples: vec![0.0; 144_000],
        },
        Encoding::Float { bits: 32 },
    )
    .unwrap();
    assert_eq!(
        stated(&stereo),
        "48000 Hz · stereo · 32-bit float · 1.500 s"
    );
    let six = wav::write(
        &Audio {
            rate: 44_100,
            channels: 6,
            samples: Vec::new(),
        },
        Encoding::Int { bits: 24 },
    )
    .unwrap();
    assert_eq!(stated(&six), "44100 Hz · 6 channels · 24-bit · 0.000 s");
}

#[test]
fn a_wav_is_a_take_once_it_marks_a_stroke_region() {
    let raw = mono(&[0; 1000]);
    let marked = |label: &str| {
        let region = wav::Region {
            start: 0,
            frames: 500,
            label: label.into(),
        };
        let marks = wav::Marks {
            regions: vec![region],
            loops: Vec::new(),
        };
        wav::with_marks(&raw, &marks).unwrap()
    };
    assert!(!is_take(&raw), "as recorded");
    assert!(!is_take(&marked("intro")), "a region that names no stroke");
    assert!(is_take(&marked("060-b0-v22")));
    assert_eq!(
        crate::strings::kind_word(Kind::Wav, Some(crate::browser::Qualifier::Processed)),
        "WAV (processed)"
    );
}

#[test]
fn only_a_riff_wave_container_is_a_wav_by_its_bytes() {
    assert!(is_wav(&mono(&[0; 8])));
    assert!(!is_wav(b"RIFF"));
    assert!(!is_wav(b"not a wav at all"));
    assert!(!is_wav(&[]));
}

#[test]
fn detect_marks_what_it_found_in_place_of_the_regions() {
    let found = wav::Marks {
        regions: vec![
            wav::Region {
                start: 100,
                frames: 900,
                label: "060-b0-v00".into(),
            },
            wav::Region {
                start: 1_000,
                frames: 500,
                label: "060-b2-v00".into(),
            },
        ],
        loops: vec![wav::Loop::forward(300, 699)],
    };
    let value = detected_value(&found);
    let bare = wav::pcm16(&[0i16; 4_000], 35_002, 1).unwrap();
    let before = wav::Marks {
        regions: vec![wav::Region {
            start: 0,
            frames: 50,
            label: "072-b0-v00".into(),
        }],
        loops: Vec::new(),
    };
    let old = wav::with_marks(&bare, &before).unwrap();
    let sets = [(DETECTED.to_string(), value)];
    let (out, _) = apply(&old, &old, &sets).unwrap();
    assert_eq!(
        wav::read_marks(&out).unwrap(),
        found,
        "the old regions are gone"
    );
    assert!(detected_marks("12 x 060-b0-v00").is_err());
}

/// A take at a rate the detectors cannot take is refused as it opens, not left to
/// panic: 30 Hz, and 7,999 Hz.
#[test]
fn a_take_at_too_low_a_rate_does_not_read() {
    for rate in [30u32, 7_999] {
        let audio = Audio {
            rate,
            channels: 1,
            samples: vec![0.1; rate as usize * 2],
        };
        let bytes = wav::write(&audio, wav::Encoding::Int { bits: 16 }).unwrap();
        let state = opened(&bytes);
        let why = state.read.source.as_ref().unwrap_err();
        assert!(
            why.ends_with("drawbar opens WAVs of 8000 Hz and up"),
            "{why}"
        );
    }
    assert!(opened(&take(&[0.5])).read.source.is_ok());
}

/// Detect asks before it replaces a take's regions, and starts at once on a take
/// that marks none.
#[test]
fn detect_asks_before_replacing_regions() {
    let ctx = egui::Context::default();
    let mut marked = opened(&marked_take(&[0.9, 0.3]));
    marked.start_detect(&ctx);
    assert!(
        marked.detect.asking && !marked.detect.running(),
        "it asks first"
    );
    let mut bare = opened(&take(&[0.9, 0.3]));
    bare.start_detect(&ctx);
    assert!(
        !bare.detect.asking && bare.detect.running(),
        "nothing to replace"
    );
}

/// What Detect replaces, as its question and its button name it.
pub(crate) const REPLACED: &str = "hits, regions and loops";

/// One frame of `ask`, a Detect question, with `events`, and what it painted.
pub(crate) fn asked(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    mut ask: impl FnMut(&egui::Context),
) -> Vec<crate::testing::Word> {
    let input = crate::testing::screen(egui::vec2(900.0, 600.0), events);
    let output = crate::testing::run(ctx, input, |ctx| ask(ctx));
    crate::testing::painted(&output)
}

/// Four seconds of `rate`: silence, then a note that dies away.
fn struck(rate: u32) -> Audio {
    Audio {
        rate,
        channels: 1,
        samples: (0..rate as usize * 4)
            .map(|i| {
                let t = i as f32 / rate as f32;
                match t {
                    t if t < 1.0 => 0.0,
                    t => 0.5 * (-(t - 1.0)).exp() * (std::f32::consts::TAU * 220.0 * t).sin(),
                }
            })
            .collect(),
    }
}

/// On a take that marks a region of the user's own and a loop, the question and its button
/// name all that Detect replaces. Cancel keeps both marks, and the button replaces them.
#[test]
fn detects_question_names_all_it_replaces() {
    let ctx = crate::testing::context();
    let own = wav::Marks {
        regions: vec![wav::Region {
            start: 100,
            frames: 5000,
            label: "verse".into(),
        }],
        loops: vec![wav::Loop::forward(1000, 1999)],
    };
    let bytes = wav::write(&struck(35_002), wav::Encoding::Int { bits: 16 }).unwrap();
    let bytes = wav::with_marks(&bytes, &own).unwrap();
    let mut state = opened(&bytes);
    let button = format!("Replace {REPLACED}");
    for (answer, replaces) in [("Cancel", false), (button.as_str(), true)] {
        state.start_detect(&ctx);
        asked(&ctx, Vec::new(), |ctx| state.confirm_detect(ctx));
        let said = asked(&ctx, Vec::new(), |ctx| state.confirm_detect(ctx));
        let title = format!("Replace all {REPLACED} in “{}”?", state.name);
        assert!(said.iter().any(|word| word.text == title), "{said:?}");
        let at = crate::testing::where_(&said, answer).center();
        asked(&ctx, crate::testing::click(at), |ctx| {
            state.confirm_detect(ctx)
        });
        assert!(!state.detect.asking, "{answer} answers it");
        assert_eq!(state.detect.running(), replaces, "{answer}");

        let mut sets = Sets::new();
        loop {
            let audio = state.read.source.as_ref().ok();
            state.detect.follow(&mut sets, &state.name, audio);
            if !state.detect.running() {
                break;
            }
            std::thread::yield_now();
        }
        if !replaces {
            assert!(sets.is_empty(), "{answer}");
            assert_eq!(state.read.marks.as_ref(), Ok(&own), "{answer}");
            continue;
        }
        let (after, _) = apply(&bytes, &bytes, &sets).unwrap();
        let marks = wav::read_marks(&after).unwrap();
        assert!(marks_a_stroke(&marks), "{marks:?}");
        assert!(!marks.regions.contains(&own.regions[0]), "{marks:?}");
        assert!(!marks.loops.contains(&own.loops[0]), "{marks:?}");
    }
}

/// Detect's result marks the take only while it holds the audio searched, and says
/// the limit it ran with, whatever the field holds since.
#[test]
fn a_detect_result_for_audio_since_changed_is_let_go() {
    let audio = struck(35_002);
    let gained = Audio {
        samples: audio.samples.iter().map(|v| v * 0.5).collect(),
        ..audio.clone()
    };
    let ctx = egui::Context::default();
    let settle = |detect: &mut Detect, now: &Audio| -> Sets {
        loop {
            let mut sets = Sets::new();
            detect.follow(&mut sets, "take.wav", Some(now));
            if !detect.running() {
                return sets;
            }
            std::thread::yield_now();
        }
    };
    let mut detect = Detect::default();
    detect.start(&ctx, &audio);
    assert!(settle(&mut detect, &gained).is_empty(), "nothing marked");
    let said = detect.said().unwrap();
    assert!(said.contains("changed. Run Detect again."), "{said}");

    detect.start(&ctx, &audio);
    let sets = settle(&mut detect, &audio);
    assert_eq!(sets.len(), 1, "the take still holds what was searched");

    detect.limit = 200.0;
    detect.start(&ctx, &audio);
    assert!(
        settle(&mut detect, &audio).is_empty(),
        "every note too quiet"
    );
    detect.limit = 70.0;
    let said = detect.said().unwrap();
    assert!(
        said.contains("200 dB or less") && !said.contains("70"),
        "{said}"
    );
}

/// Of the releases other WAVs mark, a hit takes its note's at its own layer, or else
/// the nearest, the louder of two as near; another note's never.
#[test]
fn a_hit_takes_its_notes_nearest_release() {
    use drawbar_format::formats::npno::encode::LayerTag::{Index, Value};
    let attacks: Vec<_> = (0..4).map(|at| (60, Index(at))).collect();
    let releases = [
        ((60, Index(0)), 1),
        ((60, Index(2)), 2),
        ((62, Index(1)), 3),
    ];
    let lent = |hit| super::release_for(hit, &attacks, &releases);
    assert_eq!(lent((60, Index(0))), Some(((60, Index(0)), 1)));
    assert_eq!(lent((60, Index(1))), Some(((60, Index(0)), 1)));
    assert_eq!(lent((60, Index(3))), Some(((60, Index(2)), 2)));
    assert_eq!(lent((61, Index(0))), None);
    let valued = [((60, Index(1)), 1), ((60, Value(20)), 2)];
    assert_eq!(
        super::release_for((60, Value(22)), &[], &valued),
        Some(((60, Value(20)), 2))
    );
}

/// A hit takes the key-off whose layer value is its own as a format 6 library values
/// each: of two attacks `l00` and `l01`, the soft one takes `v50`, not `v00`.
#[test]
fn a_hit_takes_the_release_at_the_layer_value_it_plays_at() {
    use drawbar_format::formats::npno::encode::LayerTag::{Index, Value};
    let attacks = [(60, Index(0)), (60, Index(1))];
    let releases = [((60, Value(0)), 1), ((60, Value(50)), 2)];
    assert_eq!(
        super::release_for((60, Index(1)), &attacks, &releases),
        Some(((60, Value(50)), 2))
    );
    assert_eq!(
        super::release_for((60, Index(0)), &attacks, &releases),
        Some(((60, Value(0)), 1))
    );
}

/// A WAV's own key-offs take their part in valuing its note's key-offs, as the build values
/// every key-off of the session: of `l00` here and `l01` and `l02` elsewhere, an attack at
/// `v30` plays with `l01` at 25, and one at `v00` with its own `l00`.
#[test]
fn a_hit_takes_its_release_among_every_key_off_of_its_session() {
    use encode::LayerTag::Index;
    let region = |start: u32, label: &str| wav::Region {
        start,
        frames: 30_000,
        label: label.into(),
    };
    let marked = |attack: &str| {
        let marks = wav::Marks {
            regions: vec![region(22_050, attack), region(110_250, "060-b2-l00")],
            loops: Vec::new(),
        };
        let mut state = opened(&wav::with_marks(&take(&[0.5, 0.5]), &marks).unwrap());
        state.pick_first();
        state
    };
    let elsewhere = [((60, Index(1)), 2), ((60, Index(2)), 3)];
    assert_eq!(
        marked("060-b0-v30").lender(1, &[], &elsewhere),
        Some(((60, Index(1)), 2))
    );
    assert_eq!(
        marked("060-b0-v00").lender(1, &[], &elsewhere),
        Some(((60, Index(0)), 1))
    );
    assert_eq!(
        marked("060-b0-v00").lender(1, &[], &[]),
        Some(((60, Index(0)), 1)),
        "its own key-off, where the session marks no other"
    );
}

/// A release lent from another WAV is cut where its working marks put it, an unsaved move
/// included, and is lent again once they move.
#[test]
fn a_lent_release_is_cut_where_its_working_marks_put_it() {
    let hit = (
        60,
        drawbar_format::formats::npno::encode::LayerTag::Value(0),
    );
    let marks = |start: u32| wav::Marks {
        regions: vec![wav::Region {
            start,
            frames: 1000 - start,
            label: "060-b2-v00".into(),
        }],
        loops: Vec::new(),
    };
    let bytes = wav::with_marks(&mono(&[1_000; 1000]), &marks(0)).unwrap();
    let (mut workspace, id) = library(&bytes);
    let saved = super::borrow(&workspace, id, hit).unwrap();
    assert_eq!(saved.audio.samples.len(), 1000);

    let mut take = super::Take::of(&bytes).unwrap();
    take.marks = marks(200);
    workspace.hold_take(id, take, crate::workspace::Cause::User);
    assert!(workspace.get(id).unwrap().is_unsaved());
    let moved = super::borrow(&workspace, id, hit).unwrap();
    assert_eq!(moved.audio.samples.len(), 800, "cut where it was moved to");
    assert_ne!(moved.from, saved.from, "lent again");
}

/// Where none is picked, Add ▸ Release marks a WAV that marks nothing as a key-off over
/// the whole of it: of the note and layer its name states as one, or the note it names
/// at the loudest layer, named as the session's hits are. A WAV marking a stroke, or
/// naming no note, says why it cannot.
#[test]
fn a_wav_marking_nothing_is_added_whole_as_a_key_off() {
    use encode::LayerTag::{Index, Value};
    let empty: Result<take::Marked, String> = Ok(take::Marked {
        regions: Vec::new(),
        loops: Vec::new(),
    });
    let taken_l = [((60, Index(1)), "a.wav".to_string())];
    assert_eq!(
        whole_keyoff("Toy-077-b2-v00.wav", &empty, &[]),
        Ok((77, Value(0)))
    );
    assert_eq!(
        whole_keyoff("Toy-077-b2-l01.wav", &empty, &[]),
        Ok((77, Index(1)))
    );
    assert_eq!(
        whole_keyoff("Toy-077-b0-v00.wav", &empty, &[]),
        Ok((77, Value(0)))
    );
    assert_eq!(
        whole_keyoff("keyoff-G4.wav", &empty, &taken_l),
        Ok((67, Index(0)))
    );
    assert_eq!(
        whole_keyoff("keyoff.wav", &empty, &[]),
        Err(hit::KEYOFF_UNNAMED)
    );
    let bytes = marked_take(&[0.9]);
    let marked = Ok(take::Marked::from_marks(&wav::read_marks(&bytes).unwrap()));
    assert_eq!(
        whole_keyoff("077-b2-v00.wav", &marked, &[]),
        Err(hit::KEYOFF_MARKED)
    );

    let audio = wav::read(&bytes).unwrap();
    let frames = (audio.samples.len() / usize::from(audio.channels)) as u32;
    let mut view = take::View::default();
    view.place = Some(100);
    let mut sets = Sets::new();
    pieces(
        hit::Wanted::Add(hit::Piece::Release),
        &audio,
        &take::Marked {
            regions: Vec::new(),
            loops: Vec::new(),
        },
        None,
        None,
        false,
        Some((77, Value(0))),
        &mut view,
        &mut sets,
    );
    assert_eq!(
        sets,
        [(format!("{ADDED}077-b2-v00"), span_value(&(0..frames)))]
    );
    assert_eq!(
        (view.picked, view.place),
        (Some((77, Value(0))), None),
        "picked, so its lane shows it at once"
    );

    // Added, it is picked by itself, deleted, and its cuts drag.
    let blank = wav::with_marks(&bytes, &wav::Marks::default()).unwrap();
    let (added, _) = apply(&blank, &blank, &sets).unwrap();
    let marks = wav::read_marks(&added).unwrap();
    let marked = take::Marked::from_marks(&marks);
    let cuts = hit::Cuts::of(&marked, (77, Value(0)));
    assert_eq!(cuts.label, "077-b2-v00");
    assert_eq!(cuts.release, Some(0..frames));
    let mut sets = Sets::new();
    pieces(
        hit::Wanted::Delete(hit::Piece::Release),
        &audio,
        &marked,
        None,
        None,
        false,
        None,
        &mut view,
        &mut sets,
    );
    let (deleted, _) = apply(&added, &added, &sets).unwrap();
    assert!(wav::read_marks(&deleted).unwrap().regions.is_empty());
    assert_eq!(view.picked, None);
    let dragged = hit::moved(
        &marks,
        (77, Value(0)),
        hit::Cut::ReleaseStart,
        500,
        frames,
        44_100,
    );
    assert_eq!(dragged.unwrap().regions[0].start, 500, "{sets:?}");
}

/// Add ▸ Release on an unmarked WAV takes its note from the name the WAV has now, as it
/// is renamed while open.
#[test]
fn a_whole_take_key_off_follows_the_wav_s_name() {
    let (mut workspace, id) = library(&take(&[0.9]));
    workspace.rename(id, "Ivy-C4.wav".into());
    let mut state = State::new(workspace.get(id).unwrap(), None);
    let keyoff = |state: &State| whole_keyoff(&state.name, &state.read.marked, &state.taken);
    assert_eq!(keyoff(&state), Ok((60, encode::LayerTag::Value(0))));
    workspace.rename(id, "Ivy-D4.wav".into());
    state.follow(workspace.get(id).unwrap(), None);
    assert_eq!(keyoff(&state), Ok((62, encode::LayerTag::Value(0))));
    workspace.rename(id, "recording.wav".into());
    state.follow(workspace.get(id).unwrap(), None);
    assert_eq!(keyoff(&state), Err(hit::KEYOFF_UNNAMED));
}
