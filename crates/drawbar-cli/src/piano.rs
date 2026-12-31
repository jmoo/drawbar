//! `drawbar-cli piano`: the verbs that apply only to a piano library file.
//!
//! `edit`, `trim` and `split` copy every stroke they keep byte for byte. Only `build`
//! encodes audio.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Args, ValueEnum};
use drawbar_format::formats::npno::encode::{parse_stroke_name, Clash, LayerTag, Stem};
use drawbar_format::formats::npno::{
    self, codec, encode, Bank, Change, Layers, Library, Version, UNCOVERED,
};
use drawbar_format::note;
use drawbar_format::take::build;
use drawbar_format::take::layers::TAKE_PEAK_DB;
use drawbar_format::wav;
use drawbar_format::Entity;

use crate::edit::{refuse_input_as_output, write_edit, write_file};
use crate::ui::Ui;

/// The banks a trim can drop, named as [`Bank::name`] spells them. Dropping the attack
/// bank would leave silence, so it is not offered.
fn droppable_bank() -> impl TypedValueParser<Value = Bank> {
    PossibleValuesParser::new([
        PossibleValue::new(Bank::Resonance.name())
            .help("The pedal-down resonance set, which the larger libraries add"),
        PossibleValue::new(Bank::Release.name()).help("The note-off sample"),
    ])
    .try_map(|name| {
        Bank::ALL
            .into_iter()
            .find(|bank| bank.name() == name)
            .ok_or_else(|| format!("{name} is not a bank"))
    })
}

#[derive(Args)]
pub struct InspectArgs {
    /// The piano libraries to report on.
    #[arg(required = true, value_name = "FILE")]
    pub files: Vec<PathBuf>,

    /// List every stroke instead of one line per root.
    #[arg(long)]
    pub strokes: bool,

    /// List every covered key with the root it plays and its fine tune.
    #[arg(long)]
    pub keys: bool,
}

#[derive(Args)]
pub struct EditArgs {
    /// The piano library to edit.
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    /// Rename the library. The name shares a fixed-width field with the variant and
    /// is split from it on a `#`, so a name holding one is refused.
    #[arg(long)]
    pub name: Option<String>,

    /// Replace the variant: the text after the `#`, whose last word the instrument shows
    /// as the library's size. It cannot contain a `#`.
    #[arg(long)]
    pub variant: Option<String>,

    /// Replace the description, a separate field that only the newer stream version
    /// has.
    #[arg(long)]
    pub description: Option<String>,

    /// `KEY=UNITS`, repeatable: retune one key. A bare number is fine-tune units;
    /// a number suffixed with `c` is cents, rounded to the nearest unit.
    #[arg(long = "tune", value_name = "KEY=UNITS")]
    pub tune: Vec<String>,

    /// `KEY=ROOT`, repeatable: play KEY with ROOT's strokes. `KEY=-` uncovers the
    /// key. Both sides take a note name or a number. A KEY more than a semitone above
    /// ROOT is refused.
    #[arg(long = "map", value_name = "KEY=ROOT")]
    pub map: Vec<String>,

    /// Write the edit here instead of over the input file.
    #[arg(short, long, value_name = "FILE")]
    pub out: Option<PathBuf>,

    /// Confirm the write. Editing a file in place needs it.
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args)]
pub struct TrimArgs {
    /// The piano library to trim.
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    /// Drop every stroke of one bank. Dropping the resonance set is what turns a
    /// large library into a small one.
    #[arg(long, value_name = "BANK", value_parser = droppable_bank())]
    pub drop_bank: Vec<Bank>,

    /// `N` keeps the N loudest layers of each root and bank; `=0,3,7` keeps only
    /// those layer values. The layers kept keep their numbers.
    #[arg(long, value_name = "N|=LIST")]
    pub layers: Option<String>,

    /// `LO..HI`, inclusive: uncover every key outside it and drop the roots nothing
    /// plays anymore. Both ends take a note name or a number.
    #[arg(long, value_name = "LO..HI")]
    pub range: Option<String>,

    /// Where to write the trimmed library.
    #[arg(short, long, value_name = "FILE")]
    pub out: PathBuf,
}

#[derive(Args)]
pub struct BuildArgs {
    /// A directory of WAVs, one per stroke, named `<root>-b<bank>-l<layer>.wav`:
    /// `060-b0-l00.wav` is MIDI note 60, the attack bank, the loudest layer. Banks are
    /// 0 attack, 1 pedal resonance and 2 release. `l00`, `l01`, … count from the
    /// loudest. Write `v12` in place of `l00` to set a layer's value directly; every
    /// layer of one root and bank must use the same form. Files that are not WAVs are
    /// skipped, and a WAV named any other way is refused.
    ///
    /// Or one WAV, a take, whose regions are the strokes: each region labeled as a
    /// stroke's WAV is named (`060-b0-l00`), with the `smpl` loop it holds, if any, as
    /// its loop. The take may be PCM of 8 to 32 bits or float; each region is rounded to
    /// 16 bits, as a 16-bit WAV of it would be. In a format 6 library a softer region
    /// is first raised to its root's loudest layer's peak, which keeps its detail and
    /// does not change how loud it plays.
    ///
    /// The `frames` column in the output counts the WAV's frames. A stroke pads them
    /// out to whole blocks, or ends with the block holding its loop's end.
    ///
    /// Several takes build one library, such as one take per velocity layer, each
    /// holding every note.
    #[arg(value_name = "DIR|TAKE", required = true, num_args = 1..)]
    pub input: Vec<PathBuf>,

    /// The piano format to write. Format 6 states velocity on a finer scale, and format
    /// 5 is for instruments that do not play format 6.
    #[arg(long, value_enum, default_value_t = FormatName::Six)]
    pub format: FormatName,

    /// The kind of instrument the library holds. It sets the damper limit and how the
    /// instrument files the library. Defaults to the kind the takes state, as drawbar's
    /// take editor saves it, and otherwise to grand.
    #[arg(long, value_parser = kind_parser())]
    pub kind: Option<encode::Kind>,

    /// A gain over the whole library, in decibels. Stored in tenths, so the range is
    /// -12.8 to 12.7.
    #[arg(long, value_name = "DB", default_value_t = 5.0)]
    pub gain: f64,

    /// The highest key the instrument damps at note-off; keys above it ring on. A note
    /// name or 0-127, defaulting to what `--kind` implies. Anything above the top key
    /// the instrument plays damps every key.
    #[arg(long, value_name = "KEY")]
    pub damper_top: Option<String>,

    /// How fast a held loop at middle C fades, in decibels per second, from the loop's
    /// start until the key is released. The rate rises up the keyboard as it does on
    /// the instrument's own pianos of `--kind`, which also sets the default. 0 holds
    /// every loop at its level.
    #[arg(long, value_name = "DB_PER_S")]
    pub loop_fade: Option<f64>,

    /// Held notes keep their level: no fade from note-on, and loops held at their
    /// level, for sounds that sustain, such as organ, strings or pads. A note still has
    /// its recording's own decay.
    #[arg(long, conflicts_with = "loop_fade")]
    pub no_decay: bool,

    /// The library's name, the half of its name field before the `#`.
    #[arg(long)]
    pub name: String,

    /// The half after the `#`, whose last word the instrument shows as the library's size.
    #[arg(long, default_value = "")]
    pub variant: String,

    /// Where to write the library.
    #[arg(short, long, value_name = "FILE")]
    pub out: PathBuf,
}

/// The piano formats a build writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum FormatName {
    #[value(name = "5")]
    Five,
    #[value(name = "6")]
    Six,
}

impl From<FormatName> for Version {
    fn from(format: FormatName) -> Version {
        match format {
            FormatName::Five => Version::V5,
            FormatName::Six => Version::V6,
        }
    }
}

/// The instruments a library can state it holds, at body `0x18`, by [`encode::Kind::word`].
fn kind_parser() -> impl TypedValueParser<Value = encode::Kind> {
    use encode::Kind;
    PossibleValuesParser::new(Kind::ALL.map(|kind| {
        let value = PossibleValue::new(kind.word());
        match kind {
            Kind::ElectricPiano => value.help("The tine electric pianos"),
            Kind::Wurlitzer => value.help("The reed electric pianos"),
            Kind::Hybrid => value.help("The hybrid and ballad electric pianos"),
            _ => value,
        }
    }))
    .try_map(|word| Kind::from_word(&word).ok_or_else(|| format!("{word} is not a kind")))
}

#[derive(Args)]
pub struct VerifyArgs {
    /// The piano libraries to check.
    #[arg(required = true, value_name = "FILE")]
    pub files: Vec<PathBuf>,
}

#[derive(Args)]
pub struct SplitArgs {
    /// The piano library to split.
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    /// The first key of the upper half: a note name or 0-127.
    #[arg(long, value_name = "KEY")]
    pub at: String,

    /// Directory for the two halves, named after the input.
    #[arg(short, long, value_name = "DIR")]
    pub out: PathBuf,
}

/// Read a file and parse it as a piano library, naming the format it turned out to
/// be when it is not one.
pub(crate) fn read(path: &Path) -> Result<(Vec<u8>, npno::Piano), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let entity = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match entity {
        Entity::Piano(piano) => Ok((bytes, piano)),
        other => Err(format!(
            "{}: a {} file, not a piano library ({})",
            path.display(),
            other.identity().format,
            npno::FORMAT,
        )),
    }
}

fn to_bytes(library: &Library<'_>, path: &Path) -> Result<Vec<u8>, String> {
    library
        .to_piano()
        .and_then(|piano| drawbar_format::to_bytes(&Entity::Piano(piano)))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// `KEY=VALUE`, with the key as a note.
fn split_pair<'a>(spec: &'a str, flag: &str) -> Result<(u8, &'a str), String> {
    let (key, value) = spec
        .split_once('=')
        .ok_or_else(|| format!("--{flag} takes KEY=VALUE, got {spec:?}"))?;
    Ok((note::parse(key)?, value.trim()))
}

pub fn inspect(ui: &Ui, args: InspectArgs) -> Result<(), String> {
    let heading = |path: &PathBuf| path.display().to_string();
    crate::file::report_each(ui, &args.files, "file(s) did not read", heading, |path| {
        inspect_one(ui, path, &args)
    })
}

