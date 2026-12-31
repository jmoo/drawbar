//! `drawbar-cli piano prep`: a recorded take's hits as the regions `piano build` reads.

use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use drawbar_format::formats::npno::codec;
use drawbar_format::note;
use drawbar_format::take::detect::{self, Floor};
use drawbar_format::take::folder::{self, SetShape};
use drawbar_format::take::layers::{Choice, Order, Placed};
use drawbar_format::take::plan::{self, Fate, PlanOptions};
use drawbar_format::take::set::{self, Shape};
use drawbar_format::take::sustain::Sustain;
use drawbar_format::wav;

use crate::edit::{refuse_input_as_output, write_file};
use crate::ui::Ui;

#[derive(Args)]
pub struct PrepArgs {
    /// The take: one WAV of every note played, 16 to 32-bit PCM or float, mono or
    /// stereo, at any rate. Or several, one per velocity layer, the loudest first, each
    /// holding every note once: a note played again keeps its last hit. Or several ranges
    /// of the keyboard with --ranges, each played as a single take is. Or a folder of
    /// one-note files, a sample set, its subfolders too: each file's note is found from
    /// its pitch and its layer from its level, or from its name where every file's name
    /// states a note or a stroke, and each is written into the -o folder.
    #[arg(value_name = "TAKE", required = true, num_args = 1..)]
    pub takes: Vec<PathBuf>,

    /// The notes played, in playing order, as names or numbers: `B1,D2,F#2`. In a
    /// single take each note may be hit several times in a row; the hits of one note
    /// become its layers. Without it, each hit is named by its pitch, and the notes
    /// found are listed.
    #[arg(long, value_name = "NOTES", value_delimiter = ',')]
    pub notes: Vec<String>,

    /// The most layers each note of a single take or a folder of one-note files gets, the
    /// loudest kept: unless given, every hit it keeps after --min-snr and --min-layer-gap,
    /// or every file a folder's stroke names place there. Takes of one layer each give a
    /// note one layer per take.
    #[arg(long, value_name = "N")]
    pub layers: Option<usize>,

    /// How a single take's layers are chosen from each note's hits: by loudness unless
    /// given.
    #[arg(long, value_enum)]
    pub order: Option<OrderName>,

    /// Hits to leave out, by the number the listing gives them: `12,40`, or with several
    /// takes, the take's number too: `2:12`.
    #[arg(long, value_name = "HITS", value_delimiter = ',')]
    pub skip: Vec<String>,

    /// Hits of one note closer than this in level are one layer, in decibels.
    #[arg(long, value_name = "DB", default_value_t = 1.0)]
    pub min_layer_gap: f64,

    /// A hit less than this many decibels over the take's floor, its hum taken out, is
    /// left out as too quiet: the build raises every layer to one level, and a quiet
    /// hit's hiss rises with it.
    #[arg(long, value_name = "DB", default_value_t = plan::MIN_SNR_DB)]
    pub min_snr: f64,

    /// The longest attack, in seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 6.0)]
    pub max_seconds: f64,

    /// The longest release, in seconds.
    #[arg(long, value_name = "SECONDS", default_value_t = 1.0)]
    pub release_seconds: f64,

    /// Where to write the take with its regions, or with several takes, the directory
    /// to write each into under its own name. A take at another rate is resampled to
    /// the instrument's first, at its own bit depth.
    #[arg(short, long, value_name = "FILE|DIR")]
    pub out: PathBuf,

