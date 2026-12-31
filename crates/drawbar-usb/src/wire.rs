//! The vendor wire protocol.
//!
//! Every message on the vendor bulk endpoints is a length-prefixed frame of big-endian
//! `u32`s with a CRC trailer. The file formats in [`drawbar_format`] are little-endian.
//!
//! ```text
//! ┌────────┬─────────┬───────────┬─────────┬───────────────┬───────┐
//! │ length │ service │ subsystem │ command │ args…         │ crc16 │
//! │  u32   │   u32   │    u32    │   u32   │               │  u16  │
//! └────────┴─────────┴───────────┴─────────┴───────────────┴───────┘
//!   total inc. crc                          responses lead   over all
//!                                           with u32 status  preceding bytes
//! ```
//!
//! Derived from captured traffic. Confirmed on hardware. This framing carries every
//! operation the crate performs, and two platforms emit byte-identical request frames
//! for the same command. The meaning of several commands below is still open.
//!
//! A response to a request is `command + 1` and inserts a `u32` status (0 = success)
//! ahead of the echoed arguments. The unsolicited [`cmd::CHANGED`] notification is
//! status-less.
//!
//! Requests are usually even, but [`cmd::SELECT`] is `0x2f`, an odd request whose
//! response is `0x30`. Only the direction of travel reliably tells a request from a
//! response, so this module records it at decode time (see
//! [`Message::decode_response`]).

use std::num::NonZeroU32;

use crate::error::{Error, Result};
use drawbar_format::accept::Slot;
use drawbar_format::fields::Library;

/// Bytes ahead of the argument region: length, service, subsystem, command.
pub const HEADER_LEN: usize = 16;
/// Trailing CRC-16.
pub const CRC_LEN: usize = 2;

/// Functional area the message is addressed to.
///
/// Only two have been observed. `Ui` carries session control and the progress strings
/// shown on the instrument (`"Deleting..."`, `"Uploading..."`); `Program` carries the
/// operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// Session control and UI progress strings. Pairs with subsystem `1`.
    Ui,
    /// Program/slot operations. Pairs with subsystem `10`.
    Program,
    Unknown(u32),
}

impl Service {
    pub fn from_raw(v: u32) -> Self {
        match v {
            6 => Service::Ui,
            12 => Service::Program,
            other => Service::Unknown(other),
        }
    }

    pub fn to_raw(self) -> u32 {
        match self {
            Service::Ui => 6,
            Service::Program => 12,
            Service::Unknown(v) => v,
        }
    }
}

/// Command codes observed on [`Service::Program`] (subsystem 10).
///
/// The response is always the request `+1`, so only the request code is named. Codes
/// come from captured traffic unless their documentation says otherwise. Most requests
/// are even, but [`cmd::SELECT`] is odd, so parity carries no meaning.
///
/// A command acts on the class its session opened, so one [`cmd::DELETE`] serves every
/// class.
pub mod cmd {
    /// Subsystem paired with [`Service::Program`](super::Service::Program). The device
    /// reads it as a protocol version.
    pub const SUBSYSTEM: u32 = 10;
    /// Open the transaction (the `O22 I26` that starts every operation).
    pub const SESSION_OPEN: u32 = 0x04;
    /// Close the transaction.
    pub const SESSION_CLOSE: u32 = 0x06;
    /// Device/memory status; the response carries several counters.
    pub const STATUS: u32 = 0x08;
    /// Delete the object in a slot.
    pub const DELETE: u32 = 0x14;
    /// Read a chunk of an entity body. Args: bank, slot, offset, length.
    pub const READ: u32 = 0x12;
    /// Duplicate an object: `src_bank, src_slot, dst_bank, dst_slot`. The device copies
    /// internally, and no body crosses the wire.
    pub const COPY: u32 = 0x16;
    /// Move an object between slots.
    pub const MOVE: u32 = 0x18;
    /// Read an object's metadata (name, format tag).
    pub const INFO: u32 = 0x1e;
    /// Rename an object; args carry a length-prefixed string.
    pub const RENAME: u32 = 0x1c;
    /// Load an object live on the instrument ("open on device", or a double-click).
    /// Nothing stored changes. This is the only request with an odd code and an even
    /// response (`0x30`), so direction cannot be inferred from the command number.
    pub const SELECT: u32 = 0x2f;
    /// Relink an object's dependency table ("set slot table"). Rewrites which library
    /// pianos and samples a program points at, or which programs a set list holds. Its
    /// payload, notably the per-entry flag byte, is not fully understood, so no typed
    /// operation uses it.
    pub const RELINK: u32 = 0x35;

    /// Begin writing an entity. Args: bank, slot, body length, format tag, timestamp,
    /// `0xFFFFFFFF`, then the slot's name, length-prefixed. The name sent here becomes
    /// the slot's name, even a placeholder.
    pub const BEGIN_WRITE: u32 = 0x0a;

    /// Reclaim library storage. The argument is a block count in the partition's
    /// [`AllocationUnit`](super::AllocationUnit), the unit `STATUS` counts. A library
    /// `BEGIN_WRITE` short on free blocks is refused `0x16` until this has run in the
    /// same session. Destroys nothing.
    pub const WRITE_PREPARE: u32 = 0x22;
    /// Query the cleaning pass: three reply words `[requested, done, running]`, ready
    /// when `running` is 0. Only meaningful after `0x22` in the same session.
    pub const WRITE_PREPARE_2: u32 = 0x26;
    /// Begin reading an entity. Args: bank, slot.
    pub const BEGIN_READ: u32 = 0x0c;
    /// Finish a transfer, either direction. Args: bank, slot.
    pub const END_TRANSFER: u32 = 0x0e;
    /// Push entity bytes. Args: bank, slot, offset, length, then the body.
    pub const WRITE_DATA: u32 = 0x10;
    /// List an entity's dependencies: pianos and samples for a program, programs for a
    /// set list.
    pub const DEPENDENCIES: u32 = 0x28;

    /// List the device's storage partitions. No arguments.
    ///
    /// A partition's position in the reply is what sessions and dependency rows address
    /// it by. On the Electro 5, 0 and 2 are `(Native)` variants of the piano and sample
    /// libraries, holding the same objects in a different order.
    pub const PARTITIONS: u32 = 0x00;

    /// List one partition's banks and their slot capacity. Args: partition index.
    ///
    /// The only source of a class's geometry. Piano "banks" are the panel's categories
    /// (`Grand`, `Upright`, …), so a piano address is category:position.
    pub const BANKS: u32 = 0x02;

    /// The object the panel currently has loaded, for the session's class. No arguments;
    /// the reply is a bank/slot pair. The read half of [`SELECT`].
    ///
    /// Class-dependent: status `0x1` when nothing of the session's class is loaded, and
    /// status `0x15` from the library classes, which have no focus.
    pub const FOCUS: u32 = 0x31;

    /// Adjacent occupied slot: `bank, slot, direction` (`0` forward, `1` backward).
    /// Slot `0xffff_ffff` walks from the bank's boundary. Status `1` ends the walk. An
    /// empty bank and a missing bank answer the same way, so bank existence comes from
    /// [`BANKS`].
    ///
    /// ⚠️ Omitting the direction word is refused `0x11` after any write since power-up.
    pub const NEXT_SLOT: u32 = 0x20;

    /// Highest command the instrument has been seen to answer.
    ///
    /// ⚠️ The codes above this are unexplored but not empty. One, sent with no arguments,
    /// shows `"Deleting..."` on the display unprompted, never replies, and needs a power
    /// cycle; what it does with arguments is unknown. Confirmed on hardware. A code far
    /// from the known range may still be implemented.
    pub const HIGHEST_ANSWERING: u32 = 0x3d;

    /// Unsolicited device → host notification. No request pairs with it, so it arrives
    /// in place of whatever reply the host reads next. A front-panel STORE queues one
    /// while a cable session is possible.
    ///
    /// Confirmed on hardware.
    ///
    /// Unexplained: what it announces. It is absent from the capture corpus, and a
    /// front-panel STORE is the only trigger observed.
    pub const CHANGED: u32 = 0x2c;
}

/// The UI/session service (service 6, subsystem 1): the transaction's outer handshake,
/// and the progress strings shown on the instrument's display during a transfer.
///
/// The device never replies to the progress messages ([`ui::label`], [`ui::percent`]).
/// They must be sent with `Session::notify`, because `request` would wait forever for
/// a reply.
pub mod ui {
    use super::{Message, Service};
    use crate::error::{Error, Result};

    /// Subsystem paired with [`Service::Ui`].
    pub const SUBSYSTEM: u32 = 1;
    /// Open the UI side of a transaction (the `O18 I22` that starts every operation).
    pub const HELLO: u32 = 0x00;
    /// Close the UI side of a transaction.
    pub const GOODBYE: u32 = 0x02;
    /// A text progress label, e.g. `"Downloading..."`.
    pub const LABEL: u32 = 0x06;
    /// A progress percentage, 0..=100.
    pub const PERCENT: u32 = 0x07;

    /// The longest label the one-byte length field can describe.
    pub const MAX_LABEL_LEN: usize = u8::MAX as usize;

    /// A progress label: six zero bytes, a one-byte length, then unpadded ASCII, as
    /// captured.
    ///
    /// Fails for a label longer than [`MAX_LABEL_LEN`] UTF-8 bytes. Truncating the
    /// length into a `u8` would encode a 256-byte label with length `0` and send a
    /// malformed frame.
    pub fn label(text: &str) -> Result<Message> {
        if text.len() > MAX_LABEL_LEN {
            return Err(Error::InvalidArgument(format!(
                "progress label is {} bytes; the length field holds at most {MAX_LABEL_LEN}",
                text.len(),
            )));
        }
        let mut args = vec![0u8; 6];
        args.push(text.len() as u8);
        args.extend_from_slice(text.as_bytes());
        Ok(Message::new(Service::Ui, SUBSYSTEM, LABEL, args))
    }

