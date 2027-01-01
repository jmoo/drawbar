//! `drawbar-cli`, a command-line tool over [`drawbar_format`] and `drawbar_usb` for Clavia Nord
//! files and instruments.
//!
//! > This is an unofficial community project: **not affiliated with, endorsed
//! > by, or supported by Clavia DMI AB**. "Nord" and the instrument names are
//! > Clavia's trademarks, used here only to identify which files this crate
//! > reads.
//!
//! The nouns are the protocol's object classes, each running [`slot_action`] with its
//! class fixed. `inspect`, `verify` and `edit` dispatch on the file format, so they sit
//! at the top level.
//!
//! ⚠️ `raw` is hidden but supported: it is the only way to reach a class with no noun of
//! its own.

mod bundle;
mod device;
mod edit;
mod editors;
mod file;
mod file_edit;
mod piano;
mod prep;
mod sample;
mod slot;
mod summary;
mod ui;
mod wav;

use clap::{Args, Parser, Subcommand};
use drawbar_usb::ObjectClass;
use std::path::PathBuf;
use std::process::ExitCode;

use ui::{ColorChoice, Ui};

#[derive(Parser)]
#[command(
    name = "drawbar-cli",
    about = "Inspect and edit Clavia Nord files and instruments",
    version
)]
struct Cli {
    /// When to color output.
    #[arg(long, global = true, value_name = "WHEN", value_enum, default_value_t)]
    color: ColorChoice,

    /// Record USB traffic, except `device info`, to a replay script at PATH. Transferred
    /// files are written to it in full.
    #[arg(long, global = true, value_name = "PATH")]
    record: Option<PathBuf>,

    /// Folder for the copy kept while a slot is replaced. Default: `DRAWBAR_RESCUE_DIR`,
    /// else the working directory.
    #[arg(long, global = true, value_name = "DIR")]
    rescue_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print a summary of each file.
    Inspect {
        /// Nord files, bundles or backups.
        #[arg(required = true)]
        files: Vec<PathBuf>,

        /// Print the full decoded structure instead of the summary.
        #[arg(long)]
        raw: bool,
    },

    /// Check that each file re-encodes to the same bytes.
    Verify {
        /// Files to check, other than bundles and backups.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },

    /// Change fields in any editable file. `--fields` lists them.
    Edit(file_edit::FileEditArgs),

    /// Make and unpack bundles (`.ne5pbundle`, `.ne5tbundle`).
    Bundle {
        #[command(subcommand)]
        action: BundleAction,
    },

    /// Identify the instrument, see what it holds, or recover it.
    Device {
        #[command(subcommand)]
        action: DeviceAction,
    },

    /// Programs, on the instrument or in `.ne5p` files.
    ///
    /// A slot is `BANK:SLOT`, as the instrument displays it.
    Program {
        #[command(subcommand)]
        action: ProgramAction,
    },

    /// Set lists, on the instrument or in `.ne5t` files.
    Setlist {
        #[command(subcommand)]
        action: SetlistAction,
    },

    /// Live slots, on the instrument or in `.ne5l` files.
    Live {
        #[command(subcommand)]
        action: LiveAction,
    },

    /// Global settings, on the instrument or in a `.ne5s` file.
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },

    /// Sample instruments, on the instrument or in files.
    Sample {
        #[command(subcommand)]
        action: SampleAction,
    },

    /// Piano libraries, on the instrument or in `.npno` files.
    Piano {
        #[command(subcommand)]
        action: PianoAction,
    },

    /// Address a partition by index.
    #[command(hide = true)]
    Raw {
        /// The partition's index, as `drawbar-cli device geometry` prints it.
        #[arg(long, global = true, value_name = "N", default_value_t = 4)]
        class: u32,

        #[command(subcommand)]
        action: SlotAction,
    },
}

#[derive(Subcommand)]
enum DeviceAction {
    /// Try each vendor control request and print the answers.
    #[command(hide = true)]
    Controls(device::ControlsArgs),

