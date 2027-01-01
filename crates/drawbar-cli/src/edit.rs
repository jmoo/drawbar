//! `drawbar-cli program edit`, `drawbar-cli live edit`, `drawbar-cli setlist edit`, `drawbar-cli settings
//! edit` and `drawbar-cli sample edit`: change fields in an Electro 5 body or a sample
//! instrument.
//!
//! Field paths come from the registry `#[bitbody]` generates, so `--fields` cannot go
//! stale. The set list and the sample instrument have no registry and are set through
//! [`editors::SongEditor`] and [`editors::SampleEditor`] with the same `--set` syntax.
//! Editing a slot, or a file in place, describes the target and then needs `--yes`.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use drawbar_format::cbin::Generation;
use drawbar_format::fields::{ControlKind, Field, Registry, Unit};
use drawbar_format::{Entity, Live, Program, Settings, Song};
use drawbar_usb::ObjectClass;

use crate::editors::{self, Accepts, Declared, Fields, Row};
use crate::slot::Target;
use crate::ui::{JsonArg, Ui};
use crate::EditArgs;

pub fn run(ui: &Ui, args: EditArgs, class: ObjectClass) -> Result<(), String> {
    // With no target, `--fields` and `-o` start from a default object.
    let target = args
        .target
        .as_deref()
        .map(crate::slot::target)
        .transpose()?;

    let original = match &target {
        Some(Target::File(path)) => {
            std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?
        }
        Some(Target::Slot(at)) => crate::device::fetch(*at, class)?,
        None => fresh(class)?,
    };

    let named = |what: String| match &target {
        Some(Target::File(path)) => format!("{}: {what}", path.display()),
        Some(Target::Slot(at)) => format!("{}: {what}", crate::slot::addr(*at)),
        None => format!("a fresh {}: {what}", crate::slot::noun(class)),
    };
    let mut entity = drawbar_format::from_stream(&mut std::io::Cursor::new(&original))
        .map_err(|e| named(e.to_string()))?;
    let what = match (&entity, class) {
        (Entity::Program(Program::Electro5(_)), ObjectClass::Program) => "the edited program",
        (Entity::Live(Live::Electro5(_)), ObjectClass::Live) => "the edited live slot",
        (Entity::Settings(Settings::Electro5(_)), ObjectClass::Settings) => "the edited settings",
        (Entity::Song(Song::Electro5(_)), ObjectClass::SetList) => "the edited set list",
        (Entity::Sample(_), ObjectClass::Sample) => "the edited sample",
        _ => return Err(mismatch(&mut entity, class)),
    };
    let Some(edited) = staged_bytes(ui, &mut entity, &original, &args.common)? else {
        return Ok(());
    };

    match (target, args.common.out) {
        (Some(Target::File(path)), out) => write_edit(ui, &path, out, args.common.yes, &edited),
        // An explicit destination is the unambiguous case, whatever the source was.
        (_, Some(out)) => write_file(ui, &out, &edited),
        // The slot keeps whatever it is already called, so the write carries no name.
        (Some(Target::Slot(at)), None) => crate::device::send(
            ui,
            &mut edited.as_slice(),
            at,
            class,
            args.common.yes,
            what,
            crate::device::SlotName::Kept,
            None,
        ),
        (None, None) => {
            Err("editing a fresh default needs -o: there is nothing to write back to".into())
        }
    }
}

/// Apply `args` to `entity` and print the bytes that change, returning the edited file,
/// or `None` when there is nothing to write: `--fields`, no field changed, or
/// `--dry-run`.
pub(crate) fn staged_bytes(
    ui: &Ui,
    entity: &mut Entity,
    original: &[u8],
    args: &SetArgs,
) -> Result<Option<Vec<u8>>, String> {
    // The editor's mutable borrow ends here, before `to_bytes` reads the whole entity.
    let staged = editors::stage(
        ui,
        args.fields,
        args.json.json,
        &args.set,
        editor_for(entity)?.as_mut(),
    )?;
    let Some(changed) = staged else {
        return Ok(None);
    };
    if changed == 0 {
        ui.note("no field changed; writing nothing");
        return Ok(None);
    }

    let edited = drawbar_format::to_bytes(entity).map_err(|e| e.to_string())?;
    print_byte_diff(ui, original, &edited);

    if args.dry_run {
        ui.note("--dry-run: nothing written");
        return Ok(None);
    }
    Ok(Some(edited))
}