    /// A progress percentage: a constant `u16` 1, then the value as a `u16`.
    ///
    /// Clamped to 100. Every `u16` encodes to a valid frame, so an out-of-range value
    /// would only show a meaningless number on the display, and is not an error.
    pub fn percent(pct: u16) -> Message {
        let mut args = 1u16.to_be_bytes().to_vec();
        args.extend_from_slice(&pct.min(100).to_be_bytes());
        Message::new(Service::Ui, SUBSYSTEM, PERCENT, args)
    }
}

/// What [`cmd::INFO`] reports about one slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramInfo {
    pub location: Location,
    /// Length of the entity body on the wire, for example 121 for an Electro 5 program.
    pub body_len: u32,
    /// Four-character CBIN format tag, e.g. `ne5p`.
    pub format: String,
    /// Schema or content version: the field the CBIN header carries at `0x14`, shown in
    /// Nord Sound Manager's "Version" column.
    ///
    /// It is per format tag: `ne5p` reports 4 and `ne5t` reports 0 or 1. For library
    /// content it is the version in the object's name times 100, so
    /// `Royal Grand 3D YaS6 XL 5.4` reports `540`.
    pub version: u32,
    /// CRC-32 of the body as the device reports it, for verifying a read.
    ///
    /// Programs and set lists report one. Pianos, samples, and Settings report
    /// `0xffffffff`, which is mapped to `None` so callers cannot verify against it; what
    /// such a slot holds is known only by reading it.
    pub crc32: Option<u32>,
    /// When a piano or sample was last changed, in seconds since the Unix epoch.
    ///
    /// Confirmed on hardware: two pianos report the times Nord Sound Manager stamps on
    /// them in a bundle. `None` where the instrument reports no time.
    pub modified: Option<u32>,
    /// The word a `CBIN` file of this object holds as its header's `aux`.
    ///
    /// Confirmed on hardware: an Electro 7 reports a program's category here, and both
    /// it and an Electro 5 a sample's category in the high half over its sub-category.
    /// An Electro 5 reports `0xffffffff` for programs, set lists, and pianos. ⚠️ For some
    /// samples it reports a word of another shape, such as `0x00000f00`.
    pub aux: u32,
    /// Slot name as shown on the instrument. The file does not store it.
    pub name: String,
}

impl ProgramInfo {
    /// Offset of the name's length word, after bank, slot, body_len, format, version,
    /// modified, and aux.
    const NAME_LEN_AT: usize = 28;

    pub fn decode(msg: &Message) -> Result<Self> {
        let p = msg.response_payload("object info")?;
        if p.len() < Self::NAME_LEN_AT + 4 {
            return Err(Error::Truncated {
                got: p.len(),
                need: Self::NAME_LEN_AT + 4,
            });
        }
        let word = |i: usize| u32::from_be_bytes(p[i..i + 4].try_into().unwrap());

        let name_len = word(Self::NAME_LEN_AT) as usize;
        let name_start = Self::NAME_LEN_AT + 4;
        let name_end = checked_end(p, name_start, name_len)?;
        let name = String::from_utf8_lossy(&p[name_start..name_end])
            .trim_end()
            .to_owned();

        // The reply's last word; two more sit between it and the unpadded name. Absent
        // if the reply stops at the name.
        let crc32 = match p.len().saturating_sub(name_end) >= 4 {
            true => match word(p.len() - 4) {
                u32::MAX => None,
                crc => Some(crc),
            },
            false => None,
        };

        Ok(Self {
            location: Location::read(p, 0)?,
            body_len: word(8),
            format: String::from_utf8_lossy(&p[12..16]).into_owned(),
            version: word(16),
            crc32,
            // An Electro 7 reports 0 for some programs: confirmed on hardware.
            modified: Some(word(20)).filter(|&time| time != 0 && time != u32::MAX),
            aux: word(24),
            name,
        })
    }
}

/// Fixed-size field block trailing each partition record.
const PARTITION_FIELDS: usize = 29;

pub(crate) fn read_u32(buf: &[u8], at: usize) -> Result<u32> {
    let end = at.checked_add(4).ok_or(Error::Truncated {
        got: buf.len(),
        need: usize::MAX,
    })?;
    buf.get(at..end)
        .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
        .ok_or(Error::Truncated {
            got: buf.len(),
            need: end,
        })
}

/// `count` records from `at`, each `[u32 name_len][name][trailer bytes]`: the name
/// with trailing whitespace trimmed, and the trailer.
fn named_records(
    p: &[u8],
    mut at: usize,
    count: usize,
    trailer: usize,
) -> Result<Vec<(String, &[u8])>> {
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let len = read_u32(p, at)? as usize;
        let name_start = at + 4;
        let name_end = checked_end(p, name_start, len)?;
        let end = checked_end(p, name_end, trailer)?;
        let name = String::from_utf8_lossy(&p[name_start..name_end])
            .trim_end()
            .to_string();
        out.push((name, &p[name_end..end]));
        at = end;
    }
    Ok(out)
}

fn checked_end(buf: &[u8], start: usize, len: usize) -> Result<usize> {
    let end = start.checked_add(len).ok_or(Error::Truncated {
        got: buf.len(),
        need: usize::MAX,
    })?;
    if end > buf.len() {
        return Err(Error::Truncated {
            got: buf.len(),
            need: end,
        });
    }
    Ok(end)
}

/// One of the device's storage partitions, from [`cmd::PARTITIONS`].
///
/// A partition's position in this table is the code every session and dependency row
/// addresses it by. [`Classes`] says which class each position holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    /// Position in the table, which sessions and dependency rows carry.
    pub index: u32,
    /// The device's own name: `Piano`, `Samp Lib`, `Program`, `Set List`, …
    pub name: String,
    /// Whether this is the `(Native)` view of a library. Native and user partitions
    /// describe one pool, with identical capacity fields, in a different order.
    pub native: bool,
    /// The 29 trailing bytes: four big-endian words, then 13 one-byte flags. Only the
    /// words with an accessor are decoded; the rest are kept so a caller can inspect
    /// them without another read.
    ///
    /// These are static configuration: storing or deleting content changes none of them.
    ///
    /// Confirmed on hardware.
    pub fields: Vec<u8>,
}

/// Which class each partition of one instrument's table holds, by position.
///
/// A partition holds the class whose [`ObjectClass::partition_name`] it carries. A
/// `(Native)` partition, a name no class has, and a name two partitions share all
/// resolve to [`ObjectClass::Unknown`], so no class is addressed at a guessed position.
/// An `Unknown` class addresses its own position on any table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Classes {
    by_index: Vec<ObjectClass>,
}

impl Classes {
    pub fn of(partitions: &[Partition]) -> Classes {
        let named = |partition: &Partition| match partition.native {
            true => None,
            false => ObjectClass::of_partition(&partition.name),
        };
        let shared = |class: ObjectClass| {
            partitions
                .iter()
                .filter(|p| named(p) == Some(class))
                .count()
                > 1
        };
        let by_index = partitions
            .iter()
            .map(|partition| match named(partition) {
                Some(class) if !shared(class) => class,
                _ => ObjectClass::Unknown(partition.index),
            })
            .collect();
        Classes { by_index }
    }

    /// The class at `index`, or [`ObjectClass::Unknown`] for a position the table does
    /// not name.
    pub fn at(&self, index: u32) -> ObjectClass {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.by_index.get(i))
            .copied()
            .unwrap_or(ObjectClass::Unknown(index))
    }

    /// `class` as this table holds it: an [`ObjectClass::Unknown`] position the table
    /// names becomes that class, so a partition addressed by number is treated as what
    /// it holds.
    pub fn resolve(&self, class: ObjectClass) -> ObjectClass {
        match class {
            ObjectClass::Unknown(index) => self.at(index),
            named => named,
        }
    }

    /// The position holding `class`, or `None` where no partition holds it.
    pub fn index(&self, class: ObjectClass) -> Option<u32> {
        if let ObjectClass::Unknown(index) = class {
            return Some(index);
        }
        let i = self.by_index.iter().position(|held| *held == class)?;
        u32::try_from(i).ok()
    }
}

/// One bank within a partition, from [`cmd::BANKS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bank {
    /// Zero-based position, as addresses use it. The panel shows this plus one.
    pub index: u32,
    /// The device's name for the bank. For pianos these are the panel's categories
    /// (`Grand`, `Upright`, `EPiano1`, …).
    pub name: String,
    /// How many slots the bank holds, or the [`Self::UNBOUNDED`] sentinel for the
    /// `(Native)` partitions.
    pub slots: u32,
}

impl Partition {
    /// Decode a [`cmd::PARTITIONS`] reply: `[u8 count]` then that many
    /// `[u32 name_len][name][29 bytes]` records.
    ///
    /// ⚠️ The length prefix is a `u32`. Read as a `u16`, the first record still parses
    /// and every later one lands mid-field, which looks like corruption.
    pub fn decode_all(msg: &Message) -> Result<Vec<Self>> {
        let p = msg.response_payload("partitions")?;
        let count = *p.first().ok_or(Error::Truncated { got: 0, need: 1 })?;
        let records = named_records(p, 1, count.into(), PARTITION_FIELDS)?;
        Ok((0..)
            .zip(records)
            .map(|(index, (name, fields))| Partition {
                index,
                native: name.contains("(Native)"),
                name,
                fields: fields.to_vec(),
            })
            .collect())
    }

