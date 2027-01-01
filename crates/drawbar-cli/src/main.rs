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
mod shell;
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
    /// When to color output. `auto` colors only when stdout is a terminal and `NO_COLOR`
    /// is not set.
    #[arg(long, global = true, value_name = "WHEN", value_enum, default_value_t)]
    color: ColorChoice,

    /// Record every frame exchanged with the instrument to a replay script at PATH.
    ///
    /// `device status --replay` and the protocol tests read the script back. A
    /// transferred body is written to it in full.
    ///
    /// Only bulk traffic is recorded. `device info` and `device controls` use endpoint 0,
    /// which never reaches the script.
    #[arg(long, global = true, value_name = "PATH")]
    record: Option<PathBuf>,

    /// Where a write into an occupied slot keeps the slot's occupant until the new
    /// object has landed, and leaves it if the write fails. Defaults to the folder
    /// `DRAWBAR_RESCUE_DIR` names, else the working directory.
    #[arg(long, global = true, value_name = "DIR")]
    rescue_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Decode Nord files and print a summary of each.
    Inspect {
        /// Files to read, such as a program (.ne5p), live slot (.ne5l), set list
        /// (.ne5t), settings (.ne5s), piano (.npno), sample (.nsmp), Sample Editor
        /// project (.nsmpproj), or a ZIP bundle or backup (.ne5pbundle, .ne5tbundle).
        #[arg(required = true)]
        files: Vec<PathBuf>,

        /// Print the full decoded structure (Rust `Debug` output) instead of the summary.
        #[arg(long)]
        raw: bool,
    },

    /// Re-encode files and check that each matches its input byte for byte.
    ///
    /// A mismatch is reported with the offset of the first differing byte.
    Verify {
        /// Files to round-trip. ZIP bundles and backups cannot be re-encoded.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },

    /// Change fields in any editable file, whatever its format.
    ///
    /// This works out the format from the file itself, so it also edits formats that
    /// have no command of their own: Stage programs and presets, and Sample Editor
    /// projects. `--fields` lists what the file offers.
    Edit(file_edit::FileEditArgs),

    /// Nord Sound Manager bundles (`.ne5pbundle`, `.ne5tbundle`): programs or a set list
    /// in one file with the pianos and samples they play.
    Bundle {
        #[command(subcommand)]
        action: BundleAction,
    },

    /// The connected instrument: what is attached, and what it holds.
    Device {
        #[command(subcommand)]
        action: DeviceAction,
    },

    /// Programs on the instrument, or `.ne5p` files.
    ///
    /// Slots are `BANK:SLOT`, as the instrument displays them. The read-only verbs and
    /// `edit` also take a file.
    Program {
        #[command(subcommand)]
        action: ProgramAction,
    },

    /// Set lists on the instrument. Same verbs as `drawbar-cli program`.
    Setlist {
        #[command(subcommand)]
        action: SetlistAction,
    },

    /// Live slots, which hold the panel as it stands.
    Live {
        #[command(subcommand)]
        action: LiveAction,
    },

    /// The global settings singleton: the System, MIDI and Sound menus, plus the panel
    /// state the instrument restores at power-up.
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },

    /// Sample instruments in the instrument's library, or `.nsmp` files.
    Sample {
        #[command(subcommand)]
        action: SampleAction,
    },

    /// Piano libraries on the instrument, or `.npno` files.
    Piano {
        #[command(subcommand)]
        action: PianoAction,
    },

    /// The slot verbs for any partition, given by its index.
    ///
    /// Use it for a partition with no noun of its own. Every model numbers its
    /// partitions its own way; `drawbar-cli device geometry` lists them. A partition whose name
    /// gives it a class is treated as that class.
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
    /// Try each vendor control request on endpoint 0 and print the answers. For reverse
    /// engineering.
    ///
    /// Endpoint 0 is outside the bulk protocol, so these reads cannot open, desynchronize
    /// or wedge a session. An unrecognized request stalls the endpoint and has no other
    /// effect. These requests are reported to carry the model, firmware version, build
    /// and maximum transfer size.
    Controls(device::ControlsArgs),

    /// Report what the instrument stores, per object class.
    ///
    /// Read-only: this sends one query per class and reads the counters back.
    Status {
        /// Replay an exchange recorded with `--record` instead of opening a device, to
        /// run the command without hardware.
        #[arg(long, value_name = "SCRIPT")]
        replay: Option<PathBuf>,

        #[command(flatten)]
        json: ui::JsonArg,
    },

    /// Identify the attached instrument from its USB descriptors. Read-only.
    ///
    /// This opens no session, so it is the first thing to run when nothing else answers.
    Info,

    /// Clear a session that an interrupted run left open on the instrument.
    ///
    /// An abandoned UI session makes every slot read as empty, with no error. An
    /// abandoned class session makes operations fail with status 0x12. One frame clears
    /// each, and this is safe to run on a healthy instrument.
    Recover,

    /// Report the instrument's storage layout: partitions, banks and slot capacity.
    ///
    /// The layout is read from the instrument, so it is correct even for models this
    /// tool has not seen, and each partition shows the class its name makes it.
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
    ///
    /// Fields are named by path, such as `center_panel.transpose` or
    /// `effects_panel.fx1_rate`. `--fields` lists them.
    ///
    /// With no target, the edit starts from a default program: `--fields` needs no file,
    /// and `-o` writes a new `.ne5p`.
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
    /// The four slots are `slot1` to `slot4`, each taking a program address as
    /// the instrument shows it: `--set slot1=2:5`. `--fields` lists them. With
    /// no target, the edit starts from a default set list, and `-o` writes a new
    /// `.ne5t`.
    Edit(EditArgs),
}