fn inspect_one(ui: &Ui, path: &Path, args: &InspectArgs) -> Result<(), String> {
    let (bytes, piano) = read(path)?;
    let library = piano.library().map_err(|e| e.to_string())?;
    let (name, variant) = library.name();

    let covered = covered_keys(&library);
    let coverage = match (covered.first(), covered.last()) {
        (Some(&lo), Some(&hi)) => format!(
            "{}..{} ({} keys)",
            note::name(lo),
            note::name(hi),
            covered.len()
        ),
        _ => "none".to_string(),
    };
    let title = if variant.is_empty() {
        name
    } else {
        format!("{name} ({variant})")
    };
    ui.out(format!(
        "  {title}  format {} (stream {:#06x})  {} channel(s)  {} bytes",
        library.version().number(),
        library.stream_version(),
        library.channels(),
        bytes.len(),
    ));
    if let (Some(long), Some(description)) = (library.long_name(), library.description()) {
        ui.out(ui.dim(format!("  long name {long:?}, description {description:?}")));
    }
    ui.out(format!(
        "  {} stroke(s) over {} root(s); keys {coverage}",
        library.strokes().len(),
        library.roots().len(),
    ));

    let mut by_bank: BTreeMap<u8, usize> = BTreeMap::new();
    for stroke in library.strokes() {
        *by_bank.entry(stroke.bank_code()).or_default() += 1;
    }
    let banks: Vec<String> = by_bank
        .iter()
        .map(|(&code, n)| format!("{} {n}", bank_label(code)))
        .collect();
    ui.out(format!("  banks: {}", banks.join(", ")));

    if args.strokes {
        ui.out(ui.dim(format!(
            "  {:>5} {:>6} {:>9} {:>5} {:>9} {:>8}  keys",
            "index", "root", "bank", "layer", "frames", "seconds"
        )));
        for (index, stroke) in library.strokes().iter().enumerate() {
            ui.out(format!(
                "  {index:>5} {:>6} {:>9} {:>5} {:>9} {:>8.3}  {}",
                note::name(stroke.root),
                bank_label(stroke.bank_code()),
                stroke.layer(),
                stroke.frames(),
                f64::from(stroke.frames()) / f64::from(codec::RATE),
                key_span(&library.keys_for(stroke.root)),
            ));
        }
        return Ok(());
    }

    ui.out(ui.dim(format!(
        "  {:>6} {:>7} {:>7}  layers per bank",
        "root", "strokes", "keys"
    )));
    for root in library.roots() {
        let mine: Vec<_> = library
            .strokes()
            .iter()
            .filter(|s| s.root == root)
            .collect();
        let mut layers: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
        for stroke in &mine {
            layers
                .entry(stroke.bank_code())
                .or_default()
                .push(stroke.layer());
        }
        let detail: Vec<String> = layers
            .iter()
            .map(|(&code, values)| {
                format!(
                    "{} {}",
                    bank_label(code),
                    match (values.first(), values.last()) {
                        (Some(lo), Some(hi)) if lo != hi =>
                            format!("{lo}..{hi} ({})", values.len()),
                        (Some(lo), _) => format!("{lo}"),
                        _ => "none".into(),
                    }
                )
            })
            .collect();
        let keys = library.keys_for(root);
        ui.out(format!(
            "  {:>6} {:>7} {:>7}  {}",
            note::name(root),
            mine.len(),
            keys.len(),
            detail.join(", "),
        ));
    }
    let tuned: Vec<i8> = covered
        .iter()
        .map(|&k| library.fine_tune(k))
        .collect::<Result<Vec<i8>, _>>()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|&units| units != 0)
        .collect();
    match (tuned.iter().min(), tuned.iter().max()) {
        (Some(&lo), Some(&hi)) => ui.out(format!(
            "  fine tune: {} of {} key(s), {lo:+} to {hi:+} units ({:+.1} to {:+.1} c)",
            tuned.len(),
            covered.len(),
            f32::from(lo) * npno::FINE_TUNE_CENTS_PER_UNIT,
            f32::from(hi) * npno::FINE_TUNE_CENTS_PER_UNIT,
        )),
        _ => ui.out("  fine tune: none"),
    }

    if args.keys {
        ui.out(ui.dim(format!(
            "  {:>6} {:>6} {:>7}  {}",
            "key", "root", "tune", "cents"
        )));
        for key in covered {
            let units = library.fine_tune(key).map_err(|e| e.to_string())?;
            let root = library
                .key_root(key)
                .map_err(|e| e.to_string())?
                .expect("a covered key names a root");
            ui.out(format!(
                "  {:>6} {:>6} {:>7} {:>+7.1}",
                note::name(key),
                note::name(root),
                format!("{units:+}"),
                f32::from(units) * npno::FINE_TUNE_CENTS_PER_UNIT,
            ));
        }
    }
    Ok(())
}

/// The keys the map routes somewhere, ascending.
fn covered_keys(library: &Library<'_>) -> Vec<u8> {
    library
        .key_map()
        .iter()
        .enumerate()
        .filter(|&(_, &root)| root != UNCOVERED)
        .map(|(key, _)| key as u8)
        .collect()
}

fn bank_label(code: u8) -> String {
    match Bank::from_code(code) {
        Some(bank) => bank.name().to_owned(),
        None => format!("bank{code}"),
    }
}

fn key_span(keys: &[u8]) -> String {
    match (keys.first(), keys.last()) {
        (Some(lo), Some(hi)) if lo != hi => format!("{}..{}", note::name(*lo), note::name(*hi)),
        (Some(lo), _) => note::name(*lo),
        _ => "-".into(),
    }
}

pub fn edit(ui: &Ui, args: EditArgs) -> Result<(), String> {
    let (original, piano) = read(&args.file)?;
    let mut library = piano.library().map_err(|e| e.to_string())?;
    let mut changed = 0usize;

    if let Some(name) = &args.name {
        library.set_name(name).map_err(|e| format!("--name: {e}"))?;
        changed += 1;
    }
    if let Some(variant) = &args.variant {
        library
            .set_variant(variant)
            .map_err(|e| format!("--variant: {e}"))?;
        changed += 1;
    }
    if let Some(description) = &args.description {
        library
            .set_description(description)
            .map_err(|e| format!("--description: {e}"))?;
        changed += 1;
    }
    for spec in &args.tune {
        let (key, value) = split_pair(spec, "tune")?;
        let units = parse_tune(value)?;
        library
            .set_fine_tune(key, units)
            .map_err(|e| format!("--tune {spec}: {e}"))?;
        ui.out(format!(
            "  {} fine tune {units:+} ({:+.1} c)",
            note::name(key),
            f32::from(units) * npno::FINE_TUNE_CENTS_PER_UNIT
        ));
        changed += 1;
    }
    for spec in &args.map {
        let (key, value) = split_pair(spec, "map")?;
        let root = match value {
            "-" | "" => None,
            other => Some(note::parse(other)?),
        };
        library
            .set_key_root(key, root)
            .map_err(|e| format!("--map {spec}: {e}"))?;
        ui.out(format!(
            "  {} plays {}",
            note::name(key),
            root.map_or_else(|| "nothing".to_string(), note::name)
        ));
        changed += 1;
    }

    if changed == 0 {
        ui.note("no field changed; writing nothing");
        return Ok(());
    }

    let edited = to_bytes(&library, &args.file)?;
    write_edit(ui, &args.file, args.out, args.yes, &edited)?;
    ui.note(format!("{} bytes in, {} out", original.len(), edited.len()));
    Ok(())
}

/// `-4` is fine-tune units; `+2.1c` is cents, rounded to the nearest unit.
fn parse_tune(value: &str) -> Result<i8, String> {
    if let Some(cents) = value.strip_suffix(['c', 'C']) {
        // `nan` and `inf` parse, and rounding either gives 0, a tuning nobody asked
        // for. Refuse them instead.
        let cents: f32 = cents
            .parse()
            .ok()
            .filter(|c: &f32| c.is_finite())
            .ok_or_else(|| format!("{value:?} is not a number of cents"))?;
        let units = (cents / npno::FINE_TUNE_CENTS_PER_UNIT).round();
        return i8::try_from(units as i32)
            .map_err(|_| format!("{cents} c is more than the per-key fine tune reaches"));
    }
    value.parse().map_err(|_| {
        format!(
            "{value:?} is not a fine-tune unit count (-128 to 127), or cents \
                              with a `c` suffix"
        )
    })
}

pub fn trim(ui: &Ui, args: TrimArgs) -> Result<(), String> {
    refuse_input_as_output(&[&args.out], &[&args.file])?;
    let (original, piano) = read(&args.file)?;
    let mut library = piano.library().map_err(|e| e.to_string())?;
    if args.drop_bank.is_empty() && args.layers.is_none() && args.range.is_none() {
        return Err("nothing to trim; give --drop-bank, --layers or --range".into());
    }

    let mut total = Change::default();
    for &bank in &args.drop_bank {
        let present = library.strokes().iter().any(|s| s.bank() == Some(bank));
        if !present {
            return Err(format!("this library has no {bank} strokes to drop"));
        }
        let change = library.drop_bank(bank);
        ui.out(format!(
            "  dropped the {bank} bank: {} stroke(s)",
            change.strokes_removed
        ));
        total = add(total, change);
    }
    if let Some(spec) = &args.layers {
        let layers = parse_layers(spec)?;
        let change = library.keep_layers(&layers);
        ui.out(format!(
            "  kept {}: {} stroke(s) dropped",
            describe_layers(&layers),
            change.strokes_removed
        ));
        total = add(total, change);
    }
    if let Some(spec) = &args.range {
        let (lo, hi) = parse_range(spec)?;
        let change = library
            .cut_range(lo..=hi)
            .map_err(|e| format!("--range {spec}: {e}"))?;
        ui.out(format!(
            "  cut to {}..{}: {} key(s) uncovered, {} stroke(s) dropped",
            note::name(lo),
            note::name(hi),
            change.keys_uncovered,
            change.strokes_removed
        ));
        total = add(total, change);
    }

    if library.strokes().is_empty() {
        return Err("that would leave the library with no strokes at all".into());
    }
    if total.strokes_removed == 0 {
        ui.note("nothing matched; writing the library unchanged");
    }

    let trimmed = to_bytes(&library, &args.file)?;
    write_file(ui, &args.out, &trimmed)?;
    report_size(ui, original.len(), trimmed.len());
    if total.keys_uncovered > 0 {
        ui.note(format!(
            "{} key(s) are left silent, and {} root(s) were dropped",
            total.keys_uncovered, total.roots_removed
        ));
    }
    Ok(())
}