    /// The partition's allocation granularity in net bytes: the payload one unit of
    /// [`Status`] holds in this partition.
    ///
    /// Library partitions report a storage block minus its overhead; an Electro 5
    /// reports `261632` (256 KiB − 512) for pianos and `131064` (128 KiB − 8) for
    /// samples. Slot-addressed partitions report `1`, meaning their counters are
    /// byte-granular.
    ///
    /// ⚠️ Size writes by this net unit. Sizing by the power-of-two block differs only for
    /// a body within the overhead of a block boundary, but then it is off by a whole
    /// block.
    ///
    /// Confirmed on hardware.
    pub fn allocation_unit(&self) -> Result<AllocationUnit> {
        let word = read_u32(&self.fields, 0)?;
        let bytes = NonZeroU32::new(word).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "partition {} reports an allocation unit of 0, which sizes nothing",
                self.index
            ))
        })?;
        Ok(AllocationUnit {
            partition: self.index,
            bytes,
        })
    }
}

/// Net bytes per unit of [`Status`] for a partition: `1` where the counters are
/// byte-granular, and the net storage block in a library.
///
/// Only [`Partition::allocation_unit`] creates one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocationUnit {
    partition: u32,
    bytes: NonZeroU32,
}

impl AllocationUnit {
    pub fn get(self) -> u32 {
        self.bytes.get()
    }

    /// Whether this partition's counters count bytes.
    pub fn is_bytes(self) -> bool {
        self.bytes.get() == 1
    }

    pub(crate) fn belongs_to(self, partition: u32) -> bool {
        self.partition == partition
    }

    /// How many units a body of `bytes` occupies.
    ///
    /// ⚠️ Rounds up. Undercounting makes [`cmd::BEGIN_WRITE`] refuse `0x16` even right
    /// after a cleaning pass that reclaimed what the undercount asked for.
    pub fn blocks_for(self, bytes: usize) -> Result<u32> {
        let bytes = u64::try_from(bytes)
            .map_err(|_| Error::InvalidArgument("the body is larger than u64".into()))?;
        u32::try_from(bytes.div_ceil(u64::from(self.bytes.get()))).map_err(|_| {
            Error::InvalidArgument(format!(
                "a body of {bytes} bytes is more units of {} than the wire's u32 holds",
                self.bytes.get()
            ))
        })
    }
}

impl Bank {
    /// Decode a [`cmd::BANKS`] reply: the echoed partition, a count, then
    /// `[u32 name_len][name][u32 slots]` records.
    pub fn decode_all(msg: &Message) -> Result<Vec<Self>> {
        let p = msg.response_payload("banks")?;
        let count = *p.get(4).ok_or(Error::Truncated {
            got: p.len(),
            need: 5,
        })?;
        let records = named_records(p, 5, count.into(), 4)?;
        (0..)
            .zip(records)
            .map(|(index, (name, slots))| {
                Ok(Bank {
                    index,
                    name,
                    slots: read_u32(slots, 0)?,
                })
            })
            .collect()
    }

    /// The sentinel the `(Native)` partitions report instead of a real capacity.
    pub const UNBOUNDED: u32 = 0xfffe;

    /// Whether [`Self::slots`] is a real capacity and not the sentinel.
    pub fn is_bounded(&self) -> bool {
        self.slots != Self::UNBOUNDED
    }
}

/// One entry from a [`cmd::DEPENDENCIES`] response: a piano or sample that a program
/// references, or a program that a set list references.
///
/// The library `id` is the id the object carries in its own file (a `PianoPanel`'s
/// piano id, a sample's sample id), which links content on the wire to bytes on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// Whether this reference is live: `1` when the section owning it (piano or sample)
    /// is routed to a keyboard part in that program, `0` otherwise.
    ///
    /// ⚠️ Not a presence flag. A `0` row can name a piano the program's body records as
    /// `none`, and the same object can read `1` from one program and `0` from another.
    /// Use [`Dependency::is_required`] before treating a row as a dependency.
    pub flag: u8,
    /// What kind of object this dependency is (piano, sample, program).
    pub class: ObjectClass,
    /// Content id, matching the id in the object's own file header.
    pub id: u32,
    /// Human-readable name, which the `.ne5p` and `.ne5t` files do not store.
    pub name: String,
    /// Slot address, for slot-addressed dependencies (programs). Library content
    /// (pianos, samples) is addressed by `id` and reports no location.
    pub location: Option<Location>,
}

impl Dependency {
    /// Whether this row is a dependency the object has.
    ///
    /// A row addresses its object in one of two ways: library content (pianos, samples)
    /// by [`Self::id`], and slot-addressed content (a set list's programs) by
    /// [`Self::location`] with `id` always `0`. Confirmed on hardware. A row is therefore
    /// required when it addresses something by either field; filtering on `id` alone
    /// would drop every set-list dependency.
    ///
    /// Two kinds of row are reported but are not dependencies:
    ///
    /// - The section owning it is not routed to a keyboard part ([`Self::flag`] `0`). The
    ///   device resolves the section's model index to a library object regardless, so the
    ///   row can name a piano the object's body records as `none`.
    /// - The section is routed but nothing is assigned to it: a live flag with a null
    ///   [`Self::id`] and no location.
    ///
    /// Anything collecting an object's requirements, such as a bundle walk, should use
    /// this and not the raw list.
    pub fn is_required(&self) -> bool {
        self.flag == 1 && (self.id != 0 || self.location.is_some())
    }

    /// Decode a whole [`cmd::DEPENDENCIES`] response into the list it carries.
    ///
    /// Layout after the leading `bank, slot, count`, each entry is
    /// `[u8 flag][u32 reserved][u32 class][u32 id][u32 name_len][name][u32 has_location][u32 bank][u32 slot]`
    /// with no alignment padding, so an entry is `29 + name_len` bytes. The `class` word
    /// is a partition index, read through the instrument's `classes`.
    pub fn decode_all(msg: &Message, classes: &Classes) -> Result<Vec<Self>> {
        let p = msg.response_payload("dependency list")?;
        if p.len() < 12 {
            return Err(Error::Truncated {
                got: p.len(),
                need: 12,
            });
        }
        let word = |i: usize| u32::from_be_bytes(p[i..i + 4].try_into().unwrap());
        let count = word(8) as usize;

        // Bound allocation by the payload's minimum possible entry count.
        let mut out = Vec::with_capacity(count.min((p.len() - 12) / 29));
        let mut i = 12;
        for _ in 0..count {
            // flag(1) + reserved(4) + class(4) + id(4) + name_len(4) = 17 bytes.
            let name_start = checked_end(p, i, 17)?;
            let flag = p[i];
            let class = classes.at(word(i + 5));
            let id = word(i + 9);
            let name_len = word(i + 13) as usize;
            let name_end = checked_end(p, name_start, name_len)?;
            let record_end = checked_end(p, name_end, 12)?;
            let name = String::from_utf8_lossy(&p[name_start..name_end]).into_owned();
            let location = match word(name_end) {
                0 => None,
                _ => Some(Location::read(p, name_end + 4)?),
            };
            out.push(Self {
                flag,
                class,
                id,
                name,
                location,
            });
            i = record_end;
        }
        Ok(out)
    }
}

/// CRC-16/CCITT-FALSE: poly `0x1021`, init `0xFFFF`, no reflection, no xorout. The
/// type-0 container checksum, [`drawbar_format::crc::crc16`], is the same algorithm.
///
/// Identified from known message/trailer pairs and checked across the capture corpus.
pub fn crc16(data: &[u8]) -> u16 {
    drawbar_format::crc::crc16(data)
}

/// One protocol message, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub service: Service,
    pub subsystem: u32,
    pub command: u32,
    /// Everything between the command word and the CRC. Ordinary responses include
    /// their leading status word; [`cmd::CHANGED`] does not.
    pub args: Vec<u8>,
    /// Set by the decoder from the direction the bytes traveled. The command code does
    /// not imply it; see [`Message::is_response`].
    is_response: bool,
}

/// A protocol version to put on [`Service::Program`] frames in place of the caller's.
///
/// ⚠️ The device treats 8, 9, and 10 as synonyms and drops anything newer. Values below 8
/// stall the bulk endpoints until a power cycle, so use this to compare the accepted
/// versions, never to sweep.
#[cfg(feature = "fault-injection")]
fn protocol_version_override() -> Option<u32> {
    std::env::var("DRAWBAR_PROTOCOL_VERSION")
        .ok()
        .and_then(|v| v.parse().ok())
}

#[cfg(not(feature = "fault-injection"))]
fn protocol_version_override() -> Option<u32> {
    None
}

impl Message {
    /// A request, to send to the device.
    pub fn new(service: Service, subsystem: u32, command: u32, args: Vec<u8>) -> Self {
        // Only the program service's subsystem word is a protocol version. The UI
        // service's `1` selects a subsystem, so overriding it would change the frame.
        let subsystem = match service {
            Service::Program => protocol_version_override().unwrap_or(subsystem),
            _ => subsystem,
        };
        Self {
            service,
            subsystem,
            command,
            args,
            is_response: false,
        }
    }

    /// A [`Service::Program`] request.
    pub fn program(command: u32, args: impl Into<Vec<u8>>) -> Self {
        Self::new(Service::Program, cmd::SUBSYSTEM, command, args.into())
    }

    /// Whether this message was decoded as a device response.
    ///
    /// Direction is recorded at decode time because the command code's parity does not
    /// imply it: [`cmd::SELECT`] is `0x2f` (odd) with response `0x30` (even). The rule
    /// `response == request + 1` still holds. Getting direction wrong misaligns
    /// [`Self::payload`] by four bytes and hides device errors.
    pub fn is_response(&self) -> bool {
        self.is_response
    }