/// The flags an `edit` takes wherever it is reached from: the nouns, the file verb,
/// and the accessor-backed editors under both.
#[derive(clap::Args)]
#[command(mut_arg("json", |json| {
    json.requires("fields")
        .help("With `--fields`, print the list as JSON")
}))]
pub struct SetArgs {
    /// Set a field, repeatable. `--fields` lists the paths.
    #[arg(long = "set", value_name = "PATH=VALUE")]
    pub set: Vec<String>,

    /// Report what would change, including which bytes, and write nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// List every settable field with its current value, then exit.
    #[arg(long)]
    pub fields: bool,

    #[command(flatten)]
    pub json: JsonArg,

    /// Write the edit here instead of over the input file.
    #[arg(short, long, value_name = "FILE")]
    pub out: Option<PathBuf>,

    /// Confirm the write. Editing a slot, or a file in place, needs it.
    #[arg(long)]
    pub yes: bool,
}

/// The editor for this entity's fields, or `None` when nothing in it is settable.
///
/// [`editable`], the noun edits and the file verb all use this dispatch, so a body
/// cannot be editable under one and not another.
pub(crate) fn editor(entity: &mut Entity) -> Option<Box<dyn Fields + '_>> {
    if entity.registry().is_some() {
        return entity
            .registry_mut()
            .map(|r| Box::new(Registered(r)) as Box<dyn Fields>);
    }
    match entity {
        Entity::Song(Song::Electro5(song)) => Some(Box::new(editors::SongEditor(song))),
        Entity::Sample(sample) => Some(Box::new(editors::SampleEditor(sample))),
        Entity::SampleProject(project) => Some(Box::new(editors::ProjectEditor(project))),
        _ => None,
    }
}

/// Whether anything in this entity is settable.
pub(crate) fn editable(entity: &mut Entity) -> bool {
    editor(entity).is_some()
}

/// [`editor`], or the error to print when nothing is settable.
fn editor_for(entity: &mut Entity) -> Result<Box<dyn Fields + '_>, String> {
    let id = entity.identity();
    editor(entity).ok_or_else(|| {
        format!(
            "nothing in a {} ({}) is settable yet; `drawbar-cli inspect` still reads it",
            id.kind, id.format,
        )
    })
}

/// The bytes of a default object, which `--fields` and `-o` use when no target is
/// given.
fn fresh(class: ObjectClass) -> Result<Vec<u8>, String> {
    let entity = class
        .storage()
        .and_then(|slot| Entity::electro5(slot, [Default::default(); 4]))
        .ok_or_else(|| format!("edit does not exist for {}", class.label()))?
        .map_err(|e| e.to_string())?;
    drawbar_format::to_bytes(&entity).map_err(|e| e.to_string())
}

/// The target decoded, but not to what this noun edits.
pub(crate) fn mismatch(entity: &mut Entity, class: ObjectClass) -> String {
    format!(
        "this command edits {} ({}); the target holds {}{}",
        class.label(),
        crate::file::tag(class).unwrap_or("?"),
        entity.identity().format,
        steer(entity),
    )
}

/// The `edit` command for this entity's files, or empty when nothing edits it, so
/// the message never points at a command that does not exist.
fn steer(entity: &mut Entity) -> String {
    match crate::file::noun(entity.identity().format) {
        Some(noun) => format!(" — try `drawbar-cli {noun} edit`"),
        // Everything else editable (the Stage bodies, the Sample Editor project)
        // has no noun and is edited with the file verb.
        None if editable(entity) => " — try `drawbar-cli edit`".to_string(),
        None => String::new(),
    }
}