fn add(a: Change, b: Change) -> Change {
    Change {
        strokes_removed: a.strokes_removed + b.strokes_removed,
        roots_removed: a.roots_removed + b.roots_removed,
        keys_uncovered: a.keys_uncovered + b.keys_uncovered,
    }
}

fn report_size(ui: &Ui, before: usize, after: usize) {
    let percent = 100.0 * after as f64 / before.max(1) as f64;
    ui.note(format!(
        "{before} bytes in, {after} out ({percent:.1}% of the original)"
    ));
}

/// `N` keeps the N loudest; `=0,3,7` keeps only those layer values.
fn parse_layers(spec: &str) -> Result<Layers, String> {
    let spec = spec.trim();
    if let Some(list) = spec.strip_prefix('=') {
        let values: Result<BTreeSet<u8>, String> = list
            .split(',')
            .map(|v| {
                v.trim()
                    .parse::<u8>()
                    .map_err(|_| format!("{v:?} is not a layer number (0-255)"))
            })
            .collect();
        let values = values?;
        if values.is_empty() {
            return Err("--layers =LIST needs at least one layer".into());
        }
        return Ok(Layers::Only(values));
    }
    let n: usize = spec.parse().map_err(|_| {
        format!("--layers takes a count (`2`) or an explicit list (`=0,3,7`), got {spec:?}")
    })?;
    if n == 0 {
        return Err("--layers 0 would keep no stroke at all".into());
    }
    Ok(Layers::Loudest(n))
}

fn describe_layers(layers: &Layers) -> String {
    match layers {
        Layers::Loudest(n) => format!("the {n} loudest layer(s) of each root and bank"),
        Layers::Only(values) => format!(
            "layer(s) {}",
            values
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn parse_range(spec: &str) -> Result<(u8, u8), String> {
    let (lo, hi) = spec
        .split_once("..")
        .ok_or_else(|| format!("--range takes LO..HI, got {spec:?}"))?;
    let (lo, hi) = (note::parse(lo)?, note::parse(hi.trim_start_matches('='))?);
    if lo > hi {
        return Err(format!(
            "--range {spec}: {} is above {}",
            note::name(lo),
            note::name(hi)
        ));
    }
    Ok((lo, hi))
}

/// Rebuild each library from its model and compare.
pub fn verify(ui: &Ui, args: VerifyArgs) -> Result<(), String> {
    crate::file::check_each(
        ui,
        &args.files,
        "file(s) did not check out",
        |path| match verify_one(path) {
            Ok(line) => Ok(format!("ok     {} ({line})", path.display())),
            Err(line) => Err(format!(
                "{} {} ({line})",
                ui.danger("FAILED"),
                path.display()
            )),
        },
    )
}

fn verify_one(path: &Path) -> Result<String, String> {
    let (original, piano) = read(path)?;
    let library = piano.library().map_err(|e| e.to_string())?;
    let rebuilt = to_bytes(&library, path)?;
    if rebuilt != original {
        return Err(format!(
            "the rebuild differs at {}; in {} bytes, out {}",
            crate::file::first_difference(&rebuilt, &original),
            original.len(),
            rebuilt.len()
        ));
    }
    Ok(format!(
        "{} bytes, {} stroke(s)",
        original.len(),
        library.strokes().len()
    ))
}

pub fn split(ui: &Ui, args: SplitArgs) -> Result<(), String> {
    let (original, piano) = read(&args.file)?;
    let library = piano.library().map_err(|e| e.to_string())?;
    let at = note::parse(&args.at)?;
    let (low, high) = library
        .split_at(at)
        .map_err(|e| format!("--at {}: {e}", args.at))?;
    for (label, half) in [("low", &low), ("high", &high)] {
        if half.strokes().is_empty() {
            return Err(format!(
                "splitting at {} leaves the {label} half with no strokes",
                note::name(at)
            ));
        }
    }

    let stem = args
        .file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "piano".to_string());
    let [low_out, high_out] =
        ["low", "high"].map(|label| args.out.join(format!("{stem} {label}.npno")));
    refuse_input_as_output(&[&low_out, &high_out], &[&args.file])?;
    std::fs::create_dir_all(&args.out).map_err(|e| format!("{}: {e}", args.out.display()))?;
    for (label, half, path) in [("low", &low, low_out), ("high", &high, high_out)] {
        let bytes = to_bytes(half, &args.file)?;
        write_file(ui, &path, &bytes)?;
        let covered = covered_keys(half);
        ui.out(format!(
            "  {label}: {} stroke(s) over {} root(s), keys {}",
            half.strokes().len(),
            half.roots().len(),
            key_span(&covered),
        ));
        report_size(ui, original.len(), bytes.len());
    }
    ui.note("both halves keep the library's name; `drawbar-cli piano edit --name` changes it");
    Ok(())
}

/// One stroke a build reads.
enum StrokeFile<'a> {
    /// A WAV of its own, and what its name says the stroke is.
    File {
        path: PathBuf,
        root: u8,
        bank: Bank,
        layer: LayerTag,
    },
    /// A region of a take.
    Region(build::Stroke<'a>),
}

impl StrokeFile<'_> {
    /// The WAV the stroke has to itself, if it is not a region of a take.
    fn path(&self) -> Option<&Path> {
        match self {
            StrokeFile::File { path, .. } => Some(path),
            StrokeFile::Region(_) => None,
        }
    }

    fn root(&self) -> u8 {
        match self {
            StrokeFile::File { root, .. } => *root,
            StrokeFile::Region(stroke) => stroke.root,
        }
    }

    fn bank(&self) -> Bank {
        match self {
            StrokeFile::File { bank, .. } => *bank,
            StrokeFile::Region(stroke) => stroke.bank,
        }
    }

    fn layer(&self) -> LayerTag {
        match self {
            StrokeFile::File { layer, .. } => *layer,
            StrokeFile::Region(stroke) => stroke.layer,
        }
    }

    fn name(&self) -> String {
        match self {
            StrokeFile::File { path, .. } => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            StrokeFile::Region(stroke) => stroke.name(),
        }
    }

    /// Semitones the stroke is pitched by from its recording.
    fn shift(&self) -> i32 {
        match self {
            StrokeFile::File { .. } => 0,
            StrokeFile::Region(stroke) => stroke.shift,
        }
    }

    /// The stroke as an error names it.
    fn whose(&self) -> String {
        match self {
            StrokeFile::File { path, .. } => path.display().to_string(),
            StrokeFile::Region(stroke) => stroke.whose(),
        }
    }

    /// The stroke's audio raised by `gain`, then dithered to 16 bits where that changes it.
    fn pcm(&self, gain: f32) -> Result<wav::Pcm16, String> {
        match self {
            StrokeFile::File { path, .. } => {
                let mut pcm = crate::wav::pcm16(path)?;
                if gain != 1.0 {
                    let raised: Vec<f32> = (pcm.samples.iter())
                        .map(|&x| f32::from(x) / 32_768.0 * gain)
                        .collect();
                    let seed = build::dither_seed(self.root(), self.bank(), self.layer());
                    pcm.samples = wav::dithered(&raised, seed);
                }
                Ok(pcm)
            }
            StrokeFile::Region(stroke) => Ok(stroke.pcm(gain)),
        }
    }

    /// The stroke's loudest sample a library plays, at full scale 1, as
    /// [`build::played_peak`] finds it.
    fn peak(&self) -> Result<f32, String> {
        match self {
            StrokeFile::File { path, .. } => {
                let pcm = crate::wav::pcm16(path)?;
                let samples: Vec<f32> = (pcm.samples.iter())
                    .map(|&x| f32::from(x) / 32_768.0)
                    .collect();
                Ok(build::played_peak(
                    &samples,
                    usize::from(pcm.channels),
                    pcm.sample_loop,
                ))
            }
            StrokeFile::Region(stroke) => Ok(stroke.peak()),
        }
    }
}

/// The WAVs in a directory, with what their names say each one is, in stroke order.
fn stroke_files(dir: &Path) -> Result<Vec<StrokeFile<'static>>, String> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
        {
            continue;
        }
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let (root, bank, layer) = parse_stroke_name(&stem, Stem::None).ok_or_else(|| {
            format!(
                "{}: a WAV here must be named <root>-b<bank>-l<layer>.wav, as in \
                 060-b0-l00.wav for MIDI note 60, bank 0 (attack), layer 0, or \
                 <root>-b<bank>-v<value>.wav to give the layer value directly",
                path.display()
            )
        })?;
        out.push(StrokeFile::File {
            path,
            root,
            bank,
            layer,
        });
    }
    if out.is_empty() {
        return Err(format!("{}: no WAV to build a library from", dir.display()));
    }
    out.sort_by_key(|s| (s.root(), s.bank().code(), s.layer(), s.name()));
    Ok(out)
}