    /// Show how much the instrument holds and how much room is left.
    Status {
        /// Replay a script recorded with `--record` instead of opening an instrument.
        #[arg(long, value_name = "SCRIPT")]
        replay: Option<PathBuf>,

        #[command(flatten)]
        json: ui::JsonArg,
    },

    /// Identify the attached instrument.
    ///
    /// Run this first when nothing else answers.
    Info,

    /// Clear a session an interrupted run left open; safe on a healthy instrument.
    ///
    /// Use it when every slot reads as empty or commands fail after an interruption.
    Recover,

    /// List the instrument's partitions, banks and slot capacity.
    Geometry,

    /// Wedge the instrument by abandoning a session, to test recovery.
    ///
    /// Nothing stored is harmed, but every slot then reads as empty, with no error, until
    /// `drawbar-cli device recover` clears it.
    #[cfg(feature = "wedge")]
    #[command(hide = true)]
    Wedge {
        /// The partition to open the abandoned session on, by its index.
        #[arg(long, value_name = "N", default_value_t = 4)]
        class: u32,

        /// Confirm. Without this nothing is sent.
        #[arg(long)]
        yes: bool,
    },
}

/// `drawbar-cli program`: the slot verbs, plus `edit`.
#[derive(Subcommand)]
enum ProgramAction {
    #[command(flatten)]
    Slot(SlotAction),

    /// Change fields in a program, in a file or in a slot.
    Edit(EditArgs),
}

/// `drawbar-cli setlist`: the slot verbs, plus `edit` for the four program slots a set list
/// points at.
#[derive(Subcommand)]
enum SetlistAction {
    #[command(flatten)]
    Slot(SlotAction),

    /// Change the programs a set list plays, in a file or in a slot.
    ///
    /// The fields are `slot1` to `slot4`, each a program's slot: `--set slot1=2:5`.
    Edit(EditArgs),
}

/// `drawbar-cli sample`: the slot verbs, plus verbs that edit, encode and build sample
/// instruments.
#[derive(Subcommand)]
enum SampleAction {
    #[command(flatten)]
    Slot(SlotAction),

    /// Change a sample instrument's name, root keys or key ranges, in a file or in a slot.
    Edit(sample::EditArgs),

    /// Build a one-zone sample instrument from a 16-bit, 44.1 kHz WAV.
    Encode(sample::EncodeArgs),

    /// Build a sample instrument from a Sample Editor project.
    Build(sample::BuildArgs),

    /// Check that each sample instrument re-encodes to the same bytes.
    Verify(sample::VerifyArgs),

    /// Create a Sample Editor project (`.nsmpproj`).
    Project {
        #[command(subcommand)]
        action: SampleProjectAction,
    },
}

/// `drawbar-cli piano`: the slot verbs, plus verbs that read and reshape a library file.
///
/// A library is tens of megabytes, so these verbs take only a file. Move one to or from
/// the instrument with `get` and `put`.
#[derive(Subcommand)]
enum PianoAction {
    #[command(flatten)]
    Slot(SlotAction),

    /// Show a library's roots, layers, keys and size.
    Inspect(piano::InspectArgs),

    /// Change a library's name, a key's tuning, or which root a key plays.
    Edit(piano::EditArgs),

    /// Write a smaller library: fewer banks, velocity layers or keys.
    ///
    /// A key whose root loses every stroke is left silent.
    Trim(piano::TrimArgs),

    /// Cut a library in two at a key.
    Split(piano::SplitArgs),

    /// Build a piano library from a folder of stroke WAVs or from prepped takes.
    ///
    /// A loop marked in a WAV sustains while the key is held.
    Build(piano::BuildArgs),

    /// Find the notes in a recording and write a copy marked for `build`.
    Prep(prep::PrepArgs),

    /// Check that each library rebuilds to the same bytes.
    Verify(piano::VerifyArgs),
}

/// `drawbar-cli sample project`: the editor's own save file, which no object class holds.
#[derive(Subcommand)]
enum SampleProjectAction {
    /// Create a Sample Editor project from WAVs, one zone per `--zone WAV=NOTE`.
    New(sample::ProjectNewArgs),
}