/// The generated registry as one more set of [`Fields`], so a declared field and an
/// accessor-backed one are staged, listed and reported by the same code.
pub(crate) struct Registered<'a>(pub &'a mut dyn Registry);

impl Registered<'_> {
    fn row(f: Field) -> Row {
        // A field too wide to enumerate lists no values: it takes its stored bits,
        // and the current bits are already in the value column.
        let accepts = match (f.spec.legal)() {
            _ if f.spec.read_only.is_some() => "read only".into(),
            v if v.is_empty() => "stored bits, decimal or 0x…".into(),
            v => Accepts::OneOf(v),
        };
        Row {
            path: f.path,
            value: f.value,
            accepts,
            declared: Some(Declared {
                placement: f.spec.placement,
                control: control(f.spec.control),
                display: f.display,
            }),
        }
    }
}

impl Fields for Registered<'_> {
    fn rows(&self) -> Result<Vec<Row>, String> {
        Ok(self.0.fields().into_iter().map(Registered::row).collect())
    }

    fn set(&mut self, path: &str, value: &str) -> Result<(), String> {
        self.0.set_field(path, value).map_err(|e| e.to_string())
    }
}

/// Write an edit of `path`: to `out`, or over `path` itself.
///
/// ⚠️ `-o` naming the file being edited, however it is spelled, is an in-place
/// overwrite and takes the in-place guard.
pub(crate) fn write_edit(
    ui: &Ui,
    path: &Path,
    out: Option<PathBuf>,
    yes: bool,
    bytes: &[u8],
) -> Result<(), String> {
    match out {
        Some(out) if !same_file(path, &out) => write_file(ui, &out, bytes),
        _ => {
            ui.note(format!(
                "about to {} {} in place",
                ui.danger("overwrite"),
                path.display()
            ));
            ui.confirm(yes)?;
            write_file(ui, path, bytes)
        }
    }
}

/// Whether two paths name one file on disk, with links and `..` resolved.
///
/// Only a path that exists canonicalizes, which is correct here: a destination
/// that does not exist yet cannot be the file being edited.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Refuses an `outs` path that names one of the `inputs` a command reads, with links, `..`
/// and, where the volume ignores it, letter case resolved.
///
/// Call it with every path the command will write, before writing the first.
pub(crate) fn refuse_input_as_output(
    outs: &[impl AsRef<Path>],
    inputs: &[impl AsRef<Path>],
) -> Result<(), String> {
    let inputs: HashSet<PathBuf> = inputs
        .iter()
        .filter_map(|input| input.as_ref().canonicalize().ok())
        .collect();
    for out in outs.iter().map(AsRef::as_ref) {
        if out.canonicalize().is_ok_and(|out| inputs.contains(&out)) {
            return Err(format!(
                "{} is the input; give -o another path",
                out.display()
            ));
        }
    }
    Ok(())
}

/// The current time as 32-bit Unix seconds, which the wire protocol and the Sample
/// Editor's `m_modifyDate` both use to stamp a write.
pub(crate) fn unix_seconds_now() -> Result<u32, String> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| format!("system clock is before the Unix epoch: {e}"))?;
    u32::try_from(elapsed.as_secs())
        .map_err(|_| "the current time does not fit a 32-bit Unix timestamp".to_string())
}

pub(crate) fn write_file(ui: &Ui, path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace_file(path, bytes)?;
    ui.note(format!("wrote {} ({} bytes)", path.display(), bytes.len()));
    Ok(())
}

/// Write `bytes` to `path`, leaving whatever was there untouched if that fails.
///
/// Every write this CLI makes goes through here, so every verb creates a missing
/// destination directory.
///
/// ⚠️ The bytes go to a sibling file renamed over the target, because an edit's
/// destination is often its source and a write that truncated first and failed partway
/// would leave neither. A sibling keeps the rename on one filesystem.
///
/// ⚠️ A rename replaces the name it is given, so an existing destination is resolved
/// first. Editing through a symlink rewrites the file it points at and keeps the link,
/// and the replacement keeps the target's permissions instead of the umask default.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace_with(path, |file| {
        file.write_all(bytes)
            .map_err(|e| format!("{}: {e}", path.display()))
    })
}