/// `drawbar-cli sample`: the slot verbs, plus verbs that edit, encode and build sample
/// instruments.
#[derive(Subcommand)]
enum SampleAction {
    #[command(flatten)]
    Slot(SlotAction),

    /// Change fields in a sample instrument, in a file or in a slot.
    ///
    /// The editable fields are those the format can patch in place: the name, each
    /// zone's root key and top note, and its low note in the generations that store
    /// one. `--fields` lists them.
    Edit(sample::EditArgs),

    /// Build a one-zone sample instrument from a 44.1 kHz mono or stereo 16-bit WAV.
    ///
    /// The output matches what Nord Sample Editor writes for the same input, byte for
    /// byte, except for an occasional audio value off by one from resampler rounding.
    /// The v3 and v4 outputs need `--unverified`.
    Encode(sample::EncodeArgs),

    /// Build a sample instrument from a Nord Sample Editor project.
    ///
    /// The project supplies the zones, their root keys, top notes and trim points,
    /// and the WAVs they play. Unsupported layer, detune, velocity and enabled EQ
    /// settings are refused by name, and settings the instrument has no place for are
    /// ignored and reported. The v3 and v4 outputs need `--unverified`.
    Build(sample::BuildArgs),

    /// Round-trip a sample instrument from a file or a slot. A slot is only read.
    Verify(sample::VerifyArgs),

    /// Sample Editor projects (`.nsmpproj`), the files the editor builds instruments
    /// from. `drawbar-cli edit` changes one, and this creates one.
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

    /// Report a library's directory: its roots, the layers each holds per bank, the
    /// keys it covers, its channels and its size. Read-only.
    Inspect(piano::InspectArgs),

    /// Change a library's name, a key's fine tune, or which root a key plays.
    ///
    /// The audio is not touched. A key can only be routed to a root the library's
    /// directory records.
    Edit(piano::EditArgs),

    /// Write a smaller library: without a bank, without the quieter velocity
    /// layers, or covering fewer keys.
    ///
    /// The strokes that remain are copied byte for byte, with no re-encoding. Keys
    /// whose root loses every stroke are left silent, and their count is reported.
    Trim(piano::TrimArgs),

    /// Cut a library in two at a key, writing both halves.
    Split(piano::SplitArgs),

    /// Build a piano library from a directory of WAVs, or from the regions of one or more takes.
    ///
    /// Each WAV's name gives the root, bank and layer it holds, and any sample rate is
    /// resampled. A WAV whose `smpl` chunk declares a loop builds a stroke that loops
    /// there while the key is held. What the audio does not decide comes from
    /// `--kind`, `--gain`, `--damper-top` and `--loop-fade`.
    Build(piano::BuildArgs),

    /// Find the hits of a recorded take and write a copy of it with them as the regions
    /// `build` reads.
    ///
    /// Each hit is assigned to the next note of `--notes` its pitch is nearest, and a
    /// note's hits become its layers. Each kept hit is cut into an attack, from its
    /// strike to its key-up, and a release from the key-up, each a region labeled as
    /// a stroke's WAV is named. Hits standing too little over the take's hum-free floor
    /// are left out. The listing shows every hit and what became of it.
    ///
    /// Several takes, one per velocity layer, the loudest first, each hold every note
    /// once: each take is one layer, whatever its level.
    Prep(prep::PrepArgs),

    /// Rebuild each library from its decoded model and check that the bytes match.
    ///
    /// The rebuild recomputes every count, offset and checksum, so a match shows the
    /// model accounts for the whole file.
    Verify(piano::VerifyArgs),
}