/// The gain each of a folder's `files` is raised or lowered by before it is coded: as a
/// take's regions are, where the library is `leveled`, so a folder of WAVs plays as loud
/// as a take, however loud its WAVs were normalized.
fn folder_gains(files: &[StrokeFile], leveled: bool) -> Result<Vec<f32>, String> {
    let peaks = (files.iter())
        .map(|file| Ok((file.bank(), file.peak()?)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(build::peak_gains(&peaks, leveled, &vec![None; files.len()]))
}

/// The layer value each file's stroke states in a `version` library, in the order the
/// files came in, as [`encode::layer_values`] reads their names.
///
/// A `v` name past [`Version::highest_played_layer`] is a stroke no velocity would
/// reach, and is refused by the file that names it.
fn layer_values(files: &[StrokeFile], version: Version) -> Result<Vec<u8>, String> {
    let named: Vec<(u8, Bank, LayerTag)> = files
        .iter()
        .map(|file| (file.root(), file.bank(), file.layer()))
        .collect();
    let values = encode::layer_values(&named, version).map_err(|clash| {
        let what = format!("root {} {}", note::name(clash.root), clash.bank.name());
        match clash.how {
            Clash::BothForms => format!(
                "{what} names some of its layers by index (l..) and some by value \
                 (v..); all layers of one root and bank must use the same form"
            ),
            Clash::Twice => format!("{what} names one of its layers twice"),
        }
    })?;
    let highest = version.highest_played_layer();
    for (file, &value) in files.iter().zip(&values) {
        if value > highest {
            return Err(format!(
                "{}: no velocity selects layer value {value}; {highest} is the largest a \
                 key of a format {} library ever sounds",
                file.whose(),
                version.number()
            ));
        }
    }
    Ok(values)
}

/// The rules a build follows, from the flags that set them, and `stated`, the kind the
/// takes state, where `--kind` says none.
fn build_rules(args: &BuildArgs, stated: Option<encode::Kind>) -> Result<encode::Rules, String> {
    let kind = args.kind.or(stated).unwrap_or_default();
    let tenths = (args.gain * 10.0).round();
    let gain = (tenths.is_finite() && (f64::from(i8::MIN)..=f64::from(i8::MAX)).contains(&tenths))
        .then_some(tenths as i8)
        .ok_or_else(|| {
            format!(
                "--gain {} dB is outside the -12.8 to 12.7 the field holds",
                args.gain
            )
        })?;
    let damper_top = match &args.damper_top {
        Some(key) => note::parse(key)?,
        None => kind.damper_top(),
    };
    let loop_fade = match args.loop_fade {
        Some(rate) => {
            let tenths = (rate * 10.0).round();
            (tenths.is_finite() && (0.0..=f64::from(u16::MAX)).contains(&tenths))
                .then_some(tenths as u16)
                .ok_or_else(|| {
                    format!("--loop-fade {rate} dB/s is outside the 0 to 6553.5 the rules hold")
                })?
        }
        None if args.no_decay => 0,
        None => kind.loop_fade(),
    };
    Ok(encode::Rules {
        version: args.format.into(),
        kind,
        gain,
        damper_top,
        loop_fade,
        decays: !args.no_decay,
    })
}

/// The kind `takes`, named `names`, state: the one they agree on, none where none
/// states one.
fn stated_kind(
    names: &[String],
    takes: &[(wav::Audio, wav::Marks, wav::Settings)],
) -> Result<Option<encode::Kind>, String> {
    let stated = names
        .iter()
        .zip(takes)
        .map(|(name, (_, _, settings))| (name.as_str(), settings));
    build::stated_kind(stated).map_err(|e| format!("{e}; pass --kind to choose"))
}

/// The strokes of `takes`, named `names`, ready for a `version` library, as
/// [`build::prepared`] makes them, noting each take built raw and each root pitched.
fn take_strokes<'a>(
    ui: &Ui,
    names: &'a [String],
    takes: &'a [(wav::Audio, wav::Marks, wav::Settings)],
    version: Version,
    leveled: bool,
) -> Result<Vec<build::Prepared<'a>>, String> {
    let inputs: Vec<build::Take> = names
        .iter()
        .zip(takes)
        .map(|(file, (audio, marks, settings))| {
            build::Take::stated(file, audio, marks, settings).map_err(|e| format!("{file}: {e}"))
        })
        .collect::<Result<_, String>>()?;
    for take in inputs.iter().filter(|take| !take.clean) {
        ui.note(format!("{}: built as recorded, not cleaned", take.file));
    }
    let prepared = build::prepared(&inputs, version, leveled).map_err(|e| e.to_string())?;
    for stroke in prepared.iter().map(|p| &p.stroke).filter(|s| s.shift != 0) {
        ui.note(format!(
            "{}: pitched {:+} semitones to a root of {}, to reach keys the take does not",
            stroke.whose(),
            stroke.shift,
            note::name(stroke.root)
        ));
    }
    Ok(prepared)
}
/// What [`recordings`] did to the strokes, for the notes a build prints.
#[derive(Default)]
struct Counts {
    clipped: usize,
    resampled: usize,
    looped: usize,
}

/// Each of `files` as the encoder takes it, at its layer value, scaled by its gain, with
/// its balance under its attack, printing a line for each.
fn recordings(
    ui: &Ui,
    files: &[StrokeFile],
    values: Vec<u8>,
    gains: Vec<f32>,
    balances: Vec<Option<f64>>,
) -> Result<(Vec<encode::Recording>, Counts), String> {
    let mut recordings = Vec::new();
    let mut counts = Counts::default();
    for (((file, layer), gain), under_attack) in files.iter().zip(values).zip(gains).zip(balances) {
        let pcm = file.pcm(gain)?;
        let (recording, clipped) = build::recording(
            &pcm,
            file.root(),
            file.bank(),
            layer,
            under_attack,
            file.shift(),
        )
        .map_err(|e| format!("{}: {e}", file.whose()))?;
        let sustain = recording.sustain;
        counts.looped += usize::from(sustain.is_some());
        counts.clipped += clipped;
        counts.resampled += usize::from(pcm.rate != codec::RATE);
        let frames = recording.channels.first().map_or(0, Vec::len);
        ui.out(format!(
            "  {:>26}  {:>6} {:>10} {:>5} {:>9} {:>8.3}{}{}",
            file.name(),
            note::name(file.root()),
            file.bank().name(),
            layer,
            frames,
            frames as f64 / f64::from(codec::RATE),
            if pcm.rate == codec::RATE {
                String::new()
            } else {
                format!("  from {} Hz", pcm.rate)
            },
            match sustain {
                Some(sustain) => format!(
                    "  loops {:.3} s from {:.3} s",
                    f64::from(sustain.length()) / f64::from(codec::RATE),
                    f64::from(sustain.start()) / f64::from(codec::RATE)
                ),
                None => String::new(),
            }
        ));
        recordings.push(recording);
    }
    Ok((recordings, counts))
}

pub fn build(ui: &Ui, args: BuildArgs) -> Result<(), String> {
    refuse_input_as_output(&[&args.out], &args.input)?;
    let takes = match args.input.as_slice() {
        [dir] if dir.is_dir() => Vec::new(),
        paths => paths
            .iter()
            .map(|path| match path.is_dir() {
                true => Err(format!(
                    "{}: a directory of WAVs is built on its own, not with takes",
                    path.display()
                )),
                false => crate::wav::take(path),
            })
            .collect::<Result<Vec<_>, String>>()?,
    };
    let names: Vec<String> = args.input.iter().map(|p| p.display().to_string()).collect();
    // --kind decides over what the takes state.
    let stated = match args.kind {
        None => stated_kind(&names, &takes)?,
        Some(_) => None,
    };
    let rules = build_rules(&args, stated)?;
    let version = rules.version;

    ui.out(ui.dim(format!(
        "  {:>26}  {:>6} {:>10} {:>5} {:>9} {:>8}",
        "wav", "root", "bank", "value", "frames", "seconds"
    )));
    // A format 6 build plays each stroke at its root's loudest layer, so a take's
    // strokes are pitched to reach every key and leveled.
    let leveled = version == Version::V6;
    let (files, values, gains, balances) = match takes.is_empty() {
        true => {
            let files = stroke_files(&args.input[0])?;
            let wavs: Vec<&Path> = files.iter().filter_map(StrokeFile::path).collect();
            refuse_input_as_output(&[&args.out], &wavs)?;
            let values = layer_values(&files, version)?;
            let gains = folder_gains(&files, leveled)?;
            let balances = vec![None; files.len()];
            (files, values, gains, balances)
        }
        false => {
            let prepared = take_strokes(ui, &names, &takes, version, leveled)?;
            let mut files = Vec::with_capacity(prepared.len());
            let (mut values, mut gains, mut balances) = (Vec::new(), Vec::new(), Vec::new());
            for p in prepared {
                files.push(StrokeFile::Region(p.stroke));
                values.push(p.value);
                gains.push(p.gain);
                balances.push(p.under_attack);
            }
            (files, values, gains, balances)
        }
    };
    let balanced = balances.iter().flatten().count();
    let shares = |at: usize| files[at].bank() == Bank::Release && balances[at].is_none();
    let (shared, own): (Vec<usize>, Vec<usize>) = (0..files.len())
        .filter(|&at| gains[at] != 1.0)
        .partition(|&at| shares(at));
    let (least, most) = own.iter().fold((1.0f32, 1.0f32), |(l, m), &at| {
        (l.min(gains[at]), m.max(gains[at]))
    });
    let shared_gain = shared.first().map(|&at| gains[at]);
    let raised = own.len();
    let (recordings, counts) = recordings(ui, &files, values, gains, balances)?;

    let options = encode::Options::new(&args.name).variant(&args.variant);
    let library = encode::build(&rules, &options, &recordings).map_err(|e| e.to_string())?;
    let bytes = to_bytes(&library, &args.out)?;
    write_file(ui, &args.out, &bytes)?;

    let covered = covered_keys(&library);
    ui.out(format!(
        "  {} stroke(s) over {} root(s), {} channel(s); keys {}",
        library.strokes().len(),
        library.roots().len(),
        library.channels(),
        key_span(&covered),
    ));
    let Counts {
        clipped,
        resampled,
        looped,
    } = counts;
    if resampled > 0 {
        ui.note(format!(
            "{resampled} WAV(s) were resampled to the {} Hz rate the instrument plays at",
            codec::RATE
        ));
    }
    if balanced > 0 {
        ui.note(balance_note(balanced));
    }
    if let Some(gain) = shared_gain {
        ui.note(format!(
            "{} release(s) with no attack in the same WAV share one gain of {:+.1} dB \
             and one trim, which keep their recorded balance",
            shared.len(),
            20.0 * gain.log10()
        ));
    }
    if raised > 0 {
        ui.note(format!(
            "{raised} stroke(s) were brought to a {TAKE_PEAK_DB} dBFS peak, by {:+.1} to \
             {:+.1} dB, before rounding to 16 bits, so every root plays as loud as the others",
            20.0 * least.log10(),
            20.0 * most.log10()
        ));
    }
    if !rules.decays {
        ui.note("held notes do not fade from note-on; each has its recording's own decay");
    }
    if looped > 0 {
        ui.note(format!(
            "{looped} stroke(s) loop where their WAV's smpl chunk says while the key is held"
        ));
        ui.note(match rules.loop_fade {
            0 => "a held loop keeps its level until the key is released".to_string(),
            tenths => format!(
                "a held loop fades {:.1} dB/s at C4, faster up the keyboard",
                f64::from(tenths) / 10.0
            ),
        });
    }
    if clipped > 0 {
        ui.note(format!(
            "{clipped} resampled sample(s) clipped at the 16-bit limit; the source is \
             loud enough that the resampling filter overshoots"
        ));
    }
    ui.note(format!(
        "{} uses playback rules: each stroke decaying as the instrument's own pianos of \
         its kind do, {}, a fade at key-up, {:+.1} dB of library gain, and the damper \
         reaching {}",
        args.out.display(),
        match version {
            Version::V5 => "each stroke trimmed by its own layer value",
            Version::V6 =>
                "each layer trimmed to its root's loudest, softer layers lifted as its kind's are",
        },
        f64::from(rules.gain) / 10.0,
        damper_reach(rules.damper_top),
    ));
    Ok(())
}