/// [`replace_file`] with the file's contents written by `write`, into the temporary file
/// the rename puts in place. A `write` that fails leaves the target as it was.
pub(crate) fn replace_with(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<(), String>,
) -> Result<(), String> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = target
        .file_name()
        .ok_or_else(|| format!("{}: not a file to write", path.display()))?;
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut temp = name.to_os_string();
    temp.push(format!(".drawbar-cli{}.tmp", std::process::id()));
    let temp = target.with_file_name(temp);
    let existing = std::fs::metadata(&target).ok().map(|m| m.permissions());

    let failed = |e: std::io::Error| {
        let _ = std::fs::remove_file(&temp);
        format!("{}: {e}", path.display())
    };
    let mut file = std::fs::File::create(&temp).map_err(failed)?;
    if let Err(e) = write(&mut file) {
        drop(file);
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    drop(file);
    if let Some(permissions) = existing {
        std::fs::set_permissions(&temp, permissions).map_err(failed)?;
    }
    std::fs::rename(&temp, &target).map_err(failed)
}

/// ⚠️ Fields that do nothing without a companion. The field declarations do not
/// record the pairing.
///
/// Transpose: neither half works alone, and the enable is sticky once set (see
/// `ne5::program::CenterPanel::transpose_enabled` for the evidence). So
/// `--set center_panel.transpose=-5` alone can leave a program untransposed. This warns
/// instead of refusing, because setting one half alone can be intended.
const STICKY_PAIRS: [(&str, &str); 1] =
    [("center_panel.transpose", "center_panel.transpose_enabled")];

pub(crate) fn warn_on_sticky_pairs(ui: &Ui, sets: &[String]) {
    let paths: Vec<&str> = sets
        .iter()
        .filter_map(|s| s.split_once('=').map(|(p, _)| p.trim()))
        .collect();
    for (field, companion) in STICKY_PAIRS {
        if paths.contains(&field) && !paths.contains(&companion) {
            ui.warn(format!(
                "{field} was set but {companion} was not; the instrument reads the two \
                 together",
            ));
        }
    }
}

/// Where a CBIN file keeps its checksum and what to call it, or `None` for bytes that
/// are not a CBIN file.
fn checksum_bytes(file: &[u8]) -> Option<(std::ops::Range<usize>, &'static str)> {
    let generation = drawbar_usb::envelope::unwrap(file).ok()?.header.generation;
    let label = match generation {
        Generation::V0 => "  (file crc16)",
        Generation::V1 => "  (body crc32)",
    };
    Some((generation.checksum_range(file.len())?, label))
}

/// Print the bytes that changed.
///
/// The checksum changes with any body edit, so its rows are labeled to keep them from
/// reading as unexplained edits.
fn print_byte_diff(ui: &Ui, before: &[u8], after: &[u8]) {
    if before.len() != after.len() {
        ui.warn(format!(
            "length changed: {} -> {} bytes",
            before.len(),
            after.len()
        ));
        return;
    }
    let checksum = checksum_bytes(after);
    for (i, (b, a)) in before.iter().zip(after).enumerate() {
        if b == a {
            continue;
        }
        let note = match &checksum {
            Some((at, label)) if at.contains(&i) => *label,
            _ => "",
        };
        ui.out(ui.dim(format!("  byte {i:#06x}  {b:#04x} -> {a:#04x}{note}")));
    }
}