/// `drawbar-cli live`: the verbs that apply to the live buffer.
///
/// The live buffer is the panel as it stands, so it has nothing to name or delete, and
/// `select` on another class is what loads it. It keeps `get`, `info` and `deps` from
/// [`SlotAction`], plus `edit`.
#[derive(Subcommand)]
enum LiveAction {
    #[command(flatten)]
    Slot(LiveSlotAction),

    /// Change fields in a live slot, in a `.ne5l` file or on the instrument.
    Edit(EditArgs),
}

#[derive(Subcommand)]
enum BundleAction {
    /// Read programs or set lists into a bundle, with every sound they play.
    Get {
        /// What the slots hold.
        #[arg(value_enum)]
        root: BundleRoot,

        /// Slots to bundle, such as 7:4 (repeatable).
        #[arg(value_name = "BANK:SLOT", required = true)]
        slots: Vec<String>,

        /// The bundle to write.
        #[arg(short, long, value_name = "FILE")]
        out: PathBuf,
    },

    /// Write a folder into a bundle.
    ///
    /// A `meta.xml` in the folder is kept; otherwise one is made.
    Pack {
        /// The folder to pack.
        dir: PathBuf,

        /// The bundle to write.
        #[arg(short, long, value_name = "FILE")]
        out: PathBuf,
    },