    /// The status word an ordinary response leads with. `Some(0)` is success.
    pub fn status(&self) -> Option<u32> {
        if !self.is_response || self.command == cmd::CHANGED || self.args.len() < 4 {
            return None;
        }
        Some(u32::from_be_bytes(self.args[..4].try_into().ok()?))
    }

    /// Arguments with an ordinary response's status stripped. Notifications are unchanged.
    pub fn payload(&self) -> &[u8] {
        match self.status() {
            Some(_) => &self.args[4..],
            None => &self.args,
        }
    }

    /// The payload of a message decoded as a response, for a decoder of `what`.
    ///
    /// A message decoded as a request keeps the status word, which would shift every
    /// field by four bytes, so it is refused.
    pub(crate) fn response_payload(&self, what: &str) -> Result<&[u8]> {
        if !self.is_response {
            return Err(Error::InvalidArgument(format!(
                "{what} must be decoded from a response (use Message::decode_response)"
            )));
        }
        Ok(self.payload())
    }

    pub fn encode(&self) -> Vec<u8> {
        let len = (HEADER_LEN + self.args.len() + CRC_LEN) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&self.service.to_raw().to_be_bytes());
        out.extend_from_slice(&self.subsystem.to_be_bytes());
        out.extend_from_slice(&self.command.to_be_bytes());
        out.extend_from_slice(&self.args);
        out.extend_from_slice(&crc16(&out).to_be_bytes());
        out
    }

    /// Decode bytes received *from* the device.
    pub fn decode_response(buf: &[u8]) -> Result<Self> {
        let mut m = Self::decode(buf)?;
        // CHANGED is an unsolicited notification and carries no status.
        if m.command != cmd::CHANGED && buf.len() < HEADER_LEN + 4 + CRC_LEN {
            return Err(Error::Truncated {
                got: buf.len(),
                need: HEADER_LEN + 4 + CRC_LEN,
            });
        }
        m.is_response = true;
        Ok(m)
    }

    /// Decode a probe reply without requiring the status word. A short frame is a
    /// result to report, not an error.
    pub fn decode_probe(buf: &[u8]) -> Result<Self> {
        let mut m = Self::decode(buf)?;
        m.is_response = true;
        Ok(m)
    }

    /// Decode bytes without asserting a direction; treated as a request.
    /// Prefer [`Self::decode_response`] for anything read off the wire.
    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() < HEADER_LEN + CRC_LEN {
            return Err(Error::Truncated {
                got: buf.len(),
                need: HEADER_LEN + CRC_LEN,
            });
        }
        let declared = u32::from_be_bytes(buf[0..4].try_into().unwrap()) as usize;
        if declared != buf.len() {
            return Err(Error::LengthMismatch {
                declared,
                actual: buf.len(),
            });
        }

        let split = buf.len() - CRC_LEN;
        let expected = u16::from_be_bytes(buf[split..].try_into().unwrap());
        let actual = crc16(&buf[..split]);
        if expected != actual {
            return Err(Error::BadCrc { expected, actual });
        }

        Ok(Self {
            service: Service::from_raw(u32::from_be_bytes(buf[4..8].try_into().unwrap())),
            subsystem: u32::from_be_bytes(buf[8..12].try_into().unwrap()),
            command: u32::from_be_bytes(buf[12..16].try_into().unwrap()),
            args: buf[HEADER_LEN..split].to_vec(),
            is_response: false,
        })
    }
}

/// The kind of object a session addresses.
///
/// `SESSION_OPEN` carries a partition index, and [`cmd::STATUS`] then reports on that
/// partition alone. Confirmed on hardware. Each model orders its partitions its own way
/// (the Electro 5 keeps programs at 4), so a class is found by its partition's name
/// ([`Self::partition_name`]), and [`Classes`] gives the index on the attached
/// instrument.
///
/// ⚠️ How each class takes a write ([`Self::overwrites_in_place`],
/// [`Self::renames_and_copies`], [`Self::names_its_slots`], [`Self::is_library`]), which
/// classes answer [`Self::reports_dependencies`], and how Live and Settings are addressed
/// were measured on the Electro 5. Every other model is assumed to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectClass {
    Piano,
    Sample,
    Program,
    SetList,
    /// The live buffer: the panel as it stands. The Electro 5's has three slots,
    /// wire-addressed `0:0..0:2`, holding `ne5p`-shaped bodies.
    Live,
    /// The global settings singleton. The Electro 5's is wire-addressed `0:0` and reports
    /// no body checksum (`0xffffffff`), like the library classes.
    ///
    /// ⚠️ Writing the Electro 5's reloads the selected program, so unsaved panel changes
    /// are lost. Confirmed on hardware. Another model is assumed to do the same.
    Settings,
    /// The organ presets of a model that keeps them apart from its programs.
    OrganPreset,
    /// The piano presets of a model that keeps them apart from its programs.
    PianoPreset,
    /// The synth presets of a model that keeps them apart from its programs.
    SynthPreset,
    /// A partition this crate cannot name, by its index in the instrument's table. The
    /// `(Native)` partitions are among them: each lists a library's objects again, in
    /// storage order.
    Unknown(u32),
}

/// The four library classes are the libraries a decoded body can refer to.
impl From<Library> for ObjectClass {
    fn from(library: Library) -> Self {
        match library {
            Library::Piano => ObjectClass::Piano,
            Library::Sample => ObjectClass::Sample,
            Library::Program => ObjectClass::Program,
            Library::SetList => ObjectClass::SetList,
        }
    }
}

/// The longest name a program or set list slot keeps, in bytes.
///
/// Confirmed on hardware: an Electro 5 stores the first 16 of a longer name.
pub const SLOT_NAME_LEN: usize = 16;

impl ObjectClass {
    /// Every class a partition name can resolve to.
    pub const NAMED: [ObjectClass; 9] = [
        ObjectClass::Piano,
        ObjectClass::Sample,
        ObjectClass::Program,
        ObjectClass::SetList,
        ObjectClass::Live,
        ObjectClass::Settings,
        ObjectClass::OrganPreset,
        ObjectClass::PianoPreset,
        ObjectClass::SynthPreset,
    ];

    /// The classes to query for an inventory. Live and Settings also answer but report
    /// zero items, because they are fixed buffers, not slot-counted storage.
    pub const INVENTORY: [ObjectClass; 7] = [
        ObjectClass::Piano,
        ObjectClass::Sample,
        ObjectClass::Program,
        ObjectClass::SetList,
        ObjectClass::OrganPreset,
        ObjectClass::PianoPreset,
        ObjectClass::SynthPreset,
    ];

    pub fn label(self) -> String {
        match self {
            ObjectClass::Piano => "pianos".into(),
            ObjectClass::Sample => "samples".into(),
            ObjectClass::Program => "programs".into(),
            ObjectClass::SetList => "set lists".into(),
            ObjectClass::Live => "live slots".into(),
            ObjectClass::Settings => "settings".into(),
            ObjectClass::OrganPreset => "organ presets".into(),
            ObjectClass::PianoPreset => "piano presets".into(),
            ObjectClass::SynthPreset => "synth presets".into(),
            ObjectClass::Unknown(v) => format!("partition {v}"),
        }
    }