/// The panel control a field is, in the short form the listing has room for.
fn control(kind: ControlKind) -> String {
    let unit = |u: Unit| match u {
        Unit::Panel10 => "0-10",
        Unit::Decibels => "dB",
        Unit::Milliseconds => "ms",
        Unit::Hertz => "Hz",
        Unit::Bpm => "bpm",
        Unit::ClockDivision => "clock",
        Unit::Semitones => "semi",
        Unit::Octaves => "oct",
        Unit::Pan => "pan",
        Unit::None => "",
    };
    match kind {
        ControlKind::Toggle => "toggle".to_string(),
        ControlKind::Selector => "selector".to_string(),
        ControlKind::Knob(u) => format!("knob {}", unit(u)),
        ControlKind::Bipolar(u) => format!("bipolar {}", unit(u)),
        ControlKind::Shift(u) => format!("shift {}", unit(u)),
        // A whole register in one field reads as its bar count; a single bar reads as
        // where in the register the declaration places it.
        ControlKind::Drawbar { bars, rank, .. } => match (bars, rank) {
            (1, Some(rank)) => format!("drawbar {rank}"),
            (1, None) => "drawbar".to_string(),
            (bars, _) => format!("{bars} drawbars"),
        },
        ControlKind::Morph { .. } => "morph".to_string(),
        ControlKind::Pattern { steps, .. } => format!("pattern {steps}"),
        ControlKind::Reference(library) => format!("{} ref", library.label()),
        ControlKind::Number => "number".to_string(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use drawbar_format::formats::ne5;
    use drawbar_format::formats::nsmp::codec::Layout;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_signed_field_lists_its_lowest_and_highest_value() {
        use drawbar_format::formats::ne7::fresh;
        let at = fresh::ProgramLocation::new(0, 0).unwrap();
        let program = Entity::Program(Program::Electro7(fresh::program(at)));
        let accepts = |path: &str| {
            let fields = program.registry().unwrap().fields();
            let field = fields.into_iter().find(|field| field.path == path).unwrap();
            Registered::row(field).accepts.to_string()
        };
        assert_eq!(accepts("organ_fx.amp_sim_eq_treb"), "-60 .. 60");
        assert_eq!(accepts("piano.octave_shift"), "-6 .. 6");
    }

    #[test]
    fn a_read_only_field_is_listed_as_one_and_refuses_a_set() {
        use drawbar_format::formats::ne7::fresh;
        let at = fresh::ProgramLocation::new(0, 0).unwrap();
        let mut program = Entity::Program(Program::Electro7(fresh::program(at)));
        let mut editor = editor(&mut program).unwrap();
        for path in [
            "piano.model_id",
            "synth_data.sample_id",
            "synth_data.sample_number",
        ] {
            let rows = editor.rows().unwrap();
            let row = rows.iter().find(|row| row.path == path).unwrap();
            assert_eq!(row.accepts.to_string(), "read only", "{path}");
            let why = editor.set(path, "1").unwrap_err();
            assert!(why.contains("is read only"), "{why}");
        }
    }

    /// A wrong-format target points to the noun whose `edit` reads it, or to the file
    /// verb for a format with no noun, and never to a command that does not exist.
    #[test]
    fn a_mismatched_target_steers_to_the_command_that_edits_it() {
        let mut live = Entity::Live(Live::Electro5(ne5::live::new((0, 0).try_into().unwrap())));
        let err = mismatch(&mut live, ObjectClass::Program);
        assert!(err.contains("drawbar-cli live edit"), "{err}");

        let mut program = Entity::Program(Program::Electro5(ne5::program::new(
            (0, 0).try_into().unwrap(),
        )));
        let err = mismatch(&mut program, ObjectClass::Live);
        assert!(err.contains("drawbar-cli program edit"), "{err}");

        let mut settings = Entity::Settings(Settings::Electro5(ne5::settings::new()));
        let err = mismatch(&mut settings, ObjectClass::Program);
        assert!(err.contains("drawbar-cli settings edit"), "{err}");

        let mut song = Entity::Song(Song::Electro5(
            ne5::song::new(
                (0, 0).try_into().unwrap(),
                ne5::song::DEFAULT_VERSION,
                [(0, 0).try_into().unwrap(); 4],
            )
            .unwrap(),
        ));
        let err = mismatch(&mut song, ObjectClass::Program);
        assert!(err.contains("drawbar-cli setlist edit"), "{err}");

        // A registry body with no noun of its own goes to the file verb.
        let mut stage = drawbar_format::from_stream(&mut std::io::Cursor::new(
            crate::file_edit::tests::stage3_program(),
        ))
        .unwrap();
        let err = mismatch(&mut stage, ObjectClass::Program);
        assert!(err.contains("drawbar-cli edit"), "{err}");

        // A pipe-organ library has no edit anywhere, so no steer may be invented.
        let mut pipe =
            drawbar_format::from_stream(&mut std::io::Cursor::new(pipe_library())).unwrap();
        assert_eq!(steer(&mut pipe), "");
    }

    #[test]
    fn editable_knows_every_shape() {
        let mut stage3 = drawbar_format::from_stream(&mut std::io::Cursor::new(
            crate::file_edit::tests::stage3_program(),
        ))
        .unwrap();
        assert!(editable(&mut stage3));

        let mut song = Entity::Song(Song::Electro5(
            ne5::song::new(
                (0, 0).try_into().unwrap(),
                ne5::song::DEFAULT_VERSION,
                [(0, 0).try_into().unwrap(); 4],
            )
            .unwrap(),
        ));
        assert!(editable(&mut song));

        let mut project = Entity::SampleProject(
            drawbar_format::formats::nsmpproj::Project::new(
                "X",
                &[drawbar_format::formats::nsmpproj::NewZone {
                    path: "x.wav".into(),
                    sample_rate: 44100,
                    frames: 44100,
                    root_key: 60,
                }],
                0,
            )
            .unwrap(),
        );
        assert!(editable(&mut project));

        let mut stub =
            drawbar_format::from_stream(&mut std::io::Cursor::new(pipe_library())).unwrap();
        assert!(!editable(&mut stub));
    }

    /// A new empty folder, never handed out twice in this process.
    pub(crate) fn scratch(what: &str) -> std::path::PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "drawbar-cli-{what}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Asserts that `run`, given an output path, refuses every spelling of `input` and
    /// leaves its bytes as they were.
    pub(crate) fn assert_never_replaced(input: &Path, run: impl Fn(&Path) -> Result<(), String>) {
        let before = std::fs::read(input).unwrap();
        let (dir, name) = (input.parent().unwrap(), input.file_name().unwrap());
        let mut spellings = vec![input.to_path_buf(), dir.join(".").join(name)];
        let other_case = dir.join(name.to_str().unwrap().to_uppercase());
        if other_case.exists() {
            spellings.push(other_case);
        }
        #[cfg(unix)]
        {
            let link = scratch("link").join(name);
            std::os::unix::fs::symlink(input.canonicalize().unwrap(), &link).unwrap();
            spellings.push(link);
        }
        for out in spellings {
            let refused = run(&out);
            assert!(
                std::fs::read(input).unwrap() == before,
                "-o {} replaced {}",
                out.display(),
                input.display()
            );
            let err = refused.expect_err("an output naming an input");
            assert!(
                err.contains("is the input; give -o another path"),
                "-o {}: {err}",
                out.display()
            );
        }
    }

    #[test]
    fn scratch_folders_made_at_once_are_distinct() {
        let start = std::sync::Barrier::new(8);
        let dirs: Vec<std::path::PathBuf> = std::thread::scope(|threads| {
            let made: Vec<_> = (0..8)
                .map(|_| {
                    threads.spawn(|| {
                        start.wait();
                        (0..20).map(|_| scratch("at-once")).collect::<Vec<_>>()
                    })
                })
                .collect();
            made.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        let distinct: std::collections::BTreeSet<&std::path::PathBuf> = dirs.iter().collect();
        assert_eq!(distinct.len(), dirs.len(), "a folder was handed out twice");
        for dir in distinct {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// An edit's destination is often its own source, so a write that cannot finish
    /// must leave that file as it was, and must not leave its temporary file behind.
    #[test]
    fn a_write_that_cannot_finish_leaves_its_directory_as_it_was() {
        let dir = scratch("write-fails");
        let blocked = dir.join("out.ne5p");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("held"), b"kept").unwrap();

        assert!(replace_file(&blocked, b"edited").is_err());
        assert_eq!(
            std::fs::read(blocked.join("held")).unwrap(),
            b"kept".to_vec()
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn a_write_makes_the_directory_its_destination_names() {
        let dir = scratch("write-makes-dirs");
        let nested = dir.join("wavs").join("zone1.wav");
        replace_file(&nested, b"edited").unwrap();
        assert_eq!(std::fs::read(&nested).unwrap(), b"edited".to_vec());
    }

    #[test]
    fn a_write_over_an_existing_file_replaces_the_whole_of_it() {
        let dir = scratch("write-replaces");
        let path = dir.join("out.ne5p");
        std::fs::write(&path, b"the longer file that was here before").unwrap();
        replace_file(&path, b"edited").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"edited".to_vec());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_write_through_a_symlink_edits_the_file_it_points_at_and_keeps_the_link() {
        let dir = scratch("write-symlink");
        let target = dir.join("preset.ne5p");
        std::fs::write(&target, b"original").unwrap();
        let link = dir.join("linked.ne5p");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        replace_file(&link, b"edited").unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"edited".to_vec());
        let kind = std::fs::symlink_metadata(&link).unwrap().file_type();
        assert!(kind.is_symlink(), "{} is no longer a link", link.display());
        assert_eq!(std::fs::read_link(&link).unwrap(), target);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_write_over_an_existing_file_keeps_its_permission_bits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("write-keeps-mode");
        let path = dir.join("private.ne5p");
        std::fs::write(&path, b"original").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        replace_file(&path, b"edited").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{} came back as {mode:o}", path.display());
    }

    #[cfg(unix)]
    #[test]
    fn a_write_into_a_directory_that_refuses_it_leaves_the_original_bytes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("write-refused");
        let held = dir.join("held");
        std::fs::create_dir(&held).unwrap();
        let target = held.join("preset.ne5p");
        std::fs::write(&target, b"original").unwrap();
        let link = dir.join("linked.ne5p");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o500)).unwrap();

        let err = replace_file(&link, b"edited").unwrap_err();

        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(err.contains("linked.ne5p"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"original".to_vec());
        assert_eq!(std::fs::read_dir(&held).unwrap().count(), 1);
    }

    #[test]
    fn an_output_that_is_the_input_takes_the_in_place_guard() {
        let dir = scratch("edit-in-place");
        let path = dir.join("p.ne5p");
        let original = fresh(ObjectClass::Program).unwrap();
        std::fs::write(&path, &original).unwrap();
        let spelled = dir.join(".").join("p.ne5p");

        let args = EditArgs {
            target: Some(path.display().to_string()),
            common: SetArgs {
                set: vec!["center_panel.gain=64".into()],
                dry_run: false,
                fields: false,
                json: JsonArg::default(),
                out: Some(spelled),
                yes: false,
            },
        };
        let err = run(&Ui::piped(), args, ObjectClass::Program).unwrap_err();
        assert!(err.contains("--yes"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn a_target_that_does_not_decode_is_named_in_the_error() {
        let dir = scratch("edit-undecodable");
        let path = dir.join("junk.ne5p");
        std::fs::write(&path, b"not a CBIN file at all").unwrap();

        let args = EditArgs {
            target: Some(path.display().to_string()),
            common: SetArgs {
                set: vec!["center_panel.gain=64".into()],
                dry_run: false,
                fields: false,
                json: JsonArg::default(),
                out: None,
                yes: false,
            },
        };
        let err = run(&Ui::piped(), args, ObjectClass::Program).unwrap_err();
        assert!(err.contains("junk.ne5p"), "{err}");
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Listed {
        path: String,
        value: String,
        accepts: Vec<String>,
    }

    fn decode(bytes: &[u8]) -> Entity {
        drawbar_format::from_stream(&mut std::io::Cursor::new(bytes)).unwrap()
    }

    /// `--fields --json` for `bytes`, parsed back.
    fn listed(bytes: &[u8]) -> Vec<Listed> {
        let rows = editor(&mut decode(bytes)).unwrap().rows().unwrap();
        let json: Vec<editors::JsonRow> = rows.iter().map(editors::JsonRow::from).collect();
        serde_json::from_str(&serde_json::to_string(&json).unwrap()).unwrap()
    }

    /// A file of each shape `--fields` lists: registry bodies, the set list, and the
    /// accessor-backed bodies whose values are free text.
    fn listable() -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = [
            ObjectClass::Program,
            ObjectClass::Live,
            ObjectClass::Settings,
            ObjectClass::SetList,
        ]
        .into_iter()
        .map(|class| (class.label(), fresh(class).unwrap()))
        .collect();
        for layout in [Layout::V2, Layout::V3, Layout::V4] {
            let sample = Entity::Sample(editors::tests::encoded(layout, None));
            let bytes = drawbar_format::to_bytes(&sample).unwrap();
            files.push((format!("{layout:?} sample"), bytes));
        }
        let project = editors::tests::project().render().into_bytes();
        files.push(("project".into(), project));
        files
    }

    #[test]
    fn every_value_fields_json_lists_sets_back_without_changing_a_byte() {
        for (what, original) in listable() {
            let listed = listed(&original);
            assert!(!listed.is_empty(), "{what} lists no fields");
            for Listed { path, value, .. } in listed {
                let set = format!("{path}={value}");
                let mut entity = decode(&original);
                let changed = editors::stage(
                    &Ui::piped(),
                    false,
                    false,
                    std::slice::from_ref(&set),
                    editor(&mut entity).unwrap().as_mut(),
                )
                .unwrap_or_else(|e| panic!("{what}: --set {set}: {e}"));
                assert_eq!(changed, Some(0), "{what}: --set {set}");
                assert!(
                    drawbar_format::to_bytes(&entity).unwrap() == original,
                    "{what}: --set {set} changed the file"
                );
            }
        }
    }

    #[test]
    fn fields_json_lists_a_programs_transpose_with_every_value_it_takes() {
        let listed = listed(&fresh(ObjectClass::Program).unwrap());
        let transpose = listed
            .iter()
            .find(|row| row.path == "center_panel.transpose")
            .expect("center_panel.transpose is listed");
        let semitones: Vec<String> = (-6..=6).map(|n: i32| n.to_string()).collect();
        assert_eq!(transpose.accepts, semitones);
        assert!(
            transpose.accepts.contains(&transpose.value),
            "{:?} is not among {:?}",
            transpose.value,
            transpose.accepts
        );
    }

    /// The smallest container-verified stub: enough bytes to decode, nothing to edit.
    fn pipe_library() -> Vec<u8> {
        let file = drawbar_format::cbin::Cbin {
            header: drawbar_format::cbin::Header::new("npip", (0xffff, 0xffff), 1),
            body: drawbar_format::cbin::RawBody(vec![0x5a; 16]),
        };
        let mut out = std::io::Cursor::new(Vec::new());
        file.write_to(&mut out).unwrap();
        out.into_inner()
    }

    /// What a control kind carries must reach the listing: a bar's place in the
    /// register and a pattern's length.
    #[test]
    fn a_control_reads_as_what_the_field_registry_says_it_is() {
        use drawbar_format::bits::Packed;
        use drawbar_format::components::{ArpPattern, Drawbar};

        let kind = |c: ControlKind| control(c);
        assert_eq!(kind(<Drawbar as Packed>::CONTROL), "drawbar");
        assert_eq!(kind(<Drawbar as Packed>::CONTROL.ranked(3)), "drawbar 3");
        assert_eq!(kind(<ArpPattern as Packed>::CONTROL), "pattern 16");
        // A whole register in one field counts its bars rather than naming a position.
        assert_eq!(
            kind(<drawbar_format::formats::ne5::Drawbars as Packed>::CONTROL),
            "9 drawbars"
        );
    }
}
