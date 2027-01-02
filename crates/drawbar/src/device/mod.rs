//! The instrument: what the app knows about the attached Nord, and the channel that
//! talks to it. The UI never touches a transport. It sends a [`DeviceCmd`] to a worker that
//! owns one and reads [`DeviceEvent`]s back, one operation at a time, since a transaction
//! is not re-entrant. What the user asks for waits in `pending` and runs ahead of the
//! background walk in [`Scan`].

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use drawbar_format::accept::{Acceptance, Family};
use drawbar_usb::error::OpenStep;
use drawbar_usb::wire::{AllocationUnit, Bank, Dependency, ProgramInfo, Status};
use drawbar_usb::{Location, ObjectClass};
use eframe::egui;

use crate::link::{Held, Keyboard, Print, Spot, Standing, There};
use crate::log::Log;
use crate::ondisk::OnDisk;
use crate::queue::Queue;
use crate::strings::{counted, folder, place, shown};
use crate::tabs::Tabs;
use crate::workspace::{LocalEntity, Moved, Origin, Workspace};

#[cfg(all(test, unix))]
mod hardware;
#[cfg(all(test, unix))]
mod links_on_hardware;
mod scan;
mod scratch;
#[cfg(not(target_arch = "wasm32"))]
pub use scratch::shelf;
mod worker;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
use native::Link;

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
use web::Link;

pub use scan::{Progress, Scan};
use scratch::Scratch;
pub use worker::{Emit, Flow};

/// The number the panel labels a zero-indexed bank with.
///
/// `None` for an index of `u32::MAX`, which is refused instead of wrapping onto another
/// bank's cache.
pub(crate) fn user_bank(index: u32) -> Option<u32> {
    index.checked_add(1)
}

/// One row of the instrument's partition table: a class it has, under the device's name
/// for it. A class this app has no name for arrives as [`ObjectClass::Unknown`] and is
/// shown under `name`.
pub struct Partition {
    pub class: ObjectClass,
    /// The device's own word: `Piano`, `Samp Lib`, `Program`, `Set List`, …
    pub name: String,
    /// Whether this is the `(Native)` view of a library: a second view of a pool the table
    /// already lists under its user partition, not a separate folder.
    pub native: bool,
    /// `None` where the partition reports no usable unit.
    pub unit: Option<AllocationUnit>,
}

/// What the UI asks the instrument to do.
#[derive(Clone)]
pub enum DeviceCmd {
    /// One class end to end (counters and every bank) inside a single session, streaming
    /// a [`DeviceEvent::BankScanned`] as each bank arrives.
    ScanClass {
        class: ObjectClass,
    },
    /// One `INFO` per slot of a single bank. A mutation rescans only the bank it touched,
    /// since no other can have changed.
    ScanBank {
        class: ObjectClass,
        bank: u32,
    },
    SlotInfo {
        class: ObjectClass,
        at: Location,
    },
    Deps {
        class: ObjectClass,
        at: Location,
    },
    Get {
        class: ObjectClass,
        at: Location,
        why: Purpose,
    },
    /// Copy every one of `slots` to this computer inside a single session. An object too
    /// large to hold streams to a file, reported as [`DeviceEvent::Fetched`]; the rest
    /// come back as [`DeviceEvent::Got`]. A failure stops the batch there.
    CopyAll {
        class: ObjectClass,
        slots: Vec<Location>,
    },
    /// Walk set lists and programs to everything a bundle of them holds, list each one's
    /// dependencies, report those slots and `also` in [`DeviceEvent::Gathered`], and copy
    /// each once to this computer, one session per class.
    Gather {
        roots: Vec<(ObjectClass, Location)>,
        also: Vec<(ObjectClass, Location)>,
        /// Which export this is for, echoed in [`DeviceEvent::Gathered`].
        request: u64,
    },
    Put {
        /// The asset on this computer this came from. The [`DeviceEvent::Sent`] this
        /// raises names it, so a lone put settles the queue as a batch does.
        id: u64,
        class: ObjectClass,
        at: Location,
        name: String,
        payload: Payload,
        expect: Expect,
    },
    /// Every queued object of one class, written inside a single session.
    ///
    /// Each item runs the same read-back, delete, write and restore flow as a lone
    /// [`DeviceCmd::Put`]; only the session is shared, and a restore runs in one of its
    /// own after it. A refusal stops the batch there; an item whose slot is not as it
    /// expects is skipped.
    SendAll {
        class: ObjectClass,
        items: Vec<Outgoing>,
    },
    Move {
        class: ObjectClass,
        from: Location,
        to: Location,
    },
    Duplicate {
        class: ObjectClass,
        from: Location,
        to: Location,
    },
    Delete {
        class: ObjectClass,
        at: Location,
    },
    Rename {
        class: ObjectClass,
        at: Location,
        name: String,
        expect: Expect,
    },
    Select {
        class: ObjectClass,
        at: Location,
    },
    /// Select again whichever of `written` the panel is on when this runs, so it plays
    /// what was just written there.
    ///
    /// ⚠️ The panel's position is read when this runs. Selecting without reading would move
    /// a panel turned since the last walk and discard the edits made there.
    Reload {
        class: ObjectClass,
        written: Vec<Location>,
    },
    Disconnect,
}

/// What a read of a slot is for, which decides where its bytes go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    /// A view of the slot, opened in a tab without joining the local list. A double-click
    /// asks for this.
    View,
    /// A copy on this computer: a row in the list like any other.
    Copy,
    /// The occupant of a slot something is queued for, to be compared with what is
    /// waiting.
    ///
    /// ⚠️ These bytes never reach the workspace: a copy nobody asked for would be a row
    /// nobody can account for.
    Compare,
    /// The slot's content, to be saved as the file linked to it. See [`crate::bring`].
    Pull,
}

/// One object waiting to go back to the instrument.
#[derive(Clone)]
pub struct Outgoing {
    pub id: u64,
    pub at: Location,
    pub name: String,
    pub payload: Payload,
    pub expect: Expect,
}

/// What a write or a rename expects its slot to hold, as the user was shown it when they
/// asked. The worker reads the slot just before, and leaves one holding anything else as
/// it is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Expect {
    Vacant,
    /// ⚠️ `crc` is `None` where the class or the read that found the occupant reports no
    /// checksum; the occupant is then known by its name and body length.
    Holds {
        crc: Option<u32>,
        len: u32,
        name: String,
    },
}

impl Expect {
    /// What a read reporting `info` found, `None` for an empty slot.
    pub fn of(info: Option<&ProgramInfo>) -> Expect {
        match info {
            None => Expect::Vacant,
            Some(info) => Expect::Holds {
                crc: info.crc32,
                len: info.body_len,
                name: info.name.trim().to_string(),
            },
        }
    }

    /// This once every rename and save of the slot `at` waiting in `pending` has run. Any
    /// other command there puts another sound in the slot than the one shown, or none.
    fn after(
        self,
        pending: &VecDeque<(DeviceCmd, Option<Respot>)>,
        class: ObjectClass,
        at: Location,
    ) -> Expect {
        let Expect::Holds {
            mut crc,
            mut len,
            mut name,
        } = self
        else {
            return self;
        };
        for (cmd, _) in pending {
            match cmd {
                DeviceCmd::Rename {
                    class: c,
                    at: a,
                    name: given,
                    ..
                } if (*c, *a) == (class, at) => name = given.clone(),
                DeviceCmd::Put {
                    class: c,
                    at: a,
                    name: sent,
                    payload,
                    ..
                } if (*c, *a) == (class, at) => {
                    if let Some(print) = payload.print() {
                        crc = crc.map(|_| print.crc);
                        len = print.len;
                    }
                    name = slot_name(class, sent, Some(&name)).unwrap_or(name);
                }
                _ => {}
            }
        }
        Expect::Holds { crc, len, name }
    }

    /// Whether a slot found holding `now` holds what this expects: the same checksum and
    /// length, or where either side has no checksum, the same name and length.
    pub fn matches(&self, now: &Expect) -> bool {
        match (self, now) {
            (Expect::Vacant, Expect::Vacant) => true,
            (
                Expect::Holds { crc, len, name },
                Expect::Holds {
                    crc: c,
                    len: l,
                    name: n,
                },
            ) => {
                let same = match (crc, c) {
                    (Some(crc), Some(now)) => crc == now,
                    _ => name == n,
                };
                len == l && same
            }
            (Expect::Vacant, Expect::Holds { .. }) | (Expect::Holds { .. }, Expect::Vacant) => {
                false
            }
        }
    }
}

/// What a write sends: the bytes an asset holds, or the file it rests in, which the
/// write reads a transfer chunk at a time and never whole.
#[derive(Clone)]
pub enum Payload {
    Bytes(Vec<u8>),
    File {
        file: Arc<OnDisk>,
        /// What a slot holding the file reports, from the check that cleared it to be
        /// sent.
        print: Print,
    },
}

impl Payload {
    /// What sending `entity` writes, or why the instrument must not be sent it. One resting
    /// in its file under an edit is sent once the edit is saved there.
    pub fn of(entity: &LocalEntity) -> Result<Payload, String> {
        entity.sendable()?;
        match (entity.rests(), &entity.container) {
            (None, _) => Ok(Payload::Bytes(entity.bytes.to_vec())),
            (Some(_), _) if entity.is_unsaved() => {
                Err("it holds an edit not yet saved into its file".into())
            }
            (Some(file), Some(container)) => Ok(Payload::File {
                file: file.clone(),
                print: container.print().ok_or("its body is too long for a slot")?,
            }),
            (Some(_), None) => Err("its checksum has not been checked".into()),
        }
    }

    /// What a slot holding what this writes reports.
    pub fn print(&self) -> Option<Print> {
        match self {
            Payload::Bytes(bytes) => crate::workspace::print_of(bytes),
            Payload::File { print, .. } => Some(*print),
        }
    }
}

/// How the status strip describes one operation.
///
/// The activity log keeps the protocol line; the status strip gets sentences that name
/// places and things as the panel does, with no class numbers or wire verbs.
#[derive(Clone)]
pub struct Words {
    pub doing: String,
    pub done: String,
    pub failed: String,
}

fn words(verbs: (&str, &str, &str), what: String) -> Words {
    Words {
        doing: format!("{} {what}…", verbs.0),
        done: format!("{} {what}", verbs.1),
        failed: format!("Could not {} {what}", verbs.2),
    }
}

const READING: (&str, &str, &str) = ("Reading", "Read", "read");
const COPYING: (&str, &str, &str) = ("Copying", "Copied", "copy");

impl DeviceCmd {
    /// What the log and the in-flight spinner call this operation.
    pub fn label(&self) -> String {
        match self {
            DeviceCmd::ScanClass { class } => format!("scan {}", class.label()),
            DeviceCmd::ScanBank { bank, .. } => format!("scan bank {bank}"),
            DeviceCmd::SlotInfo { at, .. } => format!("info {}", shown(*at)),
            DeviceCmd::Deps { at, .. } => format!("deps {}", shown(*at)),
            DeviceCmd::Get { at, why, .. } => match why {
                Purpose::Compare => format!("get {} (to compare)", shown(*at)),
                Purpose::Pull => format!("get {} (to bring in)", shown(*at)),
                Purpose::Copy | Purpose::View => format!("get {}", shown(*at)),
            },
            DeviceCmd::CopyAll { class, slots } => {
                format!("get {} objects <- {}", slots.len(), class.label())
            }
            DeviceCmd::Gather { roots, also, .. } => {
                format!("gather a bundle of {} objects", roots.len() + also.len())
            }
            DeviceCmd::Put { at, name, .. } => format!("put {name} -> {}", shown(*at)),
            DeviceCmd::SendAll { class, items } => {
                format!("put {} objects -> {}", items.len(), class.label())
            }
            DeviceCmd::Move { from, to, .. } => {
                format!("move {} -> {}", shown(*from), shown(*to))
            }
            DeviceCmd::Duplicate { from, to, .. } => {
                format!("duplicate {} -> {}", shown(*from), shown(*to))
            }
            DeviceCmd::Delete { at, .. } => format!("delete {}", shown(*at)),
            DeviceCmd::Rename { at, name, .. } => format!("rename {} to {name:?}", shown(*at)),
            DeviceCmd::Select { at, .. } => format!("select {}", shown(*at)),
            DeviceCmd::Reload { class, .. } => format!("reload the {} panel", class.label()),
            DeviceCmd::Disconnect => "disconnect".into(),
        }
    }

    /// Whether leaving should wait for this to finish: a write, which cut short can leave a
    /// slot empty or incomplete, a read the user asked for, or what either leaves to do.
    ///
    /// ⚠️ Every command but [`DeviceCmd::Disconnect`] holds a session open, and one never
    /// closed can make every slot read as empty. A class's listing is left out all the
    /// same: drawbar starts one for every class at each connection.
    fn must_finish(&self) -> bool {
        match self {
            DeviceCmd::Put { .. }
            | DeviceCmd::SendAll { .. }
            | DeviceCmd::Move { .. }
            | DeviceCmd::Duplicate { .. }
            | DeviceCmd::Delete { .. }
            | DeviceCmd::Rename { .. }
            | DeviceCmd::Get { .. }
            | DeviceCmd::CopyAll { .. }
            | DeviceCmd::Gather { .. }
            | DeviceCmd::Select { .. }
            | DeviceCmd::SlotInfo { .. }
            | DeviceCmd::Deps { .. }
            | DeviceCmd::Reload { .. }
            | DeviceCmd::ScanBank { .. } => true,
            DeviceCmd::ScanClass { .. } | DeviceCmd::Disconnect => false,
        }
    }

    /// What telemetry calls this operation. `None` for a release, which asks nothing of
    /// the instrument.
    pub fn metric(&self) -> Option<crate::telemetry::Op> {
        let (name, class, asked) = match self {
            DeviceCmd::ScanClass { class } => ("scan-class", class, false),
            DeviceCmd::ScanBank { class, .. } => ("scan-bank", class, false),
            DeviceCmd::SlotInfo { class, .. } => ("info", class, false),
            DeviceCmd::Deps { class, .. } => ("deps", class, false),
            DeviceCmd::Get { class, why, .. } => ("get", class, !matches!(why, Purpose::Compare)),
            DeviceCmd::Put { class, .. } => ("put", class, true),
            DeviceCmd::SendAll { class, .. } => ("send-all", class, true),
            DeviceCmd::Move { class, .. } => ("move", class, true),
            DeviceCmd::Duplicate { class, .. } => ("duplicate", class, true),
            DeviceCmd::Delete { class, .. } => ("delete", class, true),
            DeviceCmd::Rename { class, .. } => ("rename", class, true),
            DeviceCmd::Select { class, .. } => ("select", class, false),
            DeviceCmd::Reload { class, .. } => ("reload", class, false),
            DeviceCmd::CopyAll { class, .. } => ("copy-all", class, true),
            // A bundle's closure crosses classes, so the row names none.
            DeviceCmd::Gather { .. } => {
                return Some(crate::telemetry::Op {
                    name: "gather",
                    class: None,
                    asked: true,
                })
            }
            DeviceCmd::Disconnect => return None,
        };
        Some(crate::telemetry::Op {
            name,
            class: Some(*class),
            asked,
        })
    }

    /// The slots this copies to this computer.
    fn copies(&self) -> Vec<(ObjectClass, Location)> {
        match self {
            DeviceCmd::CopyAll { class, slots } => slots.iter().map(|at| (*class, *at)).collect(),
            DeviceCmd::Get {
                class,
                at,
                why: Purpose::Copy,
            } => vec![(*class, *at)],
            _ => Vec::new(),
        }
    }

    /// The plain sentences the status strip shows for this operation.
    pub fn words(&self) -> Words {
        match self {
            DeviceCmd::ScanClass { class } => words(READING, folder(*class).to_string()),
            DeviceCmd::ScanBank { class, bank, .. } => {
                words(READING, format!("{} — bank {bank}", folder(*class)))
            }
            DeviceCmd::SlotInfo { class, at } => words(READING, place(*class, *at)),
            DeviceCmd::Deps { class, at } => {
                words(READING, format!("what {} needs", place(*class, *at)))
            }
            DeviceCmd::Get {
                class,
                at,
                why: Purpose::Compare,
            } => words(READING, format!("what is in {}", place(*class, *at))),
            DeviceCmd::Get {
                class,
                at,
                why: Purpose::Pull,
            } => words(
                ("Bringing in", "Brought in", "bring in"),
                place(*class, *at),
            ),
            DeviceCmd::Get { class, at, .. } => {
                words(COPYING, format!("{} to this computer", place(*class, *at)))
            }
            DeviceCmd::Gather { roots, also, .. } => words(
                COPYING,
                format!(
                    "{} and what they play to this computer",
                    counted(roots.len() + also.len(), "sound", "sounds")
                ),
            ),
            DeviceCmd::CopyAll { class, slots } => words(
                COPYING,
                format!(
                    "{} from {} to this computer",
                    counted(slots.len(), "sound", "sounds"),
                    folder(*class)
                ),
            ),
            DeviceCmd::Put {
                class, at, name, ..
            } => words(
                ("Sending", "Sent", "send"),
                format!("“{name}” to {}", place(*class, *at)),
            ),
            DeviceCmd::SendAll { class, items } => words(
                ("Sending", "Sent", "send"),
                format!(
                    "{} to {}",
                    counted(items.len(), "sound", "sounds"),
                    folder(*class)
                ),
            ),
            DeviceCmd::Move { class, from, to } => words(
                ("Moving", "Moved", "move"),
                format!("{} to {}", place(*class, *from), place(*class, *to)),
            ),
            DeviceCmd::Duplicate { class, from, to } => words(
                COPYING,
                format!("{} to {}", place(*class, *from), place(*class, *to)),
            ),
            DeviceCmd::Delete { class, at } => {
                words(("Deleting", "Deleted", "delete"), place(*class, *at))
            }
            DeviceCmd::Rename {
                class, at, name, ..
            } => words(
                ("Renaming", "Renamed", "rename"),
                format!("{} to “{name}”", place(*class, *at)),
            ),
            DeviceCmd::Select { class, at } => words(
                ("Loading", "Loaded", "load"),
                format!("{} on the instrument", place(*class, *at)),
            ),
            DeviceCmd::Reload { .. } => words(
                ("Reloading", "Reloaded", "reload"),
                "what the panel plays".into(),
            ),
            DeviceCmd::Disconnect => words(
                ("Releasing", "Released", "release"),
                "the instrument".into(),
            ),
        }
    }
}

/// An object read off the instrument into a file of drawbar's own, to be copied into the
/// library, after which the file goes.
#[derive(Debug, PartialEq, Eq)]
pub struct Fetched {
    pub class: ObjectClass,
    pub at: Location,
    /// The name its slot reports.
    pub name: String,
    /// Its format's tag, which names its file's extension.
    pub tag: String,
    pub file: crate::store::Outside,
    pub len: u64,
    /// What its slot reported, as the read took it.
    pub print: Print,
}

/// A connection that did not start.
pub struct ConnectFault {
    /// What telemetry calls the step that failed.
    pub kind: &'static str,
    /// The reason, for the log.
    pub why: String,
}

impl ConnectFault {
    /// No device to open was found.
    pub fn find(why: impl Into<String>) -> Self {
        Self {
            kind: "connect-find",
            why: why.into(),
        }
    }

    /// The transport would not open.
    pub fn open(e: &drawbar_usb::Error) -> Self {
        let kind = match e {
            drawbar_usb::Error::Open { step, .. } => match step {
                OpenStep::Device => "connect-open",
                OpenStep::Configuration => "connect-configure",
                OpenStep::Interface => "connect-interface",
                OpenStep::Endpoint => "connect-endpoint",
                OpenStep::Claim => "connect-claim",
            },
            _ => "connect-failed",
        };
        Self {
            kind,
            why: e.to_string(),
        }
    }
}

/// What the worker reports back.
pub enum DeviceEvent {
    Connected(DeviceCard),
    /// The browser's device chooser closed with nothing picked.
    ConnectDismissed,
    ConnectFailed(ConnectFault),
    Disconnected {
        /// The connection was lost to a cable or transport failure, not released on
        /// request.
        lost: bool,
    },
    Started(String),
    Finished,
    /// The instrument's partition table, in table order: the classes it has, which nothing
    /// else knows before it arrives. Read once per connection.
    Partitions(Vec<Partition>),
    /// A class's counters, read at the start of its walk and with each bank rescan.
    ClassStatus {
        class: ObjectClass,
        status: Status,
        /// Banks a starting walk will deliver, as the instrument's own bank list divides
        /// the class; `None` from a rescan, which starts no walk.
        banks: Option<u32>,
    },
    /// The device's division of a class into banks, read at the start of its walk.
    Geometry {
        class: ObjectClass,
        banks: Vec<Bank>,
    },
    /// The slot the panel has loaded in a class, from a `FOCUS` read or from the select
    /// that put it there; `None` when focus is supported but nothing is loaded. A class
    /// whose `FOCUS` answers `0x15` (focus n/a) sends none from a read.
    Focus {
        class: ObjectClass,
        at: Option<Location>,
    },
    BankScanned {
        class: ObjectClass,
        bank: u32,
        /// One entry per slot, `None` where the slot is vacant. Shorter than the bank
        /// asked for when the device said the class ends here.
        slots: Vec<Option<ProgramInfo>>,
    },
    SlotInfo {
        class: ObjectClass,
        at: Location,
        info: Option<ProgramInfo>,
    },
    Deps {
        class: ObjectClass,
        at: Location,
        deps: Vec<Dependency>,
    },
    Got {
        /// What the read's own `INFO` reported.
        info: ProgramInfo,
        origin: Origin,
        bytes: Vec<u8>,
        why: Purpose,
    },
    /// An object of a [`DeviceCmd::CopyAll`] too large to hold, read into a file.
    Fetched(Fetched),
    /// The slots a [`DeviceCmd::Gather`] found and is copying, and each piano or sample
    /// it needed and found in no one slot.
    Gathered {
        request: u64,
        slots: Vec<(ObjectClass, Location)>,
        unfound: Vec<String>,
    },
    /// A read found the slot empty. This is the instrument's answer, not a fault, and it
    /// settles a slot no walk has reached.
    Vacant {
        class: ObjectClass,
        at: Location,
        why: Purpose,
    },
    /// One object landed on the instrument, so it is no longer owed. Every write path
    /// raises one, a lone put as well as a batch.
    Sent {
        id: u64,
        class: ObjectClass,
        at: Location,
        /// The name the write was given, which names the slot without its format tag.
        name: String,
        /// What the write carried: what the slot now holds and what the asset is saved as
        /// from here on (see [`Workspace::landed`] and [`Workspace::landed_file`]). The
        /// asset may hold something else by now, since a write takes as long as the
        /// instrument takes.
        sent: Payload,
    },
    /// A write found its slot holding something other than it expected, and wrote
    /// nothing. `holds` is what the slot holds now, `None` where it is empty.
    Changed {
        id: u64,
        class: ObjectClass,
        at: Location,
        holds: Option<ProgramInfo>,
    },
    /// A rename found its slot holding something other than it expected, and was not sent.
    NotRenamed {
        class: ObjectClass,
        at: Location,
        expect: Expect,
        found: Expect,
    },
    /// A slot's former contents, which a failed write and a failed restore, or a delete
    /// that may have landed, left in the file they were read into.
    Kept {
        at: Location,
        /// Where the file is, in words a person can follow to it.
        place: String,
    },
    Note(String),
    OpOk(String),
    OpFailed(String),
    InstrumentChanged,
}

/// The attached instrument, from its USB descriptors, which answer before any transaction
/// opens.
///
/// `firmware`, `build`, `kind` and `max_transfer` come from
/// [`Identity`](drawbar_usb::transport::usb::Identity), which only the desktop transport
/// reads, so the browser build leaves them `None`.
#[derive(Clone)]
pub struct DeviceCard {
    pub product: String,
    pub manufacturer: Option<String>,
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
    /// The vendor-specific interface this app claimed, by its descriptor number.
    pub interface: Option<u8>,
    /// Firmware version in hundredths: `204` is 2.04.
    pub firmware: Option<u16>,
    /// Reported at vendor request `0x05`. Plausibly a build number, unconfirmed.
    pub build: Option<u16>,
    /// Reported at vendor request `0x00`, and shown raw. An Electro 7 61 on OS 1.14 reports
    /// 0 and an Electro 7 HP on OS 1.40 reports 2. Reported by their owner; not confirmed
    /// on hardware.
    ///
    /// ⚠️ Whether it follows the model or the OS version is not known.
    pub kind: Option<u16>,
    /// Largest transfer the device will accept or produce, in bytes, framing included.
    pub max_transfer: Option<u32>,
}