/// `drawbar-cli sample project`: the editor's own save file, which no object class holds.
#[derive(Subcommand)]
enum SampleProjectAction {
    /// Create a project from WAV files, one zone per `--zone WAV=NOTE`.
    ///
    /// Key ranges, zone ids and loop points are set the way the editor sets them for a
    /// new import. Each WAV is stored by the path given, made relative to the project's
    /// directory when it is inside it. A WAV may have any sample rate, but the project
    /// states its frame counts at 44.1 kHz.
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
    ///
    /// A live slot holds a program body under another tag, so the fields are the same as
    /// `drawbar-cli program edit`'s. An Electro 5 has slots 1:1 to 1:3 and overwrites them in
    /// place.
    Edit(EditArgs),
}

#[derive(Subcommand)]
enum BundleAction {
    /// Read programs or set lists off the instrument into a bundle, with every program a
    /// set list plays and every piano and sample those programs play. Read-only.
    Get {
        /// What the slots hold.
        #[arg(value_enum)]
        root: BundleRoot,

        /// Slots to bundle, e.g. 7:4 (repeatable).
        #[arg(value_name = "BANK:SLOT", required = true)]
        slots: Vec<String>,

        /// The bundle to write.
        #[arg(short, long, value_name = "FILE")]
        out: PathBuf,
    },

    /// Write a folder's files into a bundle, each at its path under the folder.
    ///
    /// A `meta.xml` at the top of the folder, as `unpack` leaves one, is kept as the
    /// manifest. Without one, the manifest lists which songs play which programs.
    Pack {
        /// The folder to pack.
        dir: PathBuf,

        /// The bundle to write.
        #[arg(short, long, value_name = "FILE")]
        out: PathBuf,
    },

    /// Write every member of a bundle into a folder, at its path in the bundle.
    Unpack {
        /// The bundle to read.
        bundle: PathBuf,

        /// The folder to write. Defaults to the bundle's name without its extension.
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

    /// Change fields in the global settings, in a `.ne5s` file or on the instrument.
    ///
    /// Fields are the menu settings plus the `startup_*` state the instrument restores
    /// at power-up; `--fields` lists them. The singleton is addressed as slot `1:1`, and
    /// the instrument overwrites it in place.
    ///
    /// ⚠️ A settings write reloads the selected program, losing panel state that has
    /// not been stored.
    Edit(EditArgs),
}

/// Read-only actions for the settings singleton.
#[derive(Subcommand)]
enum SettingsSlotAction {
    /// Read the settings from the instrument or a `.ne5s` file. Read-only.
    ///
    /// Prints a summary, or with `--out` writes the file. The instrument's settings are
    /// slot 1:1, and `--sweep` captures one menu setting per prompt.
    Get(GetArgs),

    /// Report everything the instrument knows about the settings singleton, or a
    /// `.ne5s` file's header. Read-only.
    Info {
        /// 1:1 for the instrument's settings, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },
}

/// The [`SlotAction`] verbs the live buffer keeps, with the same names and arguments.
#[derive(Subcommand)]
enum LiveSlotAction {
    /// Read a live slot from the instrument or a `.ne5l` file. Read-only.
    ///
    /// Prints a summary, or with `--out` writes the file. An Electro 5 has live slots 1:1,
    /// 1:2 and 1:3. The live slot is the panel itself, so each `--sweep` step can capture
    /// one change without storing a program.
    Get(GetArgs),