/// How a build levels the `balanced` releases recorded with their attacks, for the line it
/// prints.
fn balance_note(balanced: usize) -> String {
    format!(
        "{balanced} release(s) play at their recorded level under their own attack, \
         lifted by at most {:.0} dB toward {:.0} dB under it",
        encode::RELEASE_LIFT,
        encode::RELEASE_NEAREST
    )
}

/// What a `damper_top` reaches, for the line a build prints.
fn damper_reach(top: u8) -> String {
    match top >= encode::ALL_KEYS_DAMPED {
        true => "every key".to_string(),
        false => format!("{} and below", note::name(top)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn piano(argv: &[&str]) -> Result<crate::PianoAction, clap::error::ErrorKind> {
        match crate::Cli::try_parse_from([&["drawbar-cli", "piano"], argv].concat()) {
            Ok(crate::Cli {
                command: crate::Command::Piano { action },
                ..
            }) => Ok(action),
            Ok(_) => panic!("{argv:?} parsed as another noun"),
            Err(e) => Err(e.kind()),
        }
    }

    #[test]
    fn kind_takes_each_kind_by_the_word_a_take_states_it_with() {
        for kind in encode::Kind::ALL {
            let argv = [
                "build",
                "in",
                "--kind",
                kind.word(),
                "--name",
                "N",
                "-o",
                "o.npno",
            ];
            let Ok(crate::PianoAction::Build(args)) = piano(&argv) else {
                panic!("--kind {} did not parse", kind.word());
            };
            assert_eq!(args.kind, Some(kind));
        }
        assert_eq!(
            piano(&["build", "in", "--kind", "harp", "--name", "N", "-o", "o.npno"]).err(),
            Some(clap::error::ErrorKind::InvalidValue)
        );
    }

    #[test]
    fn no_decay_holds_notes_and_cannot_be_given_a_loop_fade() {
        let build = |extra: &[&str]| {
            let argv = [
                &[
                    "build", "in", "--kind", "grand", "--name", "N", "-o", "o.npno",
                ],
                extra,
            ]
            .concat();
            match piano(&argv) {
                Ok(crate::PianoAction::Build(args)) => Ok(build_rules(&args, None).unwrap()),
                Ok(_) => panic!("{argv:?} parsed as another verb"),
                Err(kind) => Err(kind),
            }
        };
        let held = build(&["--no-decay"]).unwrap();
        assert!(!held.decays);
        assert_eq!(held.loop_fade, 0, "its loops held too");
        let plain = build(&[]).unwrap();
        assert!(plain.decays);
        assert_eq!(plain.loop_fade, encode::Kind::Grand.loop_fade());
        assert_eq!(
            build(&["--no-decay", "--loop-fade", "2"]).err(),
            Some(clap::error::ErrorKind::ArgumentConflict)
        );
    }

    #[test]
    fn a_bank_is_named_as_the_format_spells_it_and_attack_is_never_dropped() {
        let trim = |bank| match piano(&["trim", "in.npno", "-o", "out.npno", "--drop-bank", bank]) {
            Ok(crate::PianoAction::Trim(args)) => Ok(args.drop_bank),
            Ok(_) => panic!("--drop-bank {bank} parsed as another verb"),
            Err(kind) => Err(kind),
        };
        assert_eq!(trim("resonance"), Ok(vec![Bank::Resonance]));
        assert_eq!(trim("release"), Ok(vec![Bank::Release]));
        assert_eq!(trim("attack"), Err(clap::error::ErrorKind::InvalidValue));
    }

    fn wav(root: u8, bank: Bank, layer: LayerTag) -> StrokeFile<'static> {
        StrokeFile::File {
            path: PathBuf::new(),
            root,
            bank,
            layer,
        }
    }

    /// `v255` parses, but no key would ever sound it, so the name is refused instead of
    /// building a stroke nothing plays.
    #[test]
    fn a_named_layer_value_no_velocity_selects_is_refused() {
        for version in Version::ALL {
            let highest = version.highest_played_layer();
            let named =
                |value| layer_values(&[wav(60, Bank::Attack, LayerTag::Value(value))], version);
            assert_eq!(named(highest).unwrap(), [highest]);
            let refused = named(highest + 1).unwrap_err();
            assert!(refused.contains("no velocity selects"), "{refused}");
            assert!(refused.contains(&highest.to_string()), "{refused}");
        }
    }

    #[test]
    fn one_root_and_bank_names_its_layers_one_way() {
        let mixed = [
            wav(60, Bank::Attack, LayerTag::Index(0)),
            wav(60, Bank::Attack, LayerTag::Value(12)),
        ];
        let refused = layer_values(&mixed, Version::V6).unwrap_err();
        assert!(refused.contains("C4 attack"), "{refused}");

        let twice = [
            wav(60, Bank::Attack, LayerTag::Index(0)),
            wav(60, Bank::Attack, LayerTag::Index(0)),
        ];
        assert!(
            layer_values(&twice, Version::V6).is_err(),
            "a layer named twice"
        );
    }

    #[test]
    fn a_layer_count_and_an_explicit_list_are_told_apart() {
        assert_eq!(parse_layers("2").unwrap(), Layers::Loudest(2));
        assert_eq!(
            parse_layers("=0,3,7").unwrap(),
            Layers::Only([0, 3, 7].into_iter().collect())
        );
        assert!(parse_layers("0").is_err(), "keeping no layer is a mistake");
        assert!(parse_layers("=").is_err());
        assert!(parse_layers("two").is_err());
    }

    #[test]
    fn a_range_takes_note_names_at_either_end() {
        assert_eq!(parse_range("C2..C6").unwrap(), (36, 84));
        assert_eq!(parse_range("36..84").unwrap(), (36, 84));
        assert!(
            parse_range("C6..C2").is_err(),
            "an inverted range is refused"
        );
        assert!(parse_range("C2").is_err());
    }

    #[test]
    fn a_tune_value_reads_units_by_default_and_cents_on_request() {
        assert_eq!(parse_tune("-4").unwrap(), -4);
        assert_eq!(parse_tune("+3").unwrap(), 3);
        // 2.1 cents at 0.7 cents a unit.
        assert_eq!(parse_tune("2.1c").unwrap(), 3);
        assert!(parse_tune("400c").is_err());
        assert!(parse_tune("loud").is_err());
    }

    /// A cent count that is not a number cannot round to one: `nan` and `inf` parse as
    /// floats, and rounding them would silently tune the key to 0.
    #[test]
    fn a_cent_count_that_is_not_finite_is_refused_rather_than_rounded() {
        for bad in ["nanc", "NaNc", "infc", "-infc"] {
            assert!(parse_tune(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_pair_splits_on_the_first_equals_and_reads_its_key_as_a_note() {
        assert_eq!(split_pair("C4=60", "map").unwrap(), (60, "60"));
        assert_eq!(split_pair("60=-", "map").unwrap(), (60, "-"));
        assert!(split_pair("C4", "map").is_err());
    }

    /// Every verb that takes a key reads it here, so a key the tables cannot hold is
    /// refused before it reaches a transform.
    #[test]
    fn a_key_past_the_midi_range_is_refused_at_every_flag_that_takes_one() {
        assert!(split_pair("127=3", "tune").is_ok());
        assert!(split_pair("128=3", "tune").is_err());
        assert!(split_pair("128=C4", "map").is_err());
        assert!(note::parse("128").is_err(), "--at and --map's root");
        assert_eq!(parse_range("0..127").unwrap(), (0, 127));
        assert!(parse_range("0..128").is_err());
    }

    /// A decaying stereo tone of `frames` at `hz`, at a rate the instrument plays.
    fn tone(hz: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let t = i as f64 / f64::from(codec::RATE);
                let x = (std::f64::consts::TAU * hz * t).sin() * (-3.0 * t).exp() * 0.4;
                [x as f32, (x * 0.7) as f32]
            })
            .collect()
    }

    fn build_from(input: &Path, out: &Path) -> Result<Vec<u8>, String> {
        build_as(input, out, "6")
    }

    fn build_as(input: &Path, out: &Path, format: &str) -> Result<Vec<u8>, String> {
        let (input, out) = (input.to_str().unwrap(), out.to_str().unwrap());
        let Ok(crate::PianoAction::Build(args)) = piano(&[
            "build",
            input,
            "--name",
            "Take",
            "--kind",
            "wurlitzer",
            "--format",
            format,
            "-o",
            out,
        ]) else {
            panic!("build did not parse");
        };
        build(&Ui::piped(), args)?;
        Ok(std::fs::read(out).unwrap())
    }

    /// A take at `path`, 24-bit, of `audio` with `marks`, as a build reads it back.
    fn write_take(path: &Path, audio: &wav::Audio, marks: &wav::Marks) -> wav::Audio {
        let deep = wav::write(audio, wav::Encoding::Int { bits: 24 }).unwrap();
        std::fs::write(path, wav::with_marks(&deep, marks).unwrap()).unwrap();
        wav::read(&deep).unwrap()
    }

    /// The regions of `take` written into `dir` as 16-bit WAVs of their own, at their
    /// take's level, cleaned and their loops shaped as a take's build does it.
    fn write_cuts(dir: &Path, take: &wav::Audio, marks: &wav::Marks) {
        std::fs::create_dir(dir).unwrap();
        let noise = drawbar_format::take::clean::Noise::of(
            &drawbar_format::take::plan::mono(take),
            take.rate,
            drawbar_format::take::detect::Floor::Take,
        );
        for (found, sample_loop) in marks.regions_with_loops().unwrap() {
            let (root, bank, layer) = parse_stroke_name(&found.label, Stem::None).unwrap();
            let frames = noise.stroke(
                &take.samples,
                usize::from(take.channels),
                found.start as usize,
                found.frames as usize,
                drawbar_format::take::clean::f0(root),
            );
            let pcm = build::cut(
                take,
                &frames,
                bank,
                sample_loop,
                None,
                1.0,
                build::dither_seed(root, bank, layer),
            );
            let file = wav::pcm16(&pcm.samples, pcm.rate, pcm.channels).unwrap();
            let loops = wav::Marks {
                regions: vec![],
                loops: sample_loop.into_iter().collect(),
            };
            let file = wav::with_marks(&file, &loops).unwrap();
            std::fs::write(dir.join(format!("{}.wav", found.label)), file).unwrap();
        }
    }

    fn region(start: u32, frames: u32, label: &str) -> wav::Region {
        wav::Region {
            start,
            frames,
            label: label.into(),
        }
    }

    /// The RFC's equivalence: a take's regions build the strokes their audio, cut into
    /// WAVs of their own, builds. A format 5 library plays each stroke at its own
    /// level, so nothing is raised.
    #[test]
    fn a_takes_regions_build_what_the_same_cuts_as_wavs_build() {
        let dir = crate::edit::tests::scratch("piano-take");
        let mut samples = tone(261.6, 9_000);
        samples.extend(tone(329.6, 8_000));
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples,
        };
        let marks = wav::Marks {
            regions: vec![
                region(100, 7_900, "060-b0-l00"),
                region(8_000, 1_000, "060-b2-l00"),
                region(9_000, 8_000, "064-b0-l00"),
            ],
            loops: vec![wav::Loop::forward(5_000, 6_999)],
        };
        let path = dir.join("take.wav");
        let take = write_take(&path, &audio, &marks);
        write_cuts(&dir.join("cuts"), &take, &marks);

        let from_take = build_as(&path, &dir.join("take.npno"), "5").unwrap();
        let from_cuts = build_as(&dir.join("cuts"), &dir.join("cuts.npno"), "5").unwrap();
        assert!(
            from_take == from_cuts,
            "the take built another library than its cuts"
        );

        // The cuts above go through the build's own cleaning and shaping, so what the
        // take holds is checked against the take itself too: each region's stroke, as
        // long as the region or up to its loop's end and padded to a whole block, with
        // the loop where it was, and each attack handed to the encoder as loud as the
        // region recorded.
        let (_, piano) = read(&dir.join("take.npno")).unwrap();
        let library = piano.library().unwrap();
        let block =
            codec::block_frames(codec::MIN_WIDTH, library.block_bytes(), 2) - codec::OVERLAP;
        let strokes: Vec<_> = library
            .strokes()
            .iter()
            .map(|s| {
                (
                    s.root,
                    s.bank(),
                    s.sustain().map(|l| (l.start(), l.length())),
                )
            })
            .collect();
        assert_eq!(
            strokes,
            [
                (60, Some(Bank::Attack), Some((4_900, 2_000))),
                (60, Some(Bank::Release), None),
                (64, Some(Bank::Attack), None),
            ],
            "the loop is counted from its region's start"
        );
        for (found, frames) in library.strokes().iter().zip([6_900, 1_000, 8_000]) {
            let padding = found
                .frames()
                .checked_sub(frames)
                .expect("no frame is lost");
            assert!(padding < block as u32, "{padding} frames past the region");
        }
        let recordings = take_recordings(&path, Version::V5, false);
        for (stroke, start, frames) in [(0, 100, 6_900), (2, 9_000, 8_000)] {
            let built =
                loudest(&recording_for(&recordings, &library.strokes()[stroke]).channels[0]);
            let recorded = loudest(
                &audio.samples[2 * start..2 * (start + frames)]
                    .iter()
                    .step_by(2)
                    .map(|&v| (f64::from(v) * 32_767.0) as i16)
                    .collect::<Vec<_>>(),
            );
            assert!(
                (built - recorded).abs() < 0.5,
                "stroke {stroke} plays {built:.2} dB, recorded {recorded:.2}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_map_routing_a_key_more_than_a_semitone_above_its_root_is_refused() {
        let dir = crate::edit::tests::scratch("piano-map-above");
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples: tone(261.6, 9_000),
        };
        let marks = wav::Marks {
            regions: vec![region(0, 9_000, "060-b0-l00")],
            loops: Vec::new(),
        };
        let take = dir.join("take.wav");
        write_take(&take, &audio, &marks);
        let built = dir.join("take.npno");
        build_as(&take, &built, "5").unwrap();
        let out = dir.join("mapped.npno");
        let mapped = |map: &str| {
            let argv = ["edit", built.to_str().unwrap(), "--map", map, "-o"];
            let Ok(crate::PianoAction::Edit(args)) =
                piano(&[&argv[..], &[out.to_str().unwrap()]].concat())
            else {
                panic!("edit did not parse");
            };
            edit(&Ui::piped(), args)
        };

        assert_eq!(
            mapped("62=60").unwrap_err(),
            "--map 62=60: value key 62 is outside the keys at most 1 semitone above root 60"
        );
        assert!(!out.exists(), "a refused map writes nothing");
        mapped("61=60").unwrap();
        mapped("40=60").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The CLI builds a take as [`build::prepared`] prepares it, the steps drawbar
    /// shares: the same library, byte for byte, from rules at format 6, leveled and
    /// pitched out to every key.
    #[test]
    fn a_take_builds_as_the_shared_steps_prepare_it() {
        let dir = crate::edit::tests::scratch("piano-take-shared");
        let mut samples = tone(261.6, 9_000);
        samples.extend(tone(329.6, 8_000));
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples,
        };
        let marks = wav::Marks {
            regions: vec![
                region(100, 7_900, "060-b0-v00"),
                region(8_000, 1_000, "060-b2-v00"),
                region(9_000, 8_000, "064-b0-v00"),
            ],
            loops: vec![wav::Loop::forward(5_000, 6_999)],
        };
        let path = dir.join("take.wav");
        write_take(&path, &audio, &marks);
        let from_cli = build_from(&path, &dir.join("take.npno")).unwrap();

        let (take, marks, settings) = crate::wav::take(&path).unwrap();
        let name = path.display().to_string();
        let inputs = [build::Take::stated(&name, &take, &marks, &settings).unwrap()];
        let prepared = build::prepared(&inputs, Version::V6, true).unwrap();
        let recordings: Vec<encode::Recording> =
            prepared.iter().map(|p| p.recording().unwrap().0).collect();
        let Ok(crate::PianoAction::Build(args)) = piano(&[
            "build",
            "x.wav",
            "--name",
            "Take",
            "--kind",
            "wurlitzer",
            "--format",
            "6",
            "-o",
            "x.npno",
        ]) else {
            panic!("build did not parse");
        };
        let library = encode::build(
            &build_rules(&args, None).unwrap(),
            &encode::Options::new("Take").variant(&args.variant),
            &recordings,
        )
        .unwrap();
        assert!(
            to_bytes(&library, &dir.join("shared.npno")).unwrap() == from_cli,
            "the CLI built another library than the shared steps"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `--no-decay` builds every stroke, its key-off too, with a flat decay ladder, where
    /// the kind's own rules fade its attacks.
    #[test]
    fn no_decay_builds_flat_ladders_on_every_stroke() {
        let dir = crate::edit::tests::scratch("piano-take-no-decay");
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples: tone(261.6, 9_000),
        };
        let marks = wav::Marks {
            regions: vec![
                region(100, 7_900, "060-b0-v00"),
                region(8_000, 1_000, "060-b2-v00"),
            ],
            loops: Vec::new(),
        };
        let path = dir.join("take.wav");
        write_take(&path, &audio, &marks);
        let ladders = |extra: &[&str]| -> Vec<[u32; drawbar_format::formats::npno::DECAYS]> {
            let out = dir.join("take.npno");
            let mut argv = vec![
                "build",
                path.to_str().unwrap(),
                "--name",
                "Take",
                "--kind",
                "grand",
                "-o",
                out.to_str().unwrap(),
            ];
            argv.extend_from_slice(extra);
            let Ok(crate::PianoAction::Build(args)) = piano(&argv) else {
                panic!("build did not parse");
            };
            build(&Ui::piped(), args).unwrap();
            let (_, piano) = read(&out).unwrap();
            let library = piano.library().unwrap();
            library.strokes().iter().map(|s| s.ladder()).collect()
        };
        let flat = |ladder: &[u32; drawbar_format::formats::npno::DECAYS]| {
            ladder.iter().all(|&entry| entry == ladder[0])
        };
        let held = ladders(&["--no-decay"]);
        assert!(
            held.len() >= 2,
            "an attack and its key-off, pitched out too"
        );
        assert!(held.iter().all(flat), "{held:x?}");
        assert!(!ladders(&[]).iter().all(flat), "a grand's attack fades");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A take states its kind and whether it is cleaned, as drawbar's take editor saves
    /// them: a build files the library as that kind where `--kind` says none, builds a
    /// take set to raw from its regions as recorded, and refuses takes whose kinds
    /// disagree, or one stating a value this version does not know.
    #[test]
    fn a_take_s_own_settings_choose_its_kind_and_whether_it_is_cleaned() {
        let dir = crate::edit::tests::scratch("piano-take-settings");
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples: tone(261.6, 9_000),
        };
        let marks = wav::Marks {
            regions: vec![region(100, 7_900, "060-b0-l00")],
            loops: Vec::new(),
        };
        let path = dir.join("take.wav");
        let take = write_take(&path, &audio, &marks);
        let settings = |kind: &str, clean: bool| wav::Settings {
            kind: Some(kind.into()),
            clean: Some(clean),
            ..wav::Settings::default()
        };
        let stated = |path: &Path, settings: &wav::Settings| {
            let bytes = std::fs::read(path).unwrap();
            std::fs::write(path, wav::with_settings(&bytes, settings).unwrap()).unwrap();
        };
        stated(&path, &settings("electric-piano", false));
        let built = |inputs: &[&Path], out: &Path| {
            let mut words = vec!["build".to_string()];
            words.extend(inputs.iter().map(|path| path.to_str().unwrap().to_string()));
            words.extend(
                [
                    "--name",
                    "Take",
                    "--format",
                    "5",
                    "-o",
                    out.to_str().unwrap(),
                ]
                .map(String::from),
            );
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let Ok(crate::PianoAction::Build(args)) = piano(&words) else {
                panic!("build did not parse");
            };
            build(&Ui::piped(), args).map(|()| std::fs::read(out).unwrap())
        };
        let raw = built(&[&path], &dir.join("raw.npno")).unwrap();
        let (_, piano_lib) = read(&dir.join("raw.npno")).unwrap();
        assert_eq!(
            piano_lib.library().unwrap().kind_code(),
            encode::Kind::ElectricPiano.code(),
            "filed as the kind the take states"
        );

        let cuts = dir.join("cuts");
        std::fs::create_dir(&cuts).unwrap();
        let (found, _) = marks.regions_with_loops().unwrap()[0];
        let channels = usize::from(take.channels);
        let frames = &take.samples
            [found.start as usize * channels..(found.start + found.frames) as usize * channels];
        let pcm = build::cut(
            &take,
            frames,
            Bank::Attack,
            None,
            None,
            1.0,
            build::dither_seed(60, Bank::Attack, LayerTag::Index(0)),
        );
        let file = wav::pcm16(&pcm.samples, pcm.rate, pcm.channels).unwrap();
        std::fs::write(cuts.join("060-b0-l00.wav"), file).unwrap();
        let mut words = vec![
            "build",
            cuts.to_str().unwrap(),
            "--name",
            "Take",
            "--kind",
            "electric-piano",
        ];
        let out = dir.join("cuts.npno");
        words.extend(["--format", "5", "-o", out.to_str().unwrap()]);
        let Ok(crate::PianoAction::Build(args)) = piano(&words) else {
            panic!("build did not parse");
        };
        build(&Ui::piped(), args).unwrap();
        assert!(
            raw == std::fs::read(&out).unwrap(),
            "a raw take builds its regions as recorded"
        );

        let other = dir.join("other.wav");
        let softer = wav::Marks {
            regions: vec![region(100, 7_900, "060-b0-l01")],
            loops: Vec::new(),
        };
        write_take(&other, &audio, &softer);
        stated(&other, &settings("grand", true));
        let refused = built(&[&path, &other], &dir.join("both.npno")).unwrap_err();
        assert!(
            refused.contains("electric-piano") && refused.contains("grand"),
            "{refused}"
        );
        let later = dir.join("later.wav");
        write_take(&later, &audio, &softer);
        stated(&later, &wav::Settings::parse("floor=loud").unwrap());
        let refused = built(&[&path, &later], &dir.join("later.npno")).unwrap_err();
        assert!(
            refused.contains("later.wav") && refused.contains("floor=loud"),
            "{refused}"
        );
        let out = dir.join("chosen.npno");
        let mut words = vec!["build", path.to_str().unwrap(), other.to_str().unwrap()];
        words.extend(["--name", "Take", "--kind", "grand"]);
        words.extend(["-o", out.to_str().unwrap()]);
        let Ok(crate::PianoAction::Build(args)) = piano(&words) else {
            panic!("build did not parse");
        };
        let both = build(&Ui::piped(), args);
        assert!(both.is_ok(), "--kind decides the kind: {both:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The most power any 10 ms of `lane` holds, in decibels.
    fn loudest(lane: &[i16]) -> f64 {
        let power = lane
            .windows(codec::RATE as usize / 100)
            .map(|window| window.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>())
            .fold(0.0, f64::max);
        10.0 * power.log10()
    }

    /// What the build of the take at `path` hands the encoder.
    fn take_recordings(path: &Path, version: Version, leveled: bool) -> Vec<encode::Recording> {
        let names = [path.display().to_string()];
        let takes = [crate::wav::take(path).unwrap()];
        take_strokes(&Ui::piped(), &names, &takes, version, leveled)
            .unwrap()
            .iter()
            .map(|prepared| prepared.recording().unwrap().0)
            .collect()
    }

    /// The directory of WAVs at `dir` built into `out` as a format 6 library with each WAV
    /// at its own level, unleveled, and what the build handed the encoder.
    fn unleveled_build(dir: &Path, out: &Path) -> Vec<encode::Recording> {
        let files = stroke_files(dir).unwrap();
        let values = layer_values(&files, Version::V6).unwrap();
        let count = files.len();
        let (recordings, _) = recordings(
            &Ui::piped(),
            &files,
            values,
            vec![1.0; count],
            vec![None; count],
        )
        .unwrap();
        let Ok(crate::PianoAction::Build(args)) = piano(&[
            "build",
            "x",
            "--name",
            "Take",
            "--kind",
            "wurlitzer",
            "--format",
            "6",
            "-o",
            "x",
        ]) else {
            panic!("build did not parse");
        };
        let library = encode::build(
            &build_rules(&args, None).unwrap(),
            &encode::Options::new("Take").variant(&args.variant),
            &recordings,
        )
        .unwrap();
        std::fs::write(out, to_bytes(&library, out).unwrap()).unwrap();
        recordings
    }

    /// The recording `stroke` was encoded from.
    fn recording_for<'a>(
        recordings: &'a [encode::Recording],
        stroke: &npno::Stroke<'_>,
    ) -> &'a encode::Recording {
        recordings
            .iter()
            .find(|r| {
                (r.root, Some(r.bank), r.layer) == (stroke.root, stroke.bank(), stroke.layer())
            })
            .expect("every stroke is encoded from a recording")
    }

    /// Each stroke of the library at `path`, encoded from `recordings`: the peak of its
    /// recording, and the decibels it plays at, the loudest 10 ms of that recording
    /// less its stored trim, as the level rule measures it.
    fn stroke_levels(path: &Path, recordings: &[encode::Recording]) -> Vec<(i16, f64)> {
        let (_, piano) = read(path).unwrap();
        let library = piano.library().unwrap();
        library
            .strokes()
            .iter()
            .map(|stroke| {
                let lane = &recording_for(recordings, stroke).channels[0];
                let peak = lane.iter().map(|v| v.saturating_abs()).max().unwrap();
                (peak, loudest(lane) - f64::from(stroke.trim()) / 10.0)
            })
            .collect()
    }

    /// A folder of WAVs normalized near full scale is brought to the peak a take's regions
    /// are, as a take would be; releases in files of their own share one gain, so they keep
    /// their balance with each other.
    #[test]
    fn a_folder_of_wavs_is_leveled_as_a_take_is() {
        let dir = crate::edit::tests::scratch("piano-folder-levels");
        let scaled =
            |frames: Vec<f32>, by: f32| -> Vec<f32> { frames.iter().map(|x| x * by).collect() };
        let write = |name: &str, samples: Vec<f32>| {
            let audio = wav::Audio {
                rate: codec::RATE,
                channels: 2,
                samples,
            };
            std::fs::write(
                dir.join(name),
                wav::write(&audio, wav::Encoding::Int { bits: 16 }).unwrap(),
            )
            .unwrap();
        };
        write("060-b0-l00.wav", scaled(tone(261.6, 9_000), 2.2));
        write("064-b0-l00.wav", scaled(tone(329.6, 9_000), 0.5));
        write("060-b2-l00.wav", scaled(tone(261.6, 2_000), 0.4));
        write("064-b2-l00.wav", scaled(tone(329.6, 2_000), 0.2));
        let files = stroke_files(&dir).unwrap();
        let gains = folder_gains(&files, true).unwrap();
        let peaks: Vec<f64> = (files.iter().zip(&gains))
            .map(|(file, &gain)| {
                let pcm = file.pcm(gain).unwrap();
                let peak = pcm.samples.iter().map(|x| x.unsigned_abs()).max().unwrap();
                20.0 * (f64::from(peak) / 32_768.0).log10()
            })
            .collect();
        let at = |name: &str| files.iter().position(|f| f.name() == name).unwrap();
        for attack in ["060-b0-l00.wav", "064-b0-l00.wav"] {
            assert!(
                (peaks[at(attack)] - TAKE_PEAK_DB).abs() < 0.05,
                "{attack} peaks at {:.2} dBFS",
                peaks[at(attack)]
            );
        }
        assert!((peaks[at("060-b2-l00.wav")] - TAKE_PEAK_DB).abs() < 0.05);
        let apart = peaks[at("060-b2-l00.wav")] - peaks[at("064-b2-l00.wav")];
        assert!(
            (apart - 20.0 * 2f64.log10()).abs() < 0.1,
            "the releases play {apart:.2} dB apart"
        );
        assert_eq!(
            folder_gains(&files, false).unwrap(),
            vec![1.0; files.len()],
            "a format 5 library plays each WAV at its own level"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A WAV's audio after its loop end is never played, so a click there leaves its
    /// level as it is: two roots peaking alike up to their loop ends get one gain.
    #[test]
    fn a_folder_wav_is_leveled_on_the_audio_it_plays() {
        let dir = crate::edit::tests::scratch("piano-folder-played-peak");
        let write = |name: &str, samples: Vec<f32>| {
            let audio = wav::Audio {
                rate: codec::RATE,
                channels: 2,
                samples,
            };
            let file = wav::write(&audio, wav::Encoding::Int { bits: 16 }).unwrap();
            let loops = wav::Marks {
                regions: vec![],
                loops: vec![wav::Loop::forward(5_000, 6_999)],
            };
            std::fs::write(dir.join(name), wav::with_marks(&file, &loops).unwrap()).unwrap();
        };
        let quiet = |hz| tone(hz, 9_000).iter().map(|x| x / 4.0).collect::<Vec<_>>();
        let mut clicked = quiet(329.6);
        clicked[2 * 8_500] = 1.0;
        write("060-b0-l00.wav", quiet(261.6));
        write("064-b0-l00.wav", clicked);
        let files = stroke_files(&dir).unwrap();
        let gains = folder_gains(&files, true).unwrap();
        let apart = 20.0 * (gains[0] / gains[1]).log10();
        assert!(
            apart.abs() < 0.1,
            "the roots are raised {apart:.2} dB apart"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A loud click just past a quiet WAV's loop end, clipped by the gain that levels what
    /// plays, reaches none of the audio a library codes from a WAV resampled to the
    /// instrument's rate, and counts as no resampled sample clipped.
    #[test]
    fn a_click_past_a_loop_end_reaches_nothing_a_library_codes() {
        let built = |click: bool| {
            let dir = crate::edit::tests::scratch(&format!("piano-folder-click-{click}"));
            let mut samples: Vec<f32> = tone(261.6, 9_000).iter().map(|x| x / 10.0).collect();
            if click {
                samples[2 * 7_000..2 * 7_003].fill(1.0);
            }
            let audio = wav::Audio {
                rate: 44_100,
                channels: 2,
                samples,
            };
            let file = wav::write(&audio, wav::Encoding::Int { bits: 16 }).unwrap();
            let loops = wav::Marks {
                regions: vec![],
                loops: vec![wav::Loop::forward(5_000, 6_999)],
            };
            let path = dir.join("060-b0-l00.wav");
            std::fs::write(path, wav::with_marks(&file, &loops).unwrap()).unwrap();
            let files = stroke_files(&dir).unwrap();
            let gains = folder_gains(&files, true).unwrap();
            let (mut made, counts) =
                recordings(&Ui::piped(), &files, vec![0], gains, vec![None]).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            let made = made.remove(0);
            let end = made.sustain.unwrap().end() as usize;
            let coded: Vec<Vec<i16>> = (made.channels.iter())
                .map(|channel| channel[..end].to_vec())
                .collect();
            (coded, counts.clipped)
        };
        let (clean, clicked) = (built(false), built(true));
        let moved = (clean.0.iter().flatten().zip(clicked.0.iter().flatten()))
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .filter(|&moved| moved != 0)
            .collect::<Vec<_>>();
        assert_eq!(
            moved, [0; 0],
            "how far each coded sample the click changed moved"
        );
        assert_eq!(clicked.1, 0, "resampled samples counted clipped");
    }

    /// A soft layer and a release, 32 dB under their root's loudest layer, are raised
    /// to its peak before rounding. The soft layer still plays as loud against it as
    /// unraised, and the release, which the WAVs' build plays under the loudest attack,
    /// plays at its recorded balance lifted by `release_under`: 14 dB under its attack.
    #[test]
    fn a_takes_soft_regions_are_raised_without_changing_how_loud_they_play() {
        let dir = crate::edit::tests::scratch("piano-take-raise");
        let soft = |hz, frames| {
            tone(hz, frames)
                .iter()
                .map(|x| x / 40.0)
                .collect::<Vec<_>>()
        };
        let gap = || vec![0.0f32; 2 * 9_000];
        let mut samples = tone(261.6, 9_000);
        samples.extend(gap());
        samples.extend(soft(261.6, 9_000));
        samples.extend(gap());
        samples.extend(soft(261.6, 2_000));
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples,
        };
        let marks = wav::Marks {
            regions: vec![
                region(0, 9_000, "060-b0-l00"),
                region(18_000, 9_000, "060-b0-l01"),
                region(36_000, 2_000, "060-b2-l00"),
            ],
            loops: vec![],
        };
        let path = dir.join("take.wav");
        let take = write_take(&path, &audio, &marks);
        write_cuts(&dir.join("cuts"), &take, &marks);
        build_from(&path, &dir.join("take.npno")).unwrap();

        let raised = stroke_levels(
            &dir.join("take.npno"),
            &take_recordings(&path, Version::V6, true),
        );
        let unraised = stroke_levels(
            &dir.join("cuts.npno"),
            &unleveled_build(&dir.join("cuts"), &dir.join("cuts.npno")),
        );
        for stroke in 1..raised.len() {
            let under = 20.0 * (f64::from(raised[0].0) / f64::from(raised[stroke].0)).log10();
            assert!(
                under < 0.5,
                "stroke {stroke} peaks {under:.1} dB under its root's"
            );
        }
        let against = |levels: &[(i16, f64)], stroke: usize| levels[stroke].1 - levels[0].1;
        assert!(
            (against(&raised, 1) - against(&unraised, 1)).abs() < 0.15,
            "the soft layer plays {:.2} dB against its root raised, {:.2} unraised",
            against(&raised, 1),
            against(&unraised, 1)
        );
        let recorded = 20.0 * 40f64.log10();
        assert!(
            (against(&raised, 2) + encode::release_under(recorded)).abs() < 0.15,
            "the release plays {:.2} dB against its attack",
            against(&raised, 2)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_build_says_how_far_it_lifts_a_takes_releases() {
        let quiet = 100.0;
        let lift = quiet - encode::release_under(quiet);
        let nearest = encode::release_under(lift);
        assert_eq!(
            balance_note(3),
            format!(
                "3 release(s) play at their recorded level under their own attack, lifted \
                 by at most {lift} dB toward {nearest} dB under it"
            )
        );
    }

    /// A fade region must end with the attack it names, and only an attack or
    /// resonance that does not loop fades.
    #[test]
    fn a_fade_that_is_not_an_attacks_end_is_refused() {
        let dir = crate::edit::tests::scratch("piano-take-fade");
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples: tone(261.6, 20_000),
        };
        let path = dir.join("take.wav");
        let cases = [
            (region(4_000, 5_000, "060-b0-l00-fade"), "end with it"),
            (region(15_000, 5_000, "060-b2-l00-fade"), "is a release"),
            (region(4_000, 6_000, "062-b0-l00-fade"), "fades no stroke"),
        ];
        for (fade, reason) in cases {
            let marks = wav::Marks {
                regions: vec![
                    region(0, 10_000, "060-b0-l00"),
                    region(10_000, 10_000, "060-b2-l00"),
                    fade,
                ],
                loops: vec![],
            };
            write_take(&path, &audio, &marks);
            let err = build_from(&path, &dir.join("out.npno")).unwrap_err();
            assert!(err.contains(reason), "want {reason:?}: {err}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_region_that_names_no_stroke_is_refused_by_label() {
        let dir = crate::edit::tests::scratch("piano-take-label");
        let take = wav::Audio {
            rate: codec::RATE,
            channels: 1,
            samples: vec![0.1; 2_000],
        };
        let path = dir.join("take.wav");
        let plain = wav::write(&take, wav::Encoding::Int { bits: 24 }).unwrap();
        for (frames, label) in [(500, "intro"), (0, "060-b0-l00")] {
            let marks = wav::Marks {
                regions: vec![wav::Region {
                    start: 10,
                    frames,
                    label: label.into(),
                }],
                loops: vec![],
            };
            std::fs::write(&path, wav::with_marks(&plain, &marks).unwrap()).unwrap();
            let err = build_from(&path, &dir.join("out.npno")).unwrap_err();
            assert!(err.contains("take.wav"), "{err}");
            assert!(err.contains(&format!("region {label:?}")), "{err}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder of two strokes, C4 and E4, each a WAV.
    fn two_strokes(dir: &Path) -> [PathBuf; 2] {
        let folder = dir.join("strokes");
        std::fs::create_dir(&folder).unwrap();
        ["060-b0-l00.wav", "064-b0-l00.wav"].map(|name| {
            let path = folder.join(name);
            let audio = wav::Audio {
                rate: codec::RATE,
                channels: 2,
                samples: tone(261.6, 8_000),
            };
            let file = wav::write(&audio, wav::Encoding::Int { bits: 16 }).unwrap();
            std::fs::write(&path, file).unwrap();
            path
        })
    }

    #[test]
    fn a_build_does_not_replace_a_take_or_a_stroke_in_its_folder() {
        let dir = crate::edit::tests::scratch("piano-build-over");
        let strokes = two_strokes(&dir);
        for stroke in &strokes {
            crate::edit::tests::assert_never_replaced(stroke, |out| {
                build_from(stroke.parent().unwrap(), out).map(drop)
            });
        }

        let take = dir.join("take.wav");
        let audio = wav::Audio {
            rate: codec::RATE,
            channels: 2,
            samples: tone(261.6, 8_000),
        };
        let marks = wav::Marks {
            regions: vec![region(100, 7_900, "060-b0-l00")],
            loops: Vec::new(),
        };
        write_take(&take, &audio, &marks);
        crate::edit::tests::assert_never_replaced(&take, |out| build_from(&take, out).map(drop));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_trim_does_not_replace_its_library() {
        let dir = crate::edit::tests::scratch("piano-trim-over");
        let library = dir.join("grand.npno");
        two_strokes(&dir);
        build_from(&dir.join("strokes"), &library).unwrap();
        crate::edit::tests::assert_never_replaced(&library, |out| {
            let args = TrimArgs {
                file: library.clone(),
                drop_bank: Vec::new(),
                layers: Some("1".into()),
                range: None,
                out: out.into(),
            };
            trim(&Ui::piped(), args)
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The upper half's name can be a link to the library being split.
    #[cfg(unix)]
    #[test]
    fn a_split_that_would_replace_its_library_writes_neither_half() {
        let dir = crate::edit::tests::scratch("piano-split-over");
        let library = dir.join("grand.npno");
        two_strokes(&dir);
        let before = build_from(&dir.join("strokes"), &library).unwrap();
        let halves = dir.join("halves");
        std::fs::create_dir(&halves).unwrap();
        std::os::unix::fs::symlink(&library, halves.join("grand high.npno")).unwrap();
        let args = SplitArgs {
            file: library.clone(),
            at: "E4".into(),
            out: halves.clone(),
        };
        let err = split(&Ui::piped(), args).unwrap_err();
        assert!(err.contains("is the input"), "{err}");
        assert!(std::fs::read(&library).unwrap() == before);
        assert!(
            !halves.join("grand low.npno").exists(),
            "a half was written"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