#[derive(Default)]
pub enum Connection {
    #[default]
    Disconnected,
    Connecting,
    Connected(DeviceCard),
}

/// One slot's detail, as the last `info`/`deps` reported it.
#[derive(Default)]
pub struct Detail {
    /// The slot it answers for, by class and address.
    ///
    /// ⚠️ Both are needed: every class uses the same bank and slot numbers (a program and
    /// a sample can both sit at 1:1), so only the class tells the two answers apart.
    pub at: Option<(ObjectClass, Location)>,
    /// What the last `info` reported, shaped as [`DeviceState::slot`] shapes a scanned
    /// slot: `Some(None)` is a slot answered empty, and `None` is one never asked about.
    pub info: Option<Option<ProgramInfo>>,
    pub deps: Option<Vec<Dependency>>,
}

/// The UI's cache of the instrument. Nothing here is authoritative: it is what the device
/// last said, and [`Scan::read_at`] says when.
#[derive(Default)]
pub struct DeviceState {
    pub connection: Connection,
    /// The operation currently running, if any. One at a time.
    pub in_flight: Option<Words>,
    pub inventory: Vec<Status>,
    /// The background read of every class.
    pub scan: Scan,
    /// The slot the panel has loaded in a class, as the instrument last reported it.
    focus: HashMap<ObjectClass, Option<Location>>,
    /// The device's banks per class, with their names and capacities.
    geometry: HashMap<ObjectClass, Vec<Bank>>,
    /// The instrument's partition table, in table order. Empty until it is read, which
    /// means unknown, not an instrument with no folders.
    partitions: Vec<Partition>,
    banks: HashMap<(ObjectClass, u32), Vec<Option<ProgramInfo>>>,
    /// What each set list or program the instrument has listed dependencies for needs,
    /// by class and slot. Cleared when the instrument reports a change or disconnects.
    needs: HashMap<(ObjectClass, u32, u32), Vec<drawbar_format::bundle::Key>>,
    pub detail: Detail,
    /// The keyboard the card last attached names. See [`DeviceState::attached`].
    keyboard: Option<Keyboard>,
    /// Whether the library has links for several keyboards the attached one may be.
    unsure: bool,
}

/// What the log says while Sync is off because the attached keyboard is
/// [`DeviceState::unsure`].
pub const UNSURE: &str = match cfg!(target_arch = "wasm32") {
    true => {
        "Sync is off: this library has more than one set of links for keyboards with this \
         name, and the browser can't tell which set is this one's. Use the desktop app to \
         sync it."
    }
    false => {
        "Sync is off: this library has more than one set of links for keyboards with this \
         name, and drawbar couldn't tell which set is this one's. Disconnect it and \
         connect it again."
    }
};

impl DeviceCard {
    /// What tells this instrument from others: its serial number, or its product name
    /// where it reports none.
    pub fn instrument(&self) -> String {
        self.serial.clone().unwrap_or_else(|| self.product.clone())
    }
}

impl DeviceState {
    pub fn connected(&self) -> bool {
        matches!(self.connection, Connection::Connected(_))
    }

    pub fn product(&self) -> Option<&str> {
        self.card().map(|card| card.product.as_str())
    }

    /// What the descriptors and endpoint 0 said about the attached instrument.
    pub fn card(&self) -> Option<&DeviceCard> {
        match &self.connection {
            Connection::Connected(card) => Some(card),
            _ => None,
        }
    }

    /// The keyboard attached, as a library knows one. `None` while its links are not told
    /// from another's ([`DeviceState::unsure`]), so nothing reads or changes either's.
    pub fn keyboard(&self) -> Option<&Keyboard> {
        self.attached().filter(|_| !self.unsure)
    }

    /// The keyboard attached, whether or not its links are told from another's.
    pub fn attached(&self) -> Option<&Keyboard> {
        self.keyboard.as_ref().filter(|_| self.connected())
    }

    /// Whether the attached keyboard's kind was not read and the library has links for
    /// several kinds of its model.
    pub fn unsure(&self) -> bool {
        self.connected() && self.unsure
    }

    /// Look again at which keyboards `workspace` has links for, and say so once where
    /// they leave the attached one [`DeviceState::unsure`].
    fn tell_apart(&mut self, workspace: &Workspace, log: &mut Log) {
        let attached = self.attached().filter(|it| it.kind.is_none());
        let unsure = attached.is_some_and(|it| workspace.kinds_of(it).len() > 1);
        if unsure && !self.unsure {
            log.trouble(UNSURE);
        }
        self.unsure = unsure;
    }

    fn attach(&mut self, mut card: DeviceCard) {
        // Measured in Chrome: WebUSB gives a device with no serial number string an
        // empty one.
        card.serial = card.serial.filter(|serial| !serial.is_empty());
        self.keyboard = Some(Keyboard {
            model: card.product.clone(),
            serial: card.serial.clone(),
            kind: card.kind.filter(|_| card.serial.is_none()),
        });
        self.unsure = false;
        self.connection = Connection::Connected(card);
    }

    /// The firmware version as the panel writes it (`2.04`), where the transport could ask
    /// for it.
    pub fn firmware(&self) -> Option<String> {
        // 204/100 = 2 and 204%100 = 04, and the panel reads 2.04.
        self.card()?
            .firmware
            .map(|held| format!("{}.{:02}", held / 100, held % 100))
    }

    /// What the instrument calls a bank, by the number the panel labels it with.
    ///
    /// For pianos these are the panel's categories, such as `Grand` and `Upright`.
    pub fn bank_name(&self, class: ObjectClass, bank: u32) -> Option<&str> {
        let name = self
            .geometry
            .get(&class)?
            .iter()
            .find(|held| user_bank(held.index) == Some(bank))?
            .name
            .trim();
        (!name.is_empty()).then_some(name)
    }

    /// The slot the panel has loaded in a class, as the instrument last reported it: at the
    /// start of a walk, and after a select or reload this app asked for.
    ///
    /// ⚠️ A selection made on the panel itself is not in here until one of those.
    pub fn focused(&self, class: ObjectClass) -> Option<Location> {
        self.focus.get(&class).copied().flatten()
    }

    /// Whether the panel loads slots of this class, as far as its reads have said.
    fn has_focus(&self, class: ObjectClass) -> bool {
        self.focus.contains_key(&class)
    }

    /// Record what a slot said it depends on. The list belongs to that slot.
    fn depends(&mut self, class: ObjectClass, at: Location, deps: Vec<Dependency>) {
        if self.detail.at != Some((class, at)) {
            self.detail = Detail {
                at: Some((class, at)),
                ..Detail::default()
            };
        }
        let key = (class, at.bank, at.slot);
        self.needs.insert(key, drawbar_usb::bundle::needs(&deps));
        self.detail.deps = Some(deps);
    }

    /// What the set list or program in a slot needs, as the instrument last listed it.
    pub fn needs_of(
        &self,
        class: ObjectClass,
        at: Location,
    ) -> Option<&[drawbar_format::bundle::Key]> {
        let key = (class, at.bank, at.slot);
        self.needs.get(&key).map(Vec::as_slice)
    }

    /// The Pianos bank a program's Type dial picks by its stored value, which counts the
    /// banks from 0 in the instrument's order. Confirmed on hardware.
    pub fn pianos_of(&self, category: u8) -> Option<&[Option<ProgramInfo>]> {
        self.bank(ObjectClass::Piano, u32::from(category) + 1)
    }

    /// The piano a program's Type and Model dials pick, by the name the scan read there:
    /// the Model dial counts the Type's bank in slot order. Confirmed on hardware.
    pub fn piano_at(&self, category: u8, model: usize) -> Option<&str> {
        let piano = self.pianos_of(category)?.get(model)?.as_ref()?;
        Some(piano.name.trim())
    }

    /// Whether every bank the class declares has been read, so a slot missing from the
    /// cache is missing from the instrument.
    pub fn read_whole(&self, class: ObjectClass) -> bool {
        self.geometry.get(&class).is_some_and(|banks| {
            !banks.is_empty()
                && banks.iter().all(|bank| {
                    user_bank(bank.index).is_some_and(|n| self.banks.contains_key(&(class, n)))
                })
        })
    }

    /// A scanned bank's slots, or `None` if it has not been scanned.
    pub fn bank(&self, class: ObjectClass, bank: u32) -> Option<&[Option<ProgramInfo>]> {
        self.banks.get(&(class, bank)).map(Vec::as_slice)
    }

    /// The classes the instrument declares, in its own table order.
    ///
    /// These are the classes the browser, the switcher and a resync walk. Empty until the
    /// partition table has been read. The `(Native)` rows are left out: each is a second
    /// view of a library the table already lists under its user partition.
    pub fn classes(&self) -> Vec<ObjectClass> {
        self.partitions
            .iter()
            .filter(|row| !row.native)
            .map(|row| row.class)
            .collect()
    }

    /// What the browser calls a class's folder: the panel's word for a class this app
    /// names, and otherwise the name the instrument's partition table gave it.
    pub fn folder_name(&self, class: ObjectClass) -> &str {
        let ObjectClass::Unknown(_) = class else {
            return folder(class);
        };
        self.partition(class)
            .map(|row| row.name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| folder(class))
    }

    /// The size of one unit of what `STATUS` counts, for this class's partition.
    ///
    /// ⚠️ `None` means not read yet, not byte-granular: a slot-addressed partition reports
    /// a unit of 1 like any other unit.
    pub fn allocation_unit(&self, class: ObjectClass) -> Option<AllocationUnit> {
        self.partition(class)?.unit
    }

    fn partition(&self, class: ObjectClass) -> Option<&Partition> {
        self.partitions
            .iter()
            .find(|row| !row.native && row.class == class)
    }

    /// How many banks a class declares.
    ///
    /// ⚠️ The device's division of the class, read at the start of its walk, not the banks
    /// scanned so far ([`DeviceState::banks_of`]). Zero until that geometry arrives.
    pub fn banks(&self, class: ObjectClass) -> usize {
        self.geometry.get(&class).map_or(0, Vec::len)
    }

    /// The banks of a class that have been read, in order.
    pub fn banks_of(&self, class: ObjectClass) -> Vec<u32> {
        let mut banks: Vec<u32> = self
            .banks
            .keys()
            .filter(|(raw, _)| *raw == class)
            .map(|(_, bank)| *bank)
            .collect();
        banks.sort_unstable();
        banks
    }

    /// What a slot holds, from the scan cache. `Some(None)` is a scanned empty slot.
    pub fn slot(&self, class: ObjectClass, at: Location) -> Option<Option<&ProgramInfo>> {
        let bank = self.bank(class, user_bank(at.bank)?)?;
        bank.get(at.slot as usize).map(Option::as_ref)
    }

    /// The format tags the scanned slots of a class report, in the order first seen.
    ///
    /// This is what the folder holds, read from each slot's own format tag. An unscanned
    /// class returns nothing, which means unknown, not empty.
    pub fn formats_in(&self, class: ObjectClass) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for bank in self.banks_of(class) {
            for info in self.bank(class, bank).into_iter().flatten().flatten() {
                let format = info.format.trim();
                if !format.is_empty() && !seen.iter().any(|held| held == format) {
                    seen.push(format.to_string());
                }
            }
        }
        seen
    }

    /// A scanned bank's slots, each with the address it answers to, in address order. A
    /// bank no walk has read has none.
    ///
    /// ⚠️ Converts the scan cache's numbering (banks as the panel counts them, slots from
    /// one) into the zero-indexed [`Location`] everything else uses.
    pub fn slots_of(
        &self,
        class: ObjectClass,
        bank: u32,
    ) -> impl Iterator<Item = (Location, &Option<ProgramInfo>)> + '_ {
        self.bank(class, bank)
            .unwrap_or_default()
            .iter()
            .zip(1u32..)
            .map(move |(held, slot)| (Location::from_user(bank, slot), held))
    }

    /// Every scanned slot of `class`, in address order.
    fn all_slots(
        &self,
        class: ObjectClass,
    ) -> impl Iterator<Item = (Location, &Option<ProgramInfo>)> + '_ {
        self.banks_of(class)
            .into_iter()
            .flat_map(move |bank| self.slots_of(class, bank))
    }

    /// Every slot of `class` a walk found vacant, in address order.
    pub fn free_slots(&self, class: ObjectClass) -> impl Iterator<Item = Location> + '_ {
        self.all_slots(class)
            .filter(|(_, held)| held.is_none())
            .map(|(at, _)| at)
    }

    /// The first slot of `class` known to be vacant and not in `taken`: where a duplicate
    /// lands when the user did not drag it anywhere, and where the next of a queued set
    /// goes.
    ///
    /// ⚠️ `taken` holds addresses already claimed. Two writes to one address leave one
    /// object, so a set queued together takes successive free slots instead of all
    /// landing on the first.
    pub fn first_free(&self, class: ObjectClass, taken: &[Location]) -> Option<Location> {
        self.free_slots(class).find(|at| !taken.contains(at))
    }

    /// Drop one bank's cached names, because something just changed them.
    fn forget_bank(&mut self, class: ObjectClass, bank: u32) {
        self.banks.remove(&(class, bank));
    }

    fn forget_everything(&mut self) {
        self.banks.clear();
        self.focus.clear();
        self.geometry.clear();
        self.partitions.clear();
        self.inventory.clear();
        self.needs.clear();
        self.detail = Detail::default();
        self.scan.clear();
    }

    /// Whether a stored link names a slot this keyboard can have: a class this build
    /// knows and the keyboard declares, a name that is not blank, and an address inside
    /// the class's banks. Unknown until the partition table and the class's banks arrive.
    fn names_a_slot(&self, held: &Held) -> bool {
        let class = held.class();
        let declared =
            self.partitions.is_empty() || self.partitions.iter().any(|row| row.class == class);
        let fits = match &held.spot {
            Spot::Named(name) => !name.trim().is_empty(),
            Spot::At { bank, slot } => self
                .geometry
                .get(&class)
                .is_none_or(|banks| banks.iter().any(|it| it.index == *bank && *slot < it.slots)),
        };
        !matches!(class, ObjectClass::Unknown(_)) && declared && fits
    }
}

/// How full a folder is, short enough for its heading: `312/400` for a class with slots.
/// A library (pianos, samples) counts blocks of its partition's allocation unit, shown as
/// bytes used out of the total once the unit is known and as an item count before.
pub fn occupancy(
    class: ObjectClass,
    inventory: &[Status],
    unit: Option<AllocationUnit>,
) -> Option<String> {
    let status = inventory.iter().find(|status| status.class == class)?;
    if let Some(slots) = status.slots() {
        return Some(format!("{}/{slots}", status.count));
    }
    let Some(unit) = unit else {
        return Some(format!("{} items", status.count));
    };
    let bytes = |units: u64| units.saturating_mul(u64::from(unit.get()));
    Some(crate::room::measure_out_of(
        bytes(u64::from(status.used)),
        bytes(status.total()),
    ))
}

/// The allocation unit a partition reporting `bytes` per unit would hand back.
///
/// Built from a partition record, the only way to build one, so a test cannot invent a
/// unit the wire could not carry.
#[cfg(test)]
pub fn pretend_allocation_unit(bytes: u32) -> AllocationUnit {
    drawbar_usb::wire::Partition {
        index: 0,
        name: String::new(),
        native: false,
        fields: bytes.to_be_bytes().to_vec(),
    }
    .allocation_unit()
    .expect("a partition reporting a unit of at least one")
}

/// The partition table an Electro 5 declares, in its own order, with the net bytes each
/// partition counts in units of. The `(Native)` rows are left out.
///
/// Confirmed on hardware.
#[cfg(test)]
pub const ELECTRO5: [(ObjectClass, &str, u32); 6] = [
    (ObjectClass::Piano, "Piano", 261_632),
    (ObjectClass::Sample, "Samp Lib", 131_064),
    (ObjectClass::Program, "Program", 1),
    (ObjectClass::SetList, "Set List", 1),
    (ObjectClass::Live, "Live", 1),
    (ObjectClass::Settings, "Settings", 1),
];

/// Whether the attached instrument takes an asset, and what is worth saying about it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Fit {
    /// Nothing is attached, so nothing can be said.
    Unattached,
    Takes,
    /// It should land, and this is what has not been checked.
    Warn(String),
    /// It is another instrument's, or a sample instrument of a generation the instrument
    /// does not play, and this is why.
    Refuses(String),
}

impl Fit {
    /// Whether a write may be attempted. Only an outright refusal stops one.
    pub fn allowed(&self) -> bool {
        !matches!(self, Fit::Refuses(_))
    }

    /// The sentence, where there is one to show.
    pub fn why(&self) -> Option<&str> {
        match self {
            Fit::Warn(why) | Fit::Refuses(why) => Some(why),
            Fit::Unattached | Fit::Takes => None,
        }
    }
}

/// Whether the attached instrument takes this asset, from the acceptance table in
/// `drawbar-format` and, where that table says nothing, from what the folder is holding.
/// A sample instrument of a generation the instrument does not play is refused first.
///
/// The asset's home folder decides the class, because an asset is only written to the
/// folder its kind belongs in.
pub fn fit(state: &DeviceState, entity: &LocalEntity) -> Fit {
    let Some(product) = state.product() else {
        return Fit::Unattached;
    };
    let family = Family::from_product(product);
    match (entity.generation(), family.and_then(Family::sample_layout)) {
        (Some(held), Some(plays)) if held != plays.generation() => {
            return Fit::Refuses(format!(
                "This is a {held} sample and a {product} plays {} (.{}).",
                plays.generation(),
                plays.extension()
            ));
        }
        _ => {}
    }
    let Some(class) = crate::browser::Kind::of(entity).home() else {
        return Fit::Takes;
    };
    let tag = entity.tag();
    let resident = || crate::browser::foreign_format(&tag, &state.formats_in(class));
    let unknown = || match resident() {
        Some(why) => Fit::Warn(why),
        None => Fit::Takes,
    };
    let (Some(slot), Some(family)) = (class.storage(), family) else {
        return unknown();
    };
    match family.accepts(slot, &tag) {
        Acceptance::Confirmed => Fit::Takes,
        Acceptance::Inferred => Fit::Warn(format!(
            "This is a {} file and the instrument is a {product}, but no file of this \
             kind has ever been written to one. Sending it is untried.",
            family.label()
        )),
        Acceptance::Refused => Fit::Refuses(match Family::of_tag(&tag) {
            Some(owner) => format!(
                "This is a {} file and the instrument is a {product}.",
                owner.label()
            ),
            // ⚠️ Unreachable while `accepts` refuses only tags another family carries;
            // handled so a widened table cannot panic here.
            None => format!("A {tag} file is not one a {product} takes."),
        }),
        Acceptance::Unknown if !family.written(slot) => Fit::Warn(format!(
            "Nothing of this kind has ever been written to a {product}. Sending it is untried."
        )),
        Acceptance::Unknown => unknown(),
    }
}

/// How `class` keys its slot at `at`: by the address, or by the name a walk found there.
pub(crate) fn spot_at(state: &DeviceState, class: ObjectClass, at: Location) -> Option<Spot> {
    match class.is_library() {
        true => Some(Spot::of(class, at, &state.slot(class, at).flatten()?.name)),
        false => Some(Spot::at(at)),
    }
}

/// Link the copy `id` of the slot `at` of `class`, read as `print`, to that slot on the
/// attached keyboard, unless another asset is linked there already. A slot no walk has
/// named goes by the name a write of the copy gives it.
pub fn link_copy(
    state: &DeviceState,
    workspace: &mut Workspace,
    id: u64,
    class: ObjectClass,
    at: Location,
    print: Print,
) {
    let (Some(keyboard), Some(entity)) = (state.keyboard(), workspace.get(id)) else {
        return;
    };
    let scanned = state
        .slot(class, at)
        .flatten()
        .map(|info| info.name.clone());
    let name = scanned
        .or_else(|| slot_name(class, &entity.name, None))
        .unwrap_or_default();
    let Some(held) = Held::new(class, at, &name, print) else {
        return;
    };
    if workspace.linked_at(keyboard, class, &held.spot).is_none() {
        workspace.link(id, keyboard, held);
    }
}

/// Every piano and sample slot a walk found, by class and name, the lowest address of
/// each name.
type ByName<'s> = HashMap<(ObjectClass, &'s str), (Location, &'s ProgramInfo)>;

fn by_name(state: &DeviceState) -> ByName<'_> {
    let mut by_name = ByName::new();
    for class in [ObjectClass::Piano, ObjectClass::Sample] {
        for (at, info) in occupied(state, class) {
            by_name
                .entry((class, info.name.trim()))
                .or_insert((at, info));
        }
    }
    by_name
}

/// Link each asset with no link on the attached keyboard to the slot it names, where that
/// slot holds exactly its saved body and nothing else is linked there, and log them in
/// one line. Other slots holding the same body do not matter.
///
/// It names the slot its header stores, then the slot it came off or was rescued from,
/// and the first of them holding its body is the one. A piano or sample names the slot
/// of its name, which must hold a body of its length. A new asset, and one the user keeps
/// off the keyboard, names none.
fn link_found(state: &DeviceState, workspace: &mut Workspace, log: &mut Log) {
    let Some(keyboard) = state.keyboard() else {
        return;
    };
    let by_name = by_name(state);
    let found: Vec<(u64, Held)> = workspace
        .listed()
        .filter_map(|entity| Some((entity.id, found(state, &by_name, keyboard, entity)?)))
        .collect();
    let mut claims: HashMap<(ObjectClass, &Spot), usize> = HashMap::new();
    let linked = workspace.entities().iter();
    let linked = linked.filter_map(|entity| entity.held_on(keyboard));
    for held in linked.chain(found.iter().map(|(_, held)| held)) {
        *claims.entry((held.class(), &held.spot)).or_default() += 1;
    }
    let found: Vec<(u64, Held)> = found
        .iter()
        .filter(|(_, held)| claims[&(held.class(), &held.spot)] == 1)
        .cloned()
        .collect();
    if found.is_empty() {
        return;
    }
    for (id, held) in &found {
        workspace.link(*id, keyboard, held.clone());
    }
    log.say(format!(
        "{} linked to {}.",
        counted(found.len(), "file", "files"),
        match found.len() {
            1 => "the slot that holds it",
            _ => "the slots that hold them",
        }
    ));
    log.offer(crate::log::Undo::Unlink {
        keyboard: keyboard.clone(),
        links: found,
    });
}

/// The slot [`link_found`] links an asset to, and what the two agree on.
fn found(
    state: &DeviceState,
    by_name: &ByName<'_>,
    keyboard: &Keyboard,
    entity: &LocalEntity,
) -> Option<Held> {
    if matches!(entity.origin, Origin::Fresh) {
        return None;
    }
    let class = home(entity)?;
    let print = entity.saved_print()?;
    if entity.kept_off(keyboard) || held_here(state, entity).is_some() {
        return None;
    }
    let (at, info) = match class.is_library() {
        true => {
            let name = slot_label(&entity.name)?;
            let &(at, info) = by_name.get(&(class, name.as_str()))?;
            (info.body_len == print.len).then_some((at, info))?
        }
        false => named_slots(entity, class).find_map(|at| {
            let info = state.slot(class, at).flatten()?;
            (info.crc32 == Some(print.crc)).then_some((at, info))
        })?,
    };
    let held = Held::new(class, at, &info.name, print)?;
    fit(state, entity).allowed().then_some(held)
}

/// Store the attached keyboard's kind with each link stored for none whose slot, once its
/// class is read, holds a version the link knows: a keyboard of that name and another kind
/// no longer has it. A slot that reports no checksum is known by its length. Any other
/// link, and every keep-off, stays any kind's.
///
/// Each asset is claimed once while the keyboard stays attached: a library that refuses
/// the change shows the link as it was again.
fn claim_links(state: &DeviceState, workspace: &mut Workspace, claimed: &mut BTreeSet<u64>) {
    let Some(keyboard) = state.keyboard().filter(|it| it.kind.is_some()) else {
        return;
    };
    let unclaimed = workspace.entities().iter().filter(|entity| {
        let link = entity.link_on(keyboard);
        let link = link.filter(|link| link.keyboard.kind.is_none());
        let held = link.and_then(|link| link.held.as_ref());
        held.is_some_and(|held| {
            state.read_whole(held.class())
                && match there(state, held).1 {
                    There::Holds { crc: Some(crc), .. } => held.knew(crc),
                    There::Holds { crc: None, len } => len == held.base.len,
                    There::Unread | There::Vacant => false,
                }
        })
    });
    let unclaimed: Vec<u64> = unclaimed.map(|entity| entity.id).collect();
    for id in unclaimed {
        if claimed.insert(id) {
            workspace.claim_link(id, keyboard);
        }
    }
}