    /// Several takes are ranges of the keyboard, not layers: each plays its own notes at
    /// every velocity, as a single take does, and no note is in two of them.
    #[arg(long)]
    pub ranges: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum OrderName {
    /// The hits by measured level, near-duplicates dropped, spread evenly in dB.
    Loudness,
    /// The first hits of each note, the first the loudest: for recordings whose level
    /// cannot be trusted, such as a phone's.
    Played,
}

pub fn prep(ui: &Ui, args: PrepArgs) -> Result<(), String> {
    let notes = args
        .notes
        .iter()
        .map(|n| note::parse(n))
        .collect::<Result<Vec<u8>, String>>()?;
    let set = args.takes.len() > 1;
    if args.ranges && !set {
        return Err("--ranges is for several takes, each a range of the keyboard".into());
    }
    if args.ranges && !notes.is_empty() {
        return Err(
            "--notes names one take's notes; with --ranges each take's are found from their \
             pitches"
                .into(),
        );
    }
    if set && !args.ranges && (args.layers.is_some() || args.order.is_some()) {
        return Err(
            "--layers and --order choose among a single take's hits; with several takes, \
             each take is one layer"
                .into(),
        );
    }
    let layers = args.layers;
    if layers == Some(0) {
        return Err("--layers must be at least 1".into());
    }
    for (flag, value) in [
        ("--max-seconds", args.max_seconds),
        ("--release-seconds", args.release_seconds),
    ] {
        if !(value.is_finite() && value > 0.0) {
            return Err(format!("{flag} {value} is no length; give seconds over 0"));
        }
    }
    if !(args.min_layer_gap.is_finite() && args.min_layer_gap >= 0.0) {
        return Err(format!(
            "--min-layer-gap {} is no gap; give decibels of 0 or more",
            args.min_layer_gap
        ));
    }
    if !(args.min_snr.is_finite() && args.min_snr >= 0.0) {
        return Err(format!(
            "--min-snr {} is no level; give decibels of 0 or more",
            args.min_snr
        ));
    }
    if let [dir] = args.takes.as_slice() {
        if dir.is_dir() {
            return prep_set(ui, dir, &args, layers);
        }
    }
    let skips = skips(&args.skip, args.takes.len())?;
    let outs: Vec<PathBuf> = match set {
        false => vec![args.out.clone()],
        true => args
            .takes
            .iter()
            .map(|take| args.out.join(take.file_name().unwrap_or_default()))
            .collect(),
    };
    for (index, (path, out)) in args.takes.iter().zip(&outs).enumerate() {
        if outs[..index].contains(out) {
            return Err(format!(
                "{}: two takes would be written to {}; give them different names",
                path.display(),
                out.display()
            ));
        }
    }
    refuse_input_as_output(&outs, &args.takes)?;
    // Every take is planned before any is written, so one that fails leaves none.
    let options = plan_options(&args, notes.clone(), layers);
    let plans: Vec<plan::Plan> = match set {
        false => {
            let mut options = options;
            options.skip = skips[0].clone();
            let loaded = load(&args.takes[0])?;
            vec![plan::plan(
                &plan::mono(&loaded.take),
                loaded.take.rate,
                &options,
            )]
        }
        true => {
            let shape = match args.ranges {
                true => Shape::PerRange,
                false => Shape::PerLayer,
            };
            let read = |i: usize| load(&args.takes[i]).map(|l| (plan::mono(&l.take), l.take.rate));
            (set::plan(args.takes.len(), shape, &options, &skips, read)
                .map_err(|e| e.to_string())?)
            .into_iter()
            .map(|planned| planned.map(|p| p.plan))
            .collect::<Result<_, _>>()?
        }
    };
    let mut planned = Vec::new();
    for (index, ((path, out), plan)) in args.takes.iter().zip(&outs).zip(plans).enumerate() {
        if set {
            ui.out(format!(
                "take {}: {}, {} {} of {}",
                index + 1,
                path.display(),
                match args.ranges {
                    true => "range",
                    false => "layer",
                },
                index + 1,
                args.takes.len()
            ));
        }
        let shape = match (set, args.ranges) {
            (false, _) => SetShape::Take,
            (true, true) => SetShape::PerRange,
            (true, false) => SetShape::PerLayer,
        };
        let (bytes, hits) = prep_take(ui, path, plan, notes.is_empty(), shape)?;
        for &skip in &skips[index] {
            if !hits.contains(&skip) {
                let named = match set {
                    true => format!("{}:{skip}", index + 1),
                    false => skip.to_string(),
                };
                return Err(format!(
                    "--skip {named:?}: {} has no hit {skip}",
                    path.display()
                ));
            }
        }
        planned.push((out, bytes));
    }
    if set {
        std::fs::create_dir_all(&args.out).map_err(|e| format!("{}: {e}", args.out.display()))?;
    }
    let mut written = Vec::new();
    for (out, bytes) in planned {
        write_file(ui, out, &bytes)?;
        written.push(quoted(&out.display().to_string()));
    }
    ui.note(format!(
        "build a library from them with `drawbar-cli piano build {}`",
        written.join(" ")
    ));
    Ok(())
}

/// Preps a folder of one-note files, a sample set, as one library: each file's loudest
/// hit, its floor read on its quietest stretch, named and layered across the set as
/// [`drawbar_format::take::layers::place`] says. Each file placed is written into
/// `args.out` with its regions, at its path under `dir`.
fn prep_set(ui: &Ui, dir: &Path, args: &PrepArgs, layers: Option<usize>) -> Result<(), String> {
    for (given, flag) in [
        (!args.notes.is_empty(), "--notes"),
        (args.order.is_some(), "--order"),
        (!args.skip.is_empty(), "--skip"),
    ] {
        if given {
            return Err(format!(
                "{flag} does not apply to a folder of one-note files: each file's note is \
                 found from its pitch, and its layer from its level; leave a file out by \
                 moving it out of the folder"
            ));
        }
    }
    if same_file(dir, &args.out) {
        return Err(format!(
            "{}: -o is the folder itself; give another, where each file is written at its own \
             path",
            dir.display()
        ));
    }
    let files = wavs_in(dir, &args.out)?;
    if files.is_empty() {
        return Err(format!("{}: no WAV files in it", dir.display()));
    }
    let outs: Vec<PathBuf> = files
        .iter()
        .map(|file| args.out.join(file.strip_prefix(dir).unwrap_or(file)))
        .collect();
    refuse_input_as_output(&outs, &files)?;
    ui.note(format!(
        "{} one-note file(s) in {}; each file's loudest hit is its note, its floor read on \
         a rest of at least {} s after it, and a file with none is built as recorded",
        files.len(),
        dir.display(),
        drawbar_format::take::detect::QUIETEST
    ));

    // Each file on its own: its hit, its pitch, and how far it stands over its floor.
    struct Found {
        hit: Option<plan::Planned>,
        floor_db: f64,
        rests: bool,
        /// Why it could not be read, which leaves it out.
        unread: Option<String>,
    }
    let read = |i: usize| load(&files[i]).map(|l| (plan::mono(&l.take), l.take.rate));
    let options = plan_options(args, Vec::new(), layers);
    let names: Vec<String> = (files.iter())
        .map(|file| {
            file.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let set = set::plan_named(files.len(), Shape::PerNote, &options, &[], &names, read)
        .map_err(|e| e.to_string())?;
    if let Some(said) = named_said(&names) {
        ui.note(said);
    }
    let mut found = Vec::new();
    let mut placed = Vec::new();
    let mut struck = Vec::new();
    let mut plans = Vec::new();
    for planned in set {
        match planned {
            Ok(planned) => {
                found.push(Found {
                    hit: set::loudest(&planned.plan).cloned(),
                    floor_db: planned.plan.floor_db,
                    rests: planned.plan.rests,
                    unread: None,
                });
                placed.push(planned.placed);
                struck.push(planned.struck);
                plans.push(Some(planned.plan));
            }
            Err(why) => {
                found.push(Found {
                    hit: None,
                    floor_db: 0.0,
                    rests: false,
                    unread: Some(why),
                });
                placed.push(None);
                struck.push(None);
                plans.push(None);
            }
        }
    }

    // Then each placed file, as its note and layer.
    let mut rows = Vec::new();
    let mut planned = Vec::new();
    for (i, (file, out)) in files.iter().zip(&outs).enumerate() {
        let shown = file.strip_prefix(dir).unwrap_or(file).display().to_string();
        let (note, what, sustain) = match (&placed[i], &found[i].hit) {
            (Some(Placed::Layer { note, layer, of }), _) => {
                let loaded = load(file)?;
                let plan = plans[i].take().expect("a placed file was read");
                let rate = f64::from(plan.rate);
                let kept = plan.hits.iter().find_map(|p| match &p.fate {
                    Fate::Kept { value, .. } => Some((*value, sustain_of(&p.fate, rate))),
                    _ => None,
                });
                match kept.map(|kept| (kept, marked(file, loaded, &plan, SetShape::PerNote))) {
                    Some(((value, sustain), Ok((bytes, _)))) => {
                        planned.push((out, bytes));
                        let heard = pitch_reads(*note, struck[i].as_ref())
                            .map(|heard| format!(", pitch reads {}", note::name(heard)));
                        (
                            Some(*note),
                            format!(
                                "layer {layer} of {of}, value {value}{}",
                                heard.unwrap_or_default()
                            ),
                            sustain,
                        )
                    }
                    // A file whose own settings this version refuses is left out, as one
                    // that does not read is, and the rest of the folder goes on.
                    Some((_, Err(why))) => (Some(*note), format!("not read: {why}"), String::new()),
                    None => (Some(*note), "no hit kept".into(), String::new()),
                }
            }
            (Some(Placed::Duplicate { note, of }), _) => (
                Some(*note),
                format!(
                    "within the layer gap of {}",
                    files[*of]
                        .strip_prefix(dir)
                        .unwrap_or(&files[*of])
                        .display()
                ),
                String::new(),
            ),
            (Some(Placed::Extra { note }), _) => {
                (Some(*note), "more files than layers".into(), String::new())
            }
            (Some(Placed::NoPitch), _) => (None, "no pitch found".into(), String::new()),
            (None, Some(_)) if set::named_release(names[i]).is_some() => {
                (None, "named as a key-off, left out".into(), String::new())
            }
            (None, Some(hit)) => match hit.fate {
                Fate::TooQuiet { over_db } => (
                    None,
                    format!("too quiet, {over_db:.0} dB over the floor"),
                    String::new(),
                ),
                _ => (None, "not placed".into(), String::new()),
            },
            (None, None) => match &found[i].unread {
                Some(why) => (None, format!("not read: {why}"), String::new()),
                None => (None, "no hit found".into(), String::new()),
            },
        };
        let hit = found[i].hit.as_ref().map(|p| &p.hit);
        let floor = (found[i].rests && found[i].unread.is_none()).then_some(found[i].floor_db);
        rows.push((note, shown, hit.cloned(), floor, what, sustain));
    }

    rows.sort_by_key(|row| (row.0.map_or(u16::MAX, u16::from), row.4.clone()));
    ui.out(ui.dim(format!(
        "  {:<28} {:>6} {:>6} {:>6} {:>4}  {:<30} {}",
        "file", "pitch", "level", "floor", "note", "", "sustain"
    )));
    for (note, shown, hit, floor_db, what, sustain) in &rows {
        ui.out(format!(
            "  {:<28} {:>6} {:>6} {:>6} {:>4}  {:<30} {}",
            shown,
            hit.as_ref()
                .and_then(|h| h.pitch)
                .map_or("-".into(), |p| format!("{p:.2}")),
            hit.as_ref()
                .map_or("-".into(), |h| format!("{:.1}", h.level_db)),
            floor_db.map_or("-".into(), |f| format!("{f:.1}")),
            note.map_or("-".into(), note::name),
            what,
            sustain
        ));
    }
    if found
        .iter()
        .any(|f| !f.rests && f.unread.is_none() && f.hit.is_some())
    {
        ui.note(format!(
            "a floor of - rests under {} s, too little to read its noise on, so it is not \
             held to --min-snr",
            detect::QUIETEST
        ));
    }
    if planned.is_empty() {
        return Err(format!(
            "{}: no file was placed, so there are no regions to write",
            dir.display()
        ));
    }
    let mut written = Vec::new();
    for (out, bytes) in planned {
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        write_file(ui, out, &bytes)?;
        written.push(quoted(&out.display().to_string()));
    }
    ui.note(format!(
        "build a library from them with `drawbar-cli piano build {}`",
        written.join(" ")
    ));
    Ok(())
}

/// What `prep` says where a folder's file names place its files, not their pitches and
/// levels, as [`set::place_notes`] places them.
fn named_said(names: &[&str]) -> Option<&'static str> {
    if set::named_strokes(names).is_some() {
        return Some(
            "every file is named as a stroke, so each is placed as the note and layer its \
             name states, whatever its level, and a file named as a key-off is left out",
        );
    }
    folder::proposed_notes(names)
        .iter()
        .all(Option::is_some)
        .then_some(
            "every file's name ends in a note name, so each is placed as that note, \
             whatever its pitch reads",
        )
}

/// The note a file's `struck` hit reads, where its pitch is not `note`, the one it is
/// placed as.
fn pitch_reads(note: u8, struck: Option<&detect::Hit>) -> Option<u8> {
    (struck?.pitch)
        .map(|pitch| pitch.round().clamp(0.0, 127.0) as u8)
        .filter(|heard| *heard != note)
}

/// `path` as a shell reads it back: in single quotes where it holds anything but
/// letters, digits and `/\._-:`, so the shell expands nothing in it, each `'` written
/// as `'\''`.
fn quoted(path: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/\\._-:".contains(c);
    match path.chars().all(plain) {
        true => path.to_string(),
        false => format!("'{}'", path.replace('\'', r"'\''")),
    }
}

/// The WAV files under `dir`, in its subfolders too, in path order, leaving out any
/// under `out`.
fn wavs_in(dir: &Path, out: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        if same_file(&folder, out) {
            continue;
        }
        let entries =
            std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", folder.display()))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            // A linked folder is not followed: a link back up would walk forever.
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_symlink() && path.is_dir() {
                continue;
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// What `args` tell [`plan::plan`], for `notes` as `layers` layers at most.
fn plan_options(args: &PrepArgs, notes: Vec<u8>, layers: Option<usize>) -> PlanOptions {
    let mut options = PlanOptions::new(notes, layers);
    options.order = match args.order {
        Some(OrderName::Played) => Order::Played,
        Some(OrderName::Loudness) | None => Order::Loudness,
    };
    options.min_layer_gap_db = args.min_layer_gap;
    options.min_snr_db = args.min_snr;
    options.cut.max_seconds = args.max_seconds;
    options.cut.release_seconds = args.release_seconds;
    options
}

/// The hits `--skip` leaves out of each of `takes` takes: `12` in a single take, and
/// `2:12` in the second of several.
fn skips(given: &[String], takes: usize) -> Result<Vec<Vec<usize>>, String> {
    let mut out = vec![Vec::new(); takes];
    for skip in given {
        let bad = || match takes {
            1 => format!("--skip {skip:?} is no hit number, as in 12"),
            _ => format!("--skip {skip:?} is no take and hit number, as in 2:12"),
        };
        let (take, hit) = match (takes, skip.split_once(':')) {
            (1, None) => (1, skip.as_str()),
            (_, Some((take, hit))) if takes > 1 => {
                (take.trim().parse::<usize>().map_err(|_| bad())?, hit)
            }
            _ => return Err(bad()),
        };
        let hit = hit.trim().parse::<usize>().map_err(|_| bad())?;
        out.get_mut(take.wrapping_sub(1))
            .ok_or_else(|| format!("--skip {skip:?}: there are {takes} takes"))?
            .push(hit);
    }
    Ok(out)
}

/// Lists one take's hits as `plan` found them: the take with its regions, stating
/// `shape`, and the numbers of its hits. `found` says its notes were found
/// from pitches.
fn prep_take(
    ui: &Ui,
    path: &std::path::Path,
    plan: plan::Plan,
    found: bool,
    shape: SetShape,
) -> Result<(Vec<u8>, Vec<usize>), String> {
    let loaded = load(path)?;
    let resampled = loaded.resampled;

    if found {
        let found: Vec<String> = plan.notes.iter().map(|&n| note::name(n)).collect();
        ui.note(format!(
            "notes found from the hits' pitches: {}",
            found.join(",")
        ));
    }
    list(ui, &plan);
    let (written, marks) = marked(path, loaded, &plan, shape)?;
    if resampled {
        ui.note(format!(
            "resampled to the {} Hz the instrument plays at, so the regions lie where the \
             build reads them",
            codec::RATE
        ));
    }
    ui.note(format!(
        "{} region(s), {} loop(s)",
        marks.regions.len(),
        marks.loops.len()
    ));
    let hits = plan.hits.iter().map(|planned| planned.hit.number).collect();
    Ok((written, hits))
}

/// A take as read, and as brought to the rate the instrument plays at.
struct Loaded {
    bytes: Vec<u8>,
    encoding: wav::Encoding,
    take: wav::Audio,
    resampled: bool,
}

/// Reads the take at `path`.
fn load(path: &std::path::Path) -> Result<Loaded, String> {
    let named = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| named(&e))?;
    let layout = wav::layout(&bytes).map_err(|e| named(&e))?;
    let take = wav::read(&bytes).map_err(|e| named(&e))?;
    let resampled = take.rate != codec::RATE;
    let take = match resampled {
        true => {
            drawbar_format::take::resample::resample(&take, codec::RATE).map_err(|e| named(&e))?
        }
        false => take,
    };
    Ok(Loaded {
        bytes,
        encoding: layout.format.encoding,
        take,
        resampled,
    })
}

/// The take read from `path` with `plan`'s regions, and those regions. It states the
/// `shape` of the set it was prepped in, so its folder opens in drawbar as a session,
/// and how its floor was read, a file of one note per file's as one note's and a take's
/// as a take's, whatever an earlier prep wrote, so the build reads it as this prep did.
fn marked(
    path: &std::path::Path,
    loaded: Loaded,
    plan: &plan::Plan,
    shape: SetShape,
) -> Result<(Vec<u8>, wav::Marks), String> {
    let named = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let regions = plan.regions();
    if regions.is_empty() {
        return Err(named(&"no hit was kept, so there are no regions to write"));
    }
    let marks = wav::Marks {
        regions,
        loops: plan.loops(),
    };
    let audio = match loaded.resampled {
        true => {
            wav::with_audio(&loaded.bytes, &loaded.take, loaded.encoding).map_err(|e| named(&e))?
        }
        false => loaded.bytes,
    };
    let mut written = wav::with_marks(&audio, &marks).map_err(|e| named(&e))?;
    let held = wav::read_settings(&written).map_err(|e| named(&e))?;
    let floor = (shape == SetShape::PerNote).then_some(Floor::OneNote);
    let mut settings = wav::Settings {
        shape: Some(shape),
        ..held.clone()
    };
    settings.set_floor(floor);
    if settings != held {
        written = wav::with_settings(&written, &settings).map_err(|e| named(&e))?;
    }
    Ok((written, marks))
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// A loop whose end matches its start less than this is warned about.
const LOOP_MATCH_WARNING: f64 = 0.5;

/// How a kept hit's attack sustains, or nothing for a hit not kept.
fn sustain_of(fate: &Fate, rate: f64) -> String {
    match fate {
        Fate::Kept {
            sustain: Sustain::Loop { start, len, score },
            ..
        } => format!(
            "loops {:.2} s from {:.2} s, match {score:.2}",
            *len as f64 / rate,
            *start as f64 / rate
        ),
        Fate::Kept {
            sustain: Sustain::Dies { fade, .. },
            ..
        } => format!("fades from {:.2} s", *fade as f64 / rate),
        Fate::Kept {
            sustain: Sustain::Whole,
            ..
        } => "plays whole".to_string(),
        _ => String::new(),
    }
}

/// Every hit, what became of it and where its strokes lie.
fn list(ui: &Ui, plan: &plan::Plan) {
    match &plan.hum {
        Ok(hum) => {
            let (lo, hi) = hum
                .track
                .iter()
                .fold((f64::INFINITY, 0.0f64), |(lo, hi), &(_, f)| {
                    (lo.min(f), hi.max(f))
                });
            ui.note(format!(
                "hum at {} Hz mains ({lo:.2}-{hi:.2} Hz), {} harmonic(s); levels are measured \
                 against the floor without it, {:.1} dBFS",
                hum.mains,
                hum.harmonics.len(),
                plan.floor_db
            ));
        }
        Err(why) => ui.note(format!("{why}; the floor is {:.1} dBFS", plan.floor_db)),
    }
    ui.out(ui.dim(format!(
        "  {:>4} {:>8}  {:>4} {:>6} {:>6}  {:<24} {:>7} {:>7}  {}",
        "hit", "at", "note", "pitch", "level", "", "attack", "release", "sustain"
    )));
    let rate = f64::from(plan.rate);
    for planned in &plan.hits {
        let hit = &planned.hit;
        let sustain = sustain_of(&planned.fate, rate);
        let (what, attack, release) = match &planned.fate {
            Fate::Kept {
                layer,
                value,
                cuts,
                sustain,
            } => (
                format!("layer {layer}, value {value}"),
                format!(
                    "{:.2} s",
                    match sustain {
                        Sustain::Dies { end, .. } => *end.min(&cuts.attack.len()),
                        Sustain::Loop { .. } | Sustain::Whole => cuts.attack.len(),
                    } as f64
                        / rate
                ),
                match (&cuts.release, &cuts.no_release) {
                    (Some(span), _) => format!("{:.2} s", span.len() as f64 / rate),
                    (None, Some(_)) => "none".to_string(),
                    (None, None) => "-".to_string(),
                },
            ),
            Fate::Skipped => ("skipped".into(), String::new(), String::new()),
            Fate::TooQuiet { over_db } => (
                format!("too quiet, {over_db:.0} dB over the floor"),
                String::new(),
                String::new(),
            ),
            Fate::Chosen(Choice::Replaced { by }) => (
                format!("played again as hit {by}"),
                String::new(),
                String::new(),
            ),
            Fate::Chosen(Choice::Duplicate { of }) => (
                format!("within the layer gap of hit {of}"),
                String::new(),
                String::new(),
            ),
            Fate::Chosen(_) => ("more hits than layers".into(), String::new(), String::new()),
        };
        ui.out(format!(
            "  {:>4} {:>7.2}s  {:>4} {:>6} {:>6.1}  {:<24} {:>7} {:>7}  {}",
            hit.number,
            hit.onset as f64 * drawbar_format::take::detect::FRAME,
            planned.note.map_or("-".into(), note::name),
            hit.pitch.map_or(
                "-".into(),
                |p| note::name(p.round().clamp(0.0, 127.0) as u8)
            ),
            hit.level_db,
            what,
            attack,
            release,
            sustain,
        ));
        if let Some(warning) = &planned.warning {
            ui.warn(format!("hit {}: {warning}", hit.number));
        }
        if let Fate::Kept {
            sustain: Sustain::Loop { score, .. },
            ..
        } = &planned.fate
        {
            if *score < LOOP_MATCH_WARNING {
                ui.warn(format!(
                    "hit {}: its loop's end matches its start only {score:.2}; listen to \
                     it, and move the loop in an editor if it is heard",
                    hit.number
                ));
            }
        }
        if let Fate::Kept { cuts, .. } = &planned.fate {
            match (&cuts.release, &cuts.no_release) {
                (None, Some(why)) => ui.note(format!("hit {}: no release: {why}", hit.number)),
                (None, None) => ui.warn(format!(
                    "hit {}: no key-up found before the next hit, so its attack runs on to \
                     it and it has no release",
                    hit.number
                )),
                (Some(_), _) => {}
            }
        }
    }
    for &missing in &plan.missing {
        ui.warn(format!("no hit was kept for {}", note::name(missing)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A take of decaying tones, one per (start, MIDI note, peak dB, key-up) in seconds.
    fn take(rate: u32, seconds: f64, notes: &[(f64, f64, f64, f64)]) -> wav::Audio {
        let n = (seconds * f64::from(rate)) as usize;
        let mut samples = vec![0.0f32; n];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for v in &mut samples {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *v = 3e-5 * ((seed >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0);
        }
        for &(start, note, peak_db, up) in notes {
            let f = 440.0 * 2f64.powf((note - 69.0) / 12.0);
            let from = (start * f64::from(rate)) as usize;
            for (i, v) in samples.iter_mut().enumerate().skip(from) {
                let t = (i - from) as f64 / f64::from(rate);
                let damp = if t < up - start {
                    1.0
                } else {
                    (-(t - (up - start)) * 90.0).exp()
                };
                let level = 10f64.powf(peak_db / 20.0) * (-t * 0.7).exp() * damp;
                *v += (level * (2.0 * std::f64::consts::PI * f * t).sin()) as f32;
            }
        }
        wav::Audio {
            rate,
            channels: 1,
            samples,
        }
    }

    fn prep_args(argv: &[&str]) -> PrepArgs {
        match crate::Cli::try_parse_from([&["drawbar-cli", "piano", "prep"], argv].concat()) {
            Ok(crate::Cli {
                command:
                    crate::Command::Piano {
                        action: crate::PianoAction::Prep(args),
                    },
                ..
            }) => args,
            _ => panic!("prep did not parse"),
        }
    }

    use clap::Parser;

    /// A take at another rate is resampled, its hits become regions named as stroke
    /// WAVs, and `piano build` makes a library from them.
    #[test]
    fn a_take_preps_into_regions_that_build() {
        let dir = crate::edit::tests::scratch("piano-prep");
        let audio = take(
            44_100,
            13.0,
            &[
                (1.0, 60.0, -12.0, 3.0),
                (5.0, 60.0, -24.0, 7.0),
                (9.0, 64.0, -12.0, 11.0),
            ],
        );
        let path = dir.join("take.wav");
        let info = b"LIST\x0e\x00\x00\x00INFOISFT\x02\x00\x00\x00me";
        let mut smpl = b"smpl\x28\x00\x00\x00".to_vec();
        // maker, product, period, unity note, pitch, SMPTE x2, no loops, 4 bytes of data
        for word in [0, 0, 22_676, 64, 0, 0, 0, 0, 4] {
            smpl.extend_from_slice(&u32::to_le_bytes(word));
        }
        smpl.extend_from_slice(b"mine");
        let mut bytes = wav::write(&audio, wav::Encoding::Int { bits: 24 }).unwrap();
        bytes.extend_from_slice(info);
        bytes.extend_from_slice(&smpl);
        let riff = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        let out = dir.join("regions.wav");
        let (take, out_s) = (path.to_str().unwrap(), out.to_str().unwrap());
        let args = prep_args(&[take, "--notes", "C4,E4", "--layers", "2", "-o", out_s]);
        prep(&Ui::piped(), args).unwrap();

        let unnamed = dir.join("unnamed.wav");
        let args = prep_args(&[take, "--layers", "2", "-o", unnamed.to_str().unwrap()]);
        prep(&Ui::piped(), args).unwrap();
        assert!(
            std::fs::read(&unnamed).unwrap() == std::fs::read(&out).unwrap(),
            "with no note list, the notes the hits' pitches name"
        );

        let bytes = std::fs::read(&out).unwrap();
        let layout = wav::layout(&bytes).unwrap();
        assert_eq!(layout.format.rate, codec::RATE);
        assert_eq!(layout.format.encoding, wav::Encoding::Int { bits: 24 });
        let found = |needle: &[u8]| bytes.windows(needle.len()).position(|w| w == needle);
        assert!(found(info).is_some(), "the take's INFO list is kept");
        let at = found(b"smpl").expect("the take's smpl chunk is kept") + 8;
        let word = |i: usize| u32::from_le_bytes(bytes[at + i..at + i + 4].try_into().unwrap());
        assert_eq!(
            (word(8), word(12)),
            (28_570, 64),
            "period at the new rate, unity note kept"
        );
        assert!(found(b"mine").is_some(), "the sampler data is kept");
        let labels: Vec<String> = wav::read_marks(&bytes)
            .unwrap()
            .regions
            .into_iter()
            .map(|r| r.label)
            .collect();
        assert_eq!(
            labels,
            [
                "060-b0-v00",
                "060-b2-v00",
                "060-b0-v40",
                "060-b2-v40",
                "064-b0-v00",
                "064-b2-v00"
            ]
        );

        let npno = dir.join("take.npno");
        let Ok(crate::PianoAction::Build(build)) = crate::Cli::try_parse_from([
            "drawbar-cli",
            "piano",
            "build",
            out_s,
            "--name",
            "Prep",
            "-o",
            npno.to_str().unwrap(),
        ])
        .map(|cli| match cli.command {
            crate::Command::Piano { action } => action,
            _ => panic!("not a piano verb"),
        }) else {
            panic!("build did not parse");
        };
        crate::piano::build(&Ui::piped(), build).unwrap();
        assert!(npno.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn build_args(argv: &[&str]) -> crate::piano::BuildArgs {
        let cli = crate::Cli::try_parse_from(
            [&["drawbar-cli", "piano", "build", "--name", "Set"], argv].concat(),
        );
        match cli.map(|cli| cli.command) {
            Ok(crate::Command::Piano {
                action: crate::PianoAction::Build(args),
            }) => args,
            _ => panic!("build did not parse"),
        }
    }

    /// Two takes of ranges: each keeps its own notes' hits as their layers, and a note
    /// both play is refused.
    #[test]
    fn takes_of_ranges_prep_their_own_notes() {
        let dir = crate::edit::tests::scratch("piano-prep-ranges");
        let low = take(
            44_100,
            9.0,
            &[(1.0, 48.0, -12.0, 3.0), (5.0, 48.0, -24.0, 7.0)],
        );
        let high = take(
            44_100,
            9.0,
            &[(1.0, 72.0, -12.0, 3.0), (5.0, 72.0, -24.0, 7.0)],
        );
        let paths = [dir.join("low.wav"), dir.join("high.wav")];
        for (path, audio) in paths.iter().zip([&low, &high]) {
            let bytes = wav::write(audio, wav::Encoding::Int { bits: 24 }).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let out = dir.join("regions");
        let (a, b, out_s) = (
            paths[0].to_str().unwrap(),
            paths[1].to_str().unwrap(),
            out.to_str().unwrap(),
        );
        let err = prep(&Ui::piped(), prep_args(&[a, "--ranges", "-o", out_s])).unwrap_err();
        assert!(err.contains("several takes"), "{err}");
        let err = prep(
            &Ui::piped(),
            prep_args(&[a, b, "--ranges", "--notes", "C3", "-o", out_s]),
        )
        .unwrap_err();
        assert!(err.contains("--notes"), "{err}");
        let err = prep(&Ui::piped(), prep_args(&[a, a, "--ranges", "-o", out_s])).unwrap_err();
        assert!(err.contains("two takes"), "{err}");

        prep(&Ui::piped(), prep_args(&[a, b, "--ranges", "-o", out_s])).unwrap();
        let labels = |name: &str| -> Vec<String> {
            let bytes = std::fs::read(out.join(name)).unwrap();
            (wav::read_marks(&bytes).unwrap().regions.into_iter())
                .map(|r| r.label)
                .filter(|l| l.contains("-b0-"))
                .collect()
        };
        assert_eq!(labels("low.wav"), ["048-b0-v00", "048-b0-v40"]);
        assert_eq!(labels("high.wav"), ["072-b0-v00", "072-b0-v40"]);

        let clash = dir.join("clash.wav");
        let bytes = wav::write(&low, wav::Encoding::Int { bits: 24 }).unwrap();
        std::fs::write(&clash, bytes).unwrap();
        let err = prep(
            &Ui::piped(),
            prep_args(&[a, clash.to_str().unwrap(), "--ranges", "-o", out_s]),
        )
        .unwrap_err();
        assert!(err.contains("both play C3"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Two takes, one per layer, the second recorded with more gain: each note's last
    /// hit in each take is that take's layer, and the two build one library. The same
    /// take given twice names each stroke twice and is refused.
    #[test]
    fn takes_of_one_layer_each_prep_into_one_library() {
        let dir = crate::edit::tests::scratch("piano-prep-set");
        let loud = take(
            44_100,
            9.0,
            &[(1.0, 60.0, -12.0, 3.0), (5.0, 64.0, -12.0, 7.0)],
        );
        let soft = take(
            44_100,
            13.0,
            &[
                (1.0, 60.0, -14.0, 3.0),
                (5.0, 64.0, -30.0, 7.0),
                (9.0, 64.0, -14.0, 11.0),
            ],
        );
        let paths = [dir.join("loud.wav"), dir.join("soft.wav")];
        for (path, audio) in paths.iter().zip([&loud, &soft]) {
            let bytes = wav::write(audio, wav::Encoding::Int { bits: 24 }).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let out = dir.join("regions");
        let (a, b) = (paths[0].to_str().unwrap(), paths[1].to_str().unwrap());
        let out_s = out.to_str().unwrap();
        let err = prep(
            &Ui::piped(),
            prep_args(&[a, b, "--notes", "C4,E4", "--layers", "2", "-o", out_s]),
        )
        .unwrap_err();
        assert!(err.contains("each take is one layer"), "{err}");
        let err = prep(
            &Ui::piped(),
            prep_args(&[a, b, "--notes", "C4,E4", "--skip", "3", "-o", out_s]),
        )
        .unwrap_err();
        assert!(err.contains("2:12"), "{err}");

        // a take that fails, or a skip that matches no hit, leaves nothing written
        let silent = dir.join("silent.wav");
        let nothing = wav::Audio {
            samples: vec![0.0; 44_100],
            ..loud.clone()
        };
        let bytes = wav::write(&nothing, wav::Encoding::Int { bits: 24 }).unwrap();
        std::fs::write(&silent, bytes).unwrap();
        let silent_s = silent.to_str().unwrap();
        let err = prep(
            &Ui::piped(),
            prep_args(&[a, silent_s, "--notes", "C4,E4", "-o", out_s]),
        )
        .unwrap_err();
        assert!(err.contains("no hit was kept"), "{err}");
        assert!(!out.join("loud.wav").exists(), "nothing written");
        let err = prep(
            &Ui::piped(),
            prep_args(&[a, b, "--notes", "C4,E4", "--skip", "2:9", "-o", out_s]),
        )
        .unwrap_err();
        assert!(err.contains("--skip \"2:9\""), "{err}");
        assert!(!out.join("loud.wav").exists(), "nothing written");

        prep(
            &Ui::piped(),
            prep_args(&[a, b, "--notes", "C4,E4", "-o", out_s]),
        )
        .unwrap();

        let labels = |name: &str| -> Vec<String> {
            let bytes = std::fs::read(out.join(name)).unwrap();
            let marks = wav::read_marks(&bytes).unwrap();
            marks.regions.into_iter().map(|r| r.label).collect()
        };
        assert_eq!(
            labels("loud.wav"),
            ["060-b0-v00", "060-b2-v00", "064-b0-v00", "064-b2-v00"]
        );
        assert_eq!(
            labels("soft.wav"),
            ["060-b0-v40", "060-b2-v40", "064-b0-v40", "064-b2-v40"]
        );

        let (loud_r, soft_r) = (out.join("loud.wav"), out.join("soft.wav"));
        let (loud_r, soft_r) = (loud_r.to_str().unwrap(), soft_r.to_str().unwrap());
        let npno = dir.join("set.npno");
        let npno_s = npno.to_str().unwrap();
        crate::piano::build(&Ui::piped(), build_args(&[loud_r, soft_r, "-o", npno_s])).unwrap();
        let (_, piano) = crate::piano::read(&npno).unwrap();
        // and C4's pitched down to C3 and E4's up to E5, to reach more keys
        assert_eq!(piano.library().unwrap().strokes().len(), 16);
        let twice = crate::piano::build(&Ui::piped(), build_args(&[loud_r, loud_r, "-o", npno_s]));
        assert!(twice.is_err(), "the same strokes twice");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A held middle C loops, and an E6 that dies within 20 dB of the floor long before its key-up fades
    /// instead: its attack ends where the fade reaches silence, the fade is a region of
    /// its own, and its stroke loops, built from a recording that ends in silence.
    #[test]
    fn a_held_note_loops_and_a_dying_one_fades() {
        let dir = crate::edit::tests::scratch("piano-prep-sustain");
        let rate = codec::RATE;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut samples: Vec<f32> = (0..rate as usize * 12)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                1e-4 * ((seed >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0)
            })
            .collect();
        for (start, note, db_per_s, up) in [(1.0, 60.0, 3.0, 4.5), (6.0, 88.0, 40.0, 10.0)] {
            let f = 440.0 * 2f64.powf((note - 69.0) / 12.0);
            let from = (start * f64::from(rate)) as usize;
            for (i, v) in samples.iter_mut().enumerate().skip(from) {
                let t = (i - from) as f64 / f64::from(rate);
                let damp = match t < up - start {
                    true => 1.0,
                    false => (-(t - (up - start)) * 90.0).exp(),
                };
                let level = 10f64.powf((-12.0 - db_per_s * t) / 20.0) * damp;
                *v += (level * (2.0 * std::f64::consts::PI * f * t).sin()) as f32;
            }
        }
        let audio = wav::Audio {
            rate,
            channels: 1,
            samples,
        };
        let path = dir.join("take.wav");
        std::fs::write(
            &path,
            wav::write(&audio, wav::Encoding::Int { bits: 24 }).unwrap(),
        )
        .unwrap();
        let recorded = path.to_str().unwrap();
        let path = dir.join("regions.wav");
        let take = path.to_str().unwrap();
        prep(
            &Ui::piped(),
            prep_args(&[recorded, "--notes", "C4,E6", "--layers", "1", "-o", take]),
        )
        .unwrap();

        let marks = wav::read_marks(&std::fs::read(&path).unwrap()).unwrap();
        let labels: Vec<&str> = marks.regions.iter().map(|r| r.label.as_str()).collect();
        assert!(labels.contains(&"088-b0-v00-fade"), "{labels:?}");
        assert_eq!(marks.loops.len(), 1, "only the held note loops");
        let held = &marks.regions[0];
        assert_eq!(held.label, "060-b0-v00");
        assert!(marks.loops[0].end < held.start + held.frames);
        let (attack, fade) = (
            marks
                .regions
                .iter()
                .find(|r| r.label == "088-b0-v00")
                .unwrap(),
            marks
                .regions
                .iter()
                .find(|r| r.label == "088-b0-v00-fade")
                .unwrap(),
        );
        assert_eq!(attack.start + attack.frames, fade.start + fade.frames);
        let fades_at = f64::from(fade.start - attack.start) / f64::from(rate);
        assert!((fades_at - 1.3).abs() < 0.15, "fades from {fades_at:.2} s");

        let npno = dir.join("take.npno");
        let npno_s = npno.to_str().unwrap();
        let cli = crate::Cli::try_parse_from([
            "drawbar-cli",
            "piano",
            "build",
            take,
            "--name",
            "S",
            "-o",
            npno_s,
        ]);
        let Ok(crate::Command::Piano {
            action: crate::PianoAction::Build(build),
        }) = cli.map(|cli| cli.command)
        else {
            panic!("build did not parse");
        };
        crate::piano::build(&Ui::piped(), build).unwrap();
        let (_, piano) = crate::piano::read(&npno).unwrap();
        let library = piano.library().unwrap();
        let stroke = library
            .strokes()
            .iter()
            .find(|s| s.root == 88 && s.bank_code() == 0)
            .unwrap();
        assert!(stroke.sustain().is_some(), "loops");
        let (audio, marks, settings) = crate::wav::take(&path).unwrap();
        let inputs =
            [drawbar_format::take::build::Take::stated(take, &audio, &marks, &settings).unwrap()];
        let prepared = drawbar_format::take::build::prepared(
            &inputs,
            drawbar_format::formats::npno::Version::V6,
            true,
        )
        .unwrap();
        let encoded = prepared
            .iter()
            .map(|p| p.recording().unwrap().0)
            .find(|r| r.root == 88 && r.bank.code() == 0)
            .unwrap();
        let lane = &encoded.channels[0];
        assert!(
            lane[lane.len() - 2_000..].iter().all(|&v| v == 0),
            "ends silent"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder whose names state notes or strokes is placed by them: a note pitched an
    /// octave up is still the note its name says, and a file named as a key-off is left
    /// out.
    #[test]
    fn a_folder_named_note_by_note_is_placed_by_its_names() {
        let dir = crate::edit::tests::scratch("piano-prep-named");
        let labels = |files: &[(&str, f64)]| -> Vec<Vec<String>> {
            let set = dir.join("set");
            let out = dir.join("out");
            let _ = std::fs::remove_dir_all(&set);
            let _ = std::fs::remove_dir_all(&out);
            std::fs::create_dir_all(&set).unwrap();
            for (name, note) in files {
                let audio = take(44_100, 4.0, &[(0.5, *note, -12.0, 3.0)]);
                let bytes = wav::write(&audio, wav::Encoding::Int { bits: 24 }).unwrap();
                std::fs::write(set.join(name), bytes).unwrap();
            }
            let args = prep_args(&[set.to_str().unwrap(), "-o", out.to_str().unwrap()]);
            prep(&Ui::piped(), args).unwrap();
            (files.iter())
                .map(|(name, _)| match std::fs::read(out.join(name)) {
                    Ok(bytes) => (wav::read_marks(&bytes).unwrap().regions.into_iter())
                        .map(|r| r.label)
                        .filter(|l| l.contains("-b0-"))
                        .collect(),
                    Err(_) => Vec::new(),
                })
                .collect()
        };
        assert_eq!(
            labels(&[("Steel_060_C4_4.wav", 72.0), ("Steel_064_E4_4.wav", 64.0)]),
            [["060-b0-v00"], ["064-b0-v00"]]
        );
        assert_eq!(
            labels(&[("Toy-060-b0-v30.wav", 60.0), ("Toy-060-b2-v00.wav", 60.0)]),
            [vec!["060-b0-v30"], vec![]],
            "the key-off is not written"
        );
        assert!(dir.join("out/Toy-060-b0-v30.wav").exists());
        assert!(!dir.join("out/Toy-060-b2-v00.wav").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `--layers` limits a folder placed by its stroke names as it limits one placed by
    /// pitch: each note keeps its loudest named layers, and the rest are not written.
    #[test]
    fn layers_limits_a_folder_placed_by_its_stroke_names() {
        let dir = crate::edit::tests::scratch("piano-prep-named-layers");
        let (set, out) = (dir.join("set"), dir.join("out"));
        std::fs::create_dir_all(&set).unwrap();
        for (name, level) in [("060-b0-l00.wav", -12.0), ("060-b0-l01.wav", -24.0)] {
            let audio = take(44_100, 4.0, &[(0.5, 60.0, level, 3.0)]);
            let bytes = wav::write(&audio, wav::Encoding::Int { bits: 24 }).unwrap();
            std::fs::write(set.join(name), bytes).unwrap();
        }
        let args = prep_args(&[
            set.to_str().unwrap(),
            "--layers",
            "1",
            "-o",
            out.to_str().unwrap(),
        ]);
        prep(&Ui::piped(), args).unwrap();
        assert!(out.join("060-b0-l00.wav").exists());
        assert!(
            !out.join("060-b0-l01.wav").exists(),
            "one layer was asked for"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_set_placed_by_its_names_says_so() {
        let said = |names: &[&str]| named_said(names).map(|said| said.split(',').next());
        assert_eq!(
            said(&["Steel_083_B5_4.wav", "Steel_084_C6_4.wav"]),
            Some(Some("every file's name ends in a note name"))
        );
        assert_eq!(
            said(&[
                "Toy-055-b0-v00.wav",
                "Toy-055-b0-v30.wav",
                "Toy-055-b2-v00.wav"
            ]),
            Some(Some("every file is named as a stroke"))
        );
        assert_eq!(said(&["Steel_083_B5_4.wav", "Steel_084.wav"]), None);
        assert_eq!(said(&["1.wav", "2.wav"]), None);
    }

    #[test]
    fn a_row_says_the_note_its_pitch_reads_where_that_is_another() {
        let hit = |pitch| detect::Hit {
            number: 1,
            onset: 0,
            next: 1,
            level_db: -12.0,
            pitch,
        };
        assert_eq!(pitch_reads(71, Some(&hit(Some(83.2)))), Some(83));
        assert_eq!(pitch_reads(71, Some(&hit(Some(70.6)))), None);
        assert_eq!(pitch_reads(71, Some(&hit(None))), None);
        assert_eq!(pitch_reads(71, None), None);
    }

    #[test]
    fn a_printed_path_is_quoted_where_a_shell_would_split_it() {
        assert_eq!(quoted("out/C4.wav"), "out/C4.wav");
        assert_eq!(
            quoted("out/Upright Piano/C4.wav"),
            "'out/Upright Piano/C4.wav'"
        );
        assert_eq!(
            quoted("Rhodes $5.wav"),
            "'Rhodes $5.wav'",
            "nothing expands"
        );
        assert_eq!(quoted("it's.wav"), r"'it'\''s.wav'");
    }

    /// A folder of one-note files, named for nothing they hold: each is placed by its
    /// pitch and level, written under the -o folder at its own path, and they build one
    /// library. A file with no hit, or one that does not read, is left out, linked
    /// folders are not followed, and a note list and -o as the folder are refused.
    #[test]
    fn a_folder_of_one_note_files_preps_into_one_library() {
        let dir = crate::edit::tests::scratch("piano-prep-folder");
        let set = dir.join("set");
        std::fs::create_dir_all(set.join("high")).unwrap();
        for (name, note, peak) in [
            ("1.wav", 60.0, -12.0),
            ("2.wav", 60.0, -24.0),
            ("high/3.wav", 64.0, -12.0),
        ] {
            let audio = take(44_100, 4.0, &[(0.5, note, peak, 3.0)]);
            let bytes = wav::write(&audio, wav::Encoding::Int { bits: 24 }).unwrap();
            std::fs::write(set.join(name), bytes).unwrap();
        }
        let silent = wav::Audio {
            rate: 44_100,
            channels: 1,
            samples: vec![0.0; 44_100],
        };
        let bytes = wav::write(&silent, wav::Encoding::Int { bits: 24 }).unwrap();
        std::fs::write(set.join("silent.wav"), bytes).unwrap();
        // A note whose npno chunk this version refuses: listed as not read, and the rest of
        // the folder still written.
        let audio = take(44_100, 4.0, &[(0.5, 67.0, -12.0, 3.0)]);
        let mut bytes = wav::write(&audio, wav::Encoding::Int { bits: 24 }).unwrap();
        let body = b"not a setting\n";
        bytes.extend_from_slice(b"npno");
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend_from_slice(body);
        let riff = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff.to_le_bytes());
        assert!(wav::read_settings(&bytes).is_err(), "refused");
        std::fs::write(set.join("odd.wav"), bytes).unwrap();
        // A stub such as macOS leaves in a zipped set: not a WAV, listed and left out.
        std::fs::write(set.join("._1.wav"), b"Mac OS X attributes").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("..", set.join("high/up")).unwrap();

        let (set_s, out) = (set.to_str().unwrap(), dir.join("out"));
        let out_s = out.to_str().unwrap();
        let err = prep(&Ui::piped(), prep_args(&[set_s, "-o", set_s])).unwrap_err();
        assert!(err.contains("-o is the folder itself"), "{err}");
        for (flag, value) in [("--notes", "C4"), ("--order", "played"), ("--skip", "1")] {
            let err =
                prep(&Ui::piped(), prep_args(&[set_s, flag, value, "-o", out_s])).unwrap_err();
            assert!(err.contains(&format!("{flag} does not apply")), "{err}");
        }
        prep(&Ui::piped(), prep_args(&[set_s, "-o", out_s])).unwrap();

        let labels = |name: &str| -> Vec<String> {
            let bytes = std::fs::read(out.join(name)).unwrap();
            let marks = wav::read_marks(&bytes).unwrap();
            marks.regions.into_iter().map(|r| r.label).collect()
        };
        assert_eq!(labels("1.wav"), ["060-b0-v00", "060-b2-v00"]);
        assert_eq!(labels("2.wav"), ["060-b0-v40", "060-b2-v40"]);
        assert_eq!(labels("high/3.wav"), ["064-b0-v00", "064-b2-v00"]);
        assert!(!out.join("silent.wav").exists(), "no hit, not written");
        assert!(
            !out.join("odd.wav").exists(),
            "its settings refused, not written"
        );
        let settings = wav::read_settings(&std::fs::read(out.join("1.wav")).unwrap()).unwrap();
        assert_eq!(
            settings.floor,
            Some(Floor::OneNote),
            "the build reads its floor so too"
        );
        assert_eq!(
            settings.shape,
            Some(SetShape::PerNote),
            "its folder opens as a session"
        );

        // The same file prepped again as a take of its own reads its floor as a take's,
        // and says so, whatever floor it stated.
        let again = dir.join("again.wav");
        let one = dir.join("one.wav");
        let bytes = std::fs::read(out.join("1.wav")).unwrap();
        let later = wav::Settings::parse("floor=loud").unwrap();
        std::fs::write(&one, wav::with_settings(&bytes, &later).unwrap()).unwrap();
        prep(
            &Ui::piped(),
            prep_args(&[one.to_str().unwrap(), "-o", again.to_str().unwrap()]),
        )
        .unwrap();
        let settings = wav::read_settings(&std::fs::read(&again).unwrap()).unwrap();
        assert_eq!(settings.floor, None, "a take's floor, not the folder's");
        assert_eq!(settings.unknown_value(), None, "nor the one it stated");
        assert_eq!(settings.shape, Some(SetShape::Take));

        let written = ["1.wav", "2.wav", "high/3.wav"].map(|n| out.join(n));
        let written: Vec<&str> = written.iter().map(|p| p.to_str().unwrap()).collect();
        let npno = dir.join("set.npno");
        let args = [written.as_slice(), &["-o", npno.to_str().unwrap()]].concat();
        crate::piano::build(&Ui::piped(), build_args(&args)).unwrap();
        assert!(npno.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A 16-bit take at `path` that strikes `note` once.
    fn write_note(path: &Path, rate: u32, note: f64) {
        let audio = take(rate, 4.0, &[(1.0, note, -12.0, 3.0)]);
        let bytes = wav::write(&audio, wav::Encoding::Int { bits: 16 }).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_take_is_not_prepped_over_itself() {
        let dir = crate::edit::tests::scratch("piano-prep-over");
        for rate in [44_100, codec::RATE] {
            let path = dir.join("take.wav");
            write_note(&path, rate, 60.0);
            crate::edit::tests::assert_never_replaced(&path, |out| {
                let (take, out) = (path.to_str().unwrap(), out.to_str().unwrap());
                prep(&Ui::piped(), prep_args(&[take, "--notes", "C4", "-o", out]))
            });
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn several_takes_are_not_prepped_into_the_folder_that_holds_one() {
        let dir = crate::edit::tests::scratch("piano-prep-set-over");
        let (low, high) = (dir.join("a/low.wav"), dir.join("b/high.wav"));
        write_note(&low, codec::RATE, 48.0);
        write_note(&high, codec::RATE, 72.0);
        let before = std::fs::read(&high).unwrap();
        let out = dir.join("b");
        let [a, b, out] = [&low, &high, &out].map(|p| p.to_str().unwrap());
        let refused = prep(&Ui::piped(), prep_args(&[a, b, "--ranges", "-o", out]));
        assert!(
            std::fs::read(&high).unwrap() == before,
            "a take was replaced"
        );
        assert!(!dir.join("b/low.wav").exists(), "one take was written");
        let err = refused.unwrap_err();
        assert!(err.contains("is the input"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Prepped into the folder above it, `set/set/1.wav` would land on `set/1.wav`.
    #[test]
    fn a_folder_is_not_prepped_over_its_own_files() {
        let dir = crate::edit::tests::scratch("piano-prep-folder-over");
        let (outer, inner) = (dir.join("set/1.wav"), dir.join("set/set/1.wav"));
        write_note(&outer, codec::RATE, 60.0);
        write_note(&inner, codec::RATE, 64.0);
        let before = std::fs::read(&outer).unwrap();
        let (set, out) = (dir.join("set"), dir.to_str().unwrap());
        let refused = prep(&Ui::piped(), prep_args(&[set.to_str().unwrap(), "-o", out]));
        assert!(
            std::fs::read(&outer).unwrap() == before,
            "a file was replaced"
        );
        assert!(!dir.join("1.wav").exists(), "one file was written");
        let err = refused.unwrap_err();
        assert!(err.contains("is the input"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lengths_and_gaps_that_mean_nothing_are_refused() {
        for (flag, value) in [
            ("--max-seconds", "0"),
            ("--release-seconds", "-1"),
            ("--min-layer-gap", "NaN"),
            ("--min-layer-gap", "-2"),
            ("--min-snr", "NaN"),
            ("--min-snr", "-1"),
        ] {
            let given = format!("{flag}={value}");
            let args = prep_args(&["take.wav", "--notes", "C4", &given, "-o", "out.wav"]);
            let err = prep(&Ui::piped(), args).unwrap_err();
            assert!(err.contains(flag), "{flag} {value}: {err}");
        }
    }
}