    /// Write a bundle's files into a folder.
    Unpack {
        /// The bundle to read.
        bundle: PathBuf,

        /// The folder to write. Default: the bundle's name without its extension.
        #[arg(short, long, value_name = "DIR")]
        out: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum BundleRoot {
    Program,
    Setlist,
}

/// `drawbar-cli settings`: read or edit the singleton at 1:1.
#[derive(Subcommand)]
enum SettingsAction {
    #[command(flatten)]
    Slot(SettingsSlotAction),

    /// Change global settings, in a `.ne5s` file or on the instrument (slot 1:1).
    ///
    /// Writing to the instrument reloads the selected program: store panel changes first.
    Edit(EditArgs),
}

/// Read-only actions for the settings singleton.
#[derive(Subcommand)]
enum SettingsSlotAction {
    /// Read the settings from the instrument (slot 1:1) or a `.ne5s` file.
    Get(GetArgs),

    /// Show the format, version and size of the settings or a `.ne5s` file.
    Info {
        /// 1:1 for the instrument's settings, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },
}

/// The [`SlotAction`] verbs the live buffer keeps, with the same names and arguments.
#[derive(Subcommand)]
enum LiveSlotAction {
    /// Read a live slot, such as 1:1, or a `.ne5l` file.
    Get(GetArgs),

    /// Show the format, version and size of a live slot or a `.ne5l` file.
    Info {
        /// Slot to describe, such as 1:1, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },

    /// List the ids of the piano and sample a live slot uses.
    Deps {
        /// Slot to inspect, such as 1:1, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },
}

/// The verbs shared by every object class.
#[derive(Subcommand)]
enum SlotAction {
    /// Print a summary of a slot or a file, or save a slot with `--out`.
    Get(GetArgs),

    /// Write a file into a slot, replacing what it holds. Asks first; `--yes` skips the
    /// question.
    Put {
        /// The file to send.
        file: PathBuf,

        /// Destination slot, e.g. 7:4.
        #[arg(value_name = "BANK:SLOT")]
        at: String,

        /// Skip the question. Required in a script.
        #[arg(long)]
        yes: bool,
    },

    /// Move an object between slots, swapping with what is there. Asks first; `--yes` skips
    /// the question.
    Move {
        /// Source slot, e.g. 8:13.
        #[arg(value_name = "FROM")]
        from: String,

        /// Destination slot, e.g. 7:16.
        #[arg(value_name = "TO")]
        to: String,

        #[arg(long)]
        yes: bool,
    },

    /// Rename what a slot holds. Asks first; `--yes` skips the question.
    Rename {
        /// Slot to rename, e.g. 6:13.
        #[arg(value_name = "BANK:SLOT")]
        at: String,

        /// The new name.
        name: String,

        /// Rename a slot that lists as empty, to bring back a program or set list hidden by
        /// a symbol in its name. If nothing was hidden, this makes an empty one; remove it
        /// with `delete`.
        #[arg(long)]
        hidden: bool,

        #[arg(long)]
        yes: bool,
    },

    /// Copy an object into another slot, replacing what it holds. Asks first; `--yes` skips
    /// the question.
    Duplicate {
        /// Source slot, e.g. 7:2.
        #[arg(value_name = "FROM")]
        from: String,

        /// Destination slot, e.g. 7:3.
        #[arg(value_name = "TO")]
        to: String,

        #[arg(long)]
        yes: bool,
    },

    /// Delete what one or more slots hold. Asks first; `--yes` skips the question.
    Delete {
        /// Slots to delete, e.g. 7:50 (repeatable).
        #[arg(value_name = "BANK:SLOT", required = true)]
        slots: Vec<String>,

        #[arg(long)]
        yes: bool,
    },

    /// Load a slot on the instrument. Changes nothing stored.
    Select {
        /// Slot to load, e.g. 2:12.
        #[arg(value_name = "BANK:SLOT")]
        at: String,
    },

    /// Show the format, version and checksum of a slot or a file, and a slot's name.
    Info {
        /// Slot to describe, e.g. 7:4, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },

    /// List the pianos and samples a slot or a file uses.
    ///
    /// A file gives only their ids.
    Deps {
        /// Slot to inspect, e.g. 7:3, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },

    /// Show which slot of this class is loaded on the panel.
    Focus,

    /// List what the instrument holds in this class.
    List,

    /// Send a raw command code and print the answer, for reverse engineering.
    ///
    /// An unknown command can destroy what it reaches or leave the instrument needing a
    /// power cycle: back up first.
    #[command(hide = true)]
    Probe(device::ProbeArgs),
}

#[derive(Args)]
struct GetArgs {
    /// A slot, such as 7:4, or a file.
    #[arg(value_name = "FILE|BANK:SLOT")]
    at: String,

    /// Save the slot to this file instead of printing a summary.
    #[arg(short, long, value_name = "FILE")]
    out: Option<PathBuf>,

    /// Save the body as sent over USB, without a CBIN header. Needs `--out`.
    #[arg(long, hide = true)]
    body: bool,

    /// Read the slot once per prompt into the `--out` directory, to compare what each
    /// control changes.
    #[arg(long, hide = true, requires = "out")]
    sweep: bool,
}

#[derive(Args)]
pub struct EditArgs {
    /// A file or a slot (`7:4`). Omit it to start from a default, with `-o`.
    #[arg(
        value_name = "FILE|BANK:SLOT",
        required_unless_present_any = ["fields", "out"],
    )]
    pub target: Option<String>,

    #[command(flatten)]
    pub common: edit::SetArgs,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let ui = Ui::new(cli.color);
    device::set_recording(cli.record);
    device::set_rescue_dir(cli.rescue_dir);

    let result = match cli.command {
        Command::Inspect { files, raw } => inspect(&ui, &files, raw),
        Command::Verify { files } => verify(&ui, &files),
        Command::Edit(args) => file_edit::run(&ui, args),
        Command::Bundle { action } => match action {
            BundleAction::Get { root, slots, out } => {
                let class = match root {
                    BundleRoot::Program => ObjectClass::Program,
                    BundleRoot::Setlist => ObjectClass::SetList,
                };
                slot::parse_all(&slots).and_then(|slots| bundle::get(&ui, class, slots, &out))
            }
            BundleAction::Pack { dir, out } => bundle::pack(&ui, &dir, &out),
            BundleAction::Unpack { bundle, out } => bundle::unpack(&ui, &bundle, out),
        },
        Command::Device { action } => match action {
            DeviceAction::Status { replay, json } => {
                let source = match replay {
                    Some(path) => device::Source::Replay(path),
                    None => device::Source::Usb,
                };
                device::status(&ui, source, json.json)
            }
            DeviceAction::Info => device::info(&ui),
            DeviceAction::Recover => device::recover(&ui),
            DeviceAction::Geometry => device::geometry(&ui),
            #[cfg(feature = "wedge")]
            DeviceAction::Wedge { class, yes } => {
                device::wedge(&ui, ObjectClass::Unknown(class), yes)
            }
            DeviceAction::Controls(args) => device::controls(&ui, args),
        },
        Command::Program { action } => match action {
            ProgramAction::Slot(action) => slot_action(&ui, action, ObjectClass::Program),
            ProgramAction::Edit(args) => edit::run(&ui, args, ObjectClass::Program),
        },
        Command::Sample { action } => match action {
            SampleAction::Slot(action) => slot_action(&ui, action, ObjectClass::Sample),
            SampleAction::Edit(args) => edit::run(
                &ui,
                EditArgs {
                    target: Some(args.target),
                    common: args.common,
                },
                ObjectClass::Sample,
            ),
            SampleAction::Encode(args) => sample::encode(&ui, args),
            SampleAction::Build(args) => sample::build(&ui, args),
            SampleAction::Verify(args) => sample::verify(&ui, args),
            SampleAction::Project { action } => match action {
                SampleProjectAction::New(args) => sample::project_new(&ui, args),
            },
        },
        Command::Piano { action } => match action {
            PianoAction::Slot(action) => slot_action(&ui, action, ObjectClass::Piano),
            PianoAction::Inspect(args) => piano::inspect(&ui, args),
            PianoAction::Edit(args) => piano::edit(&ui, args),
            PianoAction::Trim(args) => piano::trim(&ui, args),
            PianoAction::Split(args) => piano::split(&ui, args),
            PianoAction::Build(args) => piano::build(&ui, args),
            PianoAction::Prep(args) => prep::prep(&ui, args),
            PianoAction::Verify(args) => piano::verify(&ui, args),
        },
        Command::Setlist { action } => match action {
            SetlistAction::Slot(action) => slot_action(&ui, action, ObjectClass::SetList),
            SetlistAction::Edit(args) => edit::run(&ui, args, ObjectClass::SetList),
        },
        Command::Live { action } => match action {
            LiveAction::Slot(action) => slot_action(&ui, action.into(), ObjectClass::Live),
            LiveAction::Edit(args) => edit::run(&ui, args, ObjectClass::Live),
        },
        Command::Settings { action } => match action {
            SettingsAction::Slot(action) => slot_action(&ui, action.into(), ObjectClass::Settings),
            SettingsAction::Edit(args) => edit::run(&ui, args, ObjectClass::Settings),
        },
        Command::Raw { class, action } => slot_action(&ui, action, ObjectClass::Unknown(class)),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            ui.note(format!("{}: {e}", ui.danger("error")));
            ExitCode::FAILURE
        }
    }
}

impl From<SettingsSlotAction> for SlotAction {
    fn from(action: SettingsSlotAction) -> SlotAction {
        match action {
            SettingsSlotAction::Get(args) => SlotAction::Get(args),
            SettingsSlotAction::Info { at } => SlotAction::Info { at },
        }
    }
}

impl From<LiveSlotAction> for SlotAction {
    fn from(action: LiveSlotAction) -> SlotAction {
        match action {
            LiveSlotAction::Get(args) => SlotAction::Get(args),
            LiveSlotAction::Info { at } => SlotAction::Info { at },
            LiveSlotAction::Deps { at } => SlotAction::Deps { at },
        }
    }
}

/// Dispatch one verb against a fixed object class, whichever noun asked for it.
///
/// The read-only verbs take a file as well as a slot ([`slot::Target`]); the rest name
/// device storage, which no file stands in for.
fn slot_action(ui: &Ui, action: SlotAction, class: ObjectClass) -> Result<(), String> {
    match action {
        SlotAction::Get(GetArgs {
            at,
            out,
            body,
            sweep,
        }) => match slot::target(&at)? {
            slot::Target::File(path) if sweep => Err(format!(
                "--sweep re-reads the instrument as the panel changes; {} has only one state",
                path.display()
            )),
            slot::Target::File(path) => file::get(ui, &path, out, class, body),
            slot::Target::Slot(at) => match (sweep, out) {
                (true, Some(dir)) => device::sweep(ui, at, dir, class, body),
                (true, None) => Err("--sweep fills a directory; give -o a path".into()),
                (false, out) => device::get(ui, at, out, class, body),
            },
        },
        SlotAction::Put { file, at, yes } => device::put(ui, file, slot::parse(&at)?, class, yes),
        SlotAction::Move { from, to, yes } => {
            device::move_object(ui, slot::parse(&from)?, slot::parse(&to)?, class, yes)
        }
        SlotAction::Rename {
            at,
            name,
            hidden,
            yes,
        } => {
            let empty = match hidden {
                true => device::EmptySlot::Recover,
                false => device::EmptySlot::Stop,
            };
            device::rename(ui, slot::parse(&at)?, name, class, empty, yes)
        }
        SlotAction::Duplicate { from, to, yes } => {
            device::duplicate(ui, slot::parse(&from)?, slot::parse(&to)?, class, yes)
        }
        SlotAction::Delete { slots, yes } => {
            device::delete(ui, &slot::parse_all(&slots)?, class, yes)
        }
        SlotAction::Select { at } => device::select(ui, slot::parse(&at)?, class),
        SlotAction::Info { at } => match slot::target(&at)? {
            slot::Target::File(path) => file::info(ui, &path, class),
            slot::Target::Slot(at) => device::slot_info(ui, at, class),
        },
        SlotAction::Deps { at } => match slot::target(&at)? {
            slot::Target::File(path) => file::deps(ui, &path, class),
            slot::Target::Slot(at) => device::deps(ui, at, class),
        },
        SlotAction::Focus => device::focus(ui, class),
        SlotAction::List => device::list(ui, class),
        SlotAction::Probe(args) => device::probe(ui, class, args),
    }
}

fn inspect(ui: &Ui, files: &[PathBuf], raw: bool) -> Result<(), String> {
    let heading = |path: &PathBuf| path.display().to_string();
    file::report_each(ui, files, "file(s) did not parse", heading, |path| {
        let entity = drawbar_format::from_path(path).map_err(|e| e.to_string())?;
        if raw {
            ui.out(raw_text(&entity));
        } else {
            summary::print(ui, &entity);
        }
        Ok(())
    })
}

/// The full decoded structure, as `inspect --raw` prints it.
///
/// ⚠️ `Debug` names a Stage 4 oscillator type whatever the file's version. The registry
/// knows which versions have the names, so the text of those fields is taken from it.
fn raw_text(entity: &drawbar_format::Entity) -> String {
    const OSC_TYPE: &str = "analog_type_knob_1";

    let values = entity.registry().map(|fields| fields.field_values());
    let mut osc_types = values.into_iter().flatten().filter(|field| {
        let leaf = field.name.rsplit('.').next();
        leaf == Some(OSC_TYPE)
    });
    let mut text = String::new();
    for line in format!("{entity:#?}").lines() {
        let indent = &line[..line.len() - line.trim_start().len()];
        let is_osc_type = line[indent.len()..]
            .strip_prefix(OSC_TYPE)
            .is_some_and(|rest| rest.starts_with(": "));
        match is_osc_type.then(|| osc_types.next()).flatten() {
            Some(field) => text += &format!("{indent}{OSC_TYPE}: {},", field.value),
            None => text += line,
        }
        text.push('\n');
    }
    text.truncate(text.trim_end_matches('\n').len());
    text
}

/// Decode each file and re-encode it, checking that the bytes match.
///
/// Reports the offset of the first difference, which in a bit-packed format usually
/// identifies the field.
fn verify(ui: &Ui, files: &[PathBuf]) -> Result<(), String> {
    file::check_each(ui, files, "file(s) did not round-trip", |path| {
        let named = |e: &dyn std::fmt::Display| format!("error  {} ({e})", path.display());
        let original = std::fs::read(path).map_err(|e| named(&e))?;
        let reencoded = drawbar_format::from_path(path)
            .and_then(|entity| drawbar_format::to_bytes(&entity))
            .map_err(|e| named(&e))?;
        if reencoded == original {
            return Ok(format!(
                "ok     {} ({} bytes)",
                path.display(),
                original.len()
            ));
        }
        Err(format!(
            "DIFFER {} (in {} bytes, out {}; first difference at {})",
            path.display(),
            original.len(),
            reencoded.len(),
            file::first_difference(&reencoded, &original),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The slot nouns are one class of storage addressed one way, so each carries every
    /// verb `raw` has.
    #[test]
    fn every_slot_noun_carries_the_slot_verbs() {
        use clap::CommandFactory;

        let cli = Cli::command();
        let verbs = |noun: &str| -> Vec<String> {
            cli.find_subcommand(noun)
                .unwrap_or_else(|| panic!("no noun {noun}"))
                .get_subcommands()
                .map(|verb| verb.get_name().to_string())
                .collect()
        };
        let slot = verbs("raw");
        assert!(slot.iter().any(|verb| verb == "get"), "{slot:?}");
        for noun in ["program", "setlist", "sample", "piano"] {
            let has = verbs(noun);
            let missing: Vec<_> = slot.iter().filter(|verb| !has.contains(verb)).collect();
            assert!(missing.is_empty(), "drawbar-cli {noun} lacks {missing:?}");
        }
    }

    /// A Stage 4 program older than 3.13 gives its oscillator types as numbers, as
    /// `edit --fields` does.
    #[test]
    fn inspect_raw_spells_an_oscillator_type_as_the_fields_do() {
        use drawbar_format::cbin::{Cbin, Header};
        use drawbar_format::formats::ns4;
        use drawbar_format::{Entity, Program};

        for (version, words) in [
            (304, ["1", "2", "3"]),
            (312, ["1", "2", "3"]),
            (313, ["FM Harmonic", "FM Inharmonic", "Wave"]),
        ] {
            let mut entity = Entity::Program(Program::Stage4(Cbin {
                header: Header::new(ns4::program::FORMAT, (0, 0), version),
                body: ns4::Program::try_from([0; ns4::program::BODY_LEN]).unwrap(),
            }));
            let fields = entity.registry_mut().unwrap();
            for (layer, word) in ["a", "b", "c"].iter().zip(words) {
                let path = format!("synth_{layer}_voice.analog_type_knob_1");
                fields.set_field(&path, word).unwrap();
            }
            let text = raw_text(&entity);
            let shown: Vec<&str> = text
                .lines()
                .filter_map(|line| line.trim().strip_prefix("analog_type_knob_1: "))
                .collect();
            assert_eq!(shown, words.map(|word| format!("{word},")), "{version}");
        }
    }

    fn parses(args: &[&str]) -> Result<(), clap::error::ErrorKind> {
        let argv = std::iter::once("drawbar-cli").chain(args.iter().copied());
        Cli::try_parse_from(argv).map(drop).map_err(|e| e.kind())
    }

    #[test]
    fn json_is_taken_by_field_listings_and_device_status() {
        for args in [
            &["program", "edit", "--fields", "--json"][..],
            &["settings", "edit", "--fields", "--json"],
            &["setlist", "edit", "--fields", "--json"],
            &["live", "edit", "--fields", "--json"],
            &["sample", "edit", "x.nsmp", "--fields", "--json"],
            &["edit", "x.ne5p", "--fields", "--json"],
            &["device", "status", "--json"],
        ] {
            assert_eq!(parses(args), Ok(()), "{args:?}");
        }
    }

    #[test]
    fn edit_help_says_json_goes_with_fields() {
        use clap::CommandFactory;

        for path in [&["edit"][..], &["program", "edit"], &["sample", "edit"]] {
            let mut command = &Cli::command();
            for name in path {
                command = command.find_subcommand(name).expect("a subcommand");
            }
            let help = command
                .get_arguments()
                .find(|arg| arg.get_id() == "json")
                .and_then(|arg| arg.get_help())
                .expect("--json has help")
                .to_string();
            assert!(help.contains("--fields"), "{path:?}: {help}");
        }
    }

    #[test]
    fn json_is_refused_where_it_would_change_nothing() {
        use clap::error::ErrorKind;

        assert_eq!(
            parses(&["inspect", "x.ne5p", "--json"]),
            Err(ErrorKind::UnknownArgument)
        );
        assert_eq!(
            parses(&["piano", "edit", "x.npno", "--json"]),
            Err(ErrorKind::UnknownArgument)
        );
        for args in [
            &["program", "edit", "x.ne5p", "--json"][..],
            &["edit", "x.ne5p", "--set", "name=X", "--json"],
        ] {
            assert_eq!(
                parses(args),
                Err(ErrorKind::MissingRequiredArgument),
                "{args:?}"
            );
        }
    }

    #[test]
    fn yes_does_not_ask_a_rename_for_a_hidden_program() {
        let flags = |args: &[&str]| {
            let argv = ["drawbar-cli", "program", "rename", "6:13", "J Bach"];
            let cli = Cli::try_parse_from(argv.iter().chain(args)).unwrap();
            match cli.command {
                Command::Program {
                    action: ProgramAction::Slot(SlotAction::Rename { hidden, yes, .. }),
                } => (hidden, yes),
                _ => panic!("not a rename"),
            }
        };
        assert_eq!(flags(&["--yes"]), (false, true));
        assert_eq!(flags(&["--hidden"]), (true, false));
    }

    #[test]
    fn a_rescue_folder_is_taken_after_any_verb() {
        let cli = Cli::try_parse_from([
            "drawbar-cli",
            "program",
            "put",
            "x.ne5p",
            "7:4",
            "--rescue-dir",
            "/somewhere",
        ])
        .unwrap();
        assert_eq!(cli.rescue_dir, Some(PathBuf::from("/somewhere")));
    }

    #[test]
    fn engineering_commands_and_flags_are_absent_from_help() {
        use clap::CommandFactory;

        let cli = Cli::command();
        let sub = |path: [&str; 2]| {
            path.iter().fold(&cli, |command, name| {
                command.find_subcommand(name).expect("a subcommand")
            })
        };
        assert!(sub(["program", "probe"]).is_hide_set());
        assert!(sub(["device", "controls"]).is_hide_set());
        for (path, flag) in [
            (["program", "get"], "body"),
            (["program", "get"], "sweep"),
            (["program", "probe"], "bare"),
        ] {
            let mut flags = sub(path).get_arguments();
            let hidden = flags.any(|arg| arg.get_id() == flag && arg.is_hide_set());
            assert!(hidden, "{path:?} --{flag}");
        }
    }

    #[test]
    fn hidden_commands_and_flags_still_parse() {
        for args in [
            &["program", "probe", "0x20", "--yes"][..],
            &["program", "probe", "0x20", "--yes", "--bare"],
            &["device", "controls", "--to", "3"],
            &["program", "get", "7:4", "-o", "captures", "--sweep"],
            &["program", "get", "7:4", "-o", "body.bin", "--body"],
        ] {
            assert_eq!(parses(args), Ok(()), "{args:?}");
        }
    }

    #[test]
    fn raw_is_callable_and_absent_from_the_top_level_help() {
        use clap::CommandFactory;

        let cli = Cli::command();
        assert!(cli
            .find_subcommand("raw")
            .is_some_and(|raw| raw.is_hide_set()));
        let help = Cli::command().render_help().to_string();
        assert!(!help.contains(" raw "), "{help}");
    }
}