/// Settle slots two assets are linked to, as two libraries that each linked one before
/// they synced leave them: of the files linked to a slot a walk has read, one keeps its
/// link and the others are unlinked, in one log line. Its Undo links each back where no
/// slot had more than two. A link stored for no kind is settled against one stored for a kind
/// only where the library has links for no other kind of the model.
///
/// Every computer keeps the same one: the file saved as what the slot holds, else the one
/// whose link knew what it holds, else the one whose link has the slot's name, else the
/// greatest link.
fn settle_claims(state: &DeviceState, workspace: &mut Workspace, log: &mut Log) {
    let Some(keyboard) = state.keyboard().cloned() else {
        return;
    };
    let model = Keyboard {
        kind: None,
        ..keyboard.clone()
    };
    let alone = workspace.kinds_of(&model).len() < 2;
    type Claims<'e> = Vec<(&'e LocalEntity, &'e Held)>;
    let mut slots: BTreeMap<(u32, &Spot, Option<u16>), Claims<'_>> = BTreeMap::new();
    for entity in workspace.listed() {
        if let (Some(held), Some(link)) = (held_here(state, entity), entity.link_on(&keyboard)) {
            let code = crate::store::keys::class_code(held.class()).unwrap_or_default();
            let of = link.keyboard.kind.filter(|_| !alone);
            let slot = (code, &held.spot, of);
            let claims = slots.entry(slot).or_default();
            claims.push((entity, held));
        }
    }
    let settled: Vec<(u64, &Vec<(&LocalEntity, &Held)>)> = slots
        .values()
        .filter(|claims| claims.len() > 1)
        .filter_map(|claims| Some((kept(state, claims)?, claims)))
        .collect();
    // Linking one file back unlinks the kept one, so only one file per slot can be.
    let undoable = settled.iter().all(|(_, claims)| claims.len() == 2);
    let unlinked: Vec<(u64, Held, u64)> = settled
        .into_iter()
        .flat_map(|(kept, claims)| {
            let others = claims.iter().filter(move |(entity, _)| entity.id != kept);
            others.map(move |(entity, held)| (entity.id, (*held).clone(), kept))
        })
        .collect();
    if unlinked.is_empty() {
        return;
    }
    for (id, ..) in &unlinked {
        workspace.unlink(*id, &keyboard);
    }
    log.say(format!(
        "{} unlinked from a slot another file is linked to.",
        counted(unlinked.len(), "file", "files")
    ));
    if undoable {
        log.offer(crate::log::Undo::Reclaim {
            keyboard,
            links: unlinked,
        });
    }
}

/// Which of the files linked to one slot [`settle_claims`] keeps. `None` while no walk has
/// read the slot.
fn kept(state: &DeviceState, claims: &[(&LocalEntity, &Held)]) -> Option<u64> {
    let (at, there) = there(state, claims.first()?.1);
    if there == There::Unread {
        return None;
    }
    let named = at
        .and_then(|at| state.slot(claims[0].1.class(), at).flatten())
        .map(|info| info.name.trim());
    let rank = |&&(entity, held): &&(&LocalEntity, &Held)| {
        let same = crate::link::standing(held, entity.saved_print(), there) == Standing::Same;
        let knew = matches!(there, There::Holds { crc: Some(crc), .. } if held.knew(crc));
        let named = named.is_some() && held.name() == named;
        (same, knew, named, held.clone(), entity.path.clone())
    };
    claims.iter().max_by_key(rank).map(|(entity, _)| entity.id)
}

/// The slots of `class` an asset names: the address its header stores, then the slot it
/// came off or was rescued from.
pub fn named_slots(entity: &LocalEntity, class: ObjectClass) -> impl Iterator<Item = Location> {
    let stored = entity
        .container
        .as_ref()
        .map(|container| container.header.slot())
        .map(|(bank, slot)| Location {
            bank: bank.into(),
            slot: slot.into(),
        });
    let came_off = match entity.origin {
        Origin::Device { class: from, at } if from == class => Some(at),
        Origin::Rescued { at } => Some(at),
        Origin::Device { .. } | Origin::File(_) | Origin::Fresh => None,
    };
    stored.into_iter().chain(came_off)
}

/// Record the name each linked slot of a bank just read has, where it holds what its file
/// and it last agreed on under another name than the link recorded: the keyboard altered
/// the name it was sent, or the panel renamed the slot, which keeps its checksum. A slot two
/// files claim is left to [`settle_claims`].
fn follow_names(state: &DeviceState, workspace: &mut Workspace, class: ObjectClass, bank: u32) {
    let Some(keyboard) = state.keyboard() else {
        return;
    };
    let claimed = |held: &Held| {
        let others = workspace
            .listed()
            .filter_map(|entity| held_here(state, entity));
        others
            .filter(|other| other.class() == class && other.spot == held.spot)
            .count()
            > 1
    };
    let renamed: Vec<(u64, Held)> = workspace
        .listed()
        .filter_map(|entity| {
            let held = held_here(state, entity).filter(|held| held.class() == class)?;
            let at = held
                .location()
                .filter(|at| user_bank(at.bank) == Some(bank))?;
            let info = state.slot(class, at).flatten()?;
            let name = info.name.trim();
            let agrees = info.crc32 == Some(held.base.crc);
            let renamed = agrees && !name.is_empty() && held.name() != Some(name);
            (renamed && !claimed(held)).then(|| (entity.id, held.agreed(held.base, name)))
        })
        .collect();
    for (id, held) in renamed {
        workspace.link(id, keyboard, held);
    }
}

/// Link a view just kept to the slot it shows, as it was read.
pub fn link_kept(state: &DeviceState, workspace: &mut Workspace, id: u64) {
    let Some(entity) = workspace.get(id) else {
        return;
    };
    if let (Some((class, at)), Some(print)) = (entity.origin.slot(), entity.saved_print()) {
        link_copy(state, workspace, id, class, at, print);
    }
}

/// Link `id` to the slot a send of it reached under `name` as `print`, in place of any
/// other asset.
fn link_sent(
    state: &DeviceState,
    workspace: &mut Workspace,
    id: u64,
    (class, at, name): (ObjectClass, Location, &str),
    print: Print,
) {
    let (Some(keyboard), Some(entity)) = (state.keyboard(), workspace.get(id)) else {
        return;
    };
    let name = slot_name(class, name, None).unwrap_or_default();
    let Some(fresh) = Held::new(class, at, &name, print) else {
        return;
    };
    let held = match entity.held_on(keyboard) {
        Some(held) if held.class() == class && held.spot == fresh.spot => held.agreed(print, &name),
        _ => fresh,
    };
    workspace.link(id, keyboard, held);
}

/// Note the name a write called `name` left the slot `at` with, where `id` is a view of it.
/// A class that names no slots discards the name it is sent.
fn note_written(workspace: &mut Workspace, id: u64, class: ObjectClass, at: Location, name: &str) {
    let shown = workspace
        .get(id)
        .filter(|entity| class.names_its_slots() && entity.origin.slot() == Some((class, at)));
    let Some(given) = shown.and_then(|entity| slot_name(class, name, entity.slot_name())) else {
        return;
    };
    workspace.note_slot_name(id, &given);
}

/// Where the slot `held` names is, and what a walk says it holds there. A slot kept by
/// its name has no address until a walk finds it, and is vacant only once every bank of
/// its class has been read.
pub fn there(state: &DeviceState, held: &Held) -> (Option<Location>, There) {
    let class = held.class();
    let holds = |info: &ProgramInfo| There::Holds {
        crc: info.crc32,
        len: info.body_len,
    };
    let found = match &held.spot {
        Spot::At { bank, slot } => {
            let at = Location {
                bank: *bank,
                slot: *slot,
            };
            return match state.slot(class, at) {
                None => (Some(at), There::Unread),
                Some(None) => (Some(at), There::Vacant),
                Some(Some(info)) => (Some(at), holds(info)),
            };
        }
        Spot::Named(name) => named(state, class, name).next(),
    };
    match found {
        Some((at, info)) => (Some(at), holds(info)),
        None if state.read_whole(class) => (None, There::Vacant),
        None => (None, There::Unread),
    }
}

/// An asset's link on the attached keyboard, unless it names no slot that keyboard can
/// have, which counts as no link.
fn held_here<'e>(state: &DeviceState, entity: &'e LocalEntity) -> Option<&'e Held> {
    let held = entity.held_on(state.keyboard()?);
    held.filter(|held| state.names_a_slot(held))
}

/// An asset's place on a keyboard, and how the asset compares with its slot there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Linked {
    pub class: ObjectClass,
    /// The slot's address, once known: a slot kept by its name has none until a walk
    /// finds it.
    pub at: Option<Location>,
    pub there: There,
    pub standing: Standing,
}

impl Linked {
    /// Whether its address says nothing yet of what the slot holds.
    pub fn faint(&self) -> bool {
        self.at.is_none() || self.standing == Standing::Unread
    }
}

/// How an asset compares with the slot it is linked to on the attached keyboard. `None`
/// while nothing is attached, or the asset has no link there.
pub fn standing_of(state: &DeviceState, entity: &LocalEntity) -> Option<Linked> {
    let held = held_here(state, entity)?;
    let (at, there) = there(state, held);
    Some(Linked {
        class: held.class(),
        at,
        there,
        standing: crate::link::standing(held, entity.saved_print(), there),
    })
}

/// Where an asset is on a keyboard: [`standing_of`] while one is attached, and else the
/// address of its one link, unread.
pub fn place_of(state: &DeviceState, entity: &LocalEntity) -> Option<Linked> {
    if state.connected() {
        return standing_of(state, entity);
    }
    let mut held = entity.links.iter().filter_map(|link| link.held.as_ref());
    let (Some(held), None) = (held.next(), held.next()) else {
        return None;
    };
    Some(Linked {
        class: held.class(),
        at: Some(held.location()?),
        there: There::Unread,
        standing: Standing::Unread,
    })
}

/// The slot an asset stands for on the attached keyboard: the one a kept asset is linked
/// to, where a walk has found it, or the one a view shows.
pub fn slot_of(state: &DeviceState, entity: &LocalEntity) -> Option<(ObjectClass, Location)> {
    if !entity.kept {
        return entity.origin.slot();
    }
    let linked = standing_of(state, entity)?;
    Some((linked.class, linked.at?))
}

/// The slot an asset would be written back to ([`slot_of`]), when this app writes to that
/// class.
pub fn owed(state: &DeviceState, entity: &LocalEntity) -> Option<(ObjectClass, Location)> {
    slot_of(state, entity).filter(|(class, _)| !read_only(*class))
}

/// The asset that stands for the slot `at` of `class`: the one linked to it, or a view of
/// it.
pub fn standing_on<'w>(
    state: &DeviceState,
    workspace: &'w Workspace,
    class: ObjectClass,
    at: Location,
) -> Option<&'w LocalEntity> {
    let linked = state.keyboard().zip(spot_at(state, class, at));
    let linked = linked.and_then(|(keyboard, spot)| workspace.linked_at(keyboard, class, &spot));
    match linked.and_then(|id| workspace.get(id)) {
        Some(entity) => Some(entity),
        None => workspace
            .entities()
            .iter()
            .find(|entity| !entity.kept && entity.origin.slot() == Some((class, at))),
    }
}

/// A slot of the attached keyboard an asset with no link there may be linked to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Offer {
    class: ObjectClass,
    at: Location,
    /// Whether the slot holds exactly what the asset was saved as.
    holds: bool,
}

/// [`link_offers`], each with whether it holds what the asset was saved as.
fn offers(state: &DeviceState, workspace: &Workspace, entity: &LocalEntity) -> Vec<Offer> {
    let (Some(keyboard), Some(class), Some(print)) =
        (state.keyboard(), home(entity), entity.saved_print())
    else {
        return Vec::new();
    };
    if held_here(state, entity).is_some() {
        return Vec::new();
    }
    let fresh = matches!(entity.origin, Origin::Fresh);
    let free = |at: &Location| {
        let spot = spot_at(state, class, *at);
        spot.is_none_or(|spot| workspace.linked_at(keyboard, class, &spot).is_none())
    };
    let offer = |at: Location| {
        let info = state.slot(class, at).flatten()?;
        let holds = info.crc32 == Some(print.crc);
        let named = !fresh && goes_by(class, &entity.name, info.name.trim());
        (holds || named).then_some(Offer { class, at, holds })
    };
    let named = named_slots(entity, class).filter(free).find_map(offer);
    let holding = occupied(state, class)
        .filter(|(at, info)| info.crc32 == Some(print.crc) && named.is_none_or(|it| it.at != *at))
        .map(|(at, _)| at)
        .filter(free)
        .map(|at| Offer {
            class,
            at,
            holds: true,
        });
    named.into_iter().chain(holding).collect()
}

/// The slots of the attached keyboard an asset with no link there may be linked to: the
/// ones holding exactly what it was saved as, and first the slot its header or origin
/// names where that slot holds it or, for an asset that is not new, a sound under its
/// name. Only those no other asset is linked to. Only a hint: nothing is linked, merged or
/// sent by it.
pub fn link_offers(
    state: &DeviceState,
    workspace: &Workspace,
    entity: &LocalEntity,
) -> Vec<(ObjectClass, Location)> {
    let offers = offers(state, workspace, entity).into_iter();
    offers.map(|offer| (offer.class, offer.at)).collect()
}

/// The slots of [`link_offers`] holding exactly what an asset was saved as.
pub fn also_at(
    state: &DeviceState,
    workspace: &Workspace,
    entity: &LocalEntity,
) -> Vec<(ObjectClass, Location)> {
    let offers = offers(state, workspace, entity).into_iter();
    let holding = offers.filter(|offer| offer.holds);
    holding.map(|offer| (offer.class, offer.at)).collect()
}

/// The folder an asset belongs in.
///
/// A view is not on this computer until it is kept, and bytes that decode into nothing
/// belong in no folder.
fn home(entity: &LocalEntity) -> Option<ObjectClass> {
    entity
        .kept
        .then(|| crate::browser::Kind::of(entity).home())
        .flatten()
}

/// The name a write gives its slot, as `drawbar-cli put` names it: the name a rescue's file name
/// carries, else an asset's name without its format suffix, and `None` for a blank name.
pub(crate) fn slot_label(name: &str) -> Option<String> {
    // Application bound; the instrument's maximum is unknown.
    const LONGEST: usize = 64;

    let name = name.trim();
    let rescued = drawbar_usb::envelope::Rescued::parse(name)
        .map(|rescued| rescued.name)
        .filter(|carried| !carried.trim().is_empty());
    let label = rescued
        .as_deref()
        .unwrap_or_else(|| without_tag(name))
        .trim();
    if label.is_empty() {
        return None;
    }
    // A truncated UTF-8 name must still end on a character boundary.
    let end = (0..=LONGEST.min(label.len()))
        .rev()
        .find(|end| label.is_char_boundary(*end))?;
    Some(label[..end].trim_end().to_string())
}

/// The name a write of an asset called `name` leaves its slot of `class` holding, and
/// `None` where the slot can be given nothing of it. `held` is the name there now, which a
/// write of the same name leaves as it is.
pub(crate) fn slot_name(class: ObjectClass, name: &str, held: Option<&str>) -> Option<String> {
    let label = slot_label(name)?;
    match held == Some(label.as_str()) {
        true => Some(label),
        false => class.slot_name(&label),
    }
}

/// Whether a slot of `class` named `held` has the name of the asset called `name`.
fn goes_by(class: ObjectClass, name: &str, held: &str) -> bool {
    slot_name(class, name, Some(held)).as_deref() == Some(held)
}

fn without_tag(name: &str) -> &str {
    match name.rsplit_once('.') {
        // A format tag, not a name that happens to hold a dot: `Bass 2.0` keeps its `0`.
        Some((stem, tag))
            if (2..=5).contains(&tag.len())
                && tag.chars().all(|c| c.is_ascii_alphanumeric())
                && tag.chars().any(|c| c.is_ascii_alphabetic())
                && !stem.trim().is_empty() =>
        {
            stem
        }
        _ => name,
    }
}

/// The slot of a library, other than `at`, already holding the name a write of this
/// asset into `at` would give.
///
/// ⚠️ The instrument refuses that write with [`drawbar_usb::op::NAME_TAKEN`], whatever the
/// slot.
///
/// Slot classes take any number of objects of one name.
pub fn name_taken(
    state: &DeviceState,
    class: ObjectClass,
    at: Location,
    entity: &LocalEntity,
) -> Option<Location> {
    if !class.is_library() {
        return None;
    }
    let name = slot_label(&entity.name)?;
    let taken = named(state, class, &name).find(|(held, _)| *held != at);
    taken.map(|(held, _)| held)
}

/// The slot of a library a walk found under the name a write of this asset would give, the
/// lowest where several are. The names must be equal to the letter. `None` for a slot class, which takes any number of objects of one name.
pub(crate) fn namesake<'s>(
    state: &'s DeviceState,
    class: ObjectClass,
    entity: &LocalEntity,
) -> Option<(Location, &'s ProgramInfo)> {
    let name = slot_label(&entity.name).filter(|_| class.is_library())?;
    occupied(state, class).find(|(_, info)| info.name.trim() == name)
}

/// Every slot of `class` a walk found holding something, lowest address first.
pub(crate) fn occupied(
    state: &DeviceState,
    class: ObjectClass,
) -> impl Iterator<Item = (Location, &ProgramInfo)> + '_ {
    state
        .all_slots(class)
        .filter_map(|(at, held)| Some((at, held.as_ref()?)))
}

/// Every slot of `class` a walk found holding something named `name`, lowest address
/// first.
fn named<'s>(
    state: &'s DeviceState,
    class: ObjectClass,
    name: &'s str,
) -> impl Iterator<Item = (Location, &'s ProgramInfo)> + 's {
    occupied(state, class).filter(move |(_, info)| info.name.trim() == name)
}

/// Whether the browser offers to change a class at all.
///
/// ⚠️ A partition this app cannot name is listed and left alone: nothing here knows what
/// a write into it would mean. Every class it can name takes a write, piano libraries
/// included; [`crate::room::free_bytes`] answers whether the partition has room.
pub fn read_only(class: ObjectClass) -> bool {
    matches!(class, ObjectClass::Unknown(_))
}

pub fn loadable(state: &DeviceState, class: ObjectClass, at: Location) -> bool {
    state.connected()
        && !read_only(class)
        && class.loads_live()
        && state.slot(class, at).flatten().is_some()
}

/// What a write into this class disturbs beyond the slot it lands in, for the question
/// asked before it happens.
///
/// A settings write makes the Electro 5 reload the selected program, so panel state the
/// player has not stored is lost. Confirmed on hardware. Another model is assumed to do
/// the same.
pub fn write_warning(class: ObjectClass) -> Option<&'static str> {
    match class {
        ObjectClass::Settings => Some(
            "Writing settings reloads the selected program on the instrument. \
             Panel changes that have not been stored will be lost.",
        ),
        _ => None,
    }
}

/// Why nothing can be connected, in a browser with no WebUSB.
pub const NO_USB: &str = "This browser can't reach an instrument over USB. Open drawbar in \
     Chrome, Edge or Brave to connect.";

pub struct Device {
    pub state: DeviceState,
    /// Whether this build can reach an instrument at all. Settled once: a browser does
    /// not gain or lose WebUSB while the page is open.
    usb: bool,
    events: Receiver<DeviceEvent>,
    /// A second handle on the worker's end of the channel, so a headless test can hand
    /// [`Device::poll`] the events an instrument would have reported.
    #[cfg(test)]
    from_worker: std::sync::mpsc::Sender<DeviceEvent>,
    link: Link,
    /// What the user asked for, each with the links it moves once it succeeds, taken
    /// when it was asked for: an earlier command in the queue may drop the names a later
    /// one's are keyed by. Always dispatched ahead of the background scan.
    pending: VecDeque<(DeviceCmd, Option<Respot>)>,
    /// What the command in flight leaves to do when it finishes or fails.
    running: Option<Running>,
    /// The list revision [`link_found`] last looked at. It looks again when the list or
    /// the instrument changes, and not every frame.
    list_seen: u64,
    /// The assets [`claim_links`] looked at since this keyboard was attached.
    claimed: BTreeSet<u64>,
    /// Objects read into files, waiting to be copied into the library.
    fetched: Vec<Fetched>,
    /// The slots the last [`DeviceCmd::Gather`] found, until taken.
    gathered: Option<(u64, Vec<(ObjectClass, Location)>)>,
    /// Whether a command failed, a copied slot was empty, or the instrument went, since
    /// the last [`Device::take_failed`].
    failed: bool,
    /// The slots whose former occupants writes left on this computer since the last
    /// [`Device::take_kept`].
    kept: Vec<Location>,
    /// Counts what the instrument has reported and the links that moved since.
    revision: u64,
    /// The Sync sheet, and what Sync is bringing in, while this keyboard is attached.
    pub asks: crate::bring::Asks,
}

/// The follow-up owed by the command in flight, set when it is dispatched.
struct Running {
    /// The class the command is walking, so a scan that fails stops showing as running.
    reading: Option<ObjectClass>,
    /// The banks the command mutates, to be read again once it finishes.
    rescan: Vec<(ObjectClass, u32)>,
    /// The [`DeviceCmd::Reload`] to send once the write has landed.
    reload: Option<DeviceCmd>,
    /// What the command writes: a view back to its slot, or a Sync's batch.
    writing: Option<Writing>,
    /// Whether leaving should wait for the command. See [`DeviceCmd::must_finish`].
    must_finish: bool,
    /// A rescan or reload the app queued after a change. Its success stays off the status
    /// line, which keeps saying what the change did.
    follow_up: bool,
    /// The links the command moves once it succeeds. See [`respot`].
    respot: Option<Respot>,
    /// The slot the command renames.
    renamed: Option<Renamed>,
    /// The slot the command reads to bring in, so a failed read brings nothing in later.
    pulling: Option<(ObjectClass, Location)>,
    /// The slots the command copies to this computer.
    copying: Vec<(ObjectClass, Location)>,
}

/// A slot being renamed, and the names it goes from and to.
struct Renamed {
    class: ObjectClass,
    at: Location,
    from: String,
    to: String,
}

impl Renamed {
    /// `None` where `cmd` is no rename.
    fn of(cmd: &DeviceCmd) -> Option<Renamed> {
        let DeviceCmd::Rename {
            class,
            at,
            name,
            expect: Expect::Holds { name: held, .. },
        } = cmd
        else {
            return None;
        };
        Some(Renamed {
            class: *class,
            at: *at,
            from: held.clone(),
            to: name.clone(),
        })
    }

    /// Note the new name on the view of the slot, unless the slot went by another name than
    /// the view knew: what it holds is then not what the view was read as.
    fn note(self, workspace: &mut Workspace) {
        let view = workspace
            .view_of(self.class, self.at)
            .and_then(|id| workspace.get(id))
            .filter(|view| view.slot_name() == Some(&self.from));
        if let Some(id) = view.map(|view| view.id) {
            workspace.note_slot_name(id, &self.to);
        }
    }
}

/// What a write the instrument is running writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Writing {
    /// A view saved back to its slot.
    Back,
    /// A Sync's batch.
    Batch,
}

/// Slots of one class whose links move. See [`Workspace::respot`].
type Respot = (ObjectClass, Vec<Moved>);

/// The links a slot operation moves once it succeeds: a move swaps two addresses, a
/// delete unlinks, and a rename gives the slot its new name, which keys a piano or sample.
fn respot(state: &DeviceState, cmd: &DeviceCmd) -> Option<Respot> {
    match cmd {
        DeviceCmd::Move { class, from, to } if !class.is_library() => {
            let (from, to) = (Spot::at(*from), Spot::at(*to));
            Some((
                *class,
                vec![
                    (from.clone(), Some(to.clone()), None),
                    (to, Some(from), None),
                ],
            ))
        }
        DeviceCmd::Delete { class, at } => {
            Some((*class, vec![(spot_at(state, *class, *at)?, None, None)]))
        }
        DeviceCmd::Rename {
            class, at, name, ..
        } => {
            let (from, to) = (spot_at(state, *class, *at)?, Spot::of(*class, *at, name));
            Some((*class, vec![(from, Some(to), Some(name.clone()))]))
        }
        _ => None,
    }
}