    /// The name an instrument's partition table gives this class's partition: the Electro
    /// 5's table spells the first six, and a Stage 4's the presets. `None` for a partition
    /// this crate does not name.
    ///
    /// Confirmed on hardware.
    pub fn partition_name(self) -> Option<&'static str> {
        match self {
            ObjectClass::Piano => Some("Piano"),
            ObjectClass::Sample => Some("Samp Lib"),
            ObjectClass::Program => Some("Program"),
            ObjectClass::SetList => Some("Set List"),
            ObjectClass::Live => Some("Live"),
            ObjectClass::Settings => Some("Settings"),
            ObjectClass::OrganPreset => Some("Organ Preset"),
            ObjectClass::PianoPreset => Some("Piano Preset"),
            ObjectClass::SynthPreset => Some("Synth Preset"),
            ObjectClass::Unknown(_) => None,
        }
    }

    /// The class whose partition carries `name`, or `None` for a name no class has.
    pub fn of_partition(name: &str) -> Option<ObjectClass> {
        Self::NAMED
            .into_iter()
            .find(|class| class.partition_name() == Some(name))
    }

    /// The storage class `drawbar_format`'s acceptance table uses for this class. `None` for
    /// a partition this crate does not name.
    pub fn storage(self) -> Option<Slot> {
        match self {
            ObjectClass::Piano => Some(Slot::Piano),
            ObjectClass::Sample => Some(Slot::Sample),
            ObjectClass::Program => Some(Slot::Program),
            ObjectClass::SetList => Some(Slot::SetList),
            ObjectClass::Live => Some(Slot::Live),
            ObjectClass::Settings => Some(Slot::Settings),
            ObjectClass::OrganPreset => Some(Slot::OrganPreset),
            ObjectClass::PianoPreset => Some(Slot::PianoPreset),
            ObjectClass::SynthPreset => Some(Slot::SynthPreset),
            ObjectClass::Unknown(_) => None,
        }
    }

    /// Whether this class is one of the content libraries, whose objects vary in size
    /// and whose [`Status`] counters are storage blocks rather than bytes.
    pub fn is_library(self) -> bool {
        matches!(self, ObjectClass::Piano | ObjectClass::Sample)
    }

    /// Whether a write into an occupied slot of this class succeeds without a delete
    /// first.
    ///
    /// Confirmed on hardware.
    ///
    /// Live and Settings accept the ordinary `BEGIN_WRITE` → `WRITE_DATA` →
    /// `END_TRANSFER` sequence at their occupied slots, and the body reads back as sent.
    /// Every other class answers status `0x4` until the slot is empty. Delete has never
    /// been tried on Live or Settings, so delete-then-write there is both unnecessary
    /// and untested.
    pub fn overwrites_in_place(self) -> bool {
        matches!(self, ObjectClass::Live | ObjectClass::Settings)
    }

    /// Whether the device renames ([`cmd::RENAME`]) and duplicates ([`cmd::COPY`]) the
    /// objects of this class.
    ///
    /// Confirmed on hardware.
    ///
    /// The libraries refuse both with status `0x15`. A library object's name is the one
    /// its write gave it, and a copy needs a write of its own under another name (see
    /// [`crate::op::NAME_TAKEN`]).
    pub fn renames_and_copies(self) -> bool {
        !self.is_library()
    }

    /// Whether the device stores a name for the objects of this class.
    ///
    /// Confirmed on hardware.
    ///
    /// Live and Settings hold fixed names (`Live 1`, `Settings`). They answer a `0x1c`
    /// rename with success and change nothing, and they accept `BEGIN_WRITE`'s name
    /// argument and discard it. Partition record word 3, the slot-family name length, is
    /// `0` for both.
    pub fn names_its_slots(self) -> bool {
        !matches!(self, ObjectClass::Live | ObjectClass::Settings)
    }

    /// `name` as a program or set list slot can be given it, or `None` where nothing in it
    /// can be. Any other class gets `name` back unchanged.
    ///
    /// ⚠️ A slot given a name holding any other character answers success, then reads as
    /// vacant and is missing from the walk, though it still holds its object. Renaming that
    /// address to a name the slot takes brings the object back.
    ///
    /// The slot takes ASCII letters, digits, spaces and hyphens. Each run of anything else
    /// becomes one hyphen, or nothing beside a space, a hyphen or either end. Names are cut
    /// to [`SLOT_NAME_LEN`], as the device cuts them, and lose their trailing spaces, as it
    /// drops them.
    ///
    /// Confirmed on hardware: an Electro 5's programs. Its set lists declare the same name
    /// length, are hidden and brought back the same way, and are held to the same rule.
    pub fn slot_name(self, name: &str) -> Option<String> {
        if !matches!(self, ObjectClass::Program | ObjectClass::SetList) {
            return Some(name.to_string());
        }
        let mut out = String::new();
        let mut owed = false;
        for c in name.chars() {
            if !(c.is_ascii_alphanumeric() || c == ' ' || c == '-') {
                owed = true;
                continue;
            }
            let apart = |c: char| c == ' ' || c == '-';
            if std::mem::take(&mut owed) {
                match out.chars().last() {
                    // `J. Bach` keeps one space, and `Pad (soft) 2` too.
                    Some(' ') if c == ' ' => continue,
                    Some(last) if !apart(last) && !apart(c) => out.push('-'),
                    _ => {}
                }
            }
            out.push(c);
        }
        out.truncate(SLOT_NAME_LEN);
        out.truncate(out.trim_end().len());
        (!out.is_empty()).then_some(out)
    }

    /// Whether the device answers [`cmd::DEPENDENCIES`] for an object of this class.
    ///
    /// Confirmed on hardware.
    ///
    /// Pianos, samples, programs and set lists answer it. Every live slot and the
    /// settings refuse it with status `0x12`, the code a stale session gets, but the
    /// session stays usable and the next one opens as usual, so it is a refusal of the
    /// command, not a wedge.
    pub fn reports_dependencies(self) -> bool {
        !matches!(self, ObjectClass::Live | ObjectClass::Settings)
    }

    /// Whether this class is offered for loading on the panel: false where an instrument
    /// is reported to refuse [`cmd::SELECT`] for it.
    ///
    /// An Electro 5 loads a program. Confirmed on hardware, by the captured exchange in
    /// `tests/scripts/program/open_on_device_2-12.script`.
    ///
    /// An Electro 7 refuses Settings with status `0x15`. Reported by a tester; not
    /// confirmed on hardware.
    ///
    /// What an Electro 5 answers for Settings, and whether any other class loads, is not
    /// measured.
    pub fn loads_live(self) -> bool {
        self != ObjectClass::Settings
    }
}

/// What [`cmd::STATUS`] reports, for whichever [`ObjectClass`] the session opened.
///
/// The unit differs by class family. The slot-addressed classes (program, set list,
/// live, settings) count bytes: a program costs 141 = 121 body + 16 name + 4 CRC, and a
/// set list 38 = 18 + 16 + 4. The library classes (piano, sample) count storage blocks
/// of [`Partition::allocation_unit`] net bytes each, just under 256 KiB for pianos and
/// 128 KiB for samples on an Electro 5.
///
/// ⚠️ `free + used` is not the capacity. A delete moves its space into [`Self::dirty`],
/// so a report built from those two words shrinks with every delete. [`Self::total`]
/// sums all four storage words and stays constant, and [`Self::available`] is the
/// space a write can reach: `free` plus what the cleaning pass can reclaim from
/// `dirty`.
///
/// `dirty` and `spare` read `0` outside the library partitions.
///
/// Confirmed on hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub class: ObjectClass,
    pub count: u32,
    /// Space a write may use immediately, without a cleaning pass.
    pub free: u32,
    /// Space live objects occupy. Deleting lowers this and raises `dirty`.
    pub used: u32,
    /// Space held by deleted objects, reclaimable by [`cmd::WRITE_PREPARE`]. It survives
    /// a power cycle; `free`'s prepared state does not reliably survive one.
    pub dirty: u32,
    /// The fifth word: a small per-partition constant (1 and 2 observed) that has never
    /// been seen to change. Its meaning is unknown. It is counted in [`Self::total`]
    /// because the four storage words together sum to a constant.
    pub spare: u32,
}

impl Status {
    /// The partition's capacity in the class's unit, constant per class.
    pub fn total(&self) -> u64 {
        u64::from(self.free) + u64::from(self.used) + u64::from(self.dirty) + u64::from(self.spare)
    }

    /// Space a write can reach: what is free plus what cleaning can reclaim.
    ///
    /// A partition reporting `free` 0 with a large `dirty` pool is writable:
    /// [`crate::op::write`] reclaims the shortfall before it begins.
    pub fn available(&self) -> u64 {
        u64::from(self.free) + u64::from(self.dirty)
    }

    /// Bytes per item, when every item of this class costs the same.
    ///
    /// Only the slot-addressed classes have one: their `STATUS` unit is bytes and every
    /// item is one fixed-size record. The library classes count blocks of variable-size
    /// content, and an unknown class has no known unit, so both return `None`.
    pub fn bytes_per_item(&self) -> Option<u32> {
        if self.class.is_library() || matches!(self.class, ObjectClass::Unknown(_)) {
            return None;
        }
        if self.count == 0 || self.used == 0 || !self.used.is_multiple_of(self.count) {
            return None;
        }
        let per = self.used / self.count;
        // Only trust it if the class capacity is also a whole number of items;
        // otherwise the division is a coincidence.
        (per != 0 && self.total().is_multiple_of(u64::from(per))).then_some(per)
    }

    /// Total item slots, for classes whose items are fixed-size.
    ///
    /// On an Electro 5, programs report 400: 8 banks × 50 slots.
    pub fn slots(&self) -> Option<u32> {
        self.bytes_per_item()
            .and_then(|per| u32::try_from(self.total() / u64::from(per)).ok())
    }

    pub fn used_percent(&self) -> f32 {
        let total = self.total();
        if total == 0 {
            0.0
        } else {
            100.0 * self.used as f32 / total as f32
        }
    }

    /// Decode a [`cmd::STATUS`] response: `count, free, used, dirty, spare`.
    ///
    /// The five-word shape is what an Electro 5 answers. Confirmed on hardware. Only the
    /// first three words are required; a shorter reply decodes with the missing words as
    /// zero.
    pub fn decode(class: ObjectClass, msg: &Message) -> Result<Self> {
        let p = msg.response_payload("status")?;
        if p.len() < 12 {
            return Err(Error::Truncated {
                got: p.len(),
                need: 12,
            });
        }
        if !p.len().is_multiple_of(4) {
            return Err(Error::Truncated {
                got: p.len(),
                need: (p.len() / 4 + 1) * 4,
            });
        }
        let word = |i: usize| u32::from_be_bytes(p[i * 4..i * 4 + 4].try_into().unwrap());
        Ok(Self {
            class,
            count: word(0),
            free: word(1),
            used: word(2),
            dirty: if p.len() >= 16 { word(3) } else { 0 },
            spare: if p.len() >= 20 { word(4) } else { 0 },
        })
    }
}

/// A bank/slot address. Zero-indexed on the wire, and one-indexed in the UI and in
/// capture names: `move_prog_8-13_to_7-16` puts `7, 12, 6, 15` on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub bank: u32,
    pub slot: u32,
}

impl Location {
    /// From the one-indexed numbering used by the UI and capture names.
    ///
    /// Panics if either number is zero.
    pub fn from_user(bank: u32, slot: u32) -> Self {
        assert!(
            bank >= 1 && slot >= 1,
            "from_user takes the panel's one-indexed numbering; got {bank}:{slot}"
        );
        Self {
            bank: bank - 1,
            slot: slot - 1,
        }
    }

    /// The one-indexed bank number shown by the instrument.
    pub fn user_bank(self) -> u64 {
        u64::from(self.bank) + 1
    }

    /// The one-indexed slot number shown by the instrument.
    pub fn user_slot(self) -> u64 {
        u64::from(self.slot) + 1
    }

    /// The address as the wire spells it: bank, then slot, each a big-endian `u32`.
    pub fn to_bytes(self) -> [u8; 8] {
        let mut out = [0; 8];
        out[..4].copy_from_slice(&self.bank.to_be_bytes());
        out[4..].copy_from_slice(&self.slot.to_be_bytes());
        out
    }