    /// Report everything the instrument knows about a live slot, or a `.ne5l` file's
    /// header. Read-only.
    Info {
        /// Slot to describe, such as 1:1, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },

    /// List the piano and sample ids the live panel stores. Read-only.
    ///
    /// The instrument names no dependencies for live slots, so a slot is read and its
    /// stored ids printed, as for a file.
    Deps {
        /// Slot to inspect, such as 1:1, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },
}

/// The verbs shared by every object class.
#[derive(Subcommand)]
enum SlotAction {
    /// Read an object from the instrument or a file. Read-only.
    ///
    /// Prints a summary, or with `--out` writes the file. A slot is `BANK:SLOT`, such as
    /// 7:4.
    Get(GetArgs),

    /// Write a file into a slot, OVERWRITING it. Requires --yes.
    Put {
        /// The file to send.
        file: PathBuf,

        /// Destination slot, e.g. 7:4.
        #[arg(value_name = "BANK:SLOT")]
        at: String,

        /// Name the slot exactly this, as the command printed after a failed replace does.
        /// ⚠️ A program or set list given a name with a symbol in it can be hidden.
        #[arg(long, hide = true, value_name = "NAME")]
        original_name: Option<String>,

        /// Confirm the overwrite. Without this the command stops after reporting what
        /// currently occupies the slot.
        #[arg(long)]
        yes: bool,
    },

    /// Move an object between slots, SWAPPING with any occupant. Requires --yes.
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

    /// Rename the object in a slot. Requires --yes.
    Rename {
        /// Slot to rename, e.g. 6:13.
        #[arg(value_name = "BANK:SLOT")]
        at: String,

        /// The new name.
        name: String,

        /// Go ahead on a program or set list slot the instrument lists as empty, to
        /// bring back what a name with symbols in it hid there. Without this the command
        /// stops at such a slot.
        ///
        /// If nothing was hidden there, the instrument makes an empty program or set list
        /// under the new name, and the command says so and fails. `delete` removes it.
        #[arg(long)]
        hidden: bool,

        #[arg(long)]
        yes: bool,
    },

    /// Duplicate an object into another slot, copied on the instrument. Requires --yes.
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

    /// Delete one or more slots. Requires --yes.
    Delete {
        /// Slots to delete, e.g. 7:50 (repeatable).
        #[arg(value_name = "BANK:SLOT", required = true)]
        slots: Vec<String>,

        #[arg(long)]
        yes: bool,
    },

    /// Load an object on the instrument, as a double-click in Nord Sound Manager does.
    /// Changes nothing stored.
    Select {
        /// Slot to load, e.g. 2:12.
        #[arg(value_name = "BANK:SLOT")]
        at: String,
    },

    /// Report everything the instrument knows about one slot, or a file's header.
    /// Read-only.
    ///
    /// Shows the CBIN header fields that a USB transfer leaves out (format tag, version,
    /// CRC-32), plus the slot name, which files do not store.
    Info {
        /// Slot to describe, e.g. 7:4, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },

    /// List the piano and sample library objects an object depends on. Read-only.
    ///
    /// A file gives only the stored ids. For a slot, the instrument also supplies the
    /// names.
    Deps {
        /// Slot to inspect, e.g. 7:3, or a file.
        #[arg(value_name = "FILE|BANK:SLOT")]
        at: String,
    },

    /// Report which object of this class the panel has loaded. Read-only.
    ///
    /// The read side of `select`.
    Focus,

    /// List everything the instrument holds in this class. Read-only.
    ///
    /// Walks the instrument's own slot cursor, so it visits only occupied slots. They
    /// are sparse, and their indices run past the class's item count.
    List,

    /// Send a raw command code and print whatever the instrument answers. For reverse
    /// engineering only.
    ///
    /// The reply is not interpreted: the status word and payload are printed as they
    /// arrive, since for an unknown command an error status is itself the result. A
    /// command the instrument ignores is reported as a timeout.
    ///
    /// DANGER: no capture has shown the instrument receiving these bytes. An unknown
    /// command can leave the instrument needing a power cycle, and a command that writes
    /// will destroy whatever object it reaches. Send only codes that read, and back up
    /// first.
    Probe(device::ProbeArgs),
}

#[derive(Args)]
struct GetArgs {
    /// Slot to read, or a file to read with no instrument attached.
    #[arg(value_name = "FILE|BANK:SLOT")]
    at: String,

    /// Write the object to this file instead of printing a summary. With `--sweep`,
    /// the directory every capture lands in.
    #[arg(short, long, value_name = "FILE|DIR")]
    out: Option<PathBuf>,

    /// Save the body as sent over USB, without a CBIN header. Use this for classes
    /// whose header layout is unknown, where a header would be wrong. On a file,
    /// strips the header. Needs `--out`.
    #[arg(long)]
    body: bool,

    /// Read the slot repeatedly, once per prompt, into the `--out` directory.
    ///
    /// Change one thing on the instrument, then type what you changed, and the capture
    /// is saved under that name. A blank line stops. Comparing the captures shows
    /// which bytes each control changes.
    #[arg(long, requires = "out")]
    sweep: bool,
}

#[derive(Args)]
pub struct EditArgs {
    /// A file (`.ne5p` for `drawbar-cli program`, `.ne5t` for `drawbar-cli setlist`, `.ne5l` for
    /// `drawbar-cli live`, `.ne5s` for `drawbar-cli settings`) or a slot on the instrument (`7:4`).
    /// Editing a slot reads it, changes it and writes it back over USB, so it needs
    /// `--yes` or a confirmation. Omit it to start from a default, which then needs `-o`.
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
        SlotAction::Put {
            file,
            at,
            original_name,
            yes,
        } => device::put(ui, file, slot::parse(&at)?, class, original_name, yes),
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