/// What a slot's `INFO` reports for a program named `name` that sums nothing.
#[cfg(test)]
pub fn reported(at: Location, name: &str) -> ProgramInfo {
    ProgramInfo {
        location: at,
        body_len: 121,
        format: "ne5p".into(),
        version: 4,
        crc32: None,
        modified: None,
        aux: u32::MAX,
        name: name.into(),
    }
}

impl Device {
    pub fn new(ctx: egui::Context) -> Device {
        let (sender, events) = std::sync::mpsc::channel();
        Device {
            state: DeviceState::default(),
            usb: Link::available(),
            events,
            #[cfg(test)]
            from_worker: sender.clone(),
            link: Link::new(ctx, sender, Scratch::default()),
            pending: VecDeque::new(),
            running: None,
            list_seen: 0,
            claimed: BTreeSet::new(),
            fetched: Vec::new(),
            gathered: None,
            failed: false,
            kept: Vec::new(),
            revision: 0,
            asks: crate::bring::Asks::default(),
        }
    }

    /// Changes whenever what the instrument said, or a link derived from it, may have.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether an instrument can be reached from here at all. Anything that offers to
    /// connect asks this first, and is grayed out with [`NO_USB`] on hover when it cannot.
    pub fn usb(&self) -> bool {
        self.usb
    }

    /// ⚠️ Must be reached from the frame the button was clicked in. On the web the
    /// device chooser needs the click's transient user activation, and awaiting
    /// anything first spends it.
    pub fn connect(&mut self, log: &mut Log) {
        if !self.usb {
            log.trouble(NO_USB);
            return;
        }
        if !matches!(self.state.connection, Connection::Disconnected) {
            return;
        }
        self.state.connection = Connection::Connecting;
        log.say("Looking for an instrument…");
        self.link.connect();
    }

    pub fn disconnect(&mut self, log: &mut Log) {
        if !self.state.connected() {
            return;
        }
        log.say("Releasing the instrument…");
        self.pending.clear();
        self.state.scan.clear();
        self.link.disconnect();
    }