    pub fn write_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_bytes());
    }

    /// The address spelled at `at` in `buf`, as [`Self::to_bytes`] writes it.
    pub(crate) fn read(buf: &[u8], at: usize) -> Result<Self> {
        Ok(Self {
            bank: read_u32(buf, at)?,
            slot: read_u32(buf, at + 4)?,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_slot_is_given_only_a_name_it_stays_listed_under() {
        let program = |name| ObjectClass::Program.slot_name(name);
        for kept in [
            "J Bach",
            "J-Bach",
            "-ab",
            "ab-",
            "a  b",
            " ab",
            "ABCDEFGHIJKLMNOP",
        ] {
            assert_eq!(program(kept).as_deref(), Some(kept));
        }
        for (typed, given) in [
            ("J.Bach", "J-Bach"),
            ("J. Bach", "J Bach"),
            ("J .Bach", "J Bach"),
            ("a . b", "a b"),
            (".Bach", "Bach"),
            ("Bach.", "Bach"),
            ("J..Bach", "J-Bach"),
            ("Bass 2.0", "Bass 2-0"),
            ("Mix_v2", "Mix-v2"),
            ("Grand (2)", "Grand 2"),
            ("Caf\u{e9} Organ", "Caf Organ"),
            ("ABCDEFGHIJKLMNOPQ", "ABCDEFGHIJKLMNOP"),
            ("ABCDEFGHIJKLMNO P", "ABCDEFGHIJKLMNO"),
            ("ABCDEFGHIJKLMNO.PQ", "ABCDEFGHIJKLMNO-"),
        ] {
            assert_eq!(program(typed).as_deref(), Some(given), "{typed:?}");
            assert_eq!(program(given).as_deref(), Some(given), "{given:?} again");
        }
        for nothing in ["", "  ", "...", "\u{e9}", " . "] {
            assert_eq!(program(nothing), None, "{nothing:?}");
        }
        assert_eq!(
            ObjectClass::SetList.slot_name("a_b").as_deref(),
            Some("a-b")
        );
        let sample = ObjectClass::Sample.slot_name("Strings_Slow Attack 2.0");
        assert_eq!(sample.as_deref(), Some("Strings_Slow Attack 2.0"));
    }

    #[test]
    fn a_library_is_the_class_of_the_same_storage() {
        use super::ObjectClass;
        use drawbar_format::accept::Slot;
        use drawbar_format::fields::Library;
        for library in [
            Library::Piano,
            Library::Sample,
            Library::Program,
            Library::SetList,
        ] {
            let class = ObjectClass::from(library);
            assert_eq!(class.storage(), Some(Slot::from(library)), "{library:?}");
        }
        assert_eq!(
            ObjectClass::Unknown(9).storage(),
            None,
            "no table row can be about a class this crate does not name"
        );
    }

    use super::*;

    #[test]
    fn settings_alone_does_not_load_live() {
        assert!(!ObjectClass::Settings.loads_live());
        for class in ObjectClass::NAMED
            .into_iter()
            .filter(|class| *class != ObjectClass::Settings)
            .chain([ObjectClass::Unknown(9)])
        {
            assert!(class.loads_live(), "{class:?}");
        }
    }

    fn partitions(names: &[&str]) -> Vec<Partition> {
        (0..)
            .zip(names)
            .map(|(index, name)| Partition {
                index,
                name: name.to_string(),
                native: name.contains("(Native)"),
                fields: vec![0; PARTITION_FIELDS],
            })
            .collect()
    }

    /// The Electro 5's partition names in table order, as `device/geometry.script`
    /// records them.
    const ELECTRO5: [&str; 8] = [
        "Piano (Native)",
        "Piano",
        "Samp Lib (Native)",
        "Samp Lib",
        "Program",
        "Set List",
        "Live",
        "Settings",
    ];

    fn electro5() -> Classes {
        Classes::of(&partitions(&ELECTRO5))
    }

    #[test]
    fn the_electro_5_table_holds_each_class_at_its_recorded_position() {
        let classes = electro5();
        let held: Vec<ObjectClass> = (0..8).map(|index| classes.at(index)).collect();
        assert_eq!(
            held,
            [
                ObjectClass::Unknown(0),
                ObjectClass::Piano,
                ObjectClass::Unknown(2),
                ObjectClass::Sample,
                ObjectClass::Program,
                ObjectClass::SetList,
                ObjectClass::Live,
                ObjectClass::Settings,
            ]
        );
        for (index, class) in (0..).zip(held) {
            assert_eq!(classes.index(class), Some(index), "{}", class.label());
        }
    }

    /// Synthetic: the Electro 5's names in another order, with a partition no class has.
    #[test]
    fn a_class_is_found_by_its_partitions_name_wherever_it_sits() {
        let classes = Classes::of(&partitions(&[
            "Piano (Native)",
            "Piano",
            "Synth",
            "Samp Lib (Native)",
            "Samp Lib",
            "Program",
            "Settings",
        ]));
        assert_eq!(classes.index(ObjectClass::Program), Some(5));
        assert_eq!(classes.index(ObjectClass::Sample), Some(4));
        assert_eq!(
            classes.at(2),
            ObjectClass::Unknown(2),
            "a name no class has"
        );
        assert_eq!(
            classes.at(3),
            ObjectClass::Unknown(3),
            "a (Native) partition"
        );
        assert_eq!(classes.index(ObjectClass::SetList), None);
        assert_eq!(classes.index(ObjectClass::Live), None);
    }

    #[test]
    fn a_name_two_partitions_share_resolves_to_neither() {
        let classes = Classes::of(&partitions(&["Program", "Piano", "Program"]));
        assert_eq!(classes.at(0), ObjectClass::Unknown(0));
        assert_eq!(classes.at(2), ObjectClass::Unknown(2));
        assert_eq!(classes.index(ObjectClass::Program), None);
        assert_eq!(classes.index(ObjectClass::Piano), Some(1));
    }

    #[test]
    fn a_partition_addressed_by_number_is_the_class_its_name_gives() {
        let classes = electro5();
        assert_eq!(classes.resolve(ObjectClass::Unknown(6)), ObjectClass::Live);
        assert_eq!(
            classes.resolve(ObjectClass::Unknown(7)),
            ObjectClass::Settings
        );
        assert_eq!(
            classes.resolve(ObjectClass::Unknown(2)),
            ObjectClass::Unknown(2)
        );
        assert_eq!(classes.resolve(ObjectClass::Program), ObjectClass::Program);
    }

    #[test]
    fn an_unknown_class_addresses_its_own_position() {
        let classes = electro5();
        assert_eq!(classes.index(ObjectClass::Unknown(2)), Some(2));
        assert_eq!(classes.at(12), ObjectClass::Unknown(12));
        assert_eq!(Classes::default().index(ObjectClass::Unknown(4)), Some(4));
        assert_eq!(Classes::default().index(ObjectClass::Program), None);
    }

    /// The request in the middle exchange of `move_prog_8-13_to_7-16`, as captured.
    const MOVE: &str = "000000220000000c0000000a00000018000000070000000c000000060000000f4a55";
    /// Its response: command +1, status word inserted, arguments echoed.
    const MOVE_RESP: &str =
        "000000260000000c0000000a0000001900000000000000070000000c000000060000000f7197";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// A response frame carrying `payload` behind a success status, so a decoder can be
    /// given bytes no device would send.
    fn response(command: u32, payload: &[u8]) -> Message {
        let mut args = 0u32.to_be_bytes().to_vec();
        args.extend_from_slice(payload);
        let bytes = Message::new(Service::Program, 10, command + 1, args).encode();
        Message::decode_response(&bytes).expect("a well-formed response frame")
    }

    /// A `[u32 length][bytes]` record, as every name on the wire is written.
    fn length_prefixed(len: u32, bytes: &[u8]) -> Vec<u8> {
        let mut out = len.to_be_bytes().to_vec();
        out.extend_from_slice(bytes);
        out
    }

    #[test]
    fn decodes_a_real_move() {
        let m = Message::decode(&hex(MOVE)).unwrap();
        assert_eq!(m.service, Service::Program);
        assert_eq!(m.subsystem, 10);
        assert_eq!(m.command, cmd::MOVE);
        assert!(!m.is_response());

        // 8-13 -> 7-16, zero-indexed on the wire.
        let mut want = Vec::new();
        Location::from_user(8, 13).write_to(&mut want);
        Location::from_user(7, 16).write_to(&mut want);
        assert_eq!(m.payload(), want.as_slice());
    }

    #[test]
    fn response_is_request_plus_one_plus_status() {
        let req = Message::decode(&hex(MOVE)).unwrap();
        let resp = Message::decode_response(&hex(MOVE_RESP)).unwrap();

        assert_eq!(resp.command, req.command + 1);
        assert!(resp.is_response());
        assert_eq!(resp.status(), Some(0));
        // Once the status word is stripped, the arguments are identical.
        assert_eq!(resp.payload(), req.payload());
        assert_eq!(hex(MOVE_RESP).len() - hex(MOVE).len(), 4);
    }

    /// `SELECT` is `0x2f` -> `0x30`, an odd request with an even response. Both frames
    /// are captured, from `select_setlist_1-2` (set lists) and `open_on_device_2-12`
    /// (programs).
    #[test]
    fn direction_is_not_inferable_from_command_parity() {
        // Request: cmd 0x2f, args (0, 1), shown on the panel as set list 1:2.
        let req =
            Message::decode(&hex("0000001a0000000c0000000a0000002f00000000000000017f71")).unwrap();
        assert_eq!(req.command, 0x2f);
        assert!(req.command & 1 == 1, "the request is odd-numbered");
        assert!(
            !req.is_response(),
            "an odd command must still decode as a request"
        );
        assert_eq!(req.status(), None);
        // No request bytes are taken as a status word.
        assert_eq!(req.payload().len(), 8);

        // Response: cmd 0x30 (even), status 0, then the echoed args.
        let resp = Message::decode_response(&hex(
            "0000001e0000000c0000000a0000003000000000000000000000000112c4",
        ))
        .unwrap();
        assert_eq!(resp.command, req.command + 1);
        assert!(
            resp.command & 1 == 0,
            "the response to 0x2f is even-numbered"
        );
        assert!(resp.is_response());
        assert_eq!(
            resp.status(),
            Some(0),
            "the status is readable on an even command"
        );
        assert_eq!(
            resp.payload(),
            req.payload(),
            "args line up once status is stripped"
        );
    }

    #[test]
    fn round_trips_byte_exact() {
        for raw in [MOVE, MOVE_RESP] {
            let bytes = hex(raw);
            assert_eq!(Message::decode(&bytes).unwrap().encode(), bytes);
        }
    }

    #[test]
    fn rejects_a_corrupted_crc() {
        let mut bytes = hex(MOVE);
        *bytes.last_mut().unwrap() ^= 0xFF;
        assert!(matches!(Message::decode(&bytes), Err(Error::BadCrc { .. })));
    }

    #[test]
    fn a_response_without_a_status_word_is_truncated() {
        let bytes = Message::new(Service::Program, 10, cmd::STATUS + 1, Vec::new()).encode();
        assert!(matches!(
            Message::decode_response(&bytes),
            Err(Error::Truncated { need: 22, .. })
        ));
    }

    #[test]
    fn changed_is_a_statusless_notification() {
        let bytes = Message::new(Service::Program, 10, cmd::CHANGED, vec![1, 2, 3, 4]).encode();
        let message = Message::decode_response(&bytes).unwrap();
        assert_eq!(message.status(), None);
        assert_eq!(message.payload(), [1, 2, 3, 4]);
    }

    #[test]
    fn crc_matches_known_messages() {
        // The UI hello and the session open and close, as captured.
        for raw in [
            "0000001200000006000000010000000006a1",
            "000000160000000c0000000a0000000400000004a218",
            "000000120000000c0000000a000000066500",
        ] {
            assert!(Message::decode(&hex(raw)).is_ok(), "{raw}");
        }
    }

    /// The progress messages encode to the bytes Nord Sound Manager sent: the
    /// "Deleting..." label from `delete_prog_bank7_loc50` and the 100% bar from the
    /// program read.
    #[test]
    fn ui_label_and_percent_match_the_wire() {
        assert_eq!(
            super::ui::label("Deleting...").unwrap().encode(),
            hex("000000240000000600000001000000060000000000000b44656c6574696e672e2e2e7394"),
        );
        assert_eq!(
            super::ui::percent(100).encode(),
            hex("0000001600000006000000010000000700010064927b"),
        );
    }

    /// Object info uses its declared name length and treats `0xffffffff` as no checksum.
    #[test]
    fn object_info_decodes_every_format() {
        let cases: &[(&str, &str, u32, Option<u32>, &str)] = &[
            ("000000450000000c0000000a0000001f00000000000000050000000c000000796e65357000000004ffffffffffffffff00000003666f6f000000000000000021ab3d01a1ee",
             "ne5p", 4, Some(0x21ab_3d01), "foo"),
            ("000000460000000c0000000a0000001f000000000000000000000007000000126e65357400000001ffffffffffffffff00000004746573740000000000000000dce9a145bf84",
             "ne5t", 1, Some(0xdce9_a145), "test"),
            ("0000005c0000000c0000000a0000001f0000000000000000000000000c7db5446e706e6f0000021c5e98c95affffffff0000001a526f79616c204772616e64203344205961533620584c20352e340000000500000000ffffffffc30b",
             "npno", 540, None, "Royal Grand 3D YaS6 XL 5.4"),
            ("000000610000000c0000000a0000001f0000000000000000000000000011da986e736d70000000c8554100ec000800000000001f41636f7573746963205069616e6f20335f5f4b6f7267206d6f6e6f20322e300000000000000000ffffffff366f",
             "nsmp", 200, None, "Acoustic Piano 3__Korg mono 2.0"),
            ("000000780000000c0000000a0000001f00000000000000000000004b002700f66e736d70000000c8554777330009000200000036332056696f6c696e7320534d5f4368616d6265726c696e5f4d4d6173746572206d6f6e6f20736d616c6c2076657273696f6e20322e300000000000000000ffffffff062d",
             "nsmp", 200, None, "3 Violins SM_Chamberlin_MMaster mono small version 2.0"),
        ];
        for (raw, format, version, crc32, name) in cases {
            let info = ProgramInfo::decode(&Message::decode_response(&hex(raw)).unwrap()).unwrap();
            assert_eq!(&info.format, format);
            assert_eq!(info.version, *version, "{format}");
            assert_eq!(info.crc32, *crc32, "{format}");
            assert_eq!(&info.name, name);
        }
    }

    /// A piano's info carries the time it was last changed, and a program's carries none.
    /// 0x5e98c95a is 2020-04-16 21:08:42 UTC, the time an NSM bundle of the same piano
    /// stamps on it in local time.
    #[test]
    fn object_info_gives_a_library_its_modified_time() {
        let decode = |raw| ProgramInfo::decode(&Message::decode_response(&hex(raw)).unwrap());
        let piano = decode("0000005c0000000c0000000a0000001f0000000000000000000000000c7db5446e706e6f0000021c5e98c95affffffff0000001a526f79616c204772616e64203344205961533620584c20352e340000000500000000ffffffffc30b");
        assert_eq!(piano.unwrap().modified, Some(0x5e98_c95a));
        let program = decode("000000450000000c0000000a0000001f00000000000000050000000c000000796e65357000000004ffffffffffffffff00000003666f6f000000000000000021ab3d01a1ee");
        assert_eq!(program.unwrap().modified, None);
    }

    /// An `INFO` payload: bank, slot, body length, tag, version, modified, aux, the
    /// length-prefixed name, two words, and the body's CRC-32.
    fn info_payload(tag: &[u8; 4], modified: u32, aux: u32, name: &str) -> Vec<u8> {
        let words = |words: &[u32]| words.iter().flat_map(|w| w.to_be_bytes()).collect();
        let mut p: Vec<u8> = words(&[6, 9, 336]);
        p.extend_from_slice(tag);
        p.extend_from_slice(&words(&[4, modified, aux]));
        p.extend_from_slice(&length_prefixed(name.len() as u32, name.as_bytes()));
        p.extend_from_slice(&words(&[0, 0, 0x21ab_3d01]));
        p
    }

    #[test]
    fn object_info_reports_the_aux_word() {
        let aux = |tag, aux| {
            let reply = response(cmd::INFO, &info_payload(tag, 0x6a89_f433, aux, "Tine Mk"));
            ProgramInfo::decode(&reply).unwrap().aux
        };
        assert_eq!(aux(b"ne5p", u32::MAX), u32::MAX);
        assert_eq!(aux(b"ne5p", 0x2a), 0x2a);
        assert_eq!(aux(b"nsmp", 0x000c_0001), 0x000c_0001);
    }

    #[test]
    fn object_info_decodes_the_fields_around_the_aux_word() {
        let reply = response(
            cmd::INFO,
            &info_payload(b"ne5p", 0x6a89_f433, 0x2a, "Tine Mk"),
        );
        let info = ProgramInfo::decode(&reply).unwrap();
        assert_eq!(info.location, Location { bank: 6, slot: 9 });
        assert_eq!((info.body_len, info.version), (336, 4));
        assert_eq!(info.modified, Some(0x6a89_f433));
        assert_eq!(info.name, "Tine Mk");
        assert_eq!(info.crc32, Some(0x21ab_3d01));
    }

    #[test]
    fn object_info_reads_a_modified_time_of_zero_or_all_ones_as_none() {
        for none in [0, u32::MAX] {
            let reply = response(cmd::INFO, &info_payload(b"ne5p", none, 0x2a, "Tine Mk"));
            assert_eq!(ProgramInfo::decode(&reply).unwrap().modified, None);
        }
    }

    /// `256 as u8` is 0, so a truncated length would claim an empty string and carry
    /// 256 bytes of payload.
    #[test]
    fn over_long_labels_are_refused_not_truncated() {
        assert!(super::ui::label(&"x".repeat(super::ui::MAX_LABEL_LEN)).is_ok());
        assert!(super::ui::label(&"x".repeat(super::ui::MAX_LABEL_LEN + 1)).is_err());
    }

    #[test]
    fn percent_clamps_to_100() {
        assert_eq!(
            super::ui::percent(101).encode(),
            super::ui::percent(100).encode()
        );
        assert_eq!(
            super::ui::percent(u16::MAX).encode(),
            super::ui::percent(100).encode()
        );
    }

    /// A message decoded as a request keeps the status word in its payload, which would
    /// shift every offset by four bytes.
    #[test]
    fn dependencies_require_a_response() {
        let raw = hex(
            "000000820000000c0000000a0000002900000000000000060000000200000002000000000000000001d303b5f20000001a526f79616c204772616e64203344205961533620584c20352e3400000000ffffffffffffffff010000000000000003f2f5cadc0000000c6166726963615f73706c697400000000ffffffffffffffffc791",
        );
        assert!(Dependency::decode_all(&Message::decode(&raw).unwrap(), &electro5()).is_err());
        assert!(
            Dependency::decode_all(&Message::decode_response(&raw).unwrap(), &electro5()).is_ok()
        );
    }

    /// The dependency list read back after a captured duplicate: a piano and a sample,
    /// each with the content id that also appears in its file header.
    #[test]
    fn decodes_real_dependencies() {
        let resp = Message::decode_response(&hex(
            "000000820000000c0000000a0000002900000000000000060000000200000002000000000000000001d303b5f20000001a526f79616c204772616e64203344205961533620584c20352e3400000000ffffffffffffffff010000000000000003f2f5cadc0000000c6166726963615f73706c697400000000ffffffffffffffffc791",
        ))
        .unwrap();
        let deps = Dependency::decode_all(&resp, &electro5()).unwrap();
        assert_eq!(deps.len(), 2);

        assert_eq!(deps[0].class, ObjectClass::Piano);
        assert_eq!(deps[0].id, 0xd303_b5f2);
        assert_eq!(deps[0].name, "Royal Grand 3D YaS6 XL 5.4");
        assert_eq!(deps[0].location, None);

        assert_eq!(deps[1].class, ObjectClass::Sample);
        assert_eq!(deps[1].id, 0xf2f5_cadc);
        assert_eq!(deps[1].name, "africa_split");
        assert_eq!(deps[1].location, None);

        // The piano row reads flag 0: reported, but its section is not routed.
        assert!(!deps[0].is_required());
        assert!(deps[1].is_required());
    }

    /// A routed section with nothing assigned passes a flag check.
    #[test]
    fn a_live_row_addressing_nothing_is_not_required() {
        let d = Dependency {
            flag: 1,
            class: ObjectClass::Piano,
            id: 0,
            name: String::new(),
            location: None,
        };
        assert!(!d.is_required());
    }

    /// A set list's dependencies are programs: slot-addressed, with [`Dependency::id`]
    /// always `0` and the address in the location words. Confirmed on hardware. A real
    /// set list read back four such rows, all live. A filter on `id` alone would treat
    /// each as routed with nothing assigned.
    ///
    /// The frame is built to the confirmed shape, not captured: echoed bank and slot,
    /// count, then four 29-byte rows with id 0, an empty name, and a location.
    #[test]
    fn set_list_dependencies_are_required_by_location_not_id() {
        let mut args = Vec::new();
        // Status, then the echoed set-list address (panel 1:43, 0-indexed on the
        // wire) and row count.
        for w in [0u32, 0, 42, 4] {
            args.extend_from_slice(&w.to_be_bytes());
        }
        // Slots A–D held panel 1:7, 1:3, 1:39, 1:41.
        for slot in [6u32, 2, 38, 40] {
            // flag (live), reserved, class (program), id, name_len, has_location, bank, slot.
            args.push(1);
            for w in [0u32, 4, 0, 0, 1, 0, slot] {
                args.extend_from_slice(&w.to_be_bytes());
            }
        }
        assert_eq!(args.len() - 4, 128);

        let raw = Message::new(Service::Program, 10, cmd::DEPENDENCIES + 1, args).encode();
        let deps =
            Dependency::decode_all(&Message::decode_response(&raw).unwrap(), &electro5()).unwrap();

        assert_eq!(deps.len(), 4);
        let slots: Vec<u32> = deps.iter().map(|d| d.location.unwrap().slot).collect();
        assert_eq!(slots, [6, 2, 38, 40]);
        for d in &deps {
            assert_eq!(d.class, ObjectClass::Program);
            assert_eq!(d.id, 0);
            assert!(d.name.is_empty());
            assert!(d.is_required(), "a slot-addressed dependency is required");
        }
    }

    /// Every count, length, and record in a partition table comes from the device, and a
    /// reply that overruns its payload must report how far past the end it reached.
    #[test]
    fn a_partition_table_overrunning_its_payload_is_truncated() {
        let record = [length_prefixed(3, b"abc"), vec![0; PARTITION_FIELDS]].concat();

        let mut claims_two = vec![2u8];
        claims_two.extend_from_slice(&record);
        assert!(
            matches!(
                Partition::decode_all(&response(cmd::PARTITIONS, &claims_two)),
                Err(Error::Truncated { got: 37, need: 41 })
            ),
            "a count larger than the payload holds"
        );

        let mut long_name = vec![1u8];
        long_name.extend_from_slice(&length_prefixed(16, b"ab"));
        assert!(
            matches!(
                Partition::decode_all(&response(cmd::PARTITIONS, &long_name)),
                Err(Error::Truncated { got: 7, need: 21 })
            ),
            "a name length past the end of the payload"
        );

        let mut short_fields = vec![1u8];
        short_fields.extend_from_slice(&length_prefixed(3, b"abc"));
        short_fields.extend_from_slice(&[0; 10]);
        assert!(
            matches!(
                Partition::decode_all(&response(cmd::PARTITIONS, &short_fields)),
                Err(Error::Truncated { got: 18, need: 37 })
            ),
            "a record cut inside its trailing fields"
        );
    }

    /// The bank table bounds every walk, so a short one must fail instead of reporting
    /// fewer banks than the device has.
    #[test]
    fn a_bank_table_overrunning_its_payload_is_truncated() {
        let echo = 4u32.to_be_bytes();
        let record = [length_prefixed(3, b"abc"), 50u32.to_be_bytes().to_vec()].concat();

        let claims_two = [&echo[..], &[2u8][..], &record[..]].concat();
        assert!(
            matches!(
                Bank::decode_all(&response(cmd::BANKS, &claims_two)),
                Err(Error::Truncated { got: 16, need: 20 })
            ),
            "a count larger than the payload holds"
        );

        let long_name = [&echo[..], &[1u8][..], &length_prefixed(32, b"ab")[..]].concat();
        assert!(
            matches!(
                Bank::decode_all(&response(cmd::BANKS, &long_name)),
                Err(Error::Truncated { got: 11, need: 41 })
            ),
            "a name length past the end of the payload"
        );

        let short_capacity = [
            &echo[..],
            &[1u8][..],
            &length_prefixed(3, b"abc")[..],
            &[0, 0][..],
        ]
        .concat();
        assert!(
            matches!(
                Bank::decode_all(&response(cmd::BANKS, &short_capacity)),
                Err(Error::Truncated { got: 14, need: 16 })
            ),
            "a record cut inside its slot count"
        );
    }

    /// A dependency list decides what a bundle walk collects, so a row that overruns its
    /// payload must fail instead of shortening the list.
    #[test]
    fn a_dependency_list_overrunning_its_payload_is_truncated() {
        // Echoed bank and slot, then the row count.
        let header = |count: u32| [0u32.to_be_bytes(), 0u32.to_be_bytes(), count.to_be_bytes()];
        // flag, reserved, class, id, name_len, has_location, bank, slot, with no padding.
        let row = |name_len: u32| {
            let mut row = vec![1u8];
            for word in [0u32, 4, 0, name_len, 0, 0, 0] {
                row.extend_from_slice(&word.to_be_bytes());
            }
            row
        };

        assert!(
            matches!(
                Dependency::decode_all(&response(cmd::DEPENDENCIES, &[0; 11]), &electro5()),
                Err(Error::Truncated { got: 11, need: 12 })
            ),
            "a reply too short to carry its own count"
        );

        let claims_two = [&header(2).concat()[..], &row(0)[..]].concat();
        assert!(
            matches!(
                Dependency::decode_all(&response(cmd::DEPENDENCIES, &claims_two), &electro5()),
                Err(Error::Truncated { got: 41, need: 58 })
            ),
            "a count larger than the payload holds"
        );

        let long_name = [&header(1).concat()[..], &row(256)[..17]].concat();
        assert!(
            matches!(
                Dependency::decode_all(&response(cmd::DEPENDENCIES, &long_name), &electro5()),
                Err(Error::Truncated { got: 29, need: 285 })
            ),
            "a name length past the end of the payload"
        );

        let cut_location = [&header(1).concat()[..], &row(0)[..21]].concat();
        assert!(
            matches!(
                Dependency::decode_all(&response(cmd::DEPENDENCIES, &cut_location), &electro5()),
                Err(Error::Truncated { got: 33, need: 41 })
            ),
            "a row cut inside its trailing location words"
        );
    }

    /// Object info is read before every transfer, so a reply that stops short of its
    /// name must fail instead of decoding a shorter one.
    #[test]
    fn object_info_shorter_than_its_fields_is_truncated() {
        assert!(
            matches!(
                ProgramInfo::decode(&response(cmd::INFO, &[0; 31])),
                Err(Error::Truncated { got: 31, need: 32 })
            ),
            "a reply stopping inside the fixed fields"
        );

        let mut claims_a_name = vec![0u8; ProgramInfo::NAME_LEN_AT];
        claims_a_name.extend_from_slice(&5u32.to_be_bytes());
        assert!(
            matches!(
                ProgramInfo::decode(&response(cmd::INFO, &claims_a_name)),
                Err(Error::Truncated { got: 32, need: 37 })
            ),
            "a name length past the end of the payload"
        );
    }

    /// The frame's own length word and the bytes that arrived must agree, or the reader
    /// is looking at part of one message and the start of another.
    #[test]
    fn a_frame_that_contradicts_its_length_word_is_refused() {
        let mut bytes = hex(MOVE);
        let declared = bytes.len() + 4;
        bytes[..4].copy_from_slice(&(declared as u32).to_be_bytes());
        assert!(
            matches!(
                Message::decode(&bytes),
                Err(Error::LengthMismatch {
                    declared: 38,
                    actual: 34
                })
            ),
            "a length word longer than the frame"
        );

        assert!(
            matches!(
                Message::decode(&[0; 17]),
                Err(Error::Truncated { got: 17, need: 18 })
            ),
            "a frame with no room for a header and a CRC"
        );
    }
}