    /// Release the instrument on quit, and wait for the worker to close its session.
    ///
    /// ⚠️ Otherwise closing the window mid-command cuts a transaction, and the instrument
    /// holds an open session until it times out. The wait is bounded so an instrument
    /// that has stopped answering cannot hold the window open.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn release(&mut self) {
        self.link.disconnect();
        self.link.join(std::time::Duration::from_secs(2));
    }

    /// Keep the occupant of a slot a write replaces, when it is too large to hold, in
    /// `dir`: this install's own state for the open library, or `None` where the library
    /// cannot be written, for a `rescued` folder of drawbar's own data.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn keep_occupants_in(&self, dir: Option<std::path::PathBuf>) {
        self.link.scratch().keep_in(dir);
    }

    /// Keep the occupant of a slot a write replaces in `dir` of the browser's storage:
    /// the open library's own state for this install, or with `None`, the browser's
    /// library's.
    #[cfg(target_arch = "wasm32")]
    pub fn keep_occupants_in(&self, dir: Option<toshokan::RelPath>) {
        self.link.scratch().keep_in(dir);
    }

    /// Queue one command the user asked for. It runs ahead of the background read, and
    /// after whatever is already in flight, since the protocol runs one transaction at a
    /// time.
    ///
    /// A rename goes out under the name the slot will hold, and is refused where the slot
    /// can be given nothing of the name asked for. What it expects its slot to hold is
    /// brought up to date with the renames and saves already waiting.
    pub fn send(&mut self, mut cmd: DeviceCmd, log: &mut Log) {
        if !self.state.connected() {
            log.trouble("No instrument is attached.");
            return;
        }
        // The same copy again, with nothing but copies asked for since, is a second click.
        let copies = cmd.copies();
        let waiting = self.pending.iter().rev().map(|(cmd, _)| cmd.copies());
        let running = self.running.iter().map(|running| running.copying.clone());
        let mut ahead = waiting.chain(running).take_while(|held| !held.is_empty());
        if ahead.any(|held| held == copies) {
            return;
        }
        if let DeviceCmd::Rename {
            class,
            at,
            name,
            expect,
        } = &mut cmd
        {
            *expect = expect.clone().after(&self.pending, *class, *at);
            let place = place(*class, *at);
            let Some(given) = class.slot_name(name) else {
                log.trouble(format!(
                    "{place} was not renamed: a name needs an English letter or a number."
                ));
                return;
            };
            if given != *name {
                log.say(format!(
                    "{place} takes the name “{given}”: the keyboard keeps up to \
                     16 letters, numbers, spaces and hyphens."
                ));
                *name = given;
            }
        }
        let respot = respot(&self.state, &cmd);
        self.pending.push_back((cmd, respot));
    }

    /// Whether anything failed since the last call, once.
    pub fn take_failed(&mut self) -> bool {
        std::mem::take(&mut self.failed)
    }

    /// The slots whose former occupants writes left on this computer since the last call.
    pub fn take_kept(&mut self) -> Vec<Location> {
        std::mem::take(&mut self.kept)
    }

    /// The slots the last gather found, with its request, once.
    pub fn take_gathered(&mut self) -> Option<(u64, Vec<(ObjectClass, Location)>)> {
        self.gathered.take()
    }

    /// The objects read into files since the last call, to be copied into the library.
    pub fn take_fetched(&mut self) -> Vec<Fetched> {
        std::mem::take(&mut self.fetched)
    }

    /// Walk `class` again, in one session.
    ///
    /// Cached names stay until each bank's replacement arrives. Banks a mutation touches
    /// are dropped at once (see `Device::dispatch`).
    pub fn read_class(&mut self, class: ObjectClass) {
        self.state.scan.start(class);
    }

    /// Read the whole instrument again, one walk per class as attaching does. Each walk
    /// reads its class's counters, geometry and loaded slot at the start of its session.
    pub fn resync(&mut self) {
        for class in self.state.classes() {
            self.read_class(class);
        }
    }

    /// Start the next command if the instrument is free. Call once a frame, after the
    /// UI has queued its commands.
    pub fn pump(&mut self) {
        if !self.state.connected() || self.state.in_flight.is_some() {
            return;
        }
        if let Some((cmd, respot)) = self.pending.pop_front() {
            return self.dispatch(cmd, respot);
        }
        let Some(class) = self.state.scan.take() else {
            return;
        };
        self.dispatch(DeviceCmd::ScanClass { class }, None);
    }

    fn dispatch(&mut self, cmd: DeviceCmd, respot: Option<Respot>) {
        let renamed = Renamed::of(&cmd);
        // Drop affected banks before a mutation so confirmations never quote stale names.
        let touched = match &cmd {
            DeviceCmd::Delete { class, at }
            | DeviceCmd::Rename { class, at, .. }
            | DeviceCmd::Put { class, at, .. } => Some((*class, vec![*at])),
            DeviceCmd::Move { class, from, to } | DeviceCmd::Duplicate { class, from, to } => {
                Some((*class, vec![*from, *to]))
            }
            DeviceCmd::SendAll { class, items } => {
                Some((*class, items.iter().map(|item| item.at).collect()))
            }
            _ => None,
        };
        let rescan: Vec<(ObjectClass, u32)> = touched
            .as_ref()
            .map(|(class, touched)| {
                let mut banks: Vec<u32> =
                    touched.iter().filter_map(|at| user_bank(at.bank)).collect();
                banks.sort_unstable();
                banks.dedup();
                banks.into_iter().map(|bank| (*class, bank)).collect()
            })
            .unwrap_or_default();
        for (class, bank) in &rescan {
            self.state.forget_bank(*class, *bank);
            self.revision += 1;
        }
        if let Some((class, slots)) = &touched {
            let slot_touched = |(held, bank, slot): &(ObjectClass, u32, u32)| {
                held == class && slots.iter().any(|at| at.bank == *bank && at.slot == *slot)
            };
            self.state.needs.retain(|key, _| !slot_touched(key));
        }
        // Writing the Electro 5's loaded slot requires SELECT to reload it. Confirmed on
        // hardware. Another model is assumed alike.
        let written = match &cmd {
            DeviceCmd::Put { class, at, .. } | DeviceCmd::Rename { class, at, .. } => {
                Some((*class, vec![*at]))
            }
            DeviceCmd::SendAll { class, items } => {
                Some((*class, items.iter().map(|item| item.at).collect()))
            }
            _ => None,
        };
        let reload = written
            .filter(|(class, _)| self.state.has_focus(*class))
            .map(|(class, written)| DeviceCmd::Reload { class, written });
        self.running = Some(Running {
            copying: cmd.copies(),
            reading: match &cmd {
                DeviceCmd::ScanClass { class } => Some(*class),
                _ => None,
            },
            rescan,
            reload,
            writing: match &cmd {
                DeviceCmd::Put { .. } => Some(Writing::Back),
                DeviceCmd::SendAll { .. } => Some(Writing::Batch),
                _ => None,
            },
            must_finish: cmd.must_finish(),
            follow_up: matches!(cmd, DeviceCmd::ScanBank { .. } | DeviceCmd::Reload { .. }),
            respot,
            renamed,
            pulling: match &cmd {
                DeviceCmd::Get {
                    class,
                    at,
                    why: Purpose::Pull,
                } => Some((*class, *at)),
                _ => None,
            },
        });
        self.state.in_flight = Some(cmd.words());
        self.link.send(cmd);
    }

    /// Stand in for a browser with no WebUSB.
    #[cfg(test)]
    pub fn pretend_no_usb(&mut self) {
        self.usb = false;
    }

    /// Hand `poll` an event as though the worker had reported it.
    #[cfg(test)]
    pub fn pretend(&mut self, event: DeviceEvent) {
        let _ = self.from_worker.send(event);
    }

    /// What the user has asked the instrument for and it has not started yet.
    #[cfg(test)]
    pub fn queued(&self) -> VecDeque<&DeviceCmd> {
        self.pending.iter().map(|(cmd, _)| cmd).collect()
    }

    /// Attach an instrument, as its descriptors would have. The product string matches
    /// the recorded exchanges in `drawbar-usb`.
    #[cfg(test)]
    pub fn pretend_attached(&mut self) {
        self.pretend_attached_as("Nord Electro 5");
    }

    /// Attach an instrument with the given product string, for rules that depend on the
    /// model.
    #[cfg(test)]
    pub fn pretend_attached_as(&mut self, product: &str) {
        self.state.attach(DeviceCard {
            build: Some(7),
            firmware: Some(204),
            interface: Some(3),
            kind: Some(1),
            manufacturer: Some("Clavia DMI AB".into()),
            max_transfer: Some(4096),
            product: product.to_string(),
            product_id: 0,
            serial: None,
            vendor_id: 0x0ffc,
        });
    }

    /// Attach the card attached now again, reporting `kind`.
    #[cfg(test)]
    pub fn pretend_kind(&mut self, kind: Option<u16>) {
        let card = self.state.card().expect("attached").clone();
        self.state.attach(DeviceCard { kind, ..card });
        self.claimed.clear();
        self.list_seen = u64::MAX;
    }

    /// Attach the card attached now again, reporting `serial`.
    #[cfg(test)]
    pub fn pretend_serial(&mut self, serial: &str) {
        let card = self.state.card().expect("attached").clone();
        let serial = Some(serial.to_string());
        self.state.attach(DeviceCard { serial, ..card });
    }

    /// Fill in a bank as though a walk had answered, under the panel's bank number, which
    /// is the number [`DeviceEvent::BankScanned`] carries.
    #[cfg(test)]
    pub fn pretend_scanned(&mut self, class: ObjectClass, bank: u32, names: &[&str]) {
        use drawbar_usb::wire::ProgramInfo;

        self.pretend_attached();
        let slots = names
            .iter()
            .enumerate()
            .map(|(slot, name)| {
                // An empty name makes a vacant slot.
                (!name.is_empty()).then(|| ProgramInfo {
                    location: Location::from_user(bank, slot as u32 + 1),
                    body_len: 121,
                    format: "ne5p".into(),
                    version: 4,
                    crc32: None,
                    modified: None,
                    aux: u32::MAX,
                    name: (*name).to_string(),
                })
            })
            .collect();
        self.state.banks.insert((class, bank), slots);
    }

    /// Give the instrument the partition table it would have declared: the class of each
    /// row, the device's name for it, and the net bytes its counters are in units of.
    #[cfg(test)]
    pub fn pretend_partitions(&mut self, table: &[(ObjectClass, &str, u32)]) {
        self.state.partitions = table
            .iter()
            .map(|(class, name, bytes)| Partition {
                class: *class,
                name: (*name).to_string(),
                native: false,
                unit: Some(pretend_allocation_unit(*bytes)),
            })
            .collect();
    }

    /// Fill in a bank as a walk of a class that checksums what it holds would have: a
    /// name and the body CRC-32 the device reports for each occupied slot.
    ///
    /// The counterpart of [`Device::pretend_scanned`], whose slots report no checksum.
    #[cfg(test)]
    pub fn pretend_bodies(&mut self, class: ObjectClass, bank: u32, slots: &[Option<(&str, u32)>]) {
        self.pretend_attached();
        let slots = slots
            .iter()
            .enumerate()
            .map(|(slot, held)| {
                held.map(|(name, crc)| ProgramInfo {
                    location: Location::from_user(bank, slot as u32 + 1),
                    body_len: 121,
                    format: "ne5p".into(),
                    version: 4,
                    crc32: Some(crc),
                    modified: None,
                    aux: u32::MAX,
                    name: name.to_string(),
                })
            })
            .collect();
        self.state.banks.insert((class, bank), slots);
    }

    /// Fill in a bank as a walk of a piano or sample library would have: a name and a
    /// body length for each occupied slot, and no checksum, since those slots report none.
    #[cfg(test)]
    pub fn pretend_lengths(
        &mut self,
        class: ObjectClass,
        bank: u32,
        slots: &[Option<(&str, u32)>],
    ) {
        self.pretend_attached();
        let slots = slots
            .iter()
            .enumerate()
            .map(|(slot, held)| {
                held.map(|(name, body_len)| ProgramInfo {
                    location: Location::from_user(bank, slot as u32 + 1),
                    body_len,
                    format: "npno".into(),
                    version: 540,
                    crc32: None,
                    modified: None,
                    aux: u32::MAX,
                    name: name.to_string(),
                })
            })
            .collect();
        self.state.banks.insert((class, bank), slots);
    }

    /// Give a class the banks the device would have reported, for a headless render.
    #[cfg(test)]
    pub fn pretend_geometry(&mut self, class: ObjectClass, banks: &[(&str, u32)]) {
        let banks = banks
            .iter()
            .enumerate()
            .map(|(index, (name, slots))| Bank {
                index: index as u32,
                name: (*name).to_string(),
                slots: *slots,
            })
            .collect();
        self.state.geometry.insert(class, banks);
    }

    /// Answer for a slot's dependencies, as a `DEPENDENCIES` read would have.
    #[cfg(test)]
    pub fn pretend_deps(&mut self, class: ObjectClass, at: Location, deps: Vec<Dependency>) {
        self.state.depends(class, at, deps);
    }

    /// Put the panel on a slot, as a walk's `FOCUS` read would have.
    #[cfg(test)]
    pub fn pretend_focused(&mut self, class: ObjectClass, at: Location) {
        self.state.focus.insert(class, Some(at));
    }

    /// Drop everything the last instrument said, and whatever its command in flight was
    /// owed.
    fn forget(&mut self) {
        self.state.forget_everything();
        self.running = None;
        self.claimed.clear();
        self.asks = crate::bring::Asks::default();
        self.revision += 1;
    }

    /// Whether a write to the instrument is running or waiting to run.
    pub fn sending(&self) -> bool {
        let writes =
            |cmd: &DeviceCmd| matches!(cmd, DeviceCmd::Put { .. } | DeviceCmd::SendAll { .. });
        let running = self.running.as_ref();
        running.is_some_and(|running| running.writing.is_some())
            || self.pending.iter().any(|(cmd, _)| writes(cmd))
    }

    /// Whether a write, a read the user asked for, or what either leaves to do is running
    /// or waiting to run.
    pub fn must_finish(&self) -> bool {
        let running = self.running.as_ref();
        running.is_some_and(|running| running.must_finish)
            || self.pending.iter().any(|(cmd, _)| cmd.must_finish())
    }

    /// Log each slot just read whose body differs from what the asset linked to it was
    /// saved as.
    ///
    /// Once per asset per read of its bank, at info level: the checksums are protocol
    /// detail, and the user sees the row's mark.
    fn disagreements(&self, class: ObjectClass, bank: u32, workspace: &Workspace, log: &mut Log) {
        for entity in workspace.listed() {
            let Some(linked) = standing_of(&self.state, entity) else {
                continue;
            };
            let Some(at) = linked
                .at
                .filter(|at| linked.class == class && user_bank(at.bank) == Some(bank))
            else {
                continue;
            };
            let (
                Some(here),
                There::Holds {
                    crc: Some(there), ..
                },
            ) = (entity.saved.crc32(), linked.there)
            else {
                continue;
            };
            if here != there {
                log.info(format!(
                    "{} reports crc32 {there:#010x}; “{}” is saved as {here:#010x}",
                    place(class, at),
                    entity.name
                ));
            }
        }
    }

    /// Drain the worker's events into the cache, the local list and the tabs. Call once
    /// a frame.
    pub fn poll(
        &mut self,
        log: &mut Log,
        workspace: &mut Workspace,
        tabs: &mut Tabs,
        queue: &mut Queue,
    ) {
        let now = workspace.ctx().input(|input| input.time);
        let mut heard = false;
        if self.list_seen != workspace.revision() {
            self.state.tell_apart(workspace, log);
        }
        while let Ok(event) = self.events.try_recv() {
            heard = true;
            match event {
                DeviceEvent::Connected(card) => {
                    crate::telemetry::attached(Some(&card));
                    log.info(format!(
                        "connected: {} ({:04x}:{:04x})",
                        card.product, card.vendor_id, card.product_id
                    ));
                    log.say(format!("{} is attached.", card.product));
                    self.state.attach(card);
                    self.state.tell_apart(workspace, log);
                    self.forget();
                    self.pending.clear();
                }
                DeviceEvent::ConnectDismissed => {
                    crate::telemetry::fault("usb", "connect-dismissed");
                    log.say("No instrument was chosen.");
                    self.state.connection = Connection::Disconnected;
                }
                DeviceEvent::ConnectFailed(fault) => {
                    crate::telemetry::fault("usb", fault.kind);
                    log.error(fault.why);
                    log.trouble("No instrument could be opened.");
                    self.state.connection = Connection::Disconnected;
                }
                // ⚠️ Disconnection must not clear local edits waiting for the instrument.
                DeviceEvent::Disconnected { lost } => {
                    if lost {
                        crate::telemetry::fault("usb", "lost");
                    }
                    crate::telemetry::attached(None);
                    self.failed = true;
                    match lost {
                        true => log.trouble("The instrument went away. Reconnect when it's back."),
                        false => log.say("The instrument was released."),
                    }
                    self.state.connection = Connection::Disconnected;
                    self.state.in_flight = None;
                    self.forget();
                    self.pending.clear();
                }
                DeviceEvent::Started(what) => log.info(what),
                DeviceEvent::Finished => {
                    if let Some(running) = self.running.take() {
                        if let Some(class) = running.reading {
                            self.state.scan.finished(class);
                            self.state.scan.heard(class, now);
                        }
                        // The panel is still playing what it read before the write.
                        self.pending.extend(running.reload.map(|cmd| (cmd, None)));
                        self.pending.extend(
                            running
                                .rescan
                                .into_iter()
                                .map(|(class, bank)| (DeviceCmd::ScanBank { class, bank }, None)),
                        );
                    }
                    self.state.in_flight = None;
                }
                DeviceEvent::ClassStatus {
                    class,
                    status,
                    banks,
                } => {
                    self.state.inventory.retain(|held| held.class != class);
                    self.state.inventory.push(status);
                    if banks.is_some() {
                        self.state.scan.expect(class, banks);
                    }
                }
                // Only the partition table says which classes exist, so the walk starts
                // here.
                // ⚠️ The queue outlives a disconnection, and its entries were checked
                // against whatever was attached when they were queued.
                DeviceEvent::Partitions(partitions) => {
                    self.state.partitions = partitions;
                    crate::queue::refit(workspace, &self.state, queue, log);
                    crate::queue::reattach(&self.state, queue);
                    self.resync();
                }
                DeviceEvent::Geometry { class, banks } => {
                    self.state.geometry.insert(class, banks);
                }
                DeviceEvent::Focus { class, at } => {
                    self.state.focus.insert(class, at);
                }
                // An empty bank is still an answer: dropping it would leave its old names
                // in place.
                DeviceEvent::BankScanned { class, bank, slots } => {
                    self.state.banks.insert((class, bank), slots);
                    self.state.scan.bank(class, bank);
                    self.state.scan.heard(class, now);
                    self.disagreements(class, bank, workspace, log);
                    follow_names(&self.state, workspace, class, bank);
                    crate::queue::refresh(&self.state, queue);
                    crate::queue::refit(workspace, &self.state, queue, log);
                }
                DeviceEvent::SlotInfo { class, at, info } => {
                    self.state.detail = Detail {
                        at: Some((class, at)),
                        info: Some(info),
                        deps: None,
                    };
                }
                DeviceEvent::Deps { class, at, deps } => self.state.depends(class, at, deps),
                // A view belongs to its tab, a copied read becomes a local entity, and
                // an occupant read for a diff goes only to the queue.
                DeviceEvent::Got {
                    info,
                    origin,
                    bytes,
                    why,
                } => match why {
                    Purpose::View => {
                        let id = workspace.view(worker::entity_name(&info), origin, bytes, log);
                        workspace.note_slot_name(id, &info.name);
                        tabs.open(id);
                    }
                    Purpose::Copy => {
                        let print = crate::workspace::print_of(&bytes);
                        let slot = origin.slot();
                        let name = worker::entity_name(&info);
                        let id = workspace.ingest(name, origin, bytes, log);
                        if let (Some((class, at)), Some(print)) = (slot, print) {
                            link_copy(&self.state, workspace, id, class, at, print);
                        }
                    }
                    Purpose::Compare => {
                        if let Some((class, at)) = origin.slot() {
                            self.asks.read(class, at, &bytes, workspace);
                        }
                    }
                    Purpose::Pull => {
                        if let Some((class, at)) = origin.slot() {
                            let name = info.name.trim();
                            crate::bring::landed(self, workspace, log, (class, at), bytes, name);
                        }
                    }
                },
                DeviceEvent::Fetched(fetched) => self.fetched.push(fetched),
                DeviceEvent::Gathered {
                    request,
                    slots,
                    unfound,
                } => {
                    for what in unfound {
                        log.trouble(format!(
                            "The bundle leaves out the {what}: no one slot holds it."
                        ));
                    }
                    self.gathered = Some((request, slots));
                }
                // An empty slot is a failure to a user who asked to copy or open it, and
                // an answer to the queue: nothing is being replaced.
                DeviceEvent::Vacant { class, at, why } => match why {
                    Purpose::Compare => self.asks.vacant(class, at),
                    Purpose::Pull => self.asks.unpull(class, at),
                    Purpose::Copy | Purpose::View => {
                        self.failed = true;
                        log.error(format!("{} holds nothing to read", shown(at)));
                        log.trouble(format!("{} is empty.", place(class, at)));
                    }
                },
                DeviceEvent::Kept { at, place } => {
                    log.error(format!(
                        "{} may have lost what it held; its bytes are kept at {place}",
                        shown(at)
                    ));
                    self.kept.push(at);
                }
                // This covers that object only; the rest of a batch still waits on its
                // own write.
                DeviceEvent::Sent {
                    id,
                    class,
                    at,
                    name,
                    sent,
                } => {
                    queue.forget(id);
                    let print = sent.print();
                    match sent {
                        Payload::Bytes(bytes) => workspace.landed(id, bytes),
                        Payload::File { file, print } => workspace.landed_file(id, file, print.crc),
                    }
                    note_written(workspace, id, class, at, &name);
                    if let Some(print) = print {
                        link_sent(&self.state, workspace, id, (class, at, &name), print);
                    }
                }
                DeviceEvent::Changed {
                    id,
                    class,
                    at,
                    holds,
                } => {
                    let reload = self.running.as_mut().and_then(|run| run.reload.as_mut());
                    if let Some(DeviceCmd::Reload { written, .. }) = reload {
                        written.retain(|it| *it != at);
                    }
                    // The rest of this batch waits, so no program goes out ahead of
                    // what it plays.
                    self.pending
                        .retain(|(cmd, _)| !matches!(cmd, DeviceCmd::SendAll { .. }));
                    let running = self.running.as_ref();
                    let synced = running.is_some_and(|it| it.writing == Some(Writing::Batch));
                    crate::queue::changed_under(queue, (id, class, at), holds.as_ref());
                    let name = workspace.get(id).map_or("", |entity| entity.name.as_str());
                    log.trouble(format!(
                        "“{name}” was not synced: {} changed on the keyboard.",
                        place(class, at)
                    ));
                    if synced && self.asks.sheet.is_none() {
                        crate::bring::open(self, Some(id), log);
                    }
                }
                // The panel has nothing new to play there.
                DeviceEvent::NotRenamed {
                    class,
                    at,
                    expect,
                    found,
                } => {
                    if let Some(running) = self.running.as_mut() {
                        running.reload = None;
                    }
                    let name = match &expect {
                        Expect::Holds { name, .. } => name,
                        Expect::Vacant => "",
                    };
                    let why = match found {
                        Expect::Vacant => "is empty now",
                        Expect::Holds { .. } => "changed on the keyboard",
                    };
                    let place = place(class, at);
                    log.trouble(format!("“{name}” was not renamed: {place} {why}."));
                }
                DeviceEvent::Note(text) => log.info(text),
                DeviceEvent::OpOk(text) => {
                    log.info(text);
                    let renamed = self.running.as_mut().and_then(|run| run.renamed.take());
                    if let Some(renamed) = renamed {
                        renamed.note(workspace);
                    }
                    let respot = self.running.as_mut().and_then(|run| run.respot.take());
                    if let (Some((class, moves)), Some(keyboard)) = (respot, self.state.keyboard())
                    {
                        workspace.respot(keyboard, class, &moves);
                        crate::queue::unqueue_moved(workspace, queue, log, &[(class, moves)]);
                    }
                    let follow_up = self.running.as_ref().is_some_and(|run| run.follow_up);
                    if let Some(words) = self.state.in_flight.as_ref().filter(|_| !follow_up) {
                        log.say(format!("{}.", words.done));
                    }
                }
                // A refused write left its slot as it was, or empty after a rescue, so
                // the panel has nothing new to play there.
                DeviceEvent::OpFailed(text) => {
                    self.failed = true;
                    if let Some(running) = self.running.as_mut() {
                        running.reload = None;
                        if let Some((class, at)) = running.pulling {
                            self.asks.unpull(class, at);
                        }
                        if running.writing.is_some() {
                            self.pending
                                .retain(|(cmd, _)| !matches!(cmd, DeviceCmd::SendAll { .. }));
                        }
                    }
                    log.error(text);
                    match &self.state.in_flight {
                        Some(words) => {
                            let failed = words.failed.clone();
                            log.trouble(format!("{failed}. The details are below."));
                        }
                        None => log.trouble("Something went wrong. The details are below."),
                    }
                }
                // External changes invalidate every cached name used by later dialogs.
                DeviceEvent::InstrumentChanged => {
                    log.warn("the instrument changed; every cached name is dropped");
                    self.state.needs.clear();
                    log.say("Something changed on the instrument. Reading it again…");
                    self.resync();
                }
            }
        }
        // An asset that arrives while an instrument is attached is linked against what
        // the cache already shows, without waiting for the next walk.
        if heard || self.list_seen != workspace.revision() {
            let before = workspace.revision();
            claim_links(&self.state, workspace, &mut self.claimed);
            settle_claims(&self.state, workspace, log);
            link_found(&self.state, workspace, log);
            crate::bring::follow(self, workspace, queue, log);
            if heard || workspace.revision() != before {
                self.revision += 1;
            }
            self.list_seen = workspace.revision();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: ObjectClass = ObjectClass::Program;

    fn copy(slots: &[u32]) -> DeviceCmd {
        DeviceCmd::CopyAll {
            class: PROGRAM,
            slots: slots
                .iter()
                .map(|slot| Location {
                    bank: 6,
                    slot: *slot,
                })
                .collect(),
        }
    }

    /// An instrument reading the first of `copies`, and the rest asked for after it.
    fn copying(copies: &[&[u32]]) -> crate::testing::Bench {
        let mut bench = crate::testing::Bench::new();
        bench.device.pretend_attached();
        for slots in copies {
            bench.device.send(copy(slots), &mut bench.log);
        }
        bench.device.pump();
        bench
    }

    /// How many commands wait once `cmd` is asked for.
    fn waiting(bench: &mut crate::testing::Bench, cmd: DeviceCmd) -> usize {
        bench.device.send(cmd, &mut bench.log);
        bench.device.queued().len()
    }

    fn hear(bench: &mut crate::testing::Bench, events: Vec<DeviceEvent>) {
        for event in events {
            bench.device.pretend(event);
        }
        let (log, workspace) = (&mut bench.log, &mut bench.workspace);
        bench
            .device
            .poll(log, workspace, &mut bench.tabs, &mut bench.queue);
    }

    #[test]
    fn a_copy_is_asked_for_once_however_many_copies_wait_behind_it() {
        let mut bench = copying(&[&[0]]);
        assert_eq!(waiting(&mut bench, copy(&[0])), 0, "the one running");
        assert_eq!(waiting(&mut bench, copy(&[1])), 1, "another slot");
        assert_eq!(waiting(&mut bench, copy(&[0])), 1, "behind that one");
        assert_eq!(waiting(&mut bench, copy(&[1])), 1, "the one waiting");
    }

    #[test]
    fn a_slot_changed_since_its_copy_was_asked_for_is_copied_again() {
        let at = Location { bank: 6, slot: 0 };
        let rename = DeviceCmd::Rename {
            class: PROGRAM,
            at,
            name: "Grand".into(),
            expect: Expect::Vacant,
        };
        let put = DeviceCmd::Put {
            id: 1,
            class: PROGRAM,
            at,
            name: "Grand".into(),
            payload: Payload::Bytes(crate::workspace::Fresh::Program.bytes().unwrap()),
            expect: Expect::Vacant,
        };
        for change in [rename, put] {
            let label = change.label();
            let mut bench = copying(&[&[0]]);
            assert_eq!(waiting(&mut bench, change), 1, "{label}");
            assert_eq!(waiting(&mut bench, copy(&[0])), 2, "copied after {label}");
            assert_eq!(waiting(&mut bench, copy(&[0])), 2, "once after {label}");
        }
    }

    #[test]
    fn a_slot_a_running_copy_of_several_has_delivered_can_be_copied_again() {
        let at = Location { bank: 6, slot: 0 };
        let mut bench = copying(&[&[0, 1]]);
        let got = DeviceEvent::Got {
            info: reported(at, "Grand.ne5p"),
            origin: Origin::Device { class: PROGRAM, at },
            bytes: crate::workspace::Fresh::Program.bytes().unwrap(),
            why: Purpose::Copy,
        };
        hear(&mut bench, vec![got]);
        assert_eq!(waiting(&mut bench, copy(&[0, 1])), 0, "the same copy");
        assert_eq!(waiting(&mut bench, copy(&[0])), 1, "delivered");
    }

    #[test]
    fn a_copy_that_finished_failed_or_lost_its_instrument_can_be_asked_for_again() {
        let failed = || DeviceEvent::OpFailed("refused".into());
        for (how, events) in [
            ("finished", vec![DeviceEvent::Finished]),
            ("failed", vec![failed(), DeviceEvent::Finished]),
            ("lost", vec![DeviceEvent::Disconnected { lost: true }]),
        ] {
            let mut bench = copying(&[&[0], &[1]]);
            hear(&mut bench, events);
            bench.device.pretend_attached();
            let before = bench.device.queued().len();
            assert_eq!(waiting(&mut bench, copy(&[0])), before + 1, "{how}");
        }
    }

    #[test]
    fn a_slot_is_named_what_this_computer_calls_the_object() {
        let label = |name: &str| slot_label(name);
        assert_eq!(label("Africa-Split.ne5p").as_deref(), Some("Africa-Split"));
        assert_eq!(label("Squabble B.ne5t").as_deref(), Some("Squabble B"));
        assert_eq!(label("  Rotary Fast  ").as_deref(), Some("Rotary Fast"));
        // A dot that is not a tag: a name is allowed to hold one.
        assert_eq!(label("Bass 2.0").as_deref(), Some("Bass 2.0"));
        assert_eq!(label("Mr. Hammond").as_deref(), Some("Mr. Hammond"));
        assert_eq!(
            label(".ne5p").as_deref(),
            Some(".ne5p"),
            "a bare tag is kept as the name"
        );
    }

    #[test]
    fn a_rescue_names_its_slot_as_drawbar_cli_put_does() {
        let label = |name: &str| slot_label(name);
        assert_eq!(
            label("drawbar-rescued-1-4 (Grand).ne5p").as_deref(),
            Some("Grand")
        );
        assert_eq!(
            label("drawbar-rescued-1-4 (Grand) 2.npno").as_deref(),
            Some("Grand")
        );
        assert_eq!(
            label("drawbar-rescued-1-4 (Mix.v2).ne5p").as_deref(),
            Some("Mix.v2")
        );
        assert_eq!(
            label("drawbar-rescued-1-4.ne5p").as_deref(),
            Some("drawbar-rescued-1-4")
        );
        assert_eq!(
            label("drawbar-rescued-1-4 ( ).ne5p").as_deref(),
            Some("drawbar-rescued-1-4 ( )")
        );
    }

    /// ⚠️ A slot renamed to a name it cannot hold reads as empty.
    #[test]
    fn a_rename_goes_out_under_the_name_the_slot_will_hold() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_scanned(class, 8, &["Africa"]);
        let mut renamed = |name: &str| {
            bench.device.pending.clear();
            let at = Location { bank: 7, slot: 0 };
            bench.act(vec![crate::browser::Act::RenameSlot {
                class,
                at,
                name: name.into(),
            }]);
            let sent = bench.device.pending.iter().find_map(|(cmd, _)| match cmd {
                DeviceCmd::Rename { name, .. } => Some(name.clone()),
                _ => None,
            });
            (sent, bench.log.transcript())
        };
        let (sent, said) = renamed("Warm Pad");
        assert_eq!(sent.as_deref(), Some("Warm Pad"));
        assert!(!said.contains("takes the name"), "{said}");

        let (sent, said) = renamed("J.Bach");
        assert_eq!(sent.as_deref(), Some("J-Bach"));
        assert!(
            said.contains("Programs 8:1 takes the name “J-Bach”"),
            "{said}"
        );

        let (sent, said) = renamed("ABCDEFGHIJKLMNOPQRST");
        assert_eq!(sent.as_deref(), Some("ABCDEFGHIJKLMNOP"));
        assert!(said.contains("“ABCDEFGHIJKLMNOP”"), "{said}");

        let (sent, said) = renamed("...");
        assert_eq!(sent, None);
        assert!(said.contains("Programs 8:1 was not renamed"), "{said}");
    }

    /// A file whose name its slot cannot hold still goes by the name it was given there.
    #[test]
    fn a_file_goes_by_the_name_a_send_gives_its_slot() {
        let program = ObjectClass::Program;
        assert!(goes_by(program, "J.Bach.ne5p", "J-Bach"));
        assert!(goes_by(
            program,
            "Longer than sixteen.ns4p",
            "Longer than sixteen"
        ));
        assert!(!goes_by(program, "J.Bach.ne5p", "JBach"));
        assert!(goes_by(
            ObjectClass::Sample,
            "Pad_Slow 2.0.nsmp",
            "Pad_Slow 2.0"
        ));
    }

    #[test]
    fn a_name_with_nothing_in_it_is_not_sent() {
        for nothing in ["", "   ", "\t"] {
            assert_eq!(slot_label(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_long_name_is_cut_on_a_character_boundary() {
        let long = "é".repeat(200);
        let cut = slot_label(&long).expect("something is left");
        assert!(cut.len() <= 64, "{} bytes", cut.len());
        assert!(long.starts_with(&cut));
        assert_eq!(cut.chars().count(), 32, "whole characters only");
    }

    /// Every class this app has a name for. The instrument declares its own.
    fn named() -> impl Iterator<Item = ObjectClass> {
        crate::browser::Kind::ALL
            .into_iter()
            .filter_map(|kind| kind.home())
    }

    fn table() -> Vec<Partition> {
        vec![
            Partition {
                class: ObjectClass::Unknown(0),
                name: "Piano (Native)".into(),
                native: true,
                unit: None,
            },
            Partition {
                class: ObjectClass::Piano,
                name: "Piano".into(),
                native: false,
                unit: Some(pretend_allocation_unit(261_632)),
            },
            Partition {
                class: ObjectClass::Sample,
                name: "Samp Lib".into(),
                native: false,
                unit: Some(pretend_allocation_unit(131_064)),
            },
            Partition {
                class: ObjectClass::Unknown(9),
                name: "Rhythms".into(),
                native: false,
                unit: None,
            },
        ]
    }

    /// A partition this app cannot name is included under the device's name for it and is
    /// read-only. A `(Native)` row is left out.
    #[test]
    fn the_instrument_says_which_classes_it_has() {
        let ctx = egui::Context::default();
        let mut device = Device::new(ctx.clone());
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let mut tabs = Tabs::default();
        assert!(device.state.classes().is_empty(), "nothing read yet");

        device.pretend(DeviceEvent::Partitions(table()));
        device.poll(&mut log, &mut workspace, &mut tabs, &mut Queue::default());
        assert_eq!(
            device.state.classes(),
            vec![
                ObjectClass::Piano,
                ObjectClass::Sample,
                ObjectClass::Unknown(9)
            ]
        );
        assert_eq!(device.state.folder_name(ObjectClass::Piano), "Pianos");
        assert_eq!(device.state.folder_name(ObjectClass::Unknown(9)), "Rhythms");
        assert!(read_only(ObjectClass::Unknown(9)));

        for class in device.state.classes() {
            assert!(device.state.scan.progress(class).is_some(), "{class:?}");
        }
        assert!(device.state.scan.progress(ObjectClass::Program).is_none());

        device.pretend(DeviceEvent::Disconnected { lost: false });
        device.poll(&mut log, &mut workspace, &mut tabs, &mut Queue::default());
        assert!(device.state.classes().is_empty());
    }

    /// A write or delete rescans its bank, and the rescan's counters replace the folder's
    /// total without restarting its walk.
    #[test]
    fn a_rescan_moves_the_folder_total_and_leaves_the_walk_alone() {
        let ctx = egui::Context::default();
        let mut device = Device::new(ctx.clone());
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let mut tabs = Tabs::default();
        let class = ObjectClass::Program;
        let counted = |count| Status {
            class,
            count,
            free: 400 - count,
            used: count,
            dirty: 0,
            spare: 0,
        };

        device.pretend(DeviceEvent::ClassStatus {
            class,
            status: counted(396),
            banks: Some(8),
        });
        device.pretend(DeviceEvent::ClassStatus {
            class,
            status: counted(397),
            banks: None,
        });
        device.poll(&mut log, &mut workspace, &mut tabs, &mut Queue::default());

        assert_eq!(
            occupancy(class, &device.state.inventory, None).as_deref(),
            Some("397/400")
        );
        assert_eq!(
            device
                .state
                .scan
                .progress(class)
                .and_then(|walk| walk.total),
            Some(8)
        );
    }

    #[test]
    fn connecting_without_usb_says_so_and_never_starts_looking() {
        let mut device = Device::new(egui::Context::default());
        let mut log = Log::default();
        device.pretend_no_usb();

        device.connect(&mut log);
        assert!(
            matches!(device.state.connection, Connection::Disconnected),
            "a connection that cannot start must not be left looking"
        );
        assert_eq!(log.status(), (crate::log::Level::Error, NO_USB));
    }

    fn after_connecting(event: DeviceEvent) -> (Device, Log) {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        device.state.connection = Connection::Connecting;
        device.pretend(event);
        device.poll(
            &mut log,
            &mut workspace,
            &mut Tabs::default(),
            &mut Queue::default(),
        );
        (device, log)
    }

    #[test]
    fn closing_the_chooser_stops_looking_without_an_error() {
        let (device, log) = after_connecting(DeviceEvent::ConnectDismissed);

        assert!(matches!(device.state.connection, Connection::Disconnected));
        assert_eq!(
            log.status(),
            (crate::log::Level::Info, "No instrument was chosen.")
        );
        assert_eq!(
            crate::telemetry::recent(),
            vec!["usb: connect-dismissed".to_string()]
        );
    }

    #[test]
    fn a_connection_that_fails_names_the_step_that_stopped_it() {
        let refused = drawbar_usb::Error::Open {
            step: OpenStep::Claim,
            why: "claiming the vendor interface".into(),
        };
        let (device, log) =
            after_connecting(DeviceEvent::ConnectFailed(ConnectFault::open(&refused)));

        assert!(matches!(device.state.connection, Connection::Disconnected));
        assert_eq!(
            log.status(),
            (crate::log::Level::Error, "No instrument could be opened.")
        );
        assert_eq!(
            crate::telemetry::recent(),
            vec!["usb: connect-claim".to_string()]
        );
    }

    #[test]
    fn finding_no_device_and_an_unnamed_open_failure_have_their_own_kinds() {
        let unplugged = drawbar_usb::Error::Transport("bulk read".into());
        assert_eq!(ConnectFault::find("none attached").kind, "connect-find");
        assert_eq!(ConnectFault::open(&unplugged).kind, "connect-failed");
    }

    /// The unit a count is measured in is the partition's own, so it arrives with the
    /// table and is forgotten when the instrument disconnects.
    #[test]
    fn a_count_is_measured_in_the_unit_its_partition_reports() {
        let ctx = egui::Context::default();
        let mut device = Device::new(ctx.clone());
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let mut tabs = Tabs::default();
        let class = ObjectClass::Sample;
        assert_eq!(
            device.state.allocation_unit(class),
            None,
            "nothing read yet"
        );

        device.pretend(DeviceEvent::Partitions(table()));
        device.poll(&mut log, &mut workspace, &mut tabs, &mut Queue::default());
        assert_eq!(
            device.state.allocation_unit(class).map(|unit| unit.get()),
            Some(131_064)
        );
        assert_eq!(
            device.state.allocation_unit(ObjectClass::Unknown(9)),
            None,
            "a partition that reported none"
        );

        device.pretend(DeviceEvent::Disconnected { lost: false });
        device.poll(&mut log, &mut workspace, &mut tabs, &mut Queue::default());
        assert_eq!(device.state.allocation_unit(class), None);
    }

    /// A library counts blocks, not bytes, and one block is its partition's allocation
    /// unit. Until the unit arrives the row shows only the item count; a block count read
    /// as bytes would be off by five orders of magnitude.
    #[test]
    fn a_library_reads_in_bytes_only_once_its_allocation_unit_has_arrived() {
        let class = ObjectClass::Sample;
        // The shape an Electro 5 answers with: 1,472 of the partition's 1,536 blocks
        // in use, each 131,064 net bytes.
        let inventory = [Status {
            class,
            count: 84,
            free: 60,
            used: 1472,
            dirty: 0,
            spare: 4,
        }];
        assert_eq!(
            occupancy(class, &inventory, None).as_deref(),
            Some("84 items"),
            "the count alone until the unit lands"
        );
        assert_eq!(
            occupancy(class, &inventory, Some(pretend_allocation_unit(131_064))).as_deref(),
            Some("184.0/192.0 MB")
        );

        // A slot-addressed class divides into slots, so it never reaches the unit at all.
        let programs = [Status {
            class: ObjectClass::Program,
            count: 128,
            free: 272 * 121,
            used: 128 * 121,
            dirty: 0,
            spare: 0,
        }];
        assert_eq!(
            occupancy(ObjectClass::Program, &programs, None).as_deref(),
            Some("128/400")
        );
    }

    /// The Live and Settings partitions hold less than a megabyte and would read 0/0 in
    /// megabytes.
    #[test]
    fn a_partition_reads_in_the_unit_its_total_calls_for() {
        let partition = |class, used: u32, free: u32| {
            [Status {
                class,
                count: 0,
                free,
                used,
                dirty: 0,
                spare: 0,
            }]
        };
        let byte = Some(pretend_allocation_unit(1));

        let live = ObjectClass::Live;
        assert_eq!(
            occupancy(live, &partition(live, 121, 379), byte).as_deref(),
            Some("121/500 B")
        );

        // The used figure takes the total's unit: 500 bytes alone would read in bytes
        // and look larger than the 24 kB it sits inside.
        let settings = ObjectClass::Settings;
        assert_eq!(
            occupancy(settings, &partition(settings, 500, 24_076), byte).as_deref(),
            Some("0.5/24.0 kB")
        );

        let samples = ObjectClass::Sample;
        assert_eq!(
            occupancy(
                samples,
                &partition(samples, 128, 128),
                Some(pretend_allocation_unit(1024 * 1024))
            )
            .as_deref(),
            Some("128.0/256.0 MB")
        );
    }

    /// A folder emptied on the instrument must not keep showing its old names, and must
    /// not look as if it was never read.
    #[test]
    fn a_bank_that_scans_as_empty_replaces_what_it_held() {
        let ctx = egui::Context::default();
        let mut device = Device::new(ctx.clone());
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let mut tabs = Tabs::default();
        let class = ObjectClass::Sample;

        device.pretend_scanned(class, 1, &["Marimba"]);
        assert_eq!(device.state.bank(class, 1).map(<[_]>::len), Some(1));

        device.pretend(DeviceEvent::BankScanned {
            class,
            bank: 1,
            slots: Vec::new(),
        });
        device.poll(&mut log, &mut workspace, &mut tabs, &mut Queue::default());
        let slots = device.state.bank(class, 1).expect("the bank was read");
        assert!(slots.is_empty(), "read and empty, not never read");
    }

    /// A bank index of `u32::MAX` has no panel number, and is refused instead of wrapping
    /// onto another bank's cache.
    #[test]
    fn a_bank_index_with_no_panel_number_is_refused() {
        let ctx = egui::Context::default();
        let mut device = Device::new(ctx);
        let class = ObjectClass::Program;
        device.pretend_scanned(class, 1, &["Africa Split"]);
        device.state.geometry.insert(
            class,
            vec![Bank {
                index: u32::MAX,
                name: "Nowhere".into(),
                slots: 1,
            }],
        );

        assert!(device
            .state
            .slot(class, Location { bank: 0, slot: 0 })
            .is_some());
        assert!(device
            .state
            .slot(
                class,
                Location {
                    bank: u32::MAX,
                    slot: 0
                }
            )
            .is_none());
        assert_eq!(device.state.bank_name(class, 0), None);
    }

    #[test]
    fn a_settings_write_warns_that_the_panel_reloads() {
        let why = write_warning(ObjectClass::Settings).expect("must warn");
        assert!(why.contains("reloads the selected program"), "{why}");
        for class in named().filter(|class| *class != ObjectClass::Settings) {
            assert!(write_warning(class).is_none(), "{}", folder(class));
        }
    }

    /// What landed is no longer owed, and nothing else is touched: a batch that stops
    /// halfway leaves the rest of the queue as it was.
    #[test]
    fn a_sent_event_clears_the_object_it_names_and_no_other() {
        use crate::workspace::{Fresh, Origin};

        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        let mut tabs = Tabs::default();

        let bytes = {
            let id = workspace.create(Fresh::Program, &mut log).unwrap();
            let bytes = workspace.get(id).unwrap().bytes.to_vec();
            workspace.remove(id, &mut log);
            bytes
        };
        let at = |slot| Location { bank: 6, slot };
        let landed = workspace.ingest(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at: at(3),
            },
            bytes.clone(),
            &mut log,
        );
        let still_owed = workspace.ingest(
            "Squabble-B.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at: at(4),
            },
            bytes,
            &mut log,
        );
        let mut queue = Queue::default();
        for (id, slot) in [(landed, 3), (still_owed, 4)] {
            crate::queue::enqueue(
                &workspace,
                &mut device,
                &mut queue,
                &mut log,
                id,
                ObjectClass::Program,
                at(slot),
            );
        }

        device.pretend(DeviceEvent::Sent {
            id: landed,
            class: ObjectClass::Program,
            at: at(3),
            name: "Sent.ne5p".into(),
            sent: Payload::Bytes(workspace.get(landed).unwrap().bytes.to_vec()),
        });
        device.poll(&mut log, &mut workspace, &mut tabs, &mut queue);

        assert!(!queue.holds(landed), "it was written");
        assert!(queue.holds(still_owed), "still waiting");
        assert_eq!(queue.ids(), vec![still_owed]);
    }

    /// A file that lands after its asset was saved as something else leaves the asset
    /// saved as the file: what the slot holds. The edit saved meanwhile is still on this
    /// computer, now unsaved against the file.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_file_that_lands_after_another_save_is_what_its_asset_is_saved_as() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        device.pretend_attached();
        let (mut log, mut tabs, mut queue) = (Log::default(), Tabs::default(), Queue::default());
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::piano(4);
        let file = crate::testing::on_disk(&dir, "Upright.npno", &bytes);
        let id = crate::testing::rest(&mut workspace, "Upright.npno", file.clone());
        workspace.settle_files(&mut log);
        let crc32 = workspace.get(id).unwrap().saved.crc32().unwrap();
        let sent = Payload::of(workspace.get(id).unwrap()).unwrap();

        // The last byte of its audio, changed, under a checksum that agrees.
        let mut edited = bytes.clone();
        let last = edited.len() - 1;
        edited[last] ^= 1;
        let v1 = drawbar_format::cbin::Generation::V1;
        let body = drawbar_format::crc::crc32(&edited[v1.body_start() as usize..]);
        let stored = v1.checksum_range(edited.len()).unwrap();
        edited[stored].copy_from_slice(&body.to_le_bytes());
        workspace.replace_bytes(id, edited.clone(), crate::workspace::Cause::User, &mut log);
        workspace.mark_saved(id);
        assert!(!workspace.get(id).unwrap().is_unsaved());

        let at = Location::from_user(1, 1);
        device.pretend(DeviceEvent::Sent {
            id,
            class: ObjectClass::Piano,
            at,
            name: "Upright.npno".into(),
            sent,
        });
        device.poll(&mut log, &mut workspace, &mut tabs, &mut queue);

        let entity = workspace.get(id).unwrap();
        assert_eq!(entity.bytes, edited, "the edit is kept");
        assert!(entity.is_unsaved(), "and is not what the slot holds");
        assert!(entity
            .saved
            .file()
            .is_some_and(|held| Arc::ptr_eq(held, &file)));
        assert_eq!(entity.saved.crc32(), Some(crc32));
        let keyboard = device.state.keyboard().cloned().unwrap();
        let held = entity.held_on(&keyboard).map(|held| held.spot.clone());
        assert_eq!(held, Some(Spot::Named("Upright".into())));
        assert_eq!(file.take_reads(), [], "nothing read the file");
    }

    /// One program on this computer, and the body checksum a walk would report for the
    /// slot holding it.
    fn program(workspace: &mut Workspace, log: &mut Log, origin: Origin) -> (u64, u32) {
        let made = workspace
            .create(crate::workspace::Fresh::Program, log)
            .unwrap();
        let bytes = workspace.get(made).unwrap().bytes.to_vec();
        workspace.remove(made, log);
        let id = workspace.ingest("Africa-Split.ne5p".into(), origin, bytes, log);
        let crc = workspace
            .get(id)
            .and_then(|entity| entity.saved.crc32())
            .expect("every CBIN container has one");
        (id, crc)
    }

    /// An asset of another family, on this computer.
    fn stage(workspace: &mut Workspace, log: &mut Log, origin: Origin) -> (u64, u32) {
        let made = workspace
            .create(crate::workspace::Fresh::Stage4Program, log)
            .unwrap();
        let bytes = workspace.get(made).unwrap().bytes.to_vec();
        workspace.remove(made, log);
        let id = workspace.ingest("Africa-Split.ns4p".into(), origin, bytes, log);
        let crc = workspace
            .get(id)
            .and_then(|entity| entity.saved.crc32())
            .expect("every CBIN container has one");
        (id, crc)
    }

    /// The four answers the acceptance table gives, and the fifth for nothing attached.
    #[test]
    fn what_the_instrument_takes_is_decided_by_the_table_then_by_the_folder() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        let (own, _) = program(&mut workspace, &mut log, Origin::Fresh);
        let (other, _) = stage(&mut workspace, &mut log, Origin::Fresh);
        let shared = workspace.ingest(
            "Pad.nsmp".into(),
            Origin::Fresh,
            include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp").to_vec(),
            &mut log,
        );
        let wide = workspace.ingest(
            "Pad.nsmp4".into(),
            Origin::Fresh,
            include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp4")
                .to_vec(),
            &mut log,
        );
        fn held(device: &Device, workspace: &Workspace, id: u64) -> Fit {
            fit(&device.state, workspace.get(id).expect("it is on the list"))
        }
        let held = |device: &Device, id| held(device, &workspace, id);

        assert_eq!(held(&device, own), Fit::Unattached);

        device.pretend_attached();
        assert_eq!(held(&device, own), Fit::Takes, "confirmed on hardware");
        assert_eq!(held(&device, shared), Fit::Takes, "confirmed on hardware");
        match held(&device, other) {
            Fit::Refuses(why) => {
                assert!(why.contains("Stage 4"), "{why}");
                assert!(why.contains("Nord Electro 5"), "{why}");
            }
            answer => panic!("a Stage 4 program on an Electro 5: {answer:?}"),
        }

        device.pretend_attached_as("Nord Stage 4 88");
        match held(&device, other) {
            Fit::Warn(why) => assert!(why.contains("untried"), "{why}"),
            answer => panic!("a Stage 4 program on a Stage 4: {answer:?}"),
        }
        match held(&device, wide) {
            Fit::Warn(why) => assert!(why.contains("untried"), "{why}"),
            answer => panic!("a sample on a Stage 4, which nothing was written to: {answer:?}"),
        }

        // A model with no row in the table falls back to what the folder is holding.
        device.pretend_attached_as("unnamed device");
        assert_eq!(held(&device, own), Fit::Takes);
        device.pretend_scanned(ObjectClass::Program, 7, &["Africa Split"]);
        device.pretend_attached_as("unnamed device");
        match held(&device, other) {
            Fit::Warn(why) => assert!(why.contains("ns4p"), "{why}"),
            answer => panic!("an unnameable instrument holding ne5p: {answer:?}"),
        }
    }

    #[test]
    fn an_electro_7_warns_of_a_live_slot_and_a_sample_and_of_nothing_it_has_taken() {
        use crate::workspace::Fresh;
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        let mut add = |name: &str, bytes: Vec<u8>| {
            workspace.ingest(name.into(), Origin::Fresh, bytes, &mut log)
        };
        let program = add("A.ne7p", Fresh::Electro7Program.bytes().unwrap());
        let settings = add("A.ne7t", Fresh::Electro7Settings.bytes().unwrap());
        let live = add("A.ne7l", Fresh::Electro7Live.bytes().unwrap());
        let piano = add(
            "Tine.npno",
            include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-tine.npno")
                .to_vec(),
        );
        let sample = add(
            "Pad.nsmp4",
            include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp4")
                .to_vec(),
        );
        device.pretend_attached_as("Nord Electro 7");
        let answer = |id| fit(&device.state, workspace.get(id).expect("it is on the list"));
        for id in [program, settings, piano] {
            assert_eq!(answer(id), Fit::Takes);
        }
        for id in [live, sample] {
            let Fit::Warn(why) = answer(id) else {
                panic!("{:?}", answer(id));
            };
            assert!(why.contains("untried"), "{why}");
        }
    }

    #[test]
    fn a_sample_of_a_generation_the_instrument_does_not_play_is_refused() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        let mut sample = |name: &str, bytes: &[u8]| {
            workspace.ingest(name.into(), Origin::Fresh, bytes.to_vec(), &mut log)
        };
        let v2 = sample(
            "Pad.nsmp",
            include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp"),
        );
        let v3 = sample(
            "Tone.nsmp3",
            include_bytes!("../../../drawbar-format/tests/fixtures/nsmp/tone.nsmp3"),
        );
        let v4 = sample(
            "Pad.nsmp4",
            include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp4"),
        );
        let refusal = |device: &Device, id| match fit(
            &device.state,
            workspace.get(id).expect("it is on the list"),
        ) {
            Fit::Refuses(why) => why,
            answer => panic!("{answer:?}"),
        };

        device.pretend_attached_as("Nord Electro 7");
        let older = refusal(&device, v2);
        assert!(older.contains("v2 sample"), "{older}");
        assert!(
            older.contains("Nord Electro 7 plays v4 (.nsmp4)"),
            "{older}"
        );
        let between = refusal(&device, v3);
        assert!(between.contains("plays v4"), "{between}");

        device.pretend_attached();
        let newer = refusal(&device, v4);
        assert!(newer.contains("plays v2 (.nsmp)"), "{newer}");

        // The Grand and the Grand 2 play different generations under one product name.
        device.pretend_attached_as("Nord Grand");
        for id in [v2, v3, v4] {
            let answer = fit(&device.state, workspace.get(id).expect("it is on the list"));
            assert!(answer.allowed(), "{answer:?}");
        }
    }

    #[test]
    fn a_sample_not_decoded_yet_is_refused_under_a_name_that_is_not_a_samples() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let v2 = include_bytes!("../../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp");
        let unread = crate::workspace::Saved {
            id: 1,
            name: "Pad.bin".into(),
            path: None,
            origin: Origin::Fresh,
            content: crate::workspace::Content::unread(v2.len() as u64),
            unsaved: None,
        };
        workspace.restore(vec![unread], None, &mut Log::default());
        workspace.took(1, Some(v2.to_vec()), None);
        let read = workspace.get(1).expect("it is on the list");
        assert!(read.reading(), "not decoded yet");
        let home = crate::browser::Kind::of(read).home();
        assert_eq!(home, None, "its name gives it no folder");

        device.pretend_attached_as("Nord Electro 7");
        let answer = fit(&device.state, read);
        assert!(matches!(answer, Fit::Refuses(_)), "{answer:?}");
    }

    /// A write is the strongest evidence of where an asset stands, because this app put
    /// the bytes there. The read after it decides the row's sign but cannot unlink the
    /// asset.
    #[test]
    fn a_send_links_its_file_to_the_slot_and_a_later_walk_says_how_they_compare() {
        /// What the read after the write reports for the slot.
        enum Rescan {
            /// Nothing read the bank again, which is where a write leaves it.
            Skipped,
            Same,
            Other,
            /// A slot that reports no checksum for what it holds.
            Silent,
        }

        let class = ObjectClass::Program;
        let at = Location { bank: 4, slot: 2 };
        let sent = |rescan: Rescan| {
            let ctx = egui::Context::default();
            let mut workspace = Workspace::new(ctx.clone());
            let mut device = Device::new(ctx);
            let mut log = Log::default();
            let mut tabs = Tabs::default();
            let mut queue = Queue::default();
            let origin = Origin::File("Africa-Split.ne5p".into());
            let (id, crc) = program(&mut workspace, &mut log, origin);
            device.pretend_attached();

            let sent = workspace.get(id).expect("it is on the list").bytes.to_vec();
            device.pretend(DeviceEvent::Sent {
                id,
                class,
                at,
                name: "Sent.ne5p".into(),
                sent: Payload::Bytes(sent),
            });
            device.poll(&mut log, &mut workspace, &mut tabs, &mut queue);

            let reported = match rescan {
                Rescan::Skipped => None,
                Rescan::Same => Some(Some(crc)),
                Rescan::Other => Some(Some(crc ^ 1)),
                Rescan::Silent => Some(None),
            };
            if let Some(crc32) = reported {
                device.pretend(DeviceEvent::BankScanned {
                    class,
                    bank: at.bank + 1,
                    slots: vec![
                        None,
                        None,
                        Some(ProgramInfo {
                            location: at,
                            body_len: 121,
                            format: "ne5p".into(),
                            version: 4,
                            crc32,
                            modified: None,
                            aux: u32::MAX,
                            name: "Africa Split".into(),
                        }),
                    ],
                });
                device.poll(&mut log, &mut workspace, &mut tabs, &mut queue);
            }
            // A second frame with nothing to report: the log is not a per-frame render.
            device.poll(&mut log, &mut workspace, &mut tabs, &mut queue);
            let entity = workspace.get(id).expect("it is on the list");
            let linked = standing_of(&device.state, entity).expect("linked where it landed");
            assert_eq!(linked.at, Some(at));
            (linked.standing, log.transcript(), crc)
        };

        let (standing, said, _) = sent(Rescan::Same);
        assert_eq!(standing, Standing::Same);
        assert!(!said.contains("crc32"), "the two agree: {said}");

        let (standing, said, crc) = sent(Rescan::Other);
        assert_eq!(standing, Standing::Theirs, "the keyboard changed it since");
        assert!(
            said.contains(&format!(
                "Programs 5:3 reports crc32 {:#010x}; “Africa-Split.ne5p” is saved as \
                 {crc:#010x}",
                crc ^ 1
            )),
            "{said}"
        );
        assert_eq!(
            said.matches("reports crc32").count(),
            1,
            "once, on the read"
        );

        let (standing, _, _) = sent(Rescan::Silent);
        assert_eq!(
            standing,
            Standing::Same,
            "a slot of the length sent that reports no checksum holds what was sent"
        );

        let (standing, _, _) = sent(Rescan::Skipped);
        assert_eq!(
            standing,
            Standing::Unread,
            "a bank nothing has read says neither way"
        );
    }

    /// A write takes as long as the instrument takes, and an edit made while one is in
    /// flight is on this computer alone. What landed is what the asset is saved as; what
    /// it holds now is still unsaved, and closing the tab would lose it.
    #[test]
    fn a_send_settles_the_baseline_on_the_bytes_it_carried_and_not_on_a_later_edit() {
        let class = ObjectClass::Program;
        let at = Location { bank: 4, slot: 2 };
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        let mut tabs = Tabs::default();
        let mut queue = Queue::default();
        let (id, _) = program(&mut workspace, &mut log, Origin::Fresh);
        device.pretend_attached();
        crate::queue::enqueue(&workspace, &mut device, &mut queue, &mut log, id, class, at);

        // What the write carries is what the asset held when it went out.
        let sent = workspace.get(id).expect("it is on the list").bytes.to_vec();

        let (_, edited) = crate::fields::apply(&sent, &[("center_panel.gain".into(), "96".into())])
            .expect("the registry takes the set");
        workspace.replace_bytes(id, edited.clone(), crate::workspace::Cause::User, &mut log);

        device.pretend(DeviceEvent::Sent {
            id,
            class,
            at,
            name: "Sent.ne5p".into(),
            sent: Payload::Bytes(sent.clone()),
        });
        device.poll(&mut log, &mut workspace, &mut tabs, &mut queue);

        let entity = workspace.get(id).expect("it is on the list");
        assert_eq!(*entity.saved.bytes(), sent, "the instrument holds these");
        assert_eq!(entity.bytes, edited);
        assert!(entity.is_unsaved(), "the edit was never sent");
        let keyboard = device.state.keyboard().cloned().unwrap();
        let held = entity.held_on(&keyboard).map(|held| held.location());
        assert_eq!(held, Some(Some(at)));
        assert!(!queue.holds(id), "it landed");
    }

    /// A write that lands owes the panel a reload of the slots it wrote, which the
    /// worker checks against where the panel is when it runs. A refused write owes
    /// nothing, and neither does a class whose panel loads no slots.
    #[test]
    fn a_write_that_lands_owes_the_panel_a_reload_and_a_refused_one_does_not() {
        let class = ObjectClass::Program;
        let at = Location { bank: 4, slot: 2 };

        let owed = |focus: bool, refused: Option<DeviceEvent>| {
            let ctx = egui::Context::default();
            let mut workspace = Workspace::new(ctx.clone());
            let mut device = Device::new(ctx);
            let mut log = Log::default();
            device.pretend_attached();
            if focus {
                device.pretend_focused(class, Location { bank: 0, slot: 0 });
            }
            device.send(
                DeviceCmd::Put {
                    id: 1,
                    class,
                    at,
                    name: "Africa Split".into(),
                    payload: Payload::Bytes(vec![0; 4]),
                    expect: Expect::Vacant,
                },
                &mut log,
            );
            device.pump();
            if let Some(refused) = refused {
                device.pretend(refused);
            }
            device.pretend(DeviceEvent::Finished);
            device.poll(
                &mut log,
                &mut workspace,
                &mut Tabs::default(),
                &mut Queue::default(),
            );
            device.queued().into_iter().find_map(|cmd| match cmd {
                DeviceCmd::Reload { class, written } => Some((*class, written.clone())),
                _ => None,
            })
        };

        let failed = || Some(DeviceEvent::OpFailed("put: refused".into()));
        let changed = || {
            let (id, holds) = (1, None);
            Some(DeviceEvent::Changed {
                id,
                class,
                at,
                holds,
            })
        };
        assert_eq!(owed(true, None), Some((class, vec![at])));
        assert_eq!(
            owed(true, failed()),
            None,
            "the refused write changed nothing"
        );
        assert_eq!(
            owed(true, changed()),
            Some((class, vec![])),
            "the slot that changed on the keyboard keeps what the panel plays"
        );
        assert_eq!(owed(false, None), None, "this panel loads no programs");
    }

    /// A write refused or failed in one folder holds back the folders after it in the
    /// same batch, so no program goes out ahead of the piano it plays.
    #[test]
    fn a_refused_write_holds_back_the_rest_of_its_send() {
        let refusals = [
            DeviceEvent::OpFailed("put: refused".into()),
            DeviceEvent::Changed {
                id: 1,
                class: ObjectClass::Piano,
                at: Location { bank: 0, slot: 0 },
                holds: None,
            },
        ];
        for refused in refusals {
            let ctx = egui::Context::default();
            let mut workspace = Workspace::new(ctx.clone());
            let mut device = Device::new(ctx);
            let mut log = Log::default();
            device.pretend_attached();
            for class in [ObjectClass::Piano, ObjectClass::Program] {
                let items = Vec::new();
                device.send(DeviceCmd::SendAll { class, items }, &mut log);
            }
            device.pump();
            device.pretend(refused);
            device.pretend(DeviceEvent::Finished);
            let (mut tabs, mut queue) = (Tabs::default(), Queue::default());
            device.poll(&mut log, &mut workspace, &mut tabs, &mut queue);
            let queued = device.queued().into_iter();
            let mut sends = queued.filter(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }));
            assert!(sends.next().is_none(), "the programs wait in the queue");
        }
    }

    /// A program written back changes what it needs, so the cached answer does not
    /// outlive the write; a write elsewhere leaves it.
    #[test]
    fn a_write_forgets_what_its_slot_needed() {
        let program = ObjectClass::Program;
        let (written, beside) = (Location { bank: 6, slot: 0 }, Location { bank: 6, slot: 1 });
        let plays = |id| {
            vec![Dependency {
                flag: 1,
                class: ObjectClass::Piano,
                id,
                name: format!("Grand {id}"),
                location: None,
            }]
        };
        let after_a_put = |class, at| {
            let mut device = Device::new(egui::Context::default());
            device.pretend_attached();
            device.pretend_deps(program, written, plays(1));
            device.pretend_deps(program, beside, plays(2));
            let put = DeviceCmd::Put {
                id: 1,
                class,
                at,
                name: "Africa Split".into(),
                payload: Payload::Bytes(vec![0; 4]),
                expect: Expect::Vacant,
            };
            device.send(put, &mut Log::default());
            device.pump();
            device.state
        };

        let state = after_a_put(program, written);
        assert_eq!(state.needs_of(program, written), None);
        assert_eq!(
            state.needs_of(program, beside),
            Some(&[drawbar_format::bundle::Key::Piano(2)][..])
        );
        let state = after_a_put(ObjectClass::Piano, Location { bank: 0, slot: 0 });
        assert!(state.needs_of(program, written).is_some());
    }

    #[test]
    fn a_move_within_one_bank_reads_that_bank_again_once() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        device.pretend_attached();
        let class = ObjectClass::Program;
        device.send(
            DeviceCmd::Move {
                class,
                from: Location { bank: 4, slot: 2 },
                to: Location { bank: 4, slot: 7 },
            },
            &mut log,
        );
        device.pump();
        device.pretend(DeviceEvent::Finished);
        device.poll(
            &mut log,
            &mut workspace,
            &mut Tabs::default(),
            &mut Queue::default(),
        );
        let rescans: Vec<(ObjectClass, u32)> = device
            .queued()
            .into_iter()
            .filter_map(|cmd| match cmd {
                DeviceCmd::ScanBank { class, bank } => Some((*class, *bank)),
                _ => None,
            })
            .collect();
        assert_eq!(rescans, vec![(class, 5)]);
    }

    /// The read of the banks a duplicate touched runs after it, and the status line
    /// still says where the copy went.
    #[test]
    fn the_reread_after_a_duplicate_keeps_where_the_copy_went() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut device = Device::new(ctx);
        let mut log = Log::default();
        device.pretend_attached();
        let finish = |device: &mut Device, log: &mut Log, workspace: &mut Workspace| {
            device.pump();
            device.pretend(DeviceEvent::OpOk("done".into()));
            device.pretend(DeviceEvent::Finished);
            device.poll(log, workspace, &mut Tabs::default(), &mut Queue::default());
        };
        device.send(
            DeviceCmd::Duplicate {
                class: ObjectClass::Program,
                from: Location::from_user(7, 15),
                to: Location::from_user(5, 46),
            },
            &mut log,
        );
        finish(&mut device, &mut log, &mut workspace);
        let copied = "Copied Programs 7:15 to Programs 5:46.";
        assert_eq!(log.status().1, copied);

        while !device.queued().is_empty() {
            finish(&mut device, &mut log, &mut workspace);
        }
        assert_eq!(log.status().1, copied);
    }

    /// The status strip names places and things; the protocol line keeps the verbs.
    #[test]
    fn the_status_sentences_never_quote_the_protocol() {
        let cmd = DeviceCmd::Put {
            id: 1,
            class: ObjectClass::Program,
            at: Location { bank: 6, slot: 3 },
            name: "Africa Split".into(),
            payload: Payload::Bytes(Vec::new()),
            expect: Expect::Vacant,
        };
        let words = cmd.words();
        assert_eq!(words.doing, "Sending “Africa Split” to Programs 7:4…");
        assert_eq!(words.done, "Sent “Africa Split” to Programs 7:4");
        assert_eq!(
            words.failed,
            "Could not send “Africa Split” to Programs 7:4"
        );
    }

    /// The folder name is what the panel calls the thing, never the class number.
    #[test]
    fn a_place_reads_as_a_folder_and_a_slot() {
        let at = Location { bank: 0, slot: 0 };
        assert_eq!(place(ObjectClass::SetList, at), "Set lists 1:1");
        assert_eq!(folder(ObjectClass::Unknown(9)), "Other");
    }

    fn linked_at(class: ObjectClass, at: Location, name: &str, len: u32) -> Held {
        Held::new(class, at, name, crate::link::Print { crc: 7, len }).unwrap()
    }

    #[test]
    fn a_slot_kept_by_its_address_is_unread_vacant_or_what_a_walk_reported() {
        let mut device = Device::new(egui::Context::default());
        let program = |slot| linked_at(ObjectClass::Program, Location { bank: 0, slot }, "", 121);
        let at = |slot| Some(Location { bank: 0, slot });
        assert_eq!(there(&device.state, &program(0)), (at(0), There::Unread));
        device.pretend_bodies(ObjectClass::Program, 1, &[Some(("Tine", 9)), None]);
        let holds = There::Holds {
            crc: Some(9),
            len: 121,
        };
        assert_eq!(there(&device.state, &program(0)), (at(0), holds));
        assert_eq!(there(&device.state, &program(1)), (at(1), There::Vacant));
    }

    #[test]
    fn a_slot_kept_by_its_name_is_found_anywhere_and_vacant_once_every_bank_is_read() {
        let mut device = Device::new(egui::Context::default());
        let piano =
            |name: &str| linked_at(ObjectClass::Piano, Location { bank: 0, slot: 0 }, name, 900);
        device.pretend_geometry(ObjectClass::Piano, &[("Grand", 4), ("Upright", 4)]);
        device.pretend_lengths(ObjectClass::Piano, 2, &[None, Some((" Yamaha ", 900))]);
        let found = (
            Some(Location { bank: 1, slot: 1 }),
            There::Holds {
                crc: None,
                len: 900,
            },
        );
        assert_eq!(there(&device.state, &piano("Yamaha")), found);
        let absent = there(&device.state, &piano("Steinway"));
        assert_eq!(absent, (None, There::Unread), "a bank is unread");
        device.pretend_lengths(ObjectClass::Piano, 1, &[None]);
        assert_eq!(
            there(&device.state, &piano("Steinway")),
            (None, There::Vacant)
        );
    }

    #[test]
    fn an_asset_stands_against_its_slot_only_on_the_keyboard_it_is_linked_on() {
        let ctx = egui::Context::default();
        let mut device = Device::new(ctx.clone());
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let program = crate::workspace::Fresh::Program.bytes().unwrap();
        let id = workspace.ingest("A.ne5p".into(), Origin::Fresh, program, &mut log);
        workspace.settle_files(&mut log);
        let print = workspace.get(id).unwrap().saved_print().expect("read");
        let held = Held::new(
            ObjectClass::Program,
            Location { bank: 0, slot: 0 },
            "",
            print,
        )
        .unwrap();
        let elsewhere = Keyboard {
            model: "Nord Electro 5".into(),
            serial: Some("B2".into()),
            kind: None,
        };
        workspace.link(id, &elsewhere, held.clone());
        let standing = |device: &Device, workspace: &Workspace| {
            standing_of(&device.state, workspace.get(id).unwrap())
        };
        assert_eq!(standing(&device, &workspace), None, "nothing attached");

        device.pretend_bodies(ObjectClass::Program, 1, &[Some(("A", print.crc))]);
        assert_eq!(standing(&device, &workspace), None, "linked elsewhere");
        let here = device.state.keyboard().cloned().expect("attached");
        workspace.link(id, &here, held);
        let linked = Linked {
            class: ObjectClass::Program,
            at: Some(Location { bank: 0, slot: 0 }),
            there: There::Holds {
                crc: Some(print.crc),
                len: 121,
            },
            standing: Standing::Same,
        };
        assert_eq!(standing(&device, &workspace), Some(linked));
    }

    fn heard(bench: &mut crate::testing::Bench) {
        bench.device.poll(
            &mut bench.log,
            &mut bench.workspace,
            &mut bench.tabs,
            &mut bench.queue,
        );
    }

    fn body() -> Vec<u8> {
        crate::workspace::Fresh::Program.bytes().unwrap()
    }

    fn gained(gain: &str) -> Vec<u8> {
        let gain = [("center_panel.gain".into(), gain.into())];
        crate::fields::apply(&body(), &gain).unwrap().1
    }

    fn print(bytes: &[u8]) -> Print {
        crate::workspace::print_of(bytes).unwrap()
    }

    fn held_at(bench: &crate::testing::Bench, id: u64) -> Option<Spot> {
        let keyboard = bench.device.state.keyboard().cloned().expect("attached");
        let entity = bench.workspace.get(id).unwrap();
        entity.held_on(&keyboard).map(|held| held.spot.clone())
    }

    fn at(slot: u32) -> Location {
        Location::from_user(1, slot)
    }

    fn file(bench: &mut crate::testing::Bench, name: &str, bytes: Vec<u8>) -> u64 {
        let origin = Origin::File(name.into());
        let id = bench
            .workspace
            .ingest(name.into(), origin, bytes, &mut bench.log);
        bench.workspace.settle_files(&mut bench.log);
        id
    }

    #[test]
    fn a_copy_is_linked_to_its_slot_and_a_second_copy_of_it_is_not() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench
            .device
            .pretend_bodies(class, 1, &[Some(("Tine", print(&body()).crc))]);
        for _ in 0..2 {
            bench.device.pretend(DeviceEvent::Got {
                info: reported(at(1), "Tine.ne5p"),
                origin: Origin::Device { class, at: at(1) },
                bytes: body(),
                why: Purpose::Copy,
            });
        }
        heard(&mut bench);
        let ids: Vec<u64> = bench.workspace.listed().map(|entity| entity.id).collect();
        let [first, second] = ids.as_slice() else {
            panic!("{} copies", ids.len())
        };
        assert_eq!(held_at(&bench, *first), Some(Spot::at(at(1))));
        assert_eq!(
            held_at(&bench, *second),
            None,
            "the slot is the first copy's"
        );
    }

    #[test]
    fn a_send_links_the_file_to_the_slot_it_reached_in_place_of_any_other() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_attached();
        let first = file(&mut bench, "A.ne5p", body());
        let second = file(&mut bench, "B.ne5p", gained("40"));
        let sent = |bench: &mut crate::testing::Bench, id, slot, bytes| {
            bench.device.pretend(DeviceEvent::Sent {
                id,
                class,
                at: at(slot),
                name: "Sent.ne5p".into(),
                sent: Payload::Bytes(bytes),
            });
            heard(bench);
        };
        sent(&mut bench, first, 1, body());
        assert_eq!(held_at(&bench, first), Some(Spot::at(at(1))));
        sent(&mut bench, second, 1, gained("40"));
        assert_eq!(
            held_at(&bench, first),
            None,
            "the slot holds the second now"
        );
        assert_eq!(held_at(&bench, second), Some(Spot::at(at(1))));
        sent(&mut bench, second, 2, gained("40"));
        assert_eq!(
            held_at(&bench, second),
            Some(Spot::at(at(2))),
            "one link per keyboard"
        );

        bench.workspace.replace_bytes(
            second,
            gained("41"),
            crate::workspace::Cause::User,
            &mut bench.log,
        );
        bench.workspace.mark_saved(second);
        sent(&mut bench, second, 2, gained("41"));
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let held = bench
            .workspace
            .get(second)
            .unwrap()
            .held_on(&keyboard)
            .unwrap();
        assert_eq!(held.base, print(&gained("41")));
        assert!(
            held.knew(print(&gained("40")).crc),
            "the slot's earlier version"
        );
    }

    fn name_held(bench: &crate::testing::Bench, id: u64) -> Option<String> {
        let keyboard = bench.device.state.keyboard().cloned().expect("attached");
        let held = bench.workspace.get(id)?.held_on(&keyboard)?;
        held.name().map(str::to_string)
    }

    #[test]
    fn a_send_records_the_name_its_write_gave_the_slot() {
        let mut bench = crate::testing::Bench::new();
        bench.device.pretend_attached();
        let id = file(&mut bench, "Clav.ne5p", body());
        let sent = |bench: &mut crate::testing::Bench, name: &str, bytes| {
            bench.device.pretend(DeviceEvent::Sent {
                id,
                class: ObjectClass::Program,
                at: at(1),
                name: name.into(),
                sent: Payload::Bytes(bytes),
            });
            heard(bench);
        };
        sent(&mut bench, "Tine.ne5p", body());
        assert_eq!(name_held(&bench, id).as_deref(), Some("Tine"));
        bench.workspace.replace_bytes(
            id,
            gained("41"),
            crate::workspace::Cause::User,
            &mut bench.log,
        );
        bench.workspace.mark_saved(id);
        sent(&mut bench, "Wurl.ne5p", gained("41"));
        assert_eq!(
            name_held(&bench, id).as_deref(),
            Some("Wurl"),
            "agreed again"
        );
    }

    /// A view of a slot listed as `Pad` without a checksum, whose slot lists `held` when it
    /// is renamed to `Lead` by the act `rename` makes, and is then listed so: whether an
    /// edit of the view saves, and what the user is told.
    fn saved_once_renamed(
        held: &str,
        rename: impl Fn(u64) -> crate::browser::Act,
    ) -> (bool, String) {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let len = print(&body()).len;
        let lists = |bench: &mut crate::testing::Bench, name| {
            bench.device.pretend_lengths(class, 1, &[Some((name, len))]);
        };
        lists(&mut bench, "Pad");
        bench.device.pretend(DeviceEvent::Got {
            info: reported(at(1), "Pad"),
            origin: Origin::Device { class, at: at(1) },
            bytes: body(),
            why: Purpose::View,
        });
        heard(&mut bench);
        let id = bench.workspace.view_of(class, at(1)).expect("a view");

        lists(&mut bench, held);
        bench.act(vec![rename(id)]);
        bench.device.pump();
        bench.device.pretend(DeviceEvent::OpOk("renamed".into()));
        heard(&mut bench);
        lists(&mut bench, "Lead");

        let cause = crate::workspace::Cause::User;
        bench
            .workspace
            .replace_bytes(id, gained("40"), cause, &mut bench.log);
        bench.act(vec![crate::browser::Act::SaveDoc(id)]);
        let queued = bench.device.queued();
        let put = queued
            .iter()
            .any(|cmd| matches!(cmd, DeviceCmd::Put { .. }));
        (put, bench.log.status().1.to_string())
    }

    #[test]
    fn a_view_saves_to_its_slot_once_the_slot_is_renamed() {
        use crate::browser::Act;
        let name = || "Lead".to_string();
        let (saved, said) = saved_once_renamed("Pad", |id| Act::RenameLocal { id, name: name() });
        assert!(saved, "renamed in the tab: {said}");
        let row = |_| Act::RenameSlot {
            class: ObjectClass::Program,
            at: at(1),
            name: name(),
        };
        let (saved, said) = saved_once_renamed("Pad", row);
        assert!(saved, "renamed in the list: {said}");

        let (saved, said) = saved_once_renamed("Someone Else", row);
        assert!(!saved, "another sound was renamed");
        assert!(said.contains("changed on the keyboard"), "{said}");
    }

    /// What each rename waiting expects its slot to hold.
    fn renames_expect(bench: &crate::testing::Bench) -> Vec<Expect> {
        let queued = bench.device.queued().into_iter();
        queued
            .filter_map(|cmd| match cmd {
                DeviceCmd::Rename { expect, .. } => Some(expect.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_second_queued_rename_expects_the_name_the_first_leaves() {
        use crate::browser::Act;

        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let len = print(&body()).len;
        let lists = |bench: &mut crate::testing::Bench, name| {
            bench.device.pretend_lengths(class, 1, &[Some((name, len))]);
        };
        lists(&mut bench, "Pad");
        bench.device.pretend(DeviceEvent::Got {
            info: reported(at(1), "Pad"),
            origin: Origin::Device { class, at: at(1) },
            bytes: body(),
            why: Purpose::View,
        });
        heard(&mut bench);
        let id = bench.workspace.view_of(class, at(1)).expect("a view");

        let rename = |name: &str| Act::RenameSlot {
            class,
            at: at(1),
            name: name.into(),
        };
        bench.act(vec![rename("Lead"), rename("Bass")]);
        let holds = |name: &str| Expect::Holds {
            crc: None,
            len,
            name: name.into(),
        };
        assert_eq!(renames_expect(&bench), [holds("Pad"), holds("Lead")]);

        for name in ["Lead", "Bass"] {
            bench.device.pump();
            bench.device.pretend(DeviceEvent::OpOk("renamed".into()));
            bench.device.pretend(DeviceEvent::Finished);
            heard(&mut bench);
            let view = bench.workspace.get(id).unwrap();
            assert_eq!(view.slot_name(), Some(name), "the open copy follows");
        }
    }

    #[test]
    fn a_rename_queued_behind_a_save_expects_what_the_save_leaves() {
        use crate::browser::Act;

        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let read = print(&body());
        let lists = [Some(("Pad", read.crc))];
        bench.device.pretend_bodies(class, 1, &lists);
        bench.device.pretend(DeviceEvent::Got {
            info: reported(at(1), "Pad"),
            origin: Origin::Device { class, at: at(1) },
            bytes: body(),
            why: Purpose::View,
        });
        heard(&mut bench);
        let id = bench.workspace.view_of(class, at(1)).expect("a view");
        let cause = crate::workspace::Cause::User;
        bench
            .workspace
            .replace_bytes(id, gained("40"), cause, &mut bench.log);
        let name = "Lead".to_string();
        bench.act(vec![Act::SaveDoc(id), Act::RenameLocal { id, name }]);

        let saved = print(&gained("40"));
        let left = Expect::Holds {
            crc: Some(saved.crc),
            len: saved.len,
            name: "Pad".into(),
        };
        assert_eq!(renames_expect(&bench), [left]);
    }

    #[test]
    fn a_rename_refused_by_its_slot_says_why_and_leaves_links_and_the_panel_alone() {
        use crate::browser::Act;

        let class = ObjectClass::Program;
        let other = Expect::Holds {
            crc: Some(9),
            len: 121,
            name: "Someone Else".into(),
        };
        for (found, why) in [
            (Expect::Vacant, "is empty now"),
            (other, "changed on the keyboard"),
        ] {
            let mut bench = crate::testing::Bench::new();
            let crc = print(&body()).crc;
            bench.device.pretend_bodies(class, 1, &[Some(("Pad", crc))]);
            bench.device.pretend_focused(class, at(1));
            let keyboard = bench.device.state.keyboard().cloned().unwrap();
            let id = file(&mut bench, "Pad.ne5p", body());
            let held = Held::new(class, at(1), "Pad", print(&body())).unwrap();
            bench.workspace.link(id, &keyboard, held);

            let name = "Lead".to_string();
            bench.act(vec![Act::RenameSlot {
                class,
                at: at(1),
                name,
            }]);
            let expect = renames_expect(&bench).remove(0);
            bench.device.pump();
            bench.device.pretend(DeviceEvent::NotRenamed {
                class,
                at: at(1),
                expect,
                found,
            });
            bench.device.pretend(DeviceEvent::Finished);
            heard(&mut bench);

            let said = format!("“Pad” was not renamed: Programs 1:1 {why}.");
            assert_eq!(bench.log.status().1, said);
            assert_eq!(name_held(&bench, id).as_deref(), Some("Pad"));
            let next = bench.device.queued();
            assert!(
                next.len() == 1 && matches!(next[0], DeviceCmd::ScanBank { .. }),
                "the bank is read again, and nothing is reloaded"
            );
        }
    }

    #[test]
    fn a_row_with_no_sound_in_it_is_not_renamed() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_bodies(class, 1, &[None]);
        for (bank, why) in [(0, "1:1 is empty"), (1, "2:1 has not been read")] {
            bench.act(vec![crate::browser::Act::RenameSlot {
                class,
                at: Location { bank, slot: 0 },
                name: "Lead".into(),
            }]);
            assert!(renames_expect(&bench).is_empty());
            let said = format!("The slot was not renamed: Programs {why}.");
            assert_eq!(bench.log.status().1, said);
        }
    }

    #[test]
    fn a_move_drawbar_makes_swaps_the_links_a_rename_renames_and_a_delete_unlinks() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench
            .device
            .pretend_bodies(class, 1, &[Some(("A", 1)), Some(("B", 2))]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let [first, second] = ["A.ne5p", "B.ne5p"].map(|name| file(&mut bench, name, body()));
        for (id, slot, name) in [(first, 1, "A"), (second, 2, "B")] {
            let held = Held::new(class, at(slot), name, print(&body())).unwrap();
            bench.workspace.link(id, &keyboard, held);
        }
        let done = |bench: &mut crate::testing::Bench, act| {
            bench.act(vec![act]);
            bench.device.pump();
            bench.device.pretend(DeviceEvent::OpOk("done".into()));
            heard(bench);
        };
        let waiting = file(&mut bench, "C.ne5p", gained("40"));
        crate::queue::enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            waiting,
            class,
            at(1),
        );
        bench.device.pending.clear();
        let swap = crate::browser::Act::Rearrange {
            class,
            from: at(1),
            to: at(2),
        };
        done(&mut bench, swap);
        assert_eq!(held_at(&bench, first), Some(Spot::at(at(2))));
        assert_eq!(held_at(&bench, second), Some(Spot::at(at(1))));
        assert!(
            !bench.queue.holds(waiting),
            "its slot holds another sound now"
        );
        let said = "“C” left out of Sync.";
        assert!(bench.log.iter().any(|entry| entry.text == said));
        bench.sync();
        let sends = bench.device.queued().into_iter();
        let mut sends = sends.filter(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }));
        assert!(sends.next().is_none(), "nothing is written to either slot");
        assert_eq!(name_held(&bench, first).as_deref(), Some("A"), "it travels");

        bench.device.state.in_flight = None;
        bench
            .device
            .pretend_bodies(class, 1, &[Some(("B", 2)), Some(("A", 1))]);
        let name = "Bright".to_string();
        done(
            &mut bench,
            crate::browser::Act::RenameSlot {
                class,
                at: at(1),
                name,
            },
        );
        assert_eq!(held_at(&bench, second), Some(Spot::at(at(1))));
        assert_eq!(name_held(&bench, second).as_deref(), Some("Bright"));

        bench.device.state.in_flight = None;
        done(
            &mut bench,
            crate::browser::Act::DeleteSlot { class, at: at(2) },
        );
        assert_eq!(held_at(&bench, first), None);
        assert_eq!(held_at(&bench, second), Some(Spot::at(at(1))));
    }

    #[test]
    fn deleting_several_pianos_at_once_unlinks_each_file() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Piano;
        let names = ["Tine", "Clav"];
        bench
            .device
            .pretend_lengths(class, 1, &[Some((names[0], 10)), Some((names[1], 10))]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let ids = names.map(|name| {
            let id = file(&mut bench, &format!("{name}.npno"), body());
            let held = Held::new(
                class,
                Location { bank: 0, slot: 0 },
                name,
                Print { crc: 1, len: 10 },
            );
            let held = held.unwrap();
            bench.workspace.link(id, &keyboard, held);
            id
        });
        bench.act(vec![
            crate::browser::Act::DeleteSlot { class, at: at(1) },
            crate::browser::Act::DeleteSlot { class, at: at(2) },
        ]);
        for _ in names {
            bench.device.pump();
            bench.device.pretend(DeviceEvent::OpOk("deleted".into()));
            bench.device.pretend(DeviceEvent::Finished);
            heard(&mut bench);
        }
        for id in ids {
            assert_eq!(held_at(&bench, id), None, "file {id}");
        }
    }

    #[test]
    fn a_sent_piano_is_linked_by_the_name_its_write_gave_the_slot() {
        let mut bench = crate::testing::Bench::new();
        bench.device.pretend_attached();
        let id = file(&mut bench, "Tine.npno", body());
        bench.workspace.rename(id, "Clav.npno".into());
        bench.device.pretend(DeviceEvent::Sent {
            id,
            class: ObjectClass::Piano,
            at: at(1),
            name: "Tine.npno".into(),
            sent: Payload::Bytes(body()),
        });
        heard(&mut bench);
        assert_eq!(held_at(&bench, id), Some(Spot::Named("Tine".into())));
    }

    #[test]
    fn undoing_a_link_made_on_its_own_leaves_a_file_linked_elsewhere_since() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let crc = print(&body()).crc;
        bench.device.pretend_geometry(class, &[("A", 3)]);
        bench
            .device
            .pretend_bodies(class, 1, &[None, Some(("Tine", crc)), None]);
        let origin = Origin::Device { class, at: at(2) };
        let id = bench
            .workspace
            .ingest("Tine.ne5p".into(), origin, body(), &mut bench.log);
        bench.workspace.settle_files(&mut bench.log);
        heard(&mut bench);
        assert_eq!(held_at(&bench, id), Some(Spot::at(at(2))));

        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let elsewhere = Held::new(class, at(3), "Tine", print(&body())).unwrap();
        bench.workspace.link(id, &keyboard, elsewhere);
        assert!(bench.log.press("1 file linked to the slot that holds it."));
        bench.log.undo_pressed(&mut bench.workspace);
        assert_eq!(held_at(&bench, id), Some(Spot::at(at(3))));
        assert_eq!(bench.log.status().1, "Not undone: “Tine” changed since.");
    }

    #[test]
    fn a_file_is_linked_on_its_own_to_the_slot_it_names_holding_its_body() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let crc = print(&body()).crc;
        bench.device.pretend_geometry(class, &[("A", 3)]);
        bench
            .device
            .pretend_bodies(class, 1, &[None, Some(("Tine", crc)), None]);
        let origin = Origin::Device { class, at: at(2) };
        let copied =
            bench
                .workspace
                .ingest("Tine.ne5p".into(), origin.clone(), body(), &mut bench.log);
        let new = bench
            .workspace
            .ingest("New.ne5p".into(), Origin::Fresh, body(), &mut bench.log);
        let kept_off =
            bench
                .workspace
                .ingest("Off.ne5p".into(), origin, gained("40"), &mut bench.log);
        bench.workspace.settle_files(&mut bench.log);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        bench.workspace.keep_off(kept_off, &keyboard);
        heard(&mut bench);
        assert_eq!(held_at(&bench, copied), Some(Spot::at(at(2))));
        assert_eq!(
            held_at(&bench, new),
            None,
            "a new file is linked only by a send"
        );
        assert_eq!(held_at(&bench, kept_off), None);

        bench.workspace.unlink(copied, &keyboard);
        bench
            .device
            .pretend_bodies(class, 1, &[None, Some(("Tine", crc)), Some(("Tine", crc))]);
        heard(&mut bench);
        assert_eq!(
            held_at(&bench, copied),
            Some(Spot::at(at(2))),
            "another slot holding its body does not matter"
        );

        bench.workspace.unlink(copied, &keyboard);
        let origin = Origin::Device { class, at: at(2) };
        let twin = bench
            .workspace
            .ingest("Twin.ne5p".into(), origin, body(), &mut bench.log);
        bench.workspace.settle_files(&mut bench.log);
        heard(&mut bench);
        assert_eq!(
            (held_at(&bench, copied), held_at(&bench, twin)),
            (None, None),
            "two files naming one slot link neither"
        );
    }

    #[test]
    fn link_to_offers_the_named_slot_first_even_edited_and_every_free_slot_holding_it() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let (mine, other) = (gained("40"), body());
        let slots = [
            None,
            Some(("A", print(&other).crc)),
            Some(("Z", print(&mine).crc)),
            Some(("X", print(&mine).crc)),
        ];
        bench.device.pretend_bodies(class, 1, &slots);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let taken = file(&mut bench, "X.ne5p", mine.clone());
        let held = Held::new(class, at(4), "", print(&mine)).unwrap();
        bench.workspace.link(taken, &keyboard, held);
        let origin = Origin::Device { class, at: at(2) };
        let id = bench
            .workspace
            .ingest("A.ne5p".into(), origin, mine, &mut bench.log);
        bench.workspace.settle_files(&mut bench.log);
        let entity = bench.workspace.get(id).unwrap();
        let offers = link_offers(&bench.device.state, &bench.workspace, entity);
        assert_eq!(offers, [(class, at(2)), (class, at(3))]);

        bench.act(vec![crate::browser::Act::Link {
            id,
            class,
            at: at(2),
        }]);
        let entity = bench.workspace.get(id).unwrap();
        let linked = standing_of(&bench.device.state, entity).unwrap();
        let attention = matches!(linked.standing, Standing::Theirs | Standing::Both);
        assert!(attention, "{:?}", linked.standing);
    }

    #[test]
    fn a_new_file_is_offered_only_the_slots_holding_its_bytes_whatever_its_header_names() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let fresh = crate::workspace::Fresh::Program.bytes().unwrap();
        let slots = [
            Some(("untitled", print(&gained("40")).crc)),
            Some(("B", print(&fresh).crc)),
        ];
        bench.device.pretend_bodies(class, 1, &slots);
        let id = bench
            .workspace
            .create(crate::workspace::Fresh::Program, &mut bench.log)
            .unwrap();
        let entity = bench.workspace.get(id).unwrap();
        assert_eq!(
            named_slots(entity, class).next(),
            Some(at(1)),
            "a New program's header names 1:1"
        );

        let state = &bench.device.state;
        let offers = link_offers(state, &bench.workspace, entity);
        assert_eq!(offers, [(class, at(2))]);
        assert_eq!(also_at(state, &bench.workspace, entity), [(class, at(2))]);
    }

    #[test]
    fn also_at_names_only_the_slots_holding_the_files_bytes_and_link_to_its_named_slot_too() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let (mine, other) = (gained("40"), body());
        let slots = [
            Some(("A", print(&other).crc)),
            Some(("Z", print(&mine).crc)),
        ];
        bench.device.pretend_bodies(class, 1, &slots);
        let origin = Origin::Device { class, at: at(1) };
        let id = bench
            .workspace
            .ingest("A.ne5p".into(), origin, mine, &mut bench.log);
        bench.workspace.settle_files(&mut bench.log);
        let entity = bench.workspace.get(id).unwrap();

        let state = &bench.device.state;
        let offers = link_offers(state, &bench.workspace, entity);
        assert_eq!(offers, [(class, at(1)), (class, at(2))]);
        assert_eq!(also_at(state, &bench.workspace, entity), [(class, at(2))]);
    }

    #[test]
    fn a_stored_link_to_no_slot_this_keyboard_has_counts_as_none() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_partitions(&ELECTRO5);
        bench.device.pretend_geometry(class, &[("A", 2)]);
        bench
            .device
            .pretend_bodies(class, 1, &[Some(("", 1)), None]);
        let id = file(&mut bench, "A.ne5p", body());
        let stored = [
            r#"{"class":999,"spot":{"at":{"bank":0,"slot":0}},"base":{"crc":1,"len":121}}"#,
            r#"{"class":4,"spot":{"named":""},"base":{"crc":1,"len":121}}"#,
            r#"{"class":4,"spot":{"at":{"bank":0,"slot":9}},"base":{"crc":1,"len":121}}"#,
            r#"{"class":4,"spot":{"at":{"bank":5,"slot":0}},"base":{"crc":1,"len":121}}"#,
        ];
        for held in stored {
            let json = format!(r#"{{"keyboard":{{"model":"Nord Electro 5"}},"held":{held}}}"#);
            let link: crate::link::Link = serde_json::from_str(&json).unwrap();
            bench.workspace.follow_links(id, vec![link]);
            let entity = bench.workspace.get(id).unwrap();
            assert_eq!(standing_of(&bench.device.state, entity), None, "{held}");
        }
    }

    /// Files `A` holding `body()` and `B` holding `gained("40")`, linked to slot 1 of bank 1
    /// as `links` says, as two libraries that synced leave them, with the slot holding
    /// `slot` under the name `A`.
    fn claimed(
        bench: &mut crate::testing::Bench,
        slot: Option<u32>,
        links: [Held; 2],
    ) -> (u64, u64) {
        let class = ObjectClass::Program;
        bench
            .device
            .pretend_bodies(class, 1, &[slot.map(|crc| ("A", crc))]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let [first, second] = [("A.ne5p", body()), ("B.ne5p", gained("40"))]
            .map(|(name, bytes)| file(bench, name, bytes));
        for (id, held) in [first, second].into_iter().zip(links) {
            let link = crate::link::Link {
                keyboard: keyboard.clone(),
                held: Some(held),
            };
            bench.workspace.follow_links(id, vec![link]);
        }
        heard(bench);
        (first, second)
    }

    fn agreed(name: &str, base: &[u8]) -> Held {
        Held::new(ObjectClass::Program, at(1), name, print(base)).unwrap()
    }

    /// Which of `A` and `B`, claiming one slot as `links` says, keeps it.
    fn keeps(slot: &[u8], links: [Held; 2]) -> [Option<Spot>; 2] {
        let mut bench = crate::testing::Bench::new();
        let (first, second) = claimed(&mut bench, Some(print(slot).crc), links);
        [held_at(&bench, first), held_at(&bench, second)]
    }

    #[test]
    fn of_two_files_linked_to_one_slot_every_computer_keeps_the_same_one() {
        let (linked, off) = (Some(Spot::at(at(1))), None);
        let both = || [agreed("", &body()), agreed("", &body())];
        assert_eq!(keeps(&gained("40"), both()), [off.clone(), linked.clone()]);
        assert_eq!(keeps(&body(), both()), [linked.clone(), off.clone()]);

        let other = gained("42");
        let knows = keeps(&other, [agreed("", &other), agreed("", &gained("41"))]);
        assert_eq!(
            knows,
            [linked.clone(), off.clone()],
            "the slot holds A's base"
        );
        let neither = gained("43");
        let named = keeps(&neither, [agreed("", &body()), agreed("A", &body())]);
        assert_eq!(named, [off.clone(), linked.clone()], "the slot is named A");

        let lesser = agreed("", &gained("44"));
        let greater = agreed("", &gained("45"));
        let (lesser, greater) = match lesser < greater {
            true => (lesser, greater),
            false => (greater, lesser),
        };
        let ordered = keeps(&neither, [lesser.clone(), greater.clone()]);
        assert_eq!(ordered, [off.clone(), linked.clone()]);
        assert_eq!(keeps(&neither, [greater, lesser]), [linked, off]);
    }

    /// Files all linked to one slot of bank 2, which is then read holding the first.
    fn claiming(files: &[(&str, Vec<u8>)]) -> (crate::testing::Bench, Vec<u64>) {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_attached();
        bench.device.pretend_geometry(class, &[("A", 1), ("B", 1)]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let slot = Location::from_user(2, 1);
        let held = Held::new(class, slot, "", print(&body())).unwrap();
        let ids: Vec<u64> = files
            .iter()
            .map(|(name, bytes)| file(&mut bench, name, bytes.clone()))
            .collect();
        for id in &ids {
            let link = crate::link::Link {
                keyboard: keyboard.clone(),
                held: Some(held.clone()),
            };
            bench.workspace.follow_links(*id, vec![link]);
        }
        heard(&mut bench);
        assert!(
            ids.iter().all(|id| held_at(&bench, *id).is_some()),
            "bank 2 is unread"
        );

        let info = ProgramInfo {
            location: slot,
            body_len: 121,
            format: "ne5p".into(),
            version: 4,
            crc32: Some(print(&files[0].1).crc),
            modified: None,
            aux: u32::MAX,
            name: "A".into(),
        };
        bench.device.pretend(DeviceEvent::BankScanned {
            class,
            bank: 2,
            slots: vec![Some(info)],
        });
        heard(&mut bench);
        (bench, ids)
    }

    #[test]
    fn a_slot_two_files_claim_is_settled_once_read_and_undo_links_the_other_back() {
        let (mut bench, ids) = claiming(&[("A.ne5p", body()), ("B.ne5p", gained("40"))]);
        let pair = [ids[0], ids[1]];
        let linked = |bench: &crate::testing::Bench| pair.map(|id| held_at(bench, id).is_some());
        assert_eq!(linked(&bench), [true, false]);
        assert!(bench
            .log
            .press("1 file unlinked from a slot another file is linked to."));
        bench.log.undo_pressed(&mut bench.workspace);
        heard(&mut bench);
        assert_eq!(linked(&bench), [false, true], "the other one, in its place");
        assert_eq!(bench.log.status().1, "Linked “B” again.");
    }

    #[test]
    fn undoing_a_settled_claim_takes_the_slot_from_no_file_linked_there_since() {
        let (mut bench, ids) = claiming(&[("A.ne5p", body()), ("B.ne5p", gained("40"))]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let slot = bench.workspace.get(ids[0]).unwrap().held_on(&keyboard);
        let slot = slot.cloned().expect("A kept it");
        let since = file(&mut bench, "C.ne5p", gained("41"));
        bench.workspace.link(since, &keyboard, slot);
        assert!(bench
            .log
            .press("1 file unlinked from a slot another file is linked to."));
        bench.log.undo_pressed(&mut bench.workspace);
        let linked = [ids[0], ids[1], since].map(|id| held_at(&bench, id).is_some());
        assert_eq!(linked, [false, false, true]);
        assert_eq!(
            bench.log.status().1,
            "Not undone: “C” is linked to Programs 2:1 now."
        );
    }

    #[test]
    fn undoing_a_settled_claim_leaves_a_file_kept_off_the_keyboard_since() {
        let (mut bench, ids) = claiming(&[("A.ne5p", body()), ("B.ne5p", gained("40"))]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        bench.workspace.keep_off(ids[1], &keyboard);
        assert!(bench
            .log
            .press("1 file unlinked from a slot another file is linked to."));
        bench.log.undo_pressed(&mut bench.workspace);
        let linked = [ids[0], ids[1]].map(|id| held_at(&bench, id).is_some());
        assert_eq!(linked, [true, false]);
        assert_eq!(bench.log.status().1, "Not undone: “B” changed since.");
    }

    /// Linking one back unlinks the kept one, so of several only the last would end up
    /// linked.
    #[test]
    fn a_slot_three_files_claim_is_settled_with_no_undo() {
        let files = [
            ("A.ne5p", body()),
            ("B.ne5p", gained("40")),
            ("C.ne5p", gained("41")),
        ];
        let (mut bench, ids) = claiming(&files);
        let linked: Vec<bool> = ids
            .iter()
            .map(|id| held_at(&bench, *id).is_some())
            .collect();
        assert_eq!(linked, [true, false, false]);
        let line = "2 files unlinked from a slot another file is linked to.";
        assert!(bench.log.iter().any(|entry| entry.text == line));
        assert!(!bench.log.press(line), "no Undo");
    }

    #[test]
    fn a_link_takes_the_name_its_slot_holds_its_version_under_and_keeps_its_own_otherwise() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_attached();
        bench.device.pretend_geometry(class, &[("A", 2)]);
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let [same, edited] = ["A.ne5p", "B.ne5p"].map(|name| file(&mut bench, name, body()));
        for (id, slot) in [(same, 1), (edited, 2)] {
            let held = Held::new(class, at(slot), "Tine", print(&body())).unwrap();
            bench.workspace.link(id, &keyboard, held);
        }
        let info = |slot, crc| ProgramInfo {
            location: at(slot),
            body_len: 121,
            format: "ne5p".into(),
            version: 4,
            crc32: Some(crc),
            modified: None,
            aux: u32::MAX,
            name: "Tine Mk".into(),
        };
        let slots = vec![
            Some(info(1, print(&body()).crc)),
            Some(info(2, print(&gained("40")).crc)),
        ];
        bench.device.pretend(DeviceEvent::BankScanned {
            class,
            bank: 1,
            slots,
        });
        heard(&mut bench);
        let name = |id| {
            let entity = bench.workspace.get(id).unwrap();
            entity
                .held_on(&keyboard)
                .unwrap()
                .name()
                .map(str::to_string)
        };
        assert_eq!(name(same).as_deref(), Some("Tine Mk"));
        assert_eq!(
            name(edited).as_deref(),
            Some("Tine"),
            "its slot holds another version"
        );
    }

    #[test]
    fn a_duplicate_has_no_link_and_sending_it_elsewhere_leaves_the_original_where_it_was() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_attached();
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let original = file(&mut bench, "A.ne5p", body());
        let held = Held::new(class, at(1), "", print(&body())).unwrap();
        bench.workspace.link(original, &keyboard, held);
        let copy = bench.workspace.duplicate(original, &mut bench.log).unwrap();
        assert_eq!(held_at(&bench, copy), None);

        bench.device.pretend(DeviceEvent::Sent {
            id: copy,
            class,
            at: at(2),
            name: "Sent.ne5p".into(),
            sent: Payload::Bytes(body()),
        });
        heard(&mut bench);
        assert_eq!(held_at(&bench, copy), Some(Spot::at(at(2))));
        assert_eq!(held_at(&bench, original), Some(Spot::at(at(1))));
    }

    #[test]
    fn a_keyboard_reporting_an_empty_serial_number_is_one_reporting_none() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let id = file(&mut bench, "A.ne5p", body());
        bench
            .device
            .pretend_bodies(class, 1, &[Some(("A", print(&body()).crc))]);
        let unnumbered = bench.device.state.keyboard().cloned().unwrap();
        assert_eq!(unnumbered.serial, None);
        let held = Held::new(class, at(1), "", print(&body())).unwrap();
        bench.workspace.link(id, &unnumbered, held);
        let linked = |bench: &crate::testing::Bench| {
            standing_of(&bench.device.state, bench.workspace.get(id).unwrap())
        };
        let before = linked(&bench);
        assert!(before.is_some(), "linked on the keyboard reporting none");

        bench.device.pretend_serial("");
        assert_eq!(bench.device.state.keyboard(), Some(&unnumbered));
        assert_eq!(linked(&bench), before);
    }

    #[test]
    fn another_keyboard_sees_no_link_and_is_sent_nothing_queued_for_this_one() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        bench.device.pretend_scanned(class, 1, &["", ""]);
        let id = file(&mut bench, "A.ne5p", body());
        crate::queue::enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            id,
            class,
            at(2),
        );
        let keyboard = bench.device.state.keyboard().cloned().unwrap();
        let held = Held::new(class, at(1), "", print(&body())).unwrap();
        bench.workspace.link(id, &keyboard, held);
        bench.device.pending.clear();

        bench.device.pretend_serial("B2");
        let entity = bench.workspace.get(id).unwrap();
        assert_eq!(standing_of(&bench.device.state, entity), None);
        crate::queue::refit(
            &bench.workspace,
            &bench.device.state,
            &mut bench.queue,
            &mut bench.log,
        );
        let why = bench.queue.entry(id).and_then(|held| held.failure.clone());
        assert_eq!(why.as_deref(), Some("It was placed for another keyboard."));
        bench.sync();
        assert!(
            !bench
                .device
                .queued()
                .into_iter()
                .any(|cmd| matches!(cmd, DeviceCmd::SendAll { .. })),
            "nothing is written"
        );
        assert!(bench.queue.holds(id), "it keeps its place");

        let other = bench.device.state.keyboard().cloned().unwrap();
        bench
            .device
            .pretend_bodies(class, 1, &[Some(("A", print(&body()).crc)), None]);
        bench.device.pretend_serial("B2");
        let held = Held::new(class, at(1), "", print(&body())).unwrap();
        bench.workspace.link(id, &other, held);
        let gain = [("center_panel.gain".into(), "40".into())];
        let edited = crate::fields::apply(&body(), &gain).unwrap().1;
        bench
            .workspace
            .replace_bytes(id, edited, crate::workspace::Cause::User, &mut bench.log);
        bench.act(vec![crate::browser::Act::SaveDoc(id)]);
        bench.act(vec![crate::browser::Act::Unqueue(id)]);
        bench.sync();
        let written = bench.device.queued().into_iter().any(|cmd| {
            let to = |it: &Outgoing| (it.id, it.at) == (id, at(1));
            matches!(cmd, DeviceCmd::SendAll { items, .. } if items.iter().any(to))
        });
        assert!(
            written,
            "Sync writes it to its slot on the keyboard attached now"
        );
    }

    #[test]
    fn a_keyboard_of_one_name_and_another_kind_is_offered_nothing_from_the_first_ones_links() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let id = file(&mut bench, "A.ne5p", body());
        let crc = print(&body()).crc;
        bench.device.pretend_geometry(class, &[("A", 1)]);
        bench.device.pretend_bodies(class, 1, &[Some(("A", crc))]);
        // Stored by a drawbar that keeps no kind.
        bench.device.pretend_kind(None);
        let unread = bench.device.state.keyboard().cloned().unwrap();
        let held = Held::new(class, at(1), "A", print(&body())).unwrap();
        bench.workspace.link(id, &unread, held);

        let differing = |bench: &mut crate::testing::Bench, kind| {
            bench.device.pretend_kind(kind);
            heard(bench);
            crate::bring::rows(&bench.device.state, &bench.workspace, &bench.queue).len()
        };
        assert_eq!(differing(&mut bench, Some(0)), 0, "its slot holds it");
        assert_eq!(held_at(&bench, id), Some(Spot::at(at(1))));

        let other = [Some(("B", crc.wrapping_add(1)))];
        bench.device.pretend_bodies(class, 1, &other);
        assert_eq!(differing(&mut bench, Some(2)), 0, "another keyboard");
        assert_eq!(held_at(&bench, id), None);
        assert_eq!(differing(&mut bench, Some(0)), 1, "the one it is linked on");
        assert_eq!(differing(&mut bench, None), 1, "a kind not read is any");
    }

    #[test]
    fn a_link_the_library_will_not_store_a_kind_for_is_asked_for_once_and_still_holds() {
        let mut bench = crate::testing::Bench::new();
        let id = file(&mut bench, "A.ne5p", body());
        let class = ObjectClass::Program;
        bench.device.pretend_geometry(class, &[("A", 1)]);
        let slots = [Some(("A", print(&body()).crc))];
        bench.device.pretend_bodies(class, 1, &slots);
        bench.device.pretend_kind(None);
        let unread = bench.device.state.keyboard().cloned().unwrap();
        let held = Held::new(class, at(1), "A", print(&body())).unwrap();
        bench.workspace.link(id, &unread, held);
        let stored = bench.workspace.get(id).unwrap().links.clone();
        bench.workspace.take_link_asks();

        bench.device.pretend_kind(Some(0));
        heard(&mut bench);
        assert_eq!(bench.workspace.take_link_asks().len(), 1);
        bench.workspace.follow_links(id, stored);
        heard(&mut bench);
        assert!(bench.workspace.take_link_asks().is_empty());
        assert_eq!(held_at(&bench, id), Some(Spot::at(at(1))));
    }

    /// Attach a keyboard of kind `kind` whose first program slot holds `crc`, its class
    /// read, and take one frame.
    fn attach_kind(bench: &mut crate::testing::Bench, kind: Option<u16>, crc: u32) {
        let class = ObjectClass::Program;
        bench.device.pretend_geometry(class, &[("A", 2)]);
        let slots = [Some(("A", crc)), None];
        bench.device.pretend_bodies(class, 1, &slots);
        bench.device.pretend_kind(kind);
        heard(bench);
    }

    fn of_kind(kind: Option<u16>) -> Keyboard {
        Keyboard {
            model: "Nord Electro 5".into(),
            serial: None,
            kind,
        }
    }

    fn links_of(bench: &crate::testing::Bench, id: u64) -> Vec<crate::link::Link> {
        bench.workspace.get(id).unwrap().links.clone()
    }

    #[test]
    fn a_keyboard_whose_kind_was_not_read_unlinks_no_file_of_either_kind() {
        let mut bench = crate::testing::Bench::new();
        let crc = print(&body()).crc;
        let ids = ["A.ne5p", "B.ne5p"].map(|name| file(&mut bench, name, body()));
        let held = Held::new(ObjectClass::Program, at(1), "A", print(&body())).unwrap();
        for (id, kind) in ids.into_iter().zip([0, 2]) {
            let link = crate::link::Link {
                keyboard: of_kind(Some(kind)),
                held: Some(held.clone()),
            };
            bench.workspace.follow_links(id, vec![link]);
        }
        let before = ids.map(|id| links_of(&bench, id));
        attach_kind(&mut bench, None, crc);
        assert_eq!(ids.map(|id| links_of(&bench, id)), before);
    }

    #[test]
    fn one_slot_linked_with_a_kind_and_without_is_settled_only_while_no_other_kind_is_linked() {
        let crc = print(&body()).crc;
        let held = |slot, crc| {
            let base = Print { crc, len: 121 };
            Held::new(ObjectClass::Program, at(slot), "A", base).unwrap()
        };
        for (attached, other_kind) in [(Some(0), false), (None, false), (Some(0), true)] {
            let mut bench = crate::testing::Bench::new();
            let [ours, stray, other] =
                ["A.ne5p", "B.ne5p", "C.ne5p"].map(|name| file(&mut bench, name, gained("40")));
            bench.workspace.link(ours, &of_kind(Some(0)), held(1, crc));
            let link = crate::link::Link {
                keyboard: of_kind(None),
                held: Some(held(1, crc.wrapping_add(1))),
            };
            bench.workspace.follow_links(stray, vec![link]);
            if other_kind {
                bench.workspace.link(other, &of_kind(Some(2)), held(2, crc));
            }
            attach_kind(&mut bench, attached, crc);
            assert_eq!(links_of(&bench, ours).len(), 1);
            let left = links_of(&bench, stray).len();
            assert_eq!(left, usize::from(other_kind), "{attached:?} {other_kind}");
        }
    }

    #[test]
    fn a_send_is_refused_and_nothing_is_read_again_while_sync_is_off() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let [linked, placed] = ["A.ne5p", "B.ne5p"].map(|name| file(&mut bench, name, body()));
        let held = Held::new(class, at(1), "A", print(&body())).unwrap();
        bench
            .workspace
            .link(linked, &of_kind(Some(0)), held.clone());
        bench.workspace.link(linked, &of_kind(Some(2)), held);
        attach_kind(&mut bench, None, 1);
        bench.device.pending.clear();
        crate::queue::enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            placed,
            class,
            at(2),
        );
        assert!(!bench.queue.holds(placed));
        let said = bench.log.status().1;
        assert!(
            said.contains("cannot go to") && said.contains("Sync is off: "),
            "{said}"
        );

        bench.act(vec![crate::browser::Act::Sync(None)]);
        assert!(bench.device.queued().is_empty());
        assert!(bench.device.asks.sheet.is_none());
        assert!(bench.log.status().1.starts_with("Sync is off: "));
    }

    #[test]
    fn links_stored_without_a_kind_wait_for_the_keyboard_whose_slots_they_know() {
        let mut bench = crate::testing::Bench::new();
        let crc = print(&body()).crc;
        let [linked, off] = ["A.ne5p", "B.ne5p"].map(|name| file(&mut bench, name, body()));
        let held = Held::new(ObjectClass::Program, at(1), "A", print(&body())).unwrap();
        bench.workspace.link(linked, &of_kind(None), held);
        bench.workspace.keep_off(off, &of_kind(None));
        let before = links_of(&bench, linked);

        attach_kind(&mut bench, Some(2), crc.wrapping_add(1));
        assert_eq!(
            links_of(&bench, linked),
            before,
            "its slot holds another sound"
        );

        attach_kind(&mut bench, Some(0), crc);
        let kinds: Vec<_> = links_of(&bench, linked)
            .into_iter()
            .map(|link| link.keyboard.kind)
            .collect();
        assert_eq!(kinds, [Some(0)], "its slot holds what the link knows");
        for kind in [Some(0), Some(2)] {
            let entity = bench.workspace.get(off).unwrap();
            assert!(entity.kept_off(&of_kind(kind)), "{kind:?}");
        }
    }

    #[test]
    fn a_library_linked_on_two_kinds_proposes_nothing_where_the_kind_was_not_read() {
        let mut bench = crate::testing::Bench::new();
        let crc = print(&body()).crc;
        let id = file(&mut bench, "A.ne5p", body());
        let queued = file(&mut bench, "B.ne5p", gained("40"));
        let held = Held::new(ObjectClass::Program, at(1), "A", print(&body())).unwrap();
        bench.workspace.link(id, &of_kind(Some(0)), held.clone());
        bench.workspace.link(id, &of_kind(Some(2)), held);
        let before = links_of(&bench, id);
        attach_kind(&mut bench, None, crc.wrapping_add(1));
        let rows = crate::bring::rows(&bench.device.state, &bench.workspace, &bench.queue);
        assert_eq!(rows, []);
        assert!(bench.log.status().1.starts_with("Sync is off: "));

        crate::bring::open(&mut bench.device, Some(id), &mut bench.log);
        heard(&mut bench);
        assert!(bench.device.asks.sheet.is_none());
        assert!(bench.log.status().1.starts_with("Sync is off: "));

        let class = ObjectClass::Program;
        bench.device.pretend(DeviceEvent::Sent {
            id: queued,
            class,
            at: at(1),
            name: "B".into(),
            sent: Payload::Bytes(gained("40")),
        });
        heard(&mut bench);
        assert_eq!(links_of(&bench, queued), []);
        assert_eq!(links_of(&bench, id), before);
    }

    #[test]
    fn a_send_placed_for_one_kind_waits_where_the_kind_was_not_read_and_another_is_linked() {
        let mut bench = crate::testing::Bench::new();
        let class = ObjectClass::Program;
        let [placed, linked] = ["A.ne5p", "B.ne5p"].map(|name| file(&mut bench, name, body()));
        attach_kind(&mut bench, Some(0), 1);
        crate::queue::enqueue(
            &bench.workspace,
            &mut bench.device,
            &mut bench.queue,
            &mut bench.log,
            placed,
            class,
            at(2),
        );
        let failure = |bench: &mut crate::testing::Bench| {
            let (workspace, state) = (&bench.workspace, &bench.device.state);
            crate::queue::refit(workspace, state, &mut bench.queue, &mut bench.log);
            bench.queue.entry(placed).and_then(|it| it.failure.clone())
        };
        attach_kind(&mut bench, None, 1);
        assert_eq!(failure(&mut bench), None, "no other kind is linked");
        let held = Held::new(class, at(1), "A", print(&body())).unwrap();
        bench.workspace.link(linked, &of_kind(Some(2)), held);
        assert_eq!(
            failure(&mut bench).as_deref(),
            Some("drawbar can't tell whether this is the keyboard it was placed for.")
        );
    }

    #[test]
    fn a_keyboard_with_a_serial_number_is_known_by_it_whatever_its_kind() {
        let mut bench = crate::testing::Bench::new();
        bench.device.pretend_attached();
        bench.device.pretend_serial("A1");
        let numbered = bench.device.state.keyboard().cloned();
        bench.device.pretend_kind(Some(9));
        assert_eq!(bench.device.state.keyboard().cloned(), numbered);
        assert_eq!(numbered.unwrap().kind, None);
    }
}
