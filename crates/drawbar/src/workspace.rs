//! This computer: the assets held in memory, and the ways bytes get in and out of them.
//! [`crate::browser`] draws the list.
//!
//! A file that does not parse still gets a row, with its error shown and its raw body
//! exportable.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use drawbar_format::accept::{self, Slot};
use drawbar_format::cbin::{Cbin, Generation, Header};
use drawbar_format::formats::nsmp::{self, codec::Layout};
use drawbar_format::formats::{ne5, ne7, ns2, ns3, ns4, nsmpproj};
use drawbar_format::{Entity, Live, OrganPreset, PianoPreset, Program, Settings, Synth};
use drawbar_usb::{Location, ObjectClass};
use eframe::egui;

use crate::document::wav::Take;
use crate::link::{self, Keyboard, Link, Print};
use crate::log::Log;
use crate::newproject::{Draft, Making};
use crate::ondisk::{self, OnDisk};
use crate::queue::Queue;
use crate::rewrite::{Edit, Rewrite};
use crate::store::{names, CopyOf, LibPath, Outside};
use crate::summary::{Naming, Plays, Summary, Verdict};
use crate::work;

/// Where an entity came from.
#[derive(Clone)]
pub enum Origin {
    File(String),
    Device {
        class: ObjectClass,
        at: Location,
    },
    Fresh,
    /// The occupant of a slot that a failed write could not put back.
    Rescued {
        at: Location,
    },
}

impl Origin {
    pub fn label(&self) -> String {
        match self {
            Origin::File(name) => format!("Opened from {name}"),
            Origin::Device { class, at } => {
                format!("Copied from {}", crate::strings::place(*class, *at))
            }
            Origin::Fresh => "New, not saved anywhere yet".into(),
            Origin::Rescued { at } => format!("Rescued from {}", crate::strings::shown(*at)),
        }
    }

    /// The slot this came off, for the tab header's link back to it.
    pub fn slot(&self) -> Option<(ObjectClass, Location)> {
        match self {
            Origin::Device { class, at } => Some((*class, *at)),
            _ => None,
        }
    }
}

/// Whether re-encoding a decode reproduced the bytes it came from.
#[derive(Clone)]
pub enum VerifyState {
    Ok,
    /// A file left on disk whose stored checksum matches its body. A file that large is
    /// checked by its checksum, never re-encoded.
    Checked,
    /// A file left on disk whose checksum is still being checked.
    Checking,
    /// A file left on disk whose checksum nothing has needed yet: it is checked once the
    /// asset is opened or sent.
    Unchecked,
    /// Offset of the first byte that came back different.
    Differs {
        at: usize,
    },
    /// Re-encoding refused.
    Failed(String),
    /// Nothing to check, and why.
    NotApplicable(&'static str),
    /// A file from the library not decoded yet, or not read yet. It is read once
    /// something needs it, and decoded off the frame, or at once by
    /// [`Workspace::read_now`] for whatever acts on it.
    Reading,
    /// A file from the library that could not be read, and why.
    NotRead(String),
    /// A file from the library not read this session, whose
    /// [`Summary`] says what a read of it found before. It is
    /// read once something needs its bytes.
    Remembered(Verdict),
}

impl VerifyState {
    pub fn badge(&self) -> &'static str {
        match self {
            VerifyState::Ok | VerifyState::Checked => "ok",
            VerifyState::Checking => "checking…",
            VerifyState::Unchecked => "not checked",
            VerifyState::Reading => "reading…",
            VerifyState::Differs { .. } => "differs",
            VerifyState::Failed(_) => "failed",
            VerifyState::NotRead(_) => "not read",
            VerifyState::NotApplicable(_) => "n/a",
            VerifyState::Remembered(verdict) => match verdict {
                Verdict::Ok | Verdict::Checked => "ok",
                Verdict::Differs { .. } => "differs",
                Verdict::Failed => "failed",
                Verdict::NotApplicable => "n/a",
            },
        }
    }

    pub fn detail(&self) -> String {
        match self {
            VerifyState::Ok => "re-encoded byte-for-byte".into(),
            VerifyState::Checked => "its stored checksum matches its body".into(),
            VerifyState::Checking => "its checksum is being checked".into(),
            VerifyState::Unchecked => "its checksum is checked once it is opened or sent".into(),
            VerifyState::Reading => "it is still being read".into(),
            VerifyState::Differs { at } => format!("first difference at byte {at:#06x}"),
            VerifyState::Failed(why) | VerifyState::NotRead(why) => why.clone(),
            VerifyState::NotApplicable(why) => (*why).to_string(),
            VerifyState::Remembered(Verdict::Differs { at }) => {
                format!("first difference at byte {at:#06x} when it was last read")
            }
            VerifyState::Remembered(_) => "as it was when it was last read".into(),
        }
    }

    pub fn color(&self, visuals: &egui::Visuals) -> egui::Color32 {
        match self {
            VerifyState::Ok
            | VerifyState::Checked
            | VerifyState::Remembered(Verdict::Ok | Verdict::Checked) => crate::app::good(visuals),
            VerifyState::Differs { .. }
            | VerifyState::Failed(_)
            | VerifyState::NotRead(_)
            | VerifyState::Remembered(Verdict::Differs { .. } | Verdict::Failed) => {
                crate::app::bad(visuals)
            }
            VerifyState::Checking
            | VerifyState::Unchecked
            | VerifyState::Reading
            | VerifyState::NotApplicable(_)
            | VerifyState::Remembered(Verdict::NotApplicable) => visuals.weak_text_color(),
        }
    }

    /// What a row says about it, where it says anything.
    pub fn note(&self) -> Option<&'static str> {
        match self {
            VerifyState::Checking => Some("checking…"),
            VerifyState::Reading => Some("reading…"),
            VerifyState::Failed(_) | VerifyState::Remembered(Verdict::Failed) => {
                Some("failed verification")
            }
            VerifyState::NotRead(_) => Some("not read"),
            VerifyState::Ok
            | VerifyState::Checked
            | VerifyState::Unchecked
            | VerifyState::Differs { .. }
            | VerifyState::NotApplicable(_)
            | VerifyState::Remembered(_) => None,
        }
    }
}

/// The container facts, read once at ingest.
///
/// ⚠️ Reading them streams the whole file to check the checksum and hash its body, so
/// it happens at ingest and never per frame. A piano library is hundreds of megabytes.
#[derive(Clone)]
pub struct Container {
    pub header: Header,
    /// Where the body sits in the file, checked against the file's length when it was
    /// read. Read the body through this range, never through a declared length.
    pub body: std::ops::Range<usize>,
    pub checksum_ok: bool,
    /// `crc32:` or `crc16:`. The two generations store different checksums in different
    /// places.
    pub checksum_label: &'static str,
    pub checksum: String,
    /// The checksum a slot holding this body reports. See
    /// [`drawbar_format::cbin::Info::body_crc32`].
    pub body_crc32: u32,
}

impl Container {
    fn read(bytes: &[u8]) -> Option<Container> {
        let info = drawbar_format::cbin::inspect(&mut std::io::Cursor::new(bytes)).ok()?;
        let body = body_of(&info)?;
        Some(Container::of(info, body))
    }

    /// The facts of a file left on disk, from what a checksum pass over it found. A pass
    /// that read another header than the index did read another file.
    fn of_file(file: &OnDisk, sums: ondisk::Sums) -> Result<Container, String> {
        if sums.info.header != *file.index.header() {
            return Err("the file changed while it was read".to_string());
        }
        let body = body_of(&sums.info).ok_or("the body is larger than this machine can address")?;
        Ok(Container::of(sums.info, body))
    }

    fn of(info: drawbar_format::cbin::Info, body: std::ops::Range<usize>) -> Container {
        let (checksum_label, checksum) = match info.header.generation {
            Generation::V0 => ("crc16:", format!("{:#06x}", info.stored_checksum)),
            Generation::V1 => ("crc32:", format!("{:#010x}", info.stored_checksum)),
        };
        Container {
            header: info.header,
            body,
            checksum_ok: info.checksum_ok,
            checksum_label,
            checksum,
            body_crc32: info.body_crc32,
        }
    }

    pub fn tag(&self) -> String {
        String::from_utf8_lossy(&self.header.tag).into_owned()
    }

    /// The body's length in bytes.
    pub fn body_len(&self) -> u64 {
        self.body.len() as u64
    }

    /// What a slot holding this body reports. `None` for a body longer than a slot's
    /// length can say.
    pub fn print(&self) -> Option<Print> {
        let len = u32::try_from(self.body_len()).ok()?;
        Some(Print {
            crc: self.body_crc32,
            len,
        })
    }
}

/// A slot drawbar moved or renamed: the link at the first spot goes to the second, or off
/// the keyboard where there is none, under the name drawbar gave the slot where it renamed
/// it.
pub type Moved = (link::Spot, Option<link::Spot>, Option<String>);

/// What a slot holding the body of the container `bytes` reports. `None` for bytes that
/// are not one.
pub fn print_of(bytes: &[u8]) -> Option<Print> {
    Container::read(bytes)?.print()
}

/// Where the body sits in a file `inspect` read.
fn body_of(info: &drawbar_format::cbin::Info) -> Option<std::ops::Range<usize>> {
    let start = usize::try_from(info.header.generation.body_start()).ok()?;
    let end = start.checked_add(usize::try_from(info.body_len).ok()?)?;
    Some(start..end)
}

/// An asset's bytes, which its saved baseline shares while they are the same bytes. An
/// edit puts new bytes in place; nothing writes through a shared allocation.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Bytes(Arc<[u8]>);

impl Bytes {
    /// Whether these and `other` are one allocation, held once.
    pub fn shares(&self, other: &Bytes) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A hold on these that does not keep them.
    fn weak(&self) -> std::sync::Weak<[u8]> {
        Arc::downgrade(&self.0)
    }

    /// Whether these hold the audio of the bytes `weak` holds, while something still
    /// keeps them: the same format, and the same data chunk.
    fn sound_as(&self, weak: &std::sync::Weak<[u8]>) -> bool {
        let audio = |bytes: &[u8]| {
            let layout = drawbar_format::wav::layout(bytes).ok()?;
            Some((layout.format, layout.data))
        };
        let same = |held: &[u8]| match (audio(held), audio(&self.0)) {
            (Some((was, there)), Some((now, here))) => was == now && held[there] == self.0[here],
            _ => false,
        };
        std::ptr::addr_eq(weak.as_ptr(), Arc::as_ptr(&self.0))
            || weak.upgrade().is_some_and(|held| same(&held))
    }
}

impl std::ops::Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl From<Vec<u8>> for Bytes {
    fn from(bytes: Vec<u8>) -> Bytes {
        Bytes(bytes.into())
    }
}

impl PartialEq<[u8]> for Bytes {
    fn eq(&self, other: &[u8]) -> bool {
        *self.0 == *other
    }
}

impl PartialEq<&[u8]> for Bytes {
    fn eq(&self, other: &&[u8]) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<Vec<u8>> for Bytes {
    fn eq(&self, other: &Vec<u8>) -> bool {
        *self.0 == **other
    }
}

impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// What an asset was last saved as, and the stamp of those bytes.
///
/// ⚠️ The slot checksum is taken when the baseline moves and never per frame. Taking one
/// streams the whole body, and every listed row asks for it while the library is shown.
#[derive(Clone)]
pub struct Baseline {
    content: Content,
    stamp: u64,
}

/// What the library, or the slot, holds of an asset as it was last saved.
#[derive(Clone)]
pub enum Content {
    /// A file nothing has read this session, `len` bytes long, as its listing gave it.
    /// `failed` is why the last read of it failed.
    ///
    /// ⚠️ `slot` is what a slot holding it reports, as a former read or summary left it
    /// behind, which nothing vouches for any longer. It still matches the asset to a slot.
    Unread {
        len: u64,
        failed: Option<String>,
        slot: Option<Print>,
    },
    /// A file nothing has read this session, `len` bytes long, and what a read of it
    /// found before, which it draws as until something needs its bytes.
    Remembered { len: u64, summary: Box<Summary> },
    /// Held whole in memory.
    Resident { bytes: Bytes, facts: Facts },
    /// Left in its file and read by range, never held. `check` is how far the check of
    /// the file's stored checksum has got.
    Resting { file: Arc<OnDisk>, check: Check },
}

/// What is known of bytes held whole, each taken once.
#[derive(Clone, Copy, Default)]
pub struct Facts {
    /// CRC-32 over all the bytes, where it was taken as they arrived.
    whole_crc: Option<u32>,
    /// What a slot holding them reports, where it has been taken.
    ///
    /// ⚠️ `Baseline::read` takes it from the header at once. A baseline that is the
    /// asset's own bytes, still to be decoded, has none until `decoded()` takes it from
    /// the decode.
    slot: Option<Print>,
}

/// How far the check of a resting file's stored checksum has got.
#[derive(Clone)]
pub enum Check {
    /// Not asked for: nothing has needed the verdict, so the file has not been read
    /// through.
    Unchecked,
    /// Not answered yet. `reported` is the checksum a slot that a send of the file just
    /// landed in reports, which stands until the check answers.
    Checking { reported: Option<u32> },
    /// The stored checksum matches the body.
    Checked(Container),
    /// The check found the file unsound, or could not read it, and why.
    Failed(String),
}

impl Content {
    /// Bytes a store holds whole, not yet inspected.
    pub fn whole(bytes: Vec<u8>) -> Content {
        Content::Resident {
            bytes: bytes.into(),
            facts: Facts::default(),
        }
    }

    /// A listed file nothing has read, `len` bytes long.
    pub fn unread(len: u64) -> Content {
        Content::Unread {
            len,
            failed: None,
            slot: None,
        }
    }

    /// A file left on disk, its checksum not checked until something needs it.
    pub fn resting(file: Arc<OnDisk>) -> Content {
        Content::Resting {
            file,
            check: Check::Unchecked,
        }
    }

    /// What a listing knows of a file `len` bytes long that nothing has read, by what its
    /// name says it is ([`crate::browser::tagged`]). A WAV is what its name says, as if
    /// remembered: its row draws nothing from its bytes, and it matches no slot.
    fn listed(by_name: Option<(&'static str, crate::browser::Kind)>, len: u64) -> Content {
        match by_name {
            Some((_, crate::browser::Kind::Wav)) => Content::Remembered {
                len,
                summary: Box::new(Summary::wav()),
            },
            _ => Content::unread(len),
        }
    }

    /// What a listing found of a file `len` bytes long: the file left on disk where the
    /// store indexed it, its bytes where it read them, or nothing read. Given both, the
    /// file is taken and the bytes dropped.
    pub fn found(bytes: Option<Vec<u8>>, file: Option<Arc<OnDisk>>, len: u64) -> Content {
        match (file, bytes) {
            (Some(file), _) => Content::resting(file),
            (None, Some(bytes)) => Content::whole(bytes),
            (None, None) => Content::unread(len),
        }
    }
}

/// The bytes a baseline holds when it holds none in memory.
fn no_bytes() -> &'static Bytes {
    static NONE: std::sync::OnceLock<Bytes> = std::sync::OnceLock::new();
    NONE.get_or_init(Bytes::default)
}

impl Baseline {
    fn new(content: Content, stamp: u64) -> Baseline {
        Baseline { content, stamp }
    }

    /// The bytes, while they are held whole. Empty while a file holds them, or while
    /// nothing has read the file that does.
    pub fn bytes(&self) -> &Bytes {
        match &self.content {
            Content::Resident { bytes, .. } => bytes,
            Content::Unread { .. } | Content::Remembered { .. } | Content::Resting { .. } => {
                no_bytes()
            }
        }
    }

    /// The checksum a slot holding these bytes would report.
    ///
    /// `None` for bytes that are not a CBIN container, and for a file whose checksum has
    /// not been checked. See [`Container::body_crc32`].
    pub fn crc32(&self) -> Option<u32> {
        match &self.content {
            Content::Resting { check, .. } => match check {
                Check::Checking { reported } => *reported,
                Check::Checked(container) => Some(container.body_crc32),
                Check::Unchecked | Check::Failed(_) => None,
            },
            Content::Unread { .. } | Content::Remembered { .. } | Content::Resident { .. } => {
                self.print().map(|print| print.crc)
            }
        }
    }

    /// What a slot holding these bytes would report: [`Baseline::crc32`] and the body's
    /// length. `None` where either is unknown, as for a file whose check has not
    /// answered and that no send has reported a checksum for.
    pub fn print(&self) -> Option<Print> {
        match &self.content {
            Content::Unread { slot, .. } => *slot,
            Content::Remembered { summary, .. } => summary.slot,
            Content::Resident { facts, .. } => facts.slot,
            Content::Resting {
                check: Check::Checked(container),
                ..
            } => container.print(),
            Content::Resting {
                file,
                check: Check::Checking {
                    reported: Some(crc),
                },
            } => {
                let len = file.index.header().generation.body_len(file.len)?;
                Some(Print {
                    crc: *crc,
                    len: u32::try_from(len).ok()?,
                })
            }
            Content::Resting { .. } => None,
        }
    }

    /// The [`LocalEntity::stamp`] of these bytes: the asset's current stamp while it
    /// still holds them, and a separate stamp once it does not.
    /// [`LocalEntity::is_unsaved`] compares these.
    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    /// The file that holds these bytes, read by range and never held.
    pub fn file(&self) -> Option<&Arc<OnDisk>> {
        match &self.content {
            Content::Resting { file, .. } => Some(file),
            Content::Unread { .. } | Content::Remembered { .. } | Content::Resident { .. } => None,
        }
    }

    /// The baseline of bytes not yet inspected, stamped with `stamp`.
    pub(crate) fn read(bytes: Bytes, stamp: u64) -> Baseline {
        let facts = Facts {
            whole_crc: Some(drawbar_format::crc::crc32(&bytes)),
            slot: Container::read(&bytes).and_then(|held| held.print()),
        };
        Baseline::new(Content::Resident { bytes, facts }, stamp)
    }

    fn on_disk(file: Arc<OnDisk>, stamp: u64) -> Baseline {
        Baseline::new(Content::resting(file), stamp)
    }

    /// CRC-32 over the whole of these bytes, where something has taken it: the file's,
    /// for a baseline resting in it, once its check has read it.
    pub fn whole_crc(&self) -> Option<u32> {
        match &self.content {
            Content::Resting { file, .. } => file.known_crc(),
            Content::Resident { facts, .. } => facts.whole_crc,
            Content::Unread { .. } | Content::Remembered { .. } => None,
        }
    }

    /// How many bytes these are.
    pub fn size(&self) -> u64 {
        match &self.content {
            Content::Unread { len, .. } | Content::Remembered { len, .. } => *len,
            Content::Resident { bytes, .. } => bytes.len() as u64,
            Content::Resting { file, .. } => file.len,
        }
    }

    /// Whether these are in a file nothing has read this session.
    fn unread(&self) -> bool {
        matches!(
            self.content,
            Content::Unread { .. } | Content::Remembered { .. }
        )
    }

    /// What a read of the file found before, while nothing has read it this session.
    fn remembered(&self) -> Option<&Summary> {
        match &self.content {
            Content::Remembered { summary, .. } => Some(summary),
            Content::Unread { .. } | Content::Resident { .. } | Content::Resting { .. } => None,
        }
    }

    /// What these say of themselves while the asset holds no decode of its own.
    fn verify(&self) -> VerifyState {
        match &self.content {
            Content::Unread { failed: None, .. } | Content::Resident { .. } => VerifyState::Reading,
            Content::Unread {
                failed: Some(why), ..
            } => VerifyState::NotRead(why.clone()),
            Content::Remembered { summary, .. } => VerifyState::Remembered(summary.verdict),
            Content::Resting { check, .. } => match check {
                Check::Unchecked => VerifyState::Unchecked,
                Check::Checking { .. } => VerifyState::Checking,
                Check::Checked(_) => VerifyState::Checked,
                Check::Failed(why) => VerifyState::Failed(why.clone()),
            },
        }
    }

    /// [`Baseline::verify`] is [`VerifyState::Reading`], without building it.
    fn reading(&self) -> bool {
        matches!(
            self.content,
            Content::Unread { failed: None, .. } | Content::Resident { .. }
        )
    }

    /// The baseline an edit is measured against: of a file nothing has read, only its
    /// length and the slot checksum it had.
    fn under_edit(&mut self) {
        let (len, slot) = match &self.content {
            Content::Unread { len, slot, .. } => (*len, *slot),
            Content::Remembered { len, summary } => (*len, summary.slot),
            Content::Resident { .. } | Content::Resting { .. } => return,
        };
        self.content = Content::Unread {
            len,
            failed: None,
            slot,
        };
    }

    /// Whether a slot holding `bytes` reports what a slot holding these does: the same
    /// length and the same checksum. Nothing is read.
    fn reports(&self, bytes: &[u8]) -> bool {
        let crc32 = self.crc32();
        self.size() == bytes.len() as u64
            && crc32.is_some()
            && crc32 == Container::read(bytes).map(|held| held.body_crc32)
    }

    /// Whether these are `bytes`. Never, for bytes not read yet.
    pub(crate) fn holds(&self, bytes: &[u8]) -> bool {
        match &self.content {
            Content::Resting { file, .. } => file.holds(bytes),
            Content::Unread { .. } | Content::Remembered { .. } => false,
            Content::Resident { bytes: held, .. } => held == bytes,
        }
    }
}

/// What a set of bytes decodes to, worked out once, when they land.
struct Decoded {
    container: Option<Container>,
    entity: Option<Box<Entity>>,
    plays: Vec<Plays>,
    parse_error: Option<String>,
    verify: VerifyState,
    words: bool,
    /// CRC-32 over all the bytes, where they were read through.
    crc: Option<u32>,
}

impl Decoded {
    /// What a decode that never answered leaves.
    fn failed(why: &str) -> Decoded {
        Decoded {
            container: None,
            entity: None,
            plays: Vec::new(),
            parse_error: Some(why.to_string()),
            verify: VerifyState::Failed(why.to_string()),
            words: false,
            crc: None,
        }
    }

    fn of(bytes: &[u8]) -> Decoded {
        let (entity, parse_error) =
            match drawbar_format::from_stream(&mut std::io::Cursor::new(bytes)) {
                Ok(entity) => (Some(Box::new(entity)), None),
                Err(_) if bytes.is_empty() => (None, Some("it is empty".to_string())),
                Err(e) => (None, Some(failed_decode(&e))),
            };
        let verify = match &entity {
            Some(entity) => verify(entity, bytes),
            None => VerifyState::NotApplicable("the file did not decode"),
        };
        Decoded {
            container: Container::read(bytes),
            plays: entity.as_deref().map(Plays::of).unwrap_or_default(),
            entity,
            parse_error,
            verify,
            words: crate::document::text::is_text(bytes),
            crc: Some(drawbar_format::crc::crc32(bytes)),
        }
    }
}

/// Why bytes that are not empty did not decode, in words that read after the file's name:
/// plain words for a file that ends early or is of no known format, and drawbar-format's own
/// for anything else.
fn failed_decode(e: &drawbar_format::error::Error) -> String {
    use drawbar_format::error::{Error, ParseError};
    const CUT_OFF: &str = "it is shorter than a Nord file should be, so it may be cut off";
    match e {
        Error::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => CUT_OFF.to_string(),
        Error::Parse(ParseError::WrongBodyLength { got, expected, .. }) if got < expected => {
            CUT_OFF.to_string()
        }
        Error::Parse(ParseError::UnknownFormat(_) | ParseError::UnknownFileType(_)) => {
            "it is not a file drawbar recognizes".to_string()
        }
        e => e.to_string(),
    }
}

/// One object held in memory: its bytes, what they decode to, and how they got here.
pub struct LocalEntity {
    /// Stable across reordering, so a selection survives a removal.
    pub id: u64,
    pub name: String,
    /// Where its file is in the library. `None` for a view of a slot, and for a kept
    /// asset whose file has not been placed yet.
    ///
    /// ⚠️ While it is set, [`LocalEntity::name`] is its last component. Set both through
    /// [`Workspace::place`].
    pub path: Option<LibPath>,
    /// When the library's listing says its file was last modified, as
    /// [`crate::store::Stat::modified`] counts it. `None` while the library lists no file
    /// for it. [`Workspace::dated`] sets it.
    modified: Option<u64>,
    pub origin: Origin,
    /// ⚠️ Empty while the asset [`rests`](LocalEntity::rests) in its file. Anything that
    /// needs the whole body asks [`LocalEntity::whole`], and its length is
    /// [`LocalEntity::size`].
    pub bytes: Bytes,
    /// Boxed, since a decode is kilobytes and most assets of a large library have none.
    pub entity: Option<Box<Entity>>,
    /// The pianos and samples its decode plays, taken with the decode.
    ///
    /// ⚠️ Taken off the frame: finding them lists every field of the body, and every
    /// listed row asks for them.
    pub plays: Vec<Plays>,
    pub parse_error: Option<String>,
    pub container: Option<Container>,
    /// Whether the bytes are words a note may hold, from `document::text::is_text`.
    /// [`LocalEntity::is_text`] decides with the name whether they are a note.
    ///
    /// ⚠️ Computed when the bytes land and never per frame: deciding it walks every
    /// byte, and every listed row asks for its kind on every frame.
    words: bool,
    /// What a decode of `bytes` found, [`VerifyState::Reading`] while they have none, or
    /// what the saved content said of them when it stopped being theirs.
    ///
    /// ⚠️ Read it through [`LocalEntity::verify`]: while it is `Reading` and the bytes are
    /// the saved ones, what the saved content says of itself stands in for it. Move the
    /// baseline through [`LocalEntity::resave`], which keeps what it said.
    verify: VerifyState,
    /// What this asset was last saved as. The asset is unsaved when its bytes differ
    /// from these or an editor holds an edit not yet applied to them. See
    /// [`LocalEntity::is_unsaved`].
    pub saved: Baseline,
    /// Whether an editor holds an edit of this asset that its bytes do not. The editor
    /// keeps this current through [`Workspace::mark_pending`].
    pending: bool,
    /// Whether this is on this computer, as opposed to a view of a slot, which is not in
    /// the local list and goes when its tab closes. [`Workspace::keep`] promotes a view,
    /// and [`Workspace::close_views`] promotes one that holds changes.
    pub kept: bool,
    /// The name of the slot a view shows, as it was read, or as the last write of the view
    /// or a rename of the slot left it. `None` for an asset that never was a view.
    ///
    /// ⚠️ [`LocalEntity::name`] is what the next write calls the slot, which a rename here
    /// moves away from this.
    slot_name: Option<String>,
    /// Distinct for every set of bytes this id has held, so a cache of their decode can
    /// tell when it is stale. It is the list revision when the bytes landed, so a rename
    /// or a send does not change it.
    pub stamp: u64,
    /// The stamp of the bytes it holds or stands for: kept where they are let go for room
    /// and read again ([`Workspace::evict`]), so it changes only where they do.
    pub bytes_stamp: u64,
    /// Its slot on each keyboard, as the library keeps them: at most one per keyboard, in
    /// order.
    ///
    /// ⚠️ Change them through [`Workspace::link`] and [`Workspace::unlink`], which keep
    /// one asset per slot and ask the library to keep the change.
    pub links: Vec<Link>,
    /// The frame something last needed it in, or 0 for never. See [`Workspace::hurry`].
    seen: std::cell::Cell<u64>,
    /// The tag and kind its name says, from [`crate::browser::tagged`], taken whenever
    /// the name is set so that no frame scans the format table for it.
    by_name: Option<(&'static str, crate::browser::Kind)>,
}

impl LocalEntity {
    fn new(id: u64, name: String, origin: Origin, bytes: Bytes, stamp: u64) -> LocalEntity {
        let decoded = Decoded::of(&bytes);
        let mut held = LocalEntity::undecoded(id, name, origin, bytes, stamp);
        held.decoded(decoded);
        held
    }

    /// An asset whose file nothing has read yet, `len` bytes long. It is
    /// [`VerifyState::Reading`], and its kind is what its name says.
    fn listed(id: u64, name: String, origin: Origin, len: u64, stamp: u64) -> LocalEntity {
        LocalEntity::listed_as(id, name, origin, Content::unread(len), stamp)
    }

    /// [`LocalEntity::listed`], saved as `content`, a file nothing has read.
    fn listed_as(
        id: u64,
        name: String,
        origin: Origin,
        content: Content,
        stamp: u64,
    ) -> LocalEntity {
        let held = LocalEntity::undecoded(id, name, origin, Bytes::default(), stamp);
        let content = match content {
            Content::Unread {
                len,
                failed: None,
                slot: None,
            } => Content::listed(held.by_name, len),
            content => content,
        };
        LocalEntity {
            saved: Baseline::new(content, stamp),
            ..held
        }
    }

    /// An asset whose bytes are not decoded yet, as [`VerifyState::Reading`] says. Until
    /// [`LocalEntity::decoded`] it has no decode, no container, and the kind its name
    /// says.
    fn undecoded(id: u64, name: String, origin: Origin, bytes: Bytes, stamp: u64) -> LocalEntity {
        let by_name = crate::browser::tagged(&name);
        LocalEntity {
            id,
            name,
            path: None,
            modified: None,
            origin,
            saved: Baseline::new(
                Content::Resident {
                    bytes: bytes.clone(),
                    facts: Facts::default(),
                },
                stamp,
            ),
            bytes,
            entity: None,
            plays: Vec::new(),
            parse_error: None,
            container: None,
            words: false,
            verify: VerifyState::Reading,
            pending: false,
            kept: true,
            slot_name: None,
            stamp,
            bytes_stamp: stamp,
            links: Vec::new(),
            seen: Default::default(),
            by_name,
        }
    }

    /// Whether re-encoding its decode reproduced its bytes, or, while it holds no decode,
    /// what its saved content says: being read, not read, remembered, or how far the
    /// check of the file it rests in has got.
    pub fn verify(&self) -> VerifyState {
        match self.speaks_for_saved() {
            true => self.saved.verify(),
            false => self.verify.clone(),
        }
    }

    /// Whether what its saved content says of itself is what it says: it holds no decode,
    /// and its bytes are the saved ones.
    fn speaks_for_saved(&self) -> bool {
        matches!(self.verify, VerifyState::Reading) && self.stamp == self.saved.stamp
    }

    /// Count it saved as `saved` from now on, keeping what it says of its own bytes, and
    /// return what it was saved as.
    fn resave(&mut self, saved: Baseline) -> Baseline {
        self.verify = self.verify();
        std::mem::replace(&mut self.saved, saved)
    }

    /// What a read of its file found before it was let go of for room: its kind, tag,
    /// slot checksum and what it plays, without its bytes. See [`Workspace::evict`].
    pub fn remembered(&self) -> Option<&Summary> {
        self.saved.remembered()
    }

    /// Whether what it is waits on its bytes being read or decoded. One whose summary is
    /// [`remembered`](LocalEntity::remembered) does not, though it is still
    /// [`unread`](LocalEntity::unread).
    pub fn reading(&self) -> bool {
        match self.speaks_for_saved() {
            true => self.saved.reading(),
            false => matches!(self.verify, VerifyState::Reading),
        }
    }

    /// Whether it holds nothing but a file nothing has read this session: no bytes, no
    /// decode, the length its listing gave, and the kind its name or its summary gives.
    /// Anything that acts on it reads it first.
    pub fn unread(&self) -> bool {
        self.saved.unread() && self.stamp == self.saved.stamp
    }

    /// Draw as `known` says, and match its slot by the checksum it gives.
    fn know(&mut self, known: Summary) {
        self.saved.content = Content::Remembered {
            len: self.saved.size(),
            summary: Box::new(known),
        };
    }

    /// Take what its bytes decode to. They are what it was saved as, since nothing can
    /// edit an asset still being read.
    fn decoded(&mut self, decoded: Decoded) {
        let container = decoded.container.as_ref();
        match &mut self.saved.content {
            Content::Resident { facts, .. } => {
                facts.slot = container.and_then(Container::print);
                facts.whole_crc = decoded.crc;
            }
            // ⚠️ Writes the slot checksum of the decoded bytes over the one a send
            // reported for the file, which holds other bytes.
            Content::Resting {
                check: Check::Checking { reported },
                ..
            } => *reported = container.map(|held| held.body_crc32),
            Content::Resting { .. } | Content::Unread { .. } | Content::Remembered { .. } => {}
        }
        self.container = decoded.container;
        self.entity = decoded.entity;
        self.plays = decoded.plays;
        self.parse_error = decoded.parse_error;
        self.verify = decoded.verify;
        self.words = decoded.words;
    }

    /// An asset whose bytes are the file `file` holds, left there and read by range. It
    /// decodes nothing, and its checksum is [`VerifyState::Checking`] until
    /// [`Workspace::poll`] has checked it.
    fn resting(
        id: u64,
        name: String,
        origin: Origin,
        file: Arc<OnDisk>,
        stamp: u64,
    ) -> LocalEntity {
        LocalEntity {
            saved: Baseline::on_disk(file, stamp),
            ..LocalEntity::undecoded(id, name, origin, Bytes::default(), stamp)
        }
    }

    /// The file holding this asset's bytes, while they are the saved ones and are left
    /// there: [`LocalEntity::bytes`] is then empty.
    pub fn rests(&self) -> Option<&Arc<OnDisk>> {
        self.saved.file().filter(|_| self.stamp == self.saved.stamp)
    }

    /// Whether this is as long as `bytes` but not read far enough to tell whether it holds
    /// them: unread, or resting in a file whose check has not taken its CRC yet.
    pub fn might_hold(&self, bytes: &[u8]) -> bool {
        if self.size() != bytes.len() as u64 {
            return false;
        }
        match self.rests() {
            Some(file) => {
                file.known_crc().is_none()
                    && matches!(
                        self.verify(),
                        VerifyState::Checking | VerifyState::Unchecked
                    )
            }
            None => self.unread() && !matches!(self.verify(), VerifyState::NotRead(_)),
        }
    }

    /// Whether it is a note: words under a note's name, or under a name no format claims.
    /// An empty file is a note only under a note's name, since a new note is one and an
    /// empty program is not.
    pub fn is_text(&self) -> bool {
        match self.by_name {
            Some((_, crate::browser::Kind::Text)) => self.words,
            Some(_) => false,
            None => self.words && !self.bytes.is_empty(),
        }
    }

    /// The index of the file this asset rests in, unless its check failed.
    pub fn indexed(&self) -> Option<&ondisk::Index> {
        let file = self.rests()?;
        (!matches!(self.verify(), VerifyState::Failed(_))).then_some(&file.index)
    }

    /// How many bytes the asset is.
    pub fn size(&self) -> u64 {
        match (self.rests(), self.unread()) {
            (Some(file), _) => file.len,
            (None, true) => self.saved.size(),
            (None, false) => self.bytes.len() as u64,
        }
    }

    /// The whole body: the bytes held, or a read of the file it rests in.
    ///
    /// ⚠️ A read of a file reads all of it, hundreds of megabytes for a piano library, on
    /// the calling thread, and the browser refuses it. A send reads the file a chunk at a
    /// time, and a copy of it is made by the library, so neither asks.
    pub fn whole(&self) -> std::io::Result<Cow<'_, [u8]>> {
        if self.unread() {
            return Err(std::io::Error::other(UNREAD));
        }
        match self.rests() {
            Some(file) => file.whole().map(Cow::Owned),
            None => Ok(Cow::Borrowed(&self.bytes)),
        }
    }

    /// Whether it rests in its file with its checksum not answered yet: a send waits for
    /// the check, which [`Workspace::check_soon`] asks for.
    pub fn awaits_check(&self) -> bool {
        self.rests().is_some()
            && matches!(
                self.verify(),
                VerifyState::Unchecked | VerifyState::Checking
            )
    }

    /// Whether the instrument can be sent this, and why not: bytes that are not what they
    /// claim to be must never reach a delete-then-write.
    pub fn sendable(&self) -> Result<(), String> {
        if self.unread() {
            return Err(UNREAD.to_string());
        }
        let Some(file) = self.rests() else {
            return drawbar_usb::envelope::unwrap(&self.bytes)
                .map(|_| ())
                .map_err(|e| e.to_string());
        };
        match (self.verify(), &self.container) {
            (VerifyState::Checked, Some(container)) if container.body_len() > 0 => Ok(()),
            (VerifyState::Checked, _) => {
                Err("the file is a bare CBIN header with no body to send".into())
            }
            (VerifyState::Checking, _) => {
                Err(format!("its {} bytes are still being checked", file.len))
            }
            (VerifyState::Unchecked, _) => Err("its checksum has not been checked yet".into()),
            (state, _) => Err(state.detail()),
        }
    }

    /// How many bytes it holds whole in memory: its bytes, and its baseline's where they
    /// are not the same allocation.
    pub fn held_whole(&self) -> u64 {
        let saved = match self.saved.bytes().shares(&self.bytes) {
            true => 0,
            false => self.saved.bytes().len(),
        };
        (self.bytes.len() + saved) as u64
    }

    /// Whether it holds its body whole, rather than resting in its file or unread.
    pub fn holds_body(&self) -> bool {
        !self.unread() && self.rests().is_none()
    }

    /// Whether it holds `bytes`. Never, while it is unread.
    fn holds(&self, bytes: &[u8]) -> bool {
        match self.rests() {
            Some(file) => file.holds(bytes),
            None => !self.unread() && self.bytes == bytes,
        }
    }

    /// Whether a write of `sent` that landed leaves it nothing to save: what it is saved
    /// as has moved since the write was queued over the baseline stamped `over`, as a
    /// save moves it, or it holds `sent` already under bytes that have moved on.
    fn settled(&self, sent: &[u8], over: Option<u64>) -> bool {
        let moved = over.is_some_and(|over| self.saved.stamp != over);
        moved || (self.saved.holds(sent) && !self.holds(sent))
    }

    /// The extension its bytes call for. See `format_tag`. One not read yet takes the
    /// one its name carries.
    pub fn format_tag(&self) -> String {
        match (self.rests(), self.listed_tag()) {
            (Some(file), _) => file.index.tag().to_string(),
            (None, Some(tag)) => tag.to_string(),
            (None, None) => format_tag(&self.bytes),
        }
    }

    /// The tag its name carries, while its bytes are not decoded.
    fn listed_tag(&self) -> Option<&'static str> {
        let undecoded = self.reading() || self.unread();
        let (tag, _) = self.by_name.filter(|_| undecoded)?;
        Some(tag)
    }

    /// The tag and kind its name says, as [`crate::browser::tagged`] gives them.
    pub fn by_name(&self) -> Option<(&'static str, crate::browser::Kind)> {
        self.by_name
    }

    /// Whether these are undecoded bytes of a WAV: named as one, or held in a RIFF/WAVE
    /// container. One named as a WAV is one whatever it holds, so its document can say
    /// why it does not read.
    pub fn is_wav(&self) -> bool {
        let named = matches!(self.by_name, Some((_, crate::browser::Kind::Wav)));
        self.entity.is_none() && (named || crate::document::wav::is_wav(&self.bytes))
    }

    /// Whether a selection reads it whole. A selection learns nothing from a WAV's bytes.
    fn read_when_selected(&self) -> bool {
        crate::browser::Kind::of(self) != crate::browser::Kind::Wav
    }

    /// Whether these bytes have no format to decode, so a parse error is no failure: a
    /// note or a WAV.
    pub fn has_no_format(&self) -> bool {
        self.is_text() || self.is_wav()
    }

    /// Name it, and take what the new name says it is.
    fn set_name(&mut self, name: String) {
        self.by_name = crate::browser::tagged(&name);
        self.name = name;
    }

    /// Whether it holds something other than what it was last saved as, an editor's
    /// pending edit included.
    ///
    /// ⚠️ Compares two stamps, not two bodies: every listed row and every frame of the
    /// header ask this, and a piano library is hundreds of megabytes. See
    /// [`Baseline::stamp`].
    pub fn is_unsaved(&self) -> bool {
        self.pending || self.stamp != self.saved.stamp
    }

    /// The current bytes as a baseline, which saving adopts.
    fn baseline(&self) -> Baseline {
        let facts = Facts {
            whole_crc: None,
            slot: self.container.as_ref().and_then(Container::print),
        };
        let bytes = self.bytes.clone();
        Baseline::new(Content::Resident { bytes, facts }, self.stamp)
    }

    /// When its file was last modified, in nanoseconds since the Unix epoch, where the
    /// library lists a file for it and the system gave that file a time.
    pub fn modified(&self) -> Option<u64> {
        self.modified
    }

    /// The slot it is linked to on `keyboard`, and what the two last agreed on. `None`
    /// where it has no link there, or is kept off it.
    pub fn held_on(&self, keyboard: &Keyboard) -> Option<&link::Held> {
        self.link_on(keyboard)?.held.as_ref()
    }

    /// Whether the user keeps it off `keyboard`: nothing links it there on its own.
    pub fn kept_off(&self, keyboard: &Keyboard) -> bool {
        self.link_on(keyboard)
            .is_some_and(|link| link.held.is_none())
    }

    /// What is stored for it on `keyboard`: a link to a slot, or that it is kept off. One
    /// stored for exactly that keyboard, else one stored for no kind. Where `keyboard`'s
    /// own kind is not known, the one stored for a kind comes first, and `None` where
    /// there are several.
    pub fn link_on(&self, keyboard: &Keyboard) -> Option<&Link> {
        let may_be = self.links.iter();
        let may_be = may_be.filter(|link| link.keyboard.may_be(keyboard));
        let (known, unknown): (Vec<_>, Vec<_>) =
            may_be.partition(|link| link.keyboard.kind.is_some());
        match known[..] {
            [] => unknown.first().copied(),
            [link] => Some(link),
            _ => None,
        }
    }

    /// `keyboard` as a link of this asset there is stored: with the kind it is stored for
    /// already where `keyboard`'s own is not known.
    fn stored_as(&self, keyboard: &Keyboard) -> Keyboard {
        let known = self.link_on(keyboard).and_then(|link| link.keyboard.kind);
        Keyboard {
            kind: keyboard.kind.or(known),
            ..keyboard.clone()
        }
    }

    /// What a slot holding its saved bytes would report. See [`Baseline::print`].
    pub fn saved_print(&self) -> Option<Print> {
        self.saved.print()
    }

    /// The name of the slot a view shows. See [`Workspace::note_slot_name`].
    pub fn slot_name(&self) -> Option<&str> {
        self.slot_name.as_deref()
    }

    /// A sample instrument's generation, `v2`, `v3` or `v4`, as [`Layout::generation`]
    /// spells it, from the header of the file it rests in or of its bytes, decoded or
    /// not, or as a read of it found. `None` for a content version no generation claims.
    pub fn generation(&self) -> Option<&'static str> {
        let layout = match (self.rests(), self.remembered()) {
            (Some(file), _) => nsmp::layout_of(file.index.header()),
            (None, Some(known)) => return known.generation,
            (None, None) => nsmp::layout_of(&Header::from_prefix(&self.bytes).ok()?),
        };
        layout.map(Layout::generation)
    }

    /// The format tag, from the decode if there is one and from the container otherwise.
    ///
    /// A note has neither, so its tag comes from its bytes being text. See
    /// `document::text::is_text`.
    pub fn tag(&self) -> String {
        self.held_tag().into_owned()
    }

    /// [`LocalEntity::tag`], borrowed where it can be.
    fn held_tag(&self) -> Cow<'_, str> {
        match (self.entity.as_deref(), &self.container) {
            (Some(entity), _) => Cow::Borrowed(entity.identity().format),
            (None, Some(container)) => Cow::Owned(container.tag()),
            (None, None) if self.is_wav() => Cow::Borrowed(crate::document::wav::EXTENSION),
            (None, None) if self.is_text() => Cow::Borrowed(crate::document::text::EXTENSION),
            (None, None) => match (self.rests(), self.remembered()) {
                (Some(file), _) => Cow::Borrowed(file.index.tag()),
                (None, Some(known)) => Cow::Borrowed(&known.tag),
                (None, None) => Cow::Borrowed(self.listed_tag().unwrap_or("?")),
            },
        }
    }

    /// The family whose files carry its [tag](LocalEntity::tag), as
    /// [`accept::Family::of_tag`] says.
    pub fn family(&self) -> Option<accept::Family> {
        family_of(&self.held_tag())
    }

    /// The bytes the wire would carry: the file with its container stripped.
    ///
    /// The counterpart of `drawbar-cli … get --body` pointed at a file. `None` for anything
    /// that is not a CBIN container.
    pub fn raw_body(&self) -> Option<Vec<u8>> {
        wire_body(&self.bytes)
    }
}

/// Why an asset not read yet has no bytes to hand over.
const UNREAD: &str = "it has not been read yet";

/// [`accept::Family::of_tag`], which scans a table, remembered by tag: every listed row
/// asks it whenever the list changes.
fn family_of(tag: &str) -> Option<accept::Family> {
    thread_local! {
        static FAMILIES: std::cell::RefCell<std::collections::HashMap<String, Option<accept::Family>>> =
            Default::default();
    }
    FAMILIES.with(|known| {
        if let Some(family) = known.borrow().get(tag) {
            return *family;
        }
        let family = accept::Family::of_tag(tag);
        known.borrow_mut().insert(tag.to_string(), family);
        family
    })
}

/// A file's body as the wire carries it, without its container, or `None` for bytes no
/// container this app unwraps.
pub(crate) fn wire_body(bytes: &[u8]) -> Option<Vec<u8>> {
    drawbar_usb::envelope::unwrap(bytes)
        .ok()
        .map(|read| read.body.0)
}

/// The offset of the first byte where the two differ, if they differ.
pub(crate) fn first_difference(a: &[u8], b: &[u8]) -> Option<usize> {
    if let Some(at) = a.iter().zip(b).position(|(a, b)| a != b) {
        return Some(at);
    }
    // One is a prefix of the other; the first difference is where the shorter one ends.
    (a.len() != b.len()).then(|| a.len().min(b.len()))
}

/// Whether an asset holds something no other copy of it does: an unsaved or owed view,
/// which [`Workspace::close_views`] keeps. A saved view holds what the slot still has.
pub fn precious(entity: &LocalEntity, queue: &Queue) -> bool {
    entity.is_unsaved() || queue.holds(entity.id)
}

/// The filename an export suggests for a name: made path-safe, and given the extension
/// the bytes call for unless the name already carries one.
fn export_filename(name: &str, bytes: &[u8]) -> String {
    tagged_filename(name, || format_tag(bytes))
}

/// [`export_filename`] with the extension `tag` gives.
fn tagged_filename(name: &str, tag: impl FnOnce() -> String) -> String {
    let stem = filename_stem(name);
    match crate::strings::carries_tag(&stem) {
        true => stem,
        false => format!("{stem}.{}", tag()),
    }
}

/// The filename a kept asset's file takes when the app chooses it: the name made one the
/// library's rule allows, and given the extension the bytes call for unless it already
/// carries one. A sound's must be one drawbar opens, since a slot's name may hold a dot;
/// anything else is named for the file it came as.
pub(crate) fn library_filename(entity: &LocalEntity) -> String {
    let stem = names::portable(&entity.name);
    let tag = entity.format_tag();
    let carries = match drawbar_format::formats::by_extension(&tag) {
        Some(_) => crate::store::opens(&stem),
        None => crate::strings::carries_tag(&stem),
    };
    match carries {
        true => stem,
        false => names::portable(&format!("{stem}.{tag}")),
    }
}

/// A name reduced to what a path can carry: runs of whitespace, dashes, and path
/// separators become one `-`, control characters are dropped, and leading or trailing
/// dots and dashes are trimmed so the file is neither hidden nor option-like. A name
/// with nothing left is `unnamed`. For filenames only; the name itself is never changed.
fn filename_stem(label: &str) -> String {
    // A separator is written only before the next kept character, so a run collapses to
    // one `-` and none trails.
    let mut owed = false;
    let mut out = String::with_capacity(label.len());
    for c in label.chars() {
        match c {
            '-' => owed = !out.is_empty(),
            _ if c.is_whitespace() => owed = !out.is_empty(),
            // Path separators, plus the characters a Windows filename cannot hold.
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => owed = !out.is_empty(),
            _ if c.is_control() => {}
            _ => {
                if std::mem::take(&mut owed) {
                    out.push('-');
                }
                out.push(c);
            }
        }
    }
    // A leading dot hides the file and dots alone spell `.` and `..`; a leading dash is
    // an option to every tool that later reads it.
    match out.trim_matches(['.', '-']) {
        "" => "unnamed".to_string(),
        stem => stem.to_string(),
    }
}

/// The extension an export gets when the name carries none: the CBIN tag in the bytes,
/// the project format's name, the note extension for text, or `bin`.
fn format_tag(bytes: &[u8]) -> String {
    // ⚠️ Offset 8 means something only after the CBIN magic. A text format can hold
    // alphanumerics there by accident.
    if bytes.starts_with(drawbar_format::cbin::MAGIC) {
        return bytes
            .get(8..12)
            .filter(|tag| tag.iter().all(|b| b.is_ascii_alphanumeric()))
            .map(|tag| String::from_utf8_lossy(tag).into_owned())
            .unwrap_or_else(|| "bin".to_string());
    }
    if bytes.starts_with(nsmpproj::MAGIC) {
        return nsmpproj::FORMAT.to_string();
    }
    if crate::document::wav::is_wav(bytes) {
        return crate::document::wav::EXTENSION.to_string();
    }
    if crate::document::text::is_text(bytes) {
        return crate::document::text::EXTENSION.to_string();
    }
    "bin".to_string()
}

/// Re-encode and compare, the same check `drawbar-cli verify` runs on a file.
fn verify(entity: &Entity, bytes: &[u8]) -> VerifyState {
    if matches!(entity, Entity::Bundle(_)) {
        return VerifyState::NotApplicable("a bundle is an archive; it does not re-encode");
    }
    let out = match drawbar_format::to_bytes(entity) {
        Ok(out) => out,
        Err(e) => return VerifyState::Failed(e.to_string()),
    };
    match first_difference(&out, bytes) {
        Some(at) => VerifyState::Differs { at },
        None => VerifyState::Ok,
    }
}

/// One product family and the objects that can be created from nothing for it. The New
/// menu is arranged this way: a family, then a kind inside it.
pub struct Family {
    pub label: &'static str,
    pub kinds: &'static [Fresh],
}

/// An all-zero body is a legal body: each field's type decodes every value of its bits,
/// so nothing is out of range. Build one under the newest version the decoder is
/// validated against.
///
/// ⚠️ Legal is not default: every control is at zero, which no panel ships with.
/// [`Fresh::zeroed`] lets the menu warn the user before they make one.
macro_rules! zeroed {
    ($body:ty, $len:expr, $format:expr, $versions:expr, $wrap:expr) => {{
        let body = <$body>::try_from([0u8; $len]).map_err(|e| format!("{e}"))?;
        let version = *$versions.last().ok_or("the format knows no version")?;
        $wrap(Cbin {
            header: Header::new($format, (0, 0), version),
            body,
        })
    }};
}

/// The objects the New menu offers, across every format this app can build from
/// nothing.
///
/// ⚠️ Only formats whose bodies decode are here, plus the note. A stub format, such as
/// the Stage 3's song or any Stage's settings, round-trips its container and nothing
/// more, so a zeroed one would say nothing true.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fresh {
    /// The Electro 5's four kinds, each built by `drawbar-format`'s constructor.
    Program,
    Live,
    SetList,
    Settings,
    /// The Electro 7's three kinds, each built by `drawbar-format`'s constructor.
    Electro7Program,
    Electro7Live,
    Electro7Settings,
    Stage2Program,
    Stage3Program,
    Stage3Synth,
    Stage4Program,
    Stage4Organ,
    Stage4Piano,
    Stage4Synth,
    /// An empty note. No instrument holds one.
    Text,
}

impl Fresh {
    pub const ALL: [Fresh; 15] = [
        Fresh::Program,
        Fresh::Live,
        Fresh::SetList,
        Fresh::Settings,
        Fresh::Electro7Program,
        Fresh::Electro7Live,
        Fresh::Electro7Settings,
        Fresh::Stage2Program,
        Fresh::Stage3Program,
        Fresh::Stage3Synth,
        Fresh::Stage4Program,
        Fresh::Stage4Organ,
        Fresh::Stage4Piano,
        Fresh::Stage4Synth,
        Fresh::Text,
    ];

    /// The kinds no product family makes, which the New menu offers on their own.
    /// Together with [`Fresh::FAMILIES`] this is every kind the menu offers, each once.
    pub const LOOSE: [Fresh; 1] = [Fresh::Text];

    pub const FAMILIES: [Family; 5] = [
        Family {
            label: "Electro 5",
            kinds: &[Fresh::Program, Fresh::Live, Fresh::SetList, Fresh::Settings],
        },
        Family {
            label: "Electro 7",
            // `Fresh::Electro7Live` belongs here once an Electro 7 takes a live slot: it
            // refuses every write of one.
            kinds: &[Fresh::Electro7Program, Fresh::Electro7Settings],
        },
        Family {
            label: "Stage 2",
            kinds: &[Fresh::Stage2Program],
        },
        Family {
            label: "Stage 3",
            kinds: &[Fresh::Stage3Program, Fresh::Stage3Synth],
        },
        Family {
            label: "Stage 4",
            kinds: &[
                Fresh::Stage4Program,
                Fresh::Stage4Organ,
                Fresh::Stage4Piano,
                Fresh::Stage4Synth,
            ],
        },
    ];

    /// What the kind is called inside its family's menu.
    pub fn label(self) -> &'static str {
        match self {
            Fresh::Program
            | Fresh::Electro7Program
            | Fresh::Stage2Program
            | Fresh::Stage3Program
            | Fresh::Stage4Program => "Program",
            Fresh::Live | Fresh::Electro7Live => "Live slot",
            Fresh::SetList => "Set list",
            Fresh::Settings | Fresh::Electro7Settings => "Settings",
            Fresh::Stage3Synth | Fresh::Stage4Synth => "Synth preset",
            Fresh::Stage4Organ => "Organ preset",
            Fresh::Stage4Piano => "Piano preset",
            Fresh::Text => "Text note",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Fresh::Program => ne5::program::FORMAT,
            Fresh::Live => ne5::live::FORMAT,
            Fresh::SetList => ne5::song::FORMAT,
            Fresh::Settings => ne5::settings::FORMAT,
            Fresh::Electro7Program => ne7::program::FORMAT,
            Fresh::Electro7Live => ne7::live::FORMAT,
            Fresh::Electro7Settings => ne7::settings::FORMAT,
            Fresh::Stage2Program => ns2::program::FORMAT,
            Fresh::Stage3Program => ns3::program::FORMAT,
            Fresh::Stage3Synth => ns3::synth::FORMAT,
            Fresh::Stage4Program => ns4::program::FORMAT,
            Fresh::Stage4Organ => ns4::organ_preset::FORMAT,
            Fresh::Stage4Piano => ns4::piano_preset::FORMAT,
            Fresh::Stage4Synth => ns4::synth::FORMAT,
            Fresh::Text => crate::document::text::EXTENSION,
        }
    }

    /// Whether this makes a zeroed body instead of a constructed object. An Electro 5 or
    /// Electro 7 kind comes from `drawbar-format`'s constructor, and every Stage kind has
    /// every control at zero.
    pub fn zeroed(self) -> bool {
        match self {
            Fresh::Program
            | Fresh::Live
            | Fresh::SetList
            | Fresh::Settings
            | Fresh::Electro7Program
            | Fresh::Electro7Live
            | Fresh::Electro7Settings
            | Fresh::Text => false,
            Fresh::Stage2Program
            | Fresh::Stage3Program
            | Fresh::Stage3Synth
            | Fresh::Stage4Program
            | Fresh::Stage4Organ
            | Fresh::Stage4Piano
            | Fresh::Stage4Synth => true,
        }
    }

    /// The hover text for the menu entry, where the user would otherwise have to open
    /// the file to find something out.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Fresh::Text => Some("A text file. It stays on this computer."),
            Fresh::Electro7Program | Fresh::Electro7Live => {
                Some("Every section off and almost every control at zero. Not a factory program.")
            }
            Fresh::Electro7Settings => {
                Some("Almost every setting at zero. Not the factory settings.")
            }
            _ => self
                .zeroed()
                .then_some("Every control at zero. Not a factory program."),
        }
    }

    /// The file this makes, as [`Workspace::create`] adds it to the list.
    pub(crate) fn bytes(self) -> Result<Vec<u8>, String> {
        let at = |slot| ne5::program::Location::new(0, slot).map_err(|e| e.to_string());
        let electro5 = |class| -> Result<Entity, String> {
            // A set list is only four program pointers, so it starts with the first four
            // programs.
            Entity::electro5(class, [at(0)?, at(1)?, at(2)?, at(3)?])
                .ok_or_else(|| format!("no new {} exists", self.label()))?
                .map_err(|e| e.to_string())
        };
        let entity = match self {
            Fresh::Program => electro5(Slot::Program)?,
            Fresh::Live => electro5(Slot::Live)?,
            Fresh::SetList => electro5(Slot::SetList)?,
            Fresh::Settings => electro5(Slot::Settings)?,
            Fresh::Electro7Program => {
                let at = ne7::fresh::ProgramLocation::new(0, 0).map_err(|e| e.to_string())?;
                Entity::Program(Program::Electro7(ne7::fresh::program(at)))
            }
            Fresh::Electro7Live => {
                let at = ne7::fresh::LiveLocation::new(0, 0).map_err(|e| e.to_string())?;
                Entity::Live(Live::Electro7(ne7::fresh::live(at)))
            }
            Fresh::Electro7Settings => Entity::Settings(Settings::Electro7(ne7::fresh::settings())),
            Fresh::Stage2Program => zeroed!(
                ns2::Program,
                ns2::program::BODY_LEN,
                ns2::program::FORMAT,
                ns2::program::KNOWN_VERSIONS,
                |f| Entity::Program(Program::Stage2(f))
            ),
            Fresh::Stage3Program => zeroed!(
                ns3::Program,
                ns3::program::BODY_LEN,
                ns3::program::FORMAT,
                ns3::program::KNOWN_VERSIONS,
                |f| Entity::Program(Program::Stage3(f))
            ),
            Fresh::Stage3Synth => zeroed!(
                ns3::SynthPreset,
                ns3::synth::BODY_LEN,
                ns3::synth::FORMAT,
                ns3::synth::KNOWN_VERSIONS,
                |f| Entity::Synth(Synth::Stage3(f))
            ),
            Fresh::Stage4Program => zeroed!(
                ns4::Program,
                ns4::program::BODY_LEN,
                ns4::program::FORMAT,
                ns4::program::KNOWN_VERSIONS,
                |f| Entity::Program(Program::Stage4(f))
            ),
            Fresh::Stage4Organ => zeroed!(
                ns4::organ_preset::OrganPreset,
                ns4::organ_preset::BODY_LEN,
                ns4::organ_preset::FORMAT,
                ns4::organ_preset::KNOWN_VERSIONS,
                |f| Entity::OrganPreset(OrganPreset::Stage4(f))
            ),
            Fresh::Stage4Piano => zeroed!(
                ns4::piano_preset::PianoPreset,
                ns4::piano_preset::BODY_LEN,
                ns4::piano_preset::FORMAT,
                ns4::piano_preset::KNOWN_VERSIONS,
                |f| Entity::PianoPreset(PianoPreset::Stage4(f))
            ),
            Fresh::Stage4Synth => zeroed!(
                ns4::synth::SynthPreset,
                ns4::synth::BODY_LEN,
                ns4::synth::FORMAT,
                ns4::synth::KNOWN_VERSIONS,
                |f| Entity::Synth(Synth::Stage4(f))
            ),
            // A new note is an empty file, with nothing to encode.
            Fresh::Text => return Ok(Vec::new()),
        };
        drawbar_format::to_bytes(&entity).map_err(|e| e.to_string())
    }
}

/// What the decode made of arriving bytes, for the status line. The details go to the
/// log either way.
enum Arrival {
    Read,
    /// It decoded, but it does not re-encode to the bytes it came from.
    Unverified,
    Unreadable,
}

/// One asset as a store holds it.
pub struct Saved {
    pub id: u64,
    pub name: String,
    pub path: Option<LibPath>,
    pub origin: Origin,
    /// What it was last saved as.
    pub content: Content,
    /// What it holds now, if that differs from what it was saved as.
    pub unsaved: Option<Vec<u8>>,
}

/// Assets to write as one bundle once slots have been copied in, as assets numbered from
/// `after`.
struct Bundling {
    ids: Vec<u64>,
    /// The slots the gather copies, once it has said.
    slots: Option<Vec<(ObjectClass, Location)>>,
    after: u64,
    /// Whether those slots are what `ids` need, so nothing is left to ask for.
    gathered: bool,
}

/// A bundle whose directory has been read, to be unpacked into a new folder in `dir`.
#[derive(Debug, PartialEq, Eq)]
pub struct Unbundled {
    pub from: Outside,
    pub dir: LibPath,
    /// The bundle's file name.
    pub name: String,
    pub members: Result<Vec<crate::bundle::Member>, String>,
}

/// What a background task hands back to the UI thread.
enum Incoming {
    Opened {
        name: String,
        bytes: Vec<u8>,
    },
    /// A file File ▸ Import… picked, to be copied into the library.
    Picked(Outside),
    /// A bundle to unpack into a new folder in `dir`, and what its directory says it
    /// holds.
    Unbundled(Unbundled),
    /// Every file one pick of WAVs returned, together, because the draft asks one
    /// question about the whole set.
    Wavs {
        making: Making,
        files: Vec<(String, Vec<u8>)>,
    },
    /// Every WAV a pick or drop for the New ▸ Piano from recordings… sheet `sheet` returned.
    PianoWavs {
        sheet: u64,
        files: Vec<(String, Vec<u8>)>,
    },
    /// Every demo file, fetched; see [`crate::demo`].
    Demos(Vec<(String, Vec<u8>)>),
    Note(String),
    Failed(String),
}

/// Something taken from the listed assets, and the revision and layout it was taken at.
#[derive(Default)]
struct Taken<T> {
    at: Option<(u64, u64)>,
    value: T,
}

/// An asset a copy or an overwrite came from, with the stamp of what it held then
/// ([`Workspace::unchanged`]). It goes once what was made of it has landed.
#[derive(Clone, Copy, Debug)]
pub struct Leaving {
    pub from: u64,
    edit: u64,
}

/// A change to an asset's file the user made, in the order made, for the store to carry
/// out ([`Workspace::take_file_asks`]). Following a change the library made, or one made
/// outside drawbar, asks for nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileAsk {
    /// Write the asset's file with what it was saved as, making the file where it has
    /// none.
    Save(u64),
    /// Move the asset's file from `from` to where the asset is now.
    Move { id: u64, from: LibPath },
    /// Trash the file at `path`: its asset is gone.
    Delete { id: u64, path: LibPath },
}

impl FileAsk {
    /// Whether it changes the file of the asset `id`.
    pub fn names(&self, id: u64) -> bool {
        match self {
            FileAsk::Save(asked) | FileAsk::Move { id: asked, .. } => *asked == id,
            FileAsk::Delete { id: asked, .. } => *asked == id,
        }
    }
}

/// Assets whose links changed, with the keyboards each changed on.
pub type LinkAsks = std::collections::BTreeMap<u64, std::collections::BTreeSet<Keyboard>>;

/// A WAV a piano library was built from, as the library keeps it: the asset it is now,
/// `None` where its file is gone, and its name when the library was built.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BuiltFrom {
    pub name: String,
    pub wav: Option<u64>,
}

/// What the editor holds of a document. It is all of the document's content: a body is
/// whole, and an edit names the baseline it is over.
#[derive(Clone, PartialEq, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Working {
    /// The whole body.
    Body(Bytes),
    /// An edit over the saved baseline stamped `over`, or none, where the document holds
    /// what that baseline does.
    Edit { over: u64, edit: Option<Edit> },
}

impl Working {
    /// About how many bytes it holds.
    pub fn size(&self) -> usize {
        match self {
            Working::Body(bytes) => bytes.len(),
            Working::Edit { edit, .. } => edit.as_ref().map_or(0, Edit::size),
        }
    }

    /// Whether both are bodies held in one allocation.
    pub fn shares(&self, other: &Working) -> bool {
        match (self, other) {
            (Working::Body(mine), Working::Body(theirs)) => mine.shares(theirs),
            _ => false,
        }
    }
}

/// Why a working copy changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cause {
    /// The user changed it: a step Undo takes back.
    User,
    /// It takes what a file, a kept draft or an undo gives it: no step.
    Follow,
}

/// What a document held before the user first changed it in a frame
/// ([`Workspace::take_notes`]).
#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub id: u64,
    pub before: Working,
    /// Whether a revert changed it.
    pub revert: bool,
}

pub struct Workspace {
    entities: Vec<LocalEntity>,
    /// The changes to files asked for and not yet taken.
    file_asks: Vec<FileAsk>,
    /// The assets whose links changed here, with the keyboards they changed on, for the
    /// library to keep, not yet taken.
    link_asks: LinkAsks,
    /// The WAV assets each piano library asset was built from, with their names, for the
    /// library to keep with each save of the asset until one lands.
    built_asks: BTreeMap<u64, Vec<(u64, String)>>,
    /// The WAVs each piano library asset was built from, as the library keeps them.
    built: BTreeMap<u64, Vec<BuiltFrom>>,
    /// Where each id sits in `entities`, as of the [`Workspace::layout`] it was built at.
    at: std::cell::RefCell<(u64, std::collections::HashMap<u64, usize>)>,
    next_id: u64,
    /// Bumped by every change to the list, so the shell can tell when the store is
    /// behind without comparing every asset's bytes.
    revision: u64,
    /// Bumped by every change to which assets are listed, or to their names and paths.
    layout: u64,
    families: std::cell::RefCell<Taken<Vec<accept::Family>>>,
    generations: std::cell::RefCell<Taken<Vec<&'static str>>>,
    kinds: std::cell::RefCell<Taken<Vec<crate::browser::Kind>>>,
    /// How many times [`Workspace::families_present`] has been taken.
    #[cfg(test)]
    pub(crate) families_taken: std::cell::Cell<usize>,
    /// How many times [`Workspace::kinds`] has been taken.
    #[cfg(test)]
    pub(crate) kinds_taken: std::cell::Cell<usize>,
    /// How many times the list has been searched end to end for an id.
    #[cfg(test)]
    pub(crate) searched: std::cell::Cell<usize>,
    /// How many times a selection has been taken.
    #[cfg(test)]
    pub(crate) selections: std::cell::Cell<usize>,
    ctx: egui::Context,
    tx: Sender<Incoming>,
    rx: Receiver<Incoming>,
    /// The WAVs a New pick came back with, waiting on their root keys. See
    /// [`crate::newproject`].
    draft: Option<Draft>,
    /// The WAVs a New ▸ Piano from recordings… pick came back with. See [`crate::newpiano`].
    piano_setup: Option<crate::newpiano::Setup>,
    /// The Build piano library sheet, while one is open, and the one the dock asked for,
    /// to open with the next frame's.
    pub(crate) piano_build: Option<crate::pianobuild::Sheet>,
    piano_ask: Option<crate::pianobuild::Ask>,
    /// Demo files fetched and waiting to be filed, which takes the folders this list
    /// does not hold.
    demos: Option<Vec<(String, Vec<u8>)>>,
    /// Assets resting in their files whose checksums are still to be checked, one at a
    /// time, in the order they arrived.
    checks: VecDeque<(u64, Arc<OnDisk>)>,
    checking: Option<Checking>,
    /// Assets whose checksum something needs: one opened, sent, or read for its slot.
    /// Each is checked once it rests in its file.
    to_check: std::cell::RefCell<std::collections::BTreeSet<u64>>,
    /// Assets whose file is being copied in, each with what it is a copy of. Each is
    /// unread until its copy lands.
    arriving: std::collections::BTreeMap<u64, CopyOf>,
    /// A bundle waiting on slots being copied to this computer.
    bundling: Option<Bundling>,
    /// The files of drawbar's own an arriving asset is copied from, deleted once it has
    /// landed.
    fetched: std::collections::BTreeMap<u64, Outside>,
    /// The asset each arriving copy moves over the file of another comes from, by the
    /// asset it lands on. It goes only once its copy has landed.
    moving_over: std::collections::BTreeMap<u64, Leaving>,
    /// The asset whose edit each copy keeps, by the copy, with the stamp the copy was made
    /// under. It holds the edit until the copy is in its own file.
    keeping: std::collections::BTreeMap<u64, (Leaving, u64)>,
    /// The asset each overwrite with bytes held whole comes from, by the asset it
    /// overwrites, with the stamp of the save that writes them. It goes only once that
    /// save has landed.
    saving_over: std::collections::BTreeMap<u64, (Leaving, u64)>,
    /// The stamp each asset was saved under when a write of its bytes was queued, until
    /// that write lands.
    writing: std::collections::BTreeMap<u64, u64>,
    /// The files File ▸ Import… picked, not yet taken.
    picked: Vec<Outside>,
    unbundled: Vec<Unbundled>,
    /// Assets whose bytes are still to be decoded, in the order they arrived, and those
    /// asked for first.
    undecoded: VecDeque<u64>,
    hurried: std::cell::RefCell<std::collections::BTreeSet<u64>>,
    /// Unread assets something needs, each with how much, not yet asked of the library,
    /// and those asked and not yet answered.
    wanted: std::cell::RefCell<std::collections::BTreeMap<u64, Need>>,
    asked: std::collections::BTreeSet<u64>,
    /// The selected assets read for the selection, needed whole while they stay
    /// selected.
    selected: std::collections::BTreeSet<u64>,
    /// Decodes running off the frame, each of a few assets, and every asset in them.
    decoding: Vec<Decode>,
    flying: std::collections::BTreeSet<u64>,
    /// The edit an editor made of each asset resting in its file, made over the file it
    /// rests in. See [`Workspace::hold_edit`].
    edits: std::collections::BTreeMap<u64, Held>,
    /// The plan a document holds of each piano library held whole that its bytes do not
    /// hold yet. See [`Workspace::hold_plan`].
    plans: std::collections::BTreeMap<u64, Planned>,
    /// What the file of each asset is known to hold while a save of it is unanswered,
    /// where a save moved its saved baseline away from that.
    on_file: std::collections::BTreeMap<u64, Baseline>,
    /// The baseline each save the store has sent, and not heard back on, carries.
    sent: std::collections::BTreeMap<u64, Baseline>,
    /// The assets whose next save writes what a write of one sound over another put in
    /// place of what the editor held, which is no save of an edit.
    replaced: std::collections::BTreeSet<u64>,
    /// What each document the user changed held first, since they were last taken.
    notes: Vec<Note>,
    /// Counts the calls to [`Workspace::poll`], one a frame, from 1.
    frame: u64,
}

/// An edit of an asset resting in its file, and how far a save of it has got.
struct Held {
    edit: Edit,
    /// Moves whenever the edit does.
    stamp: u64,
    made: Made,
}

/// What file the edit held of an asset is made over.
enum Made {
    /// The file the asset rests in, with the rewrite that writes the edit there or why it
    /// does not apply. `asked` says a save is asked and not yet sent.
    Over {
        over: Arc<OnDisk>,
        rewrite: Result<Arc<Rewrite>, String>,
        asked: bool,
    },
    /// None while the store saves the edit of stamp `sent`, since the file the save writes
    /// is not yet known. `again` says a save was asked since.
    Saving { sent: u64, again: bool },
    /// None until the asset rests in the file a save answered with. `asked` says a save
    /// is to be asked once it is made there.
    Unmade { asked: bool },
    /// A WAV take's marks and settings over the bytes stamped `at`, which hold the audio
    /// of the bytes stamped `over`: laying the take into its bytes to save it keeps the
    /// audio, so the edit stays over `over`. It lies over nothing once the asset holds
    /// other bytes. `changes` says the bytes mark or state something else. `ground` is the
    /// body the take's first edit was made over, while an undo step keeps it, whose audio
    /// the take lies over.
    Laid {
        over: u64,
        at: u64,
        changes: bool,
        ground: std::sync::Weak<[u8]>,
    },
}

/// A plan a document holds of a piano library held whole, apart from its bytes.
struct Planned {
    edit: Edit,
    /// The [`LocalEntity::stamp`] of the body the plan is over.
    over: u64,
    /// A stamp that moves whenever the plan does.
    stamp: u64,
}

impl Held {
    /// Whether an asset holding `stamp` holds this edit apart from its bytes.
    fn pends(&self, stamp: u64) -> bool {
        match self.made {
            Made::Laid { at, changes, .. } => changes && at == stamp,
            Made::Over { .. } | Made::Saving { .. } | Made::Unmade { .. } => true,
        }
    }
}

/// Assets decoded off the frame, each answered with the stamp of the bytes decoded.
struct Decode {
    ids: Vec<u64>,
    job: work::Job<Vec<(u64, u64, Decoded)>>,
}

/// How many decodes run at once, and how many assets and bytes one takes. The browser
/// has one thread, so there one runs inline each frame, and takes less.
#[cfg(not(target_arch = "wasm32"))]
const DECODES: usize = 8;
#[cfg(not(target_arch = "wasm32"))]
const DECODE: (usize, u64) = (64, 16 << 20);
#[cfg(target_arch = "wasm32")]
const DECODES: usize = 1;
#[cfg(target_arch = "wasm32")]
const DECODE: (usize, u64) = (16, 2 << 20);

/// How much something needs an unread asset read, least first: the library reads what
/// is needed most first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Need {
    /// A row in view, which draws what the read finds.
    InView,
    Selected,
    /// It is open, or acted on.
    Now,
}

/// How many files one read asks of the library at most, and how many of their bytes, so
/// a read something waits on goes in behind no more than this.
const READ: (usize, u64) = (32, 8 << 20);

/// A file's checksum being checked off the frame.
struct Checking {
    id: u64,
    file: Arc<OnDisk>,
    job: work::Job<Result<ondisk::Sums, String>>,
}

impl Workspace {
    pub fn new(ctx: egui::Context) -> Workspace {
        let (tx, rx) = std::sync::mpsc::channel();
        Workspace {
            entities: Vec::new(),
            file_asks: Vec::new(),
            link_asks: Default::default(),
            built_asks: Default::default(),
            built: Default::default(),
            at: Default::default(),
            families: Default::default(),
            generations: Default::default(),
            kinds: Default::default(),
            #[cfg(test)]
            families_taken: Default::default(),
            #[cfg(test)]
            kinds_taken: Default::default(),
            #[cfg(test)]
            searched: Default::default(),
            #[cfg(test)]
            selections: Default::default(),
            next_id: 1,
            revision: 0,
            layout: 1,
            ctx,
            tx,
            rx,
            draft: None,
            piano_setup: None,
            piano_build: None,
            piano_ask: None,
            demos: None,
            checks: VecDeque::new(),
            checking: None,
            to_check: Default::default(),
            arriving: Default::default(),
            fetched: Default::default(),
            bundling: None,
            moving_over: Default::default(),
            keeping: Default::default(),
            saving_over: Default::default(),
            writing: Default::default(),
            picked: Vec::new(),
            unbundled: Vec::new(),
            undecoded: VecDeque::new(),
            hurried: Default::default(),
            wanted: Default::default(),
            asked: Default::default(),
            selected: Default::default(),
            decoding: Vec::new(),
            flying: Default::default(),
            edits: Default::default(),
            plans: Default::default(),
            on_file: Default::default(),
            sent: Default::default(),
            replaced: Default::default(),
            notes: Vec::new(),
            frame: 1,
        }
    }

    /// The context the app draws in, for acts that need the window and not the list.
    pub fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    /// Counts changes to the list, not to any one asset.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Counts changes to which assets are listed and to their names and paths, so a view
    /// of where they are is taken again only when it would differ.
    pub fn layout(&self) -> u64 {
        self.layout
    }

    /// The families of the listed assets, in [`accept::Family::ALL`] order.
    ///
    /// Files that name no family (the shared library formats, the carriers, bytes that
    /// did not decode) add none, so a list of samples spans no families. Taken again only
    /// when the list or one of its assets changes.
    pub fn families_present(&self) -> Vec<accept::Family> {
        self.taken(&self.families, || {
            #[cfg(test)]
            self.families_taken.set(self.families_taken.get() + 1);
            let here: std::collections::HashSet<accept::Family> =
                self.listed().filter_map(LocalEntity::family).collect();
            accept::Family::ALL
                .into_iter()
                .filter(|family| here.contains(family))
                .collect()
        })
    }

    /// The sample generations of the listed assets, sorted, cached as the families are.
    pub fn generations_present(&self) -> Vec<&'static str> {
        self.taken(&self.generations, || {
            let mut here: Vec<&'static str> =
                self.listed().filter_map(LocalEntity::generation).collect();
            here.sort_unstable();
            here.dedup();
            here
        })
    }

    /// The kinds of the listed assets, in [`crate::browser::Kind::ALL`] order, cached as
    /// the families are.
    pub fn kinds(&self) -> Vec<crate::browser::Kind> {
        use crate::browser::Kind;
        self.taken(&self.kinds, || {
            #[cfg(test)]
            self.kinds_taken.set(self.kinds_taken.get() + 1);
            let mut here = Vec::new();
            for kind in self.listed().map(Kind::of) {
                if !here.contains(&kind) {
                    here.push(kind);
                }
            }
            Kind::ALL
                .into_iter()
                .filter(|kind| here.contains(kind))
                .collect()
        })
    }

    /// What `held` last took, or `take` again where the list has changed since.
    fn taken<T: Clone>(&self, held: &std::cell::RefCell<Taken<T>>, take: impl FnOnce() -> T) -> T {
        let now = Some((self.revision, self.layout));
        let mut held = held.borrow_mut();
        if held.at != now {
            *held = Taken {
                at: now,
                value: take(),
            };
        }
        held.value.clone()
    }

    /// Record a change to which assets are held, or to their names or paths.
    fn moved(&mut self) {
        self.revision += 1;
        self.layout += 1;
    }

    /// Where each id sits in the list, taken again where the layout moved since.
    fn positions(&self) -> std::cell::RefMut<'_, (u64, std::collections::HashMap<u64, usize>)> {
        let mut at = self.at.borrow_mut();
        if at.0 != self.layout {
            #[cfg(test)]
            self.searched.set(self.searched.get() + 1);
            let positions = self.entities.iter().enumerate();
            *at = (
                self.layout,
                positions
                    .map(|(position, entity)| (entity.id, position))
                    .collect(),
            );
        }
        at
    }

    /// Where `id` sits in the list.
    fn position(&self, id: u64) -> Option<usize> {
        let at = self.positions();
        // A change to the list that did not bump the layout is caught here: the list is
        // searched rather than another asset handed back.
        match at.1.get(&id) {
            Some(&position)
                if self
                    .entities
                    .get(position)
                    .is_some_and(|held| held.id == id) =>
            {
                Some(position)
            }
            _ => {
                #[cfg(test)]
                self.searched.set(self.searched.get() + 1);
                self.entities.iter().position(|held| held.id == id)
            }
        }
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut LocalEntity> {
        let position = self.position(id)?;
        self.entities.get_mut(position)
    }

    /// Everything held in memory, views included. The local **list** is
    /// [`Workspace::listed`].
    pub fn entities(&self) -> &[LocalEntity] {
        &self.entities
    }

    /// What "This computer" shows: everything except the views of a slot.
    pub fn listed(&self) -> impl Iterator<Item = &LocalEntity> {
        self.entities.iter().filter(|e| e.kept)
    }

    pub fn get(&self, id: u64) -> Option<&LocalEntity> {
        self.entities.get(self.position(id)?)
    }

    /// Whether this is a view of a slot and not on this computer.
    pub fn is_view(&self, id: u64) -> bool {
        self.get(id).is_some_and(|entity| !entity.kept)
    }

    /// Take a copy of a slot without putting it in the local list. It goes when its tab
    /// closes.
    pub fn view(&mut self, name: String, origin: Origin, bytes: Vec<u8>, log: &mut Log) -> u64 {
        let (id, _) = self.add(name, origin, bytes, log);
        let Some(entity) = self.get_mut(id) else {
            return id;
        };
        entity.kept = false;
        let where_ = match entity.origin.slot() {
            Some((class, at)) => crate::strings::place(class, at),
            None => "the instrument".to_string(),
        };
        log.say(format!(
            "Viewing {where_}. “{}” is not kept on this computer.",
            entity.name
        ));
        id
    }

    /// Note the name of the slot a view shows, as a read of it reports, or a write of the
    /// view or a rename of the slot leaves it.
    pub fn note_slot_name(&mut self, id: u64, name: &str) {
        if let Some(entity) = self.get_mut(id).filter(|entity| !entity.kept) {
            entity.slot_name = Some(name.trim().to_string());
        }
    }

    /// The view of a slot, if one is open. A slot has at most one: a second would be two
    /// working copies of one place, editable apart and both sendable back to it.
    pub fn view_of(&self, class: ObjectClass, at: Location) -> Option<u64> {
        self.entities
            .iter()
            .find(|e| !e.kept && e.origin.slot() == Some((class, at)))
            .map(|e| e.id)
    }

    /// Promote a view into the local list, with its edits and its place in the queue.
    pub fn keep(&mut self, id: u64, log: &mut Log) {
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        if std::mem::replace(&mut entity.kept, true) {
            return;
        }
        let name = entity.name.clone();
        if entity.path.is_some() {
            self.file_asks.push(FileAsk::Save(id));
        }
        self.moved();
        log.say(format!("“{name}” is on this computer."));
    }

    /// Drop the views no open tab shows anymore, except those holding changes.
    ///
    /// ⚠️ A view is the only copy of what it holds: nothing lists it and the store skips
    /// it. An edited or owed view is promoted into the list instead, and only an
    /// untouched one is dropped.
    pub fn close_views(
        &mut self,
        open: impl Fn(u64) -> bool,
        queue: &Queue,
        log: &mut Log,
    ) -> Vec<u64> {
        let mut rescued = Vec::new();
        let mut kept = Vec::new();
        let before = self.entities.len();
        self.entities.retain_mut(|entity| {
            if entity.kept || open(entity.id) {
                return true;
            }
            if !precious(entity, queue) {
                return false;
            }
            entity.kept = true;
            rescued.push(entity.name.clone());
            kept.push(entity.id);
            true
        });
        for name in &rescued {
            log.say(format!(
                "“{name}” is kept on this computer because it has changes the instrument \
                 does not."
            ));
        }
        if self.entities.len() == before && rescued.is_empty() {
            return kept;
        }
        self.moved();
        kept
    }

    /// The kinds the assets' links are stored for, of the keyboards that may be
    /// `keyboard`.
    pub fn kinds_of(&self, keyboard: &Keyboard) -> BTreeSet<u16> {
        let links = self.entities.iter().flat_map(|entity| &entity.links);
        links
            .filter(|link| link.keyboard.may_be(keyboard))
            .filter_map(|link| link.keyboard.kind)
            .collect()
    }

    /// Link an asset to a slot on `keyboard`, in place of any link it had there, and
    /// unlink every other asset from that slot, but for one whose link may be another
    /// keyboard's. A view of a slot keeps no links.
    pub fn link(&mut self, id: u64, keyboard: &Keyboard, held: link::Held) {
        let Some(entity) = self.get(id).filter(|entity| entity.kept) else {
            return;
        };
        let stored = entity.stored_as(keyboard);
        let sure = stored.kind.is_some() || self.kinds_of(&stored).len() < 2;
        let there = |entity: &&LocalEntity| {
            let link = entity.link_on(keyboard);
            let link = link.filter(|link| sure && link.keyboard.may_be(&stored));
            let other = link.and_then(|link| link.held.as_ref());
            other.is_some_and(|other| other.class() == held.class() && other.spot == held.spot)
        };
        let others = self.entities.iter().filter(|entity| entity.id != id);
        let others: Vec<u64> = others.filter(there).map(|entity| entity.id).collect();
        for other in others {
            self.unlink(other, keyboard);
        }
        self.set_link(id, keyboard, Some(Some(held)));
    }

    /// Unlink an asset from `keyboard`.
    pub fn unlink(&mut self, id: u64, keyboard: &Keyboard) {
        self.set_link(id, keyboard, None);
    }

    /// Keep an asset off `keyboard`: nothing links it there again on its own.
    pub fn keep_off(&mut self, id: u64, keyboard: &Keyboard) {
        self.set_link(id, keyboard, Some(None));
    }

    /// Store with `keyboard`'s kind what an asset holds there under none.
    pub fn claim_link(&mut self, id: u64, keyboard: &Keyboard) {
        let link = self.get(id).and_then(|entity| entity.link_on(keyboard));
        if let Some(held) = link.map(|link| link.held.clone()) {
            self.set_link(id, keyboard, Some(held));
        }
    }

    /// The asset linked to the slot of `class` at `spot` on `keyboard`: one linked for
    /// exactly that keyboard before one that may be another's.
    pub fn linked_at(
        &self,
        keyboard: &Keyboard,
        class: ObjectClass,
        spot: &link::Spot,
    ) -> Option<u64> {
        let there = |entity: &&LocalEntity| {
            let held = entity.held_on(keyboard);
            held.is_some_and(|held| held.class() == class && held.spot == *spot)
        };
        let exact = |entity: &&LocalEntity| {
            let link = entity.link_on(keyboard);
            link.is_some_and(|link| link.keyboard == *keyboard)
        };
        let linked = || self.entities.iter().filter(there);
        let first = linked().find(exact).or_else(|| linked().next());
        first.map(|entity| entity.id)
    }

    /// Follow slots of `class` that drawbar moved or renamed on `keyboard`. Every move
    /// happens at once, so a swap moves both links.
    pub fn respot(&mut self, keyboard: &Keyboard, class: ObjectClass, moves: &[Moved]) {
        let moved: Vec<(u64, Option<link::Held>)> = self
            .entities
            .iter()
            .filter_map(|entity| {
                let held = entity
                    .held_on(keyboard)
                    .filter(|held| held.class() == class)?;
                let (_, to, name) = moves.iter().find(|(from, ..)| *from == held.spot)?;
                let held = to.clone().map(|to| held.moved(to, name.as_deref()));
                Some((entity.id, held))
            })
            .collect();
        for (id, held) in moved {
            self.set_link(id, keyboard, held.map(Some));
        }
    }

    /// Store `held` for an asset on `keyboard` in place of what [`LocalEntity::link_on`]
    /// says is stored there, or nothing. A kind either of the two knows is kept. A link
    /// stored for no kind goes once `keyboard`'s is known, but a keep-off stays: it may be
    /// another keyboard's.
    fn set_link(&mut self, id: u64, keyboard: &Keyboard, held: Option<Option<link::Held>>) {
        let Some(entity) = self.get_mut(id).filter(|entity| entity.kept) else {
            return;
        };
        let was = entity.link_on(keyboard).map(|link| link.keyboard.clone());
        let keyboard = entity.stored_as(keyboard);
        let goes = |link: &Link| {
            let of = &link.keyboard;
            let any = of.kind.is_none() && of.may_be(&keyboard);
            let stays = any && keyboard.kind.is_some() && link.held.is_none();
            !stays && (any || Some(of) == was.as_ref())
        };
        let (gone, mut links): (Vec<Link>, Vec<Link>) =
            entity.links.iter().cloned().partition(goes);
        links.extend(held.map(|held| Link {
            keyboard: keyboard.clone(),
            held,
        }));
        links.sort();
        if links == entity.links {
            return;
        }
        entity.links = links;
        let asked = self.link_asks.entry(id).or_default();
        asked.extend(gone.into_iter().map(|link| link.keyboard));
        asked.insert(keyboard);
        self.revision += 1;
    }

    /// Show the links the library keeps for an asset, asking for nothing.
    pub(crate) fn follow_links(&mut self, id: u64, links: Vec<Link>) {
        let Some(entity) = self.get_mut(id).filter(|entity| entity.links != links) else {
            return;
        };
        entity.links = links;
        self.revision += 1;
    }

    /// The assets whose links changed since the last call, with the keyboards each
    /// changed on.
    pub fn take_link_asks(&mut self) -> LinkAsks {
        std::mem::take(&mut self.link_asks)
    }

    /// Have the library keep, with the save of the piano library asset `library` that
    /// lands, that it was built from those of the WAV assets `wavs` in the library, and
    /// say how many are not.
    pub fn note_built_from(&mut self, library: u64, wavs: Vec<u64>) -> usize {
        let held = wavs
            .iter()
            .filter_map(|wav| self.get(*wav).filter(|asset| asset.kept));
        let held: Vec<(u64, String)> = held.map(|asset| (asset.id, asset.name.clone())).collect();
        let outside = wavs.len() - held.len();
        if !held.is_empty() {
            self.built_asks.insert(library, held);
        }
        outside
    }

    /// The WAV assets the piano library asset `library` was built from, for its save.
    pub(crate) fn built_from_asked(&self, library: u64) -> Option<Vec<(u64, String)>> {
        self.built_asks.get(&library).cloned()
    }

    /// Leave `wavs` out of what the piano library asset `library` is to name, and let go
    /// of an ask left naming none. The name of each left out.
    pub(crate) fn drop_built_from_wavs(&mut self, library: u64, wavs: &[u64]) -> Vec<String> {
        let Some(asked) = self.built_asks.get_mut(&library) else {
            return Vec::new();
        };
        let (dropped, kept): (Vec<_>, Vec<_>) =
            asked.drain(..).partition(|(wav, _)| wavs.contains(wav));
        *asked = kept;
        if asked.is_empty() {
            self.built_asks.remove(&library);
        }
        dropped.into_iter().map(|(_, name)| name).collect()
    }

    /// Ask again for a save of the asset `id`, kept here with a file, as it stands.
    pub(crate) fn save_again(&mut self, id: u64) {
        let kept = self
            .get(id)
            .filter(|asset| asset.kept && asset.path.is_some());
        if kept.is_some() {
            self.file_asks.push(FileAsk::Save(id));
        }
    }

    /// Let go of what `library` is to name: the library named it, or whether it did is
    /// unheard, or it could not be named.
    pub(crate) fn drop_built_from(&mut self, library: u64) {
        self.built_asks.remove(&library);
    }

    /// Show what the library keeps of the WAVs each piano library was built from.
    pub(crate) fn follow_built(&mut self, built: BTreeMap<u64, Vec<BuiltFrom>>) {
        if built != self.built {
            self.built = built;
            self.revision += 1;
        }
    }

    /// The WAVs the piano library asset `id` was built from.
    pub fn built_from(&self, id: u64) -> &[BuiltFrom] {
        self.built.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The piano library assets built from the WAV asset `id`, by where their files are.
    pub fn built_into(&self, id: u64) -> Vec<u64> {
        let built = self.built.iter();
        let built = built.filter(|(_, wavs)| wavs.iter().any(|wav| wav.wav == Some(id)));
        let mut built: Vec<u64> = built.map(|(library, _)| *library).collect();
        built.sort_by_cached_key(|library| {
            let asset = self.get(*library);
            asset.map(|asset| (asset.path.clone(), asset.name.clone()))
        });
        built
    }

    /// Rename an asset held here. Nothing leaves this computer.
    pub fn rename(&mut self, id: u64, name: String) {
        if let Some(entity) = self.get_mut(id) {
            entity.set_name(name);
            self.moved();
        }
    }

    /// Put an asset's file at `path`, which also names it: its first file, or a move of
    /// the one it has.
    pub fn place(&mut self, id: u64, path: LibPath) {
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        entity.set_name(path.leaf().to_string());
        let from = entity.path.replace(path.clone());
        let ask = match (entity.kept, from) {
            (false, _) => None,
            (true, None) => Some(FileAsk::Save(id)),
            (true, Some(from)) => (from != path).then_some(FileAsk::Move { id, from }),
        };
        self.file_asks.extend(ask);
        self.moved();
    }

    /// Show when the library's listing says an asset's file was last modified, or that it
    /// lists no file for it.
    pub fn dated(&mut self, id: u64, modified: Option<u64>) {
        let Some(entity) = self
            .get_mut(id)
            .filter(|entity| entity.modified != modified)
        else {
            return;
        };
        entity.modified = modified;
        self.revision += 1;
    }

    /// Show an asset's file where the library found it, asking for nothing.
    pub fn follow(&mut self, id: u64, path: LibPath) {
        if let Some(entity) = self.get_mut(id) {
            entity.set_name(path.leaf().to_string());
            entity.path = Some(path);
            self.moved();
            self.check_again(id);
        }
    }

    /// The library moved a file or folder to `to`: check again each asset there whose
    /// check may have looked for its file where it was.
    pub fn landed_at(&mut self, to: &LibPath) {
        let there = |entity: &&LocalEntity| entity.path.as_ref().is_some_and(|at| at.is_in(to));
        let ids: Vec<u64> = self.entities.iter().filter(there).map(|e| e.id).collect();
        for id in ids {
            self.check_again(id);
        }
    }

    /// Check an asset resting in its file again where its check failed, or has begun and
    /// not answered.
    fn check_again(&mut self, id: u64) {
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        let Content::Resting { file, check } = &mut entity.saved.content else {
            return;
        };
        if !matches!(check, Check::Failed(_) | Check::Checking { .. }) {
            return;
        }
        let file = file.clone();
        if let Check::Failed(_) = check {
            *check = Check::Unchecked;
        }
        if !self.checks.iter().any(|(queued, _)| *queued == id) {
            self.check(id, file);
        }
    }

    /// Whether an asset's file is being copied in, or written over by another or over
    /// another's.
    pub fn overwriting(&self, id: u64) -> bool {
        let leaves = |leaving: &Leaving| leaving.from == id;
        self.arriving.contains_key(&id)
            || self.moving_over.contains_key(&id)
            || self.saving_over.contains_key(&id)
            || self.moving_over.values().any(leaves)
            || self
                .saving_over
                .values()
                .any(|(leaving, _)| leaves(leaving))
    }

    /// Whether a change to an asset's file is asked and not yet taken.
    pub fn asks_of(&self, id: u64) -> bool {
        self.file_asks.iter().any(|ask| ask.names(id))
    }

    /// The changes to files asked for since the last call, in order.
    pub fn take_file_asks(&mut self) -> Vec<FileAsk> {
        std::mem::take(&mut self.file_asks)
    }

    /// Forget where an asset's file was to go, so it is placed again under a free name.
    pub fn unplace(&mut self, id: u64) {
        if let Some(entity) = self.get_mut(id) {
            entity.path = None;
            self.moved();
        }
    }

    /// Move every asset under the folder `from` to the same place under `to`.
    pub fn relocate(&mut self, from: &LibPath, to: &LibPath) {
        for entity in &mut self.entities {
            if let Some(moved) = entity.path.as_ref().and_then(|at| at.moved(from, to)) {
                entity.set_name(moved.leaf().to_string());
                entity.path = Some(moved);
            }
        }
        self.moved();
    }

    /// Take bytes that were saved over this asset's file from outside the app. They are
    /// both what it holds and what it was saved as.
    ///
    /// ⚠️ Only for an asset with nothing unsaved. Over an unsaved edit, see
    /// [`Workspace::rebase`].
    pub fn adopt(&mut self, id: u64, bytes: Vec<u8>, log: &mut Log) {
        self.replace_bytes(id, bytes, Cause::Follow, log);
        self.settle_saved(id);
        self.forget_saves(id);
    }

    /// [`Workspace::adopt`] for a file left on disk: the asset rests in it.
    pub fn adopt_file(&mut self, id: u64, file: Arc<OnDisk>) {
        let stamp = self.stamp();
        self.rest(id, file, stamp);
        self.forget_saves(id);
    }

    /// Let go of what is kept of an asset's saves unanswered: its saved baseline is what a
    /// read of its file found, whatever they answer, or it is gone.
    fn forget_saves(&mut self, id: u64) {
        self.on_file.remove(&id);
        self.sent.remove(&id);
    }

    /// Make `theirs` the saved baseline, and keep what the asset holds, which is unsaved
    /// where it differs from them: the next save writes it over them, and a revert takes
    /// them. A WAV's take is laid into its bytes, which it holds as a body from then on.
    /// An asset resting in its file adopts them instead, and the edit held of it is made
    /// again over them. Bytes it was saved as leave the baseline, and its stamp, as
    /// they are.
    ///
    /// ⚠️ Compares two bodies, so it runs only when a file is read again.
    pub fn rebase(&mut self, id: u64, theirs: Vec<u8>, log: &mut Log) {
        if !self.apart(id) {
            return self.adopt(id, theirs, log);
        }
        if self
            .get(id)
            .is_some_and(|entity| entity.saved.holds(&theirs))
        {
            return self.forget_saves(id);
        }
        self.lay_body(id);
        let stamp = self.stamp_for(id, &theirs);
        if let Some(entity) = self.get_mut(id) {
            entity.resave(Baseline::read(theirs.into(), stamp));
        }
        // Over the bytes it already holds, the asset is saved and no stamp moved.
        self.forget_saves(id);
        self.revision += 1;
    }

    /// [`Workspace::rebase`] onto a file left on disk.
    pub fn rebase_file(&mut self, id: u64, theirs: Arc<OnDisk>) {
        if !self.apart(id) {
            return self.adopt_file(id, theirs);
        }
        let stamp = self.stamp();
        if let Some(entity) = self.get_mut(id) {
            entity.resave(Baseline::on_disk(theirs.clone(), stamp));
        }
        self.check(id, theirs);
        self.forget_saves(id);
    }

    /// Note that the store sends a save of an asset's saved baseline: over its file, or,
    /// without `over`, as a file where none is known. Returns whether it saves what the
    /// editor held, rather than what a write of one sound over another put in its place.
    pub(crate) fn send_save(&mut self, id: u64, over: bool) -> bool {
        let edited = !self.replaced.remove(&id);
        let Some(saved) = self.get(id).map(|entity| entity.saved.clone()) else {
            return edited;
        };
        self.sent.insert(id, saved);
        if !over {
            self.on_file.remove(&id);
        }
        edited
    }

    /// The store writes nothing for a save asked of an asset: its file holds the saved
    /// baseline already, or it has no file to write.
    pub(crate) fn skip_save(&mut self, id: u64) {
        self.replaced.remove(&id);
        if !self.sent.contains_key(&id) {
            self.on_file.remove(&id);
        }
    }

    /// Whether a save of an asset is asked and may still be answered: sent, or not yet
    /// taken by the store.
    pub(crate) fn saves_asked(&self, id: u64) -> bool {
        self.sent.contains_key(&id) || self.file_asks.contains(&FileAsk::Save(id))
    }

    /// What an asset's file is known to hold: what a save asked and not answered
    /// displaced, or else what the asset was saved as.
    pub fn filed(&self, id: u64) -> Option<&Baseline> {
        let saved = || self.get(id).map(|entity| &entity.saved);
        self.on_file.get(&id).or_else(saved)
    }

    /// Whether an asset holds what its file does not: it is unsaved, or a save of it is
    /// asked and not answered.
    pub fn unfiled(&self, id: u64) -> bool {
        let Some(entity) = self.get(id) else {
            return false;
        };
        let filed = self.filed(id).map(Baseline::stamp);
        entity.is_unsaved() || filed != Some(entity.saved.stamp)
    }

    /// The file an asset rests in was read again and holds what it held: the asset rests
    /// in it under the stamp it had, and an edit held of it is made again over it. A save
    /// asked of that edit and not sent stays asked, since the file is the one it was
    /// asked of.
    pub fn rest_again(&mut self, id: u64, file: Arc<OnDisk>) {
        let entity = self.get(id).filter(|entity| entity.rests().is_some());
        let Some(stamp) = entity.map(|entity| entity.saved.stamp) else {
            return;
        };
        let asked = (self.edits.get(&id))
            .is_some_and(|held| matches!(held.made, Made::Over { asked: true, .. }));
        self.rest(id, file, stamp);
        if asked {
            self.save_edit(id);
        }
    }

    /// An asset's file now holds `baseline`, as the library's undo or redo of a save left
    /// it. What the asset holds stays, and is unsaved where it is not that.
    pub fn refile(&mut self, id: u64, baseline: Baseline) {
        if self.on_file.contains_key(&id) || self.sent.contains_key(&id) {
            self.on_file.insert(id, baseline);
            self.revision += 1;
        } else {
            self.resave_as(id, baseline);
        }
    }

    /// [`Workspace::refile`] with the bytes a read found in the file.
    pub fn refile_bytes(&mut self, id: u64, theirs: Vec<u8>) {
        let stamp = self.stamp();
        self.refile(id, Baseline::read(theirs.into(), stamp));
    }

    /// A save of an asset landed. A newer saved baseline still to be written leaves its
    /// file known to hold what that save carried.
    pub fn save_landed(&mut self, id: u64) {
        let Some(sent) = self.sent.remove(&id) else {
            return;
        };
        match self.newer_than(id, &sent) {
            true => self.on_file.insert(id, sent),
            false => self.on_file.remove(&id),
        };
    }

    /// How many assets something is kept of for saves not answered.
    #[cfg(test)]
    pub(crate) fn saves_unanswered(&self) -> usize {
        let mut ids: std::collections::BTreeSet<&u64> = self.on_file.keys().collect();
        ids.extend(self.sent.keys());
        ids.len()
    }

    /// Whether an asset's saved baseline has moved on from `sent`.
    fn newer_than(&self, id: u64, sent: &Baseline) -> bool {
        self.get(id)
            .is_some_and(|entity| entity.saved.stamp != sent.stamp)
    }

    /// A save of an asset did not land, and returns whether a save of a newer saved
    /// baseline still waits, which goes ahead. Otherwise its saved baseline is what its
    /// file is known to hold again, or, where nothing is known of the file, the asset
    /// counts as unsaved. One resting in its file holds what the file holds, and an edit
    /// held over it stays unsaved.
    pub fn unsave(&mut self, id: u64) -> bool {
        self.edit_not_saved(id);
        let sent = self.sent.remove(&id);
        if sent.is_some_and(|sent| self.newer_than(id, &sent)) {
            return true;
        }
        if let Some(on_file) = self.on_file.remove(&id) {
            self.resave_as(id, on_file);
            return false;
        }
        self.unfile(id);
        false
    }

    /// What an asset's file holds is not known: the asset counts as unsaved until a read
    /// of the file finds what it holds. One a save of is asked and not answered counts so
    /// already, and one resting in its file holds what the file holds.
    pub fn unfile(&mut self, id: u64) {
        if !self.apart(id) || self.on_file.contains_key(&id) || self.sent.contains_key(&id) {
            return;
        }
        let stamp = self.stamp();
        if let Some(entity) = self.get_mut(id) {
            if !entity.is_unsaved() {
                entity.resave(Baseline::new(entity.saved.content.clone(), stamp));
            }
        }
    }

    /// Count an asset saved as `saved`, which its file holds. One whose bytes are those
    /// takes their stamp, or rests in the file, as a revert would leave it.
    ///
    /// ⚠️ Compares two bodies, so it runs only when a save is refused, undone or redone,
    /// or a read finds the file holding what an unsaved asset was saved as.
    fn resave_as(&mut self, id: u64, saved: Baseline) {
        if !self.apart(id) {
            return;
        }
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        let same = saved.holds(&entity.bytes);
        entity.resave(saved);
        let (was, stamp) = (entity.stamp, entity.saved.stamp);
        match (same, entity.saved.file().cloned()) {
            (false, _) => {}
            (true, Some(file)) => self.rest(id, file, stamp),
            (true, None) => {
                entity.bytes = entity.saved.bytes().clone();
                entity.stamp = stamp;
                // A take over the bytes lies over them under the stamp they are known by.
                if let Some(Held {
                    made: Made::Laid { at, .. },
                    ..
                }) = self.edits.get_mut(&id)
                {
                    if *at == was {
                        *at = stamp;
                    }
                }
            }
        }
        self.revision += 1;
    }

    /// Whether an asset's bytes stand apart from what it was saved as, so that its saved
    /// baseline can move away from them. One resting in its file holds nothing apart from
    /// the file, and is never read whole to make it so.
    fn apart(&self, id: u64) -> bool {
        self.get(id).is_none_or(|entity| entity.rests().is_none())
    }

    /// Leave an asset's bytes in `file`, which holds them, under `stamp`, and check the
    /// file's checksum off the frame.
    fn rest(&mut self, id: u64, file: Arc<OnDisk>, stamp: u64) {
        let checked = self.get(id).is_some_and(|held| {
            matches!(
                held.saved.content,
                Content::Resting {
                    check: Check::Checking { .. } | Check::Checked(_) | Check::Failed(_),
                    ..
                }
            )
        });
        // A file it was checked over is checked again where it rests now.
        let wanted = self.to_check.get_mut().remove(&id);
        self.swap(id, |held| {
            LocalEntity::resting(
                id,
                held.name.clone(),
                held.origin.clone(),
                file.clone(),
                stamp,
            )
        });
        if wanted || checked {
            self.check(id, file);
        }
        self.follow_edit(id);
    }

    /// Put `made` in place of an asset, keeping what an asset keeps whatever bytes it
    /// holds: where its file is and when the listing dates it, whether it is kept, the name
    /// of the slot it shows, its links and its pending edit.
    fn swap(&mut self, id: u64, made: impl FnOnce(&LocalEntity) -> LocalEntity) {
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        let made = made(entity);
        *entity = LocalEntity {
            path: entity.path.take(),
            modified: entity.modified,
            kept: entity.kept,
            slot_name: entity.slot_name.take(),
            links: std::mem::take(&mut entity.links),
            pending: entity.pending,
            seen: entity.seen.clone(),
            ..made
        };
        self.revision += 1;
    }

    /// Check the checksum of `file`, which holds an asset's saved bytes, once the checks
    /// before it have answered.
    fn check(&mut self, id: u64, file: Arc<OnDisk>) {
        let content = self.get_mut(id).map(|entity| &mut entity.saved.content);
        if let Some(Content::Resting {
            check: check @ Check::Unchecked,
            ..
        }) = content
        {
            *check = Check::Checking { reported: None };
        }
        self.checks.push_back((id, file));
        self.next_check();
    }

    /// Start the checks asked for of assets now resting unchecked in their files, and
    /// let go of those asked for that hold nothing left to check.
    fn start_checks(&mut self) {
        let asked = std::mem::take(self.to_check.get_mut());
        for id in asked {
            let Some(entity) = self.get(id) else {
                continue;
            };
            if entity.unread() {
                self.to_check.get_mut().insert(id);
                continue;
            }
            let file = entity.saved.file().cloned();
            if let (Some(file), VerifyState::Unchecked) = (file, entity.saved.verify()) {
                self.check(id, file);
            }
        }
    }

    fn next_check(&mut self) {
        if self.checking.is_some() {
            return;
        }
        let Some((id, file)) = self.checks.pop_front() else {
            return;
        };
        let job = file.verify(&self.ctx);
        self.checking = Some(Checking { id, file, job });
    }

    /// Fold in the check that has answered, where one has, and start the next.
    fn checked(&mut self, answer: work::Answer<Result<ondisk::Sums, String>>, log: &mut Log) {
        let answer = match answer {
            work::Answer::Running => return,
            work::Answer::Answered(answer) => answer,
            work::Answer::Died => Err("the check stopped without an answer".to_string()),
        };
        let Some(Checking { id, file, .. }) = self.checking.take() else {
            return;
        };
        let answer = answer.and_then(|sums| Container::of_file(&file, sums));
        self.next_check();
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        // An answer about a file the asset no longer stands on is dropped.
        let Content::Resting { file: held, check } = &mut entity.saved.content else {
            return;
        };
        if !Arc::ptr_eq(held, &file) {
            return;
        }
        *check = match &answer {
            Ok(container) if container.checksum_ok => Check::Checked(container.clone()),
            Ok(_) => Check::Failed("the stored checksum does not match the body".into()),
            Err(why) => Check::Failed(why.clone()),
        };
        let verify = entity.saved.verify();
        let name = entity.name.clone();
        match &verify {
            VerifyState::Checked => log.info(format!(
                "{name}: {} ({} bytes), checksum ok",
                file.index.tag(),
                file.len
            )),
            other => log.warn(format!(
                "{name}: verify {}: {}",
                other.badge(),
                other.detail()
            )),
        }
        // An edit made while the file was checked has a decode and a verify of its own.
        if entity.rests().is_some() {
            entity.parse_error = match &verify {
                VerifyState::Failed(why) => Some(why.clone()),
                _ => None,
            };
            entity.container = answer.ok();
            entity.verify = VerifyState::Reading;
        }
        self.revision += 1;
    }

    /// How many assets something needs that are still being read or decoded.
    pub fn reading(&self) -> usize {
        let undecoded = |entity: &LocalEntity| entity.reading() && !entity.unread();
        let decoding = self.entities.iter().filter(|entity| undecoded(entity));
        let asked = self.asked.iter().filter_map(|id| self.get(*id));
        let asked = asked.filter(|entity| !undecoded(entity));
        decoding.count() + asked.count() + self.wanted.borrow().len()
    }

    /// Something needs `id` whole: it is open, or acted on. One not read yet is asked of
    /// the library ahead of everything else, and one not decoded yet is decoded ahead of
    /// the others. It is not let go for room until a frame passes without it being
    /// needed.
    pub fn hurry(&self, id: u64) {
        self.need(id, Need::Now);
    }

    /// These assets are selected, in place of those selected before: as
    /// [`Workspace::hurry`] while they stay selected, read after what is open or acted
    /// on, but for a WAV, which only what opens or acts on it reads. One whose need was
    /// let go before its read, as when a read in the background was refused for room, is
    /// asked for again.
    pub fn select(&mut self, ids: impl IntoIterator<Item = u64>) {
        #[cfg(test)]
        self.selections.set(self.selections.get() + 1);
        self.selected = ids.into_iter().collect();
        for id in &self.selected {
            self.need(*id, Need::Selected);
        }
    }

    /// Whether a selected asset waits on a read that is neither wanted nor asked for.
    fn unasked_selected(&self, id: u64) -> bool {
        let Some(entity) = self.get(id) else {
            return false;
        };
        let remembered = matches!(entity.verify(), VerifyState::Remembered(_));
        let reads = entity.unread() && (entity.reading() || remembered);
        let reads = reads && entity.read_when_selected();
        reads
            && !self.arriving.contains_key(&id)
            && !self.asked.contains(&id)
            && !self.wanted.borrow().contains_key(&id)
    }

    /// Each of these assets is a row a list draws. A row draws what a summary remembers,
    /// so only one with nothing remembered is read for it, after what is open, acted on
    /// or selected, and only while it is drawn; otherwise as [`Workspace::hurry`].
    pub fn in_view(&self, ids: impl IntoIterator<Item = u64>) {
        for id in ids {
            self.need(id, Need::InView);
        }
    }

    fn need(&self, id: u64, need: Need) {
        let Some(entity) = self.get(id) else {
            return;
        };
        if self.arriving.contains_key(&id) {
            return;
        }
        entity.seen.set(self.frame);
        if need == Need::Now {
            self.check_soon(id);
        }
        let whole = match need {
            Need::InView => false,
            Need::Selected => entity.read_when_selected(),
            Need::Now => true,
        };
        let remembered = matches!(entity.verify(), VerifyState::Remembered(_));
        if !entity.reading() && !(whole && remembered) {
            return;
        }
        if !entity.unread() {
            self.hurried.borrow_mut().insert(id);
            return;
        }
        if self.asked.contains(&id) {
            return;
        }
        let mut wanted = self.wanted.borrow_mut();
        let held = wanted.get(&id).copied();
        if held.is_none_or(|held| held < need) {
            wanted.insert(id, need);
            self.ctx.request_repaint();
        }
    }

    /// Let go of the reads of `ids` wanted and not asked of the library yet, which what
    /// wanted them needs no more. A need renewed each frame, as an open document's, asks
    /// again. ⚠️ One asked for once, as restoring a kept draft's, is let go with them.
    pub fn unwant(&self, ids: impl IntoIterator<Item = u64>) {
        let mut wanted = self.wanted.borrow_mut();
        for id in ids {
            wanted.remove(&id);
        }
    }

    /// The unread assets the library is now asked for: those needed most, a read's worth
    /// of them. A row no longer drawn is not read for it.
    pub fn take_wanted(&mut self) -> Vec<u64> {
        let lost: Vec<u64> = self
            .selected
            .iter()
            .copied()
            .filter(|id| self.unasked_selected(*id))
            .collect();
        self.wanted
            .get_mut()
            .extend(lost.into_iter().map(|id| (id, Need::Selected)));
        let mut wanted = self.wanted.borrow_mut();
        wanted.retain(|id, need| {
            *need != Need::InView || self.get(*id).is_some_and(|entity| self.needed_now(entity))
        });
        let Some(most) = wanted.values().max().copied() else {
            return Vec::new();
        };
        let (files, bytes) = READ;
        let mut taken = Vec::new();
        let mut held = 0;
        for (id, _) in wanted.iter().filter(|(_, need)| **need == most) {
            if taken.len() == files || held >= bytes {
                break;
            }
            held += self.get(*id).map_or(0, LocalEntity::size);
            taken.push(*id);
        }
        for id in &taken {
            wanted.remove(id);
        }
        drop(wanted);
        self.asked.extend(taken.iter().copied());
        taken
    }

    /// Whether `id` is wanted or asked of the library and not yet answered.
    #[cfg(test)]
    pub fn wanted(&self, id: u64) -> bool {
        self.wanted.borrow().contains_key(&id) || self.asked.contains(&id)
    }

    /// Whether any read asked of the library is still to be answered.
    #[cfg(test)]
    pub fn asking(&self) -> bool {
        !self.asked.is_empty()
    }

    /// The library's answer to an asset asked for: its bytes, decoded off the frame, ahead
    /// of anything else waiting where something needs it now, or the file it rests in, or
    /// nothing, when the library no longer has its file and it stays unread. They are
    /// what it was saved as, since nothing edits an asset not read.
    pub fn took(&mut self, id: u64, bytes: Option<Vec<u8>>, file: Option<Arc<OnDisk>>) {
        self.asked.remove(&id);
        let Some(entity) = self.get(id).filter(|entity| entity.unread()) else {
            return;
        };
        let (stamp, needed) = (entity.stamp, self.needed_now(entity));
        match (bytes, file) {
            (Some(bytes), _) => {
                self.swap(id, |held| {
                    let (name, origin) = (held.name.clone(), held.origin.clone());
                    LocalEntity {
                        bytes_stamp: held.bytes_stamp,
                        ..LocalEntity::undecoded(id, name, origin, bytes.into(), stamp)
                    }
                });
                self.undecoded.push_back(id);
                if needed {
                    self.hurried.get_mut().insert(id);
                }
            }
            (None, Some(file)) => self.rest(id, file, stamp),
            (None, None) => {}
        }
    }

    /// The library could not read an asset asked for, and why. It stays unread, and is
    /// not asked for again.
    pub fn unreadable(&mut self, id: u64, why: String, log: &mut Log) {
        self.asked.remove(&id);
        let Some(entity) = self.get_mut(id).filter(|entity| entity.unread()) else {
            return;
        };
        log.warn(format!("{}: {why}", entity.name));
        entity.parse_error = Some(why.clone());
        entity.saved.content = Content::Unread {
            len: entity.saved.size(),
            failed: Some(why),
            slot: entity.saved.print(),
        };
        self.revision += 1;
    }

    /// Whether something needs an unread asset not yet asked of the library.
    pub fn wants(&self) -> bool {
        let lost = self.selected.iter().any(|id| self.unasked_selected(*id));
        lost || !self.wanted.borrow().is_empty()
    }

    /// The listed length of every file asked of the library and not yet answered.
    pub fn asked_whole(&self) -> u64 {
        let asked = self.asked.iter().filter_map(|id| self.get(*id));
        asked
            .filter(|entity| entity.unread())
            .map(LocalEntity::size)
            .sum()
    }

    /// Ask the library again for an asset it could not read, as something needs it.
    pub fn retry(&mut self, id: u64) {
        let Some(entity) = self.get_mut(id).filter(|entity| entity.unread()) else {
            return;
        };
        let Content::Unread { failed, .. } = &mut entity.saved.content else {
            return;
        };
        if failed.take().is_none() {
            return;
        }
        entity.parse_error = None;
        self.revision += 1;
        self.wanted.get_mut().insert(id, Need::Now);
    }

    /// Ask the library again for an asset whose read was refused for want of room, now
    /// that room has been made for it.
    pub fn again(&mut self, id: u64) {
        self.asked.remove(&id);
        if self.get(id).is_some_and(LocalEntity::unread) {
            self.wanted.get_mut().insert(id, Need::Now);
            self.ctx.request_repaint();
        }
    }

    /// Count an unread asset as asked of the library for a read in the background, which
    /// nothing waits on. Returns `false`, and counts nothing, where it is not unread or is
    /// wanted or asked already.
    pub fn ask_behind(&mut self, id: u64) -> bool {
        let unread = self.get(id).is_some_and(LocalEntity::unread);
        if !unread || self.wanted.get_mut().contains_key(&id) {
            return false;
        }
        // Matching it to its slot takes its checksum.
        self.to_check.get_mut().insert(id);
        self.asked.insert(id)
    }

    /// Check the checksum of `id` once it rests in its file, unless a check has begun: a
    /// send, and whatever needs its verdict, asks for it.
    pub fn check_soon(&self, id: u64) {
        let waits = self.get(id).is_some_and(|entity| {
            entity.unread() || matches!(entity.saved.verify(), VerifyState::Unchecked)
        });
        if waits && self.to_check.borrow_mut().insert(id) {
            self.ctx.request_repaint();
        }
    }

    /// The library refused to read an asset asked of it, for want of room. It stays as it
    /// was until it is asked again.
    pub fn unasked(&mut self, id: u64) {
        self.asked.remove(&id);
    }

    /// Whether something needed this asset this frame or the last. See
    /// [`Workspace::hurry`].
    fn needed_now(&self, entity: &LocalEntity) -> bool {
        let seen = entity.seen.get();
        (seen > 0 && seen + 1 >= self.frame) || self.selected.contains(&entity.id)
    }

    /// The frame something last needed this asset in, 0 for never, and how many bytes
    /// letting it go would free. `None` where it must be kept whole: it is a view, unsaved
    /// or holding an editor's pending edit, unread or resting in its file, or needed now.
    pub fn evictable(&self, id: u64) -> Option<(u64, u64)> {
        let entity = self.get(id)?;
        let held = entity.held_whole();
        let kept = !entity.kept
            || entity.is_unsaved()
            || entity.unread()
            || entity.rests().is_some()
            || self.needed_now(entity);
        (!kept && held > 0).then_some((entity.seen.get(), held))
    }

    /// Let go of what a clean asset holds whole and what it decodes to, so it is unread
    /// again under a new stamp, which this returns. It keeps its summary, so it still
    /// draws as it did and matches its slot. `None`, and nothing let go, where
    /// [`Workspace::evictable`] keeps it.
    pub fn evict(&mut self, id: u64) -> Option<u64> {
        self.evictable(id)?;
        let entity = self.get(id)?;
        let (len, slot, known) = (entity.size(), entity.saved.print(), Summary::of(entity));
        let stamp = self.stamp();
        self.swap(id, |held| {
            let (name, origin) = (held.name.clone(), held.origin.clone());
            let unread = Content::Unread {
                len,
                failed: None,
                slot,
            };
            let mut listed = LocalEntity::listed_as(id, name, origin, unread, stamp);
            if let Some(known) = known {
                listed.know(known);
            }
            LocalEntity {
                bytes_stamp: held.bytes_stamp,
                ..listed
            }
        });
        // A take its bytes held, which it was saved with, goes with them.
        self.edits.remove(&id);
        Some(stamp)
    }

    /// Give an unread asset a summary of its file, as [`Workspace::evict`] leaves one.
    #[cfg(test)]
    pub fn remember(&mut self, id: u64, summary: Summary) {
        if let Some(entity) = self.get_mut(id).filter(|entity| entity.unread()) {
            entity.know(summary);
        }
    }

    /// An unread asset's file changed on disk: what it remembers of it from before no
    /// longer stands for it, and the bytes it stands for are others
    /// ([`LocalEntity::bytes_stamp`]).
    pub fn stale(&mut self, id: u64) {
        if !self.get(id).is_some_and(LocalEntity::unread) {
            return;
        }
        let stamp = self.stamp();
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        entity.bytes_stamp = stamp;
        let forgot = match &mut entity.saved.content {
            Content::Remembered { len, .. } => {
                entity.saved.content = Content::listed(entity.by_name, *len);
                true
            }
            Content::Unread { slot, .. } => slot.take().is_some(),
            Content::Resident { .. } | Content::Resting { .. } => false,
        };
        if forgot {
            self.revision += 1;
        }
    }

    /// The projects listed here that name the WAV at `wav`: each one held, by what it
    /// holds now, and each unread by what a read of it found before.
    pub fn projects_naming(&self, wav: &LibPath) -> Naming {
        let mut naming = Naming::default();
        let projects = self
            .listed()
            .filter(|entity| crate::browser::Kind::of(entity) == crate::browser::Kind::Project);
        for entity in projects {
            let Some(dir) = entity.path.as_ref().map(LibPath::parent) else {
                continue;
            };
            let Some(known) = Summary::of(entity) else {
                naming.unknown.push(entity.id);
                continue;
            };
            let resolved = known
                .wavs
                .iter()
                .map(|named| crate::summary::resolve(&dir, named));
            if resolved.flatten().any(|named| named == *wav) {
                naming.by.push(entity.id);
            }
        }
        naming
    }

    /// How many bytes the assets hold whole in memory, their baselines' included.
    pub fn held_whole(&self) -> u64 {
        self.entities.iter().map(LocalEntity::held_whole).sum()
    }

    /// Decode these assets now, on this thread, where they are read and still to be
    /// decoded: something is about to act on what they decode to.
    pub fn read_now(&mut self, ids: impl IntoIterator<Item = u64>, log: &mut Log) {
        for id in ids {
            let Some(entity) = self.get(id) else {
                continue;
            };
            entity.seen.set(self.frame);
            if !entity.reading() || entity.unread() {
                continue;
            }
            let (stamp, decoded) = (entity.stamp, Decoded::of(&entity.bytes));
            self.take_decode(id, stamp, decoded, log);
        }
    }

    /// Fold in the decodes that have answered, and start the next.
    fn decode(&mut self, log: &mut Log) {
        for Decode { ids, job } in std::mem::take(&mut self.decoding) {
            match job.poll() {
                work::Answer::Running => self.decoding.push(Decode { ids, job }),
                answer => self.decodes(ids, answer, log),
            }
        }
        self.next_decodes();
        #[cfg(target_arch = "wasm32")]
        if !self.decoding.is_empty() || !self.undecoded.is_empty() {
            self.ctx.request_repaint();
        }
    }

    fn decodes(
        &mut self,
        ids: Vec<u64>,
        answer: work::Answer<Vec<(u64, u64, Decoded)>>,
        log: &mut Log,
    ) {
        for id in &ids {
            self.flying.remove(id);
        }
        let decoded = match answer {
            work::Answer::Running => return,
            work::Answer::Answered(decoded) => decoded,
            work::Answer::Died => {
                let why = "the decode stopped without an answer";
                ids.into_iter()
                    .filter_map(|id| Some((id, self.get(id)?.stamp, Decoded::failed(why))))
                    .collect()
            }
        };
        for (id, stamp, decoded) in decoded {
            self.take_decode(id, stamp, decoded, log);
        }
    }

    /// Give an asset what its bytes decode to, unless it no longer holds those bytes or
    /// has its decode already.
    fn take_decode(&mut self, id: u64, stamp: u64, decoded: Decoded, log: &mut Log) {
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        if !entity.reading() || entity.stamp != stamp {
            return;
        }
        entity.decoded(decoded);
        if let Some(e) = entity
            .parse_error
            .as_ref()
            .filter(|_| !entity.has_no_format())
        {
            log.warn(format!("{}: {e}", entity.name));
        }
        self.revision += 1;
    }

    /// Start decodes, up to [`DECODES`] at once, of the assets asked for first and then
    /// of the rest in the order they arrived.
    fn next_decodes(&mut self) {
        while self.decoding.len() < DECODES {
            let (most, most_bytes) = DECODE;
            let mut chunk = Vec::new();
            let mut bytes = 0;
            while chunk.len() < most && bytes < most_bytes {
                let next = self.hurried.get_mut().pop_first();
                let Some(id) = next.or_else(|| self.undecoded.pop_front()) else {
                    break;
                };
                if self.flying.contains(&id) {
                    continue;
                }
                let Some(entity) = self.get(id).filter(|entity| entity.reading()) else {
                    continue;
                };
                if entity.unread() {
                    continue;
                }
                bytes += entity.bytes.len() as u64;
                chunk.push((id, entity.stamp, entity.bytes.clone()));
            }
            if chunk.is_empty() {
                return;
            }
            let ids: Vec<u64> = chunk.iter().map(|(id, _, _)| *id).collect();
            self.flying.extend(ids.iter().copied());
            let job = work::run(&self.ctx, move |_| {
                chunk
                    .into_iter()
                    .map(|(id, stamp, bytes)| (id, stamp, Decoded::of(&bytes)))
                    .collect()
            });
            self.decoding.push(Decode { ids, job });
        }
    }

    /// Decode `bytes`, verify them, and add the row, logging the details of what
    /// arrived. Every way in (drop, picker, fresh default, device read) lands here.
    ///
    /// The caller writes the status line: [`Workspace::ingest`] announces something on
    /// this computer, and [`Workspace::view`] a slot being viewed.
    fn add(
        &mut self,
        name: String,
        origin: Origin,
        bytes: Vec<u8>,
        log: &mut Log,
    ) -> (u64, Arrival) {
        let id = self.next_id;
        self.next_id += 1;
        let entity = LocalEntity::new(id, name, origin, bytes.into(), self.stamp());
        let arrival = match (&entity.parse_error, entity.verify()) {
            (Some(_), _) if entity.has_no_format() => {
                let what = match entity.is_text() {
                    true => "text",
                    false => "WAV",
                };
                log.info(format!(
                    "{}: {what} ({} bytes)",
                    entity.name,
                    entity.bytes.len()
                ));
                Arrival::Read
            }
            (Some(e), _) => {
                log.error(format!("{}: {e}", entity.name));
                Arrival::Unreadable
            }
            (None, VerifyState::Ok) => {
                log.info(format!(
                    "{}: {} ({} bytes), verified",
                    entity.name,
                    entity.tag(),
                    entity.bytes.len(),
                ));
                Arrival::Read
            }
            (None, state) => {
                log.warn(format!(
                    "{}: {} — verify {}: {}",
                    entity.name,
                    entity.tag(),
                    state.badge(),
                    state.detail(),
                ));
                Arrival::Unverified
            }
        };
        self.entities.push(entity);
        self.layout += 1;
        (id, arrival)
    }

    /// Add `bytes` as a new asset named `name`, left undecoded until something needs it,
    /// as a file the library reads is: a large file is not copied or verified as it
    /// arrives.
    pub fn ingest_undecoded(&mut self, name: String, origin: Origin, bytes: Vec<u8>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let stamp = self.stamp();
        self.entities.push(LocalEntity::undecoded(
            id,
            name,
            origin,
            bytes.into(),
            stamp,
        ));
        self.layout += 1;
        id
    }

    /// Take a copy of `from`, about `len` bytes, onto this computer at `path`: an asset
    /// unread until the library has copied the file there, which it then reads as any
    /// file of its own.
    pub fn arrive(&mut self, path: LibPath, origin: Origin, from: CopyOf, len: u64) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let name = path.leaf().to_string();
        let stamp = self.stamp();
        self.entities.push(LocalEntity {
            path: Some(path),
            ..LocalEntity::listed(id, name, origin, len, stamp)
        });
        self.layout += 1;
        self.arriving.insert(id, from);
        id
    }

    /// [`Workspace::arrive`] from a file the instrument was read into, which is deleted
    /// once the copy has landed.
    pub fn arrive_fetched(
        &mut self,
        path: LibPath,
        origin: Origin,
        from: Outside,
        len: u64,
    ) -> u64 {
        let id = self.arrive(path, origin, CopyOf::Outside(from.clone()), len);
        self.fetched.insert(id, from);
        id
    }

    /// The copy of `id` did not land: say whether it was of a file the instrument was read
    /// into, which then stays where it was read.
    pub fn fetched_copy_failed(&mut self, id: u64) -> bool {
        self.fetched.remove(&id).is_some()
    }

    /// The copy of `id` landed: delete the file it was fetched into, where it was. In the
    /// browser the file stays where it was read.
    pub fn landed_copy(&mut self, id: u64) {
        let Some(_file) = self.fetched.remove(&id) else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let _ = std::fs::remove_file(_file);
    }

    /// Copy `from`, about `len` bytes, over the file of the asset `id`, which is unread
    /// until the copy lands. Its tags and its place stay.
    pub fn arrive_over(&mut self, id: u64, from: CopyOf, len: u64) {
        self.relist(id, len);
        if self.get(id).is_some() {
            self.arriving.insert(id, from);
        }
    }

    /// Copy the file the asset `from` rests in, with any edit held of it, over the file
    /// of the asset `id`, and let `from` go once the copy has landed: see
    /// [`Workspace::moved_over`]. Returns `false`, and copies nothing, where `from` rests
    /// in no file a copy can be made of.
    pub fn move_over(&mut self, id: u64, from: u64) -> bool {
        let (Some(copy), Some(source)) = (self.copy_of(from), self.get(from)) else {
            return false;
        };
        let len = source.size();
        let leaving = self.leaving(from);
        self.arrive_over(id, copy, len);
        self.moving_over
            .extend(leaving.map(|leaving| (id, leaving)));
        true
    }

    /// The asset an overwrite of `id` comes from, while it is as it was when moved and
    /// the overwrite's save or copy is still to answer.
    pub fn overwritten_from(&self, id: u64) -> Option<u64> {
        let saving = self.saving_over.get(&id).map(|(leaving, _)| leaving);
        let leaving = saving.or_else(|| self.moving_over.get(&id))?;
        self.unchanged(leaving).then_some(leaving.from)
    }

    /// The asset a copy that has answered over the file of `id` was moved from, which
    /// goes where the copy landed and stays where it did not.
    pub fn moved_over(&mut self, id: u64) -> Option<Leaving> {
        self.moving_over.remove(&id)
    }

    /// Let the asset `copy` keep the edit held of `from`. ⚠️ `from` holds the edit until the
    /// copy is in its own file: see [`Workspace::keep_landed`].
    pub fn keep_in(&mut self, copy: u64, from: u64) {
        let made = self.get(copy).map(|entity| entity.saved.stamp());
        if let Some(keeping) = self.leaving(from).zip(made) {
            self.keeping.insert(copy, keeping);
        }
    }

    /// The file of the copy `id` was written with what it was saved as under `saved`. Where
    /// it was made to keep an edit, let go of that edit in the asset it was made of, and
    /// return that asset. An edit made there since stays, as does one being saved, and one
    /// the copy no longer holds as it was made.
    pub fn keep_landed(&mut self, id: u64, saved: u64) -> Option<u64> {
        let (source, made) = self.keeping.remove(&id)?;
        let kept = saved == made && self.unchanged(&source) && !self.saving_edit(source.from);
        kept.then(|| self.drop_edits(source.from, Cause::Follow))?;
        Some(source.from)
    }

    /// `from` as it is now, about to be copied or saved over another asset.
    fn leaving(&self, from: u64) -> Option<Leaving> {
        Some(Leaving {
            from,
            edit: self.edited_at(from)?,
        })
    }

    /// The stamp of what an asset holds: of the edit held of it, or of its bytes.
    fn edited_at(&self, id: u64) -> Option<u64> {
        let entity = self.get(id)?;
        Some(self.kept_stamp(id).unwrap_or(entity.stamp))
    }

    /// Whether the asset `leaving` came from still holds what was copied or saved of it.
    pub fn unchanged(&self, leaving: &Leaving) -> bool {
        self.edited_at(leaving.from) == Some(leaving.edit)
    }

    /// Put `bytes` over `id` as its next save. Bytes that came from the asset `from` leave
    /// it until that save has landed ([`Workspace::saved_over`]), and are returned to be
    /// removed now only where `id` already held them and needs no save.
    pub fn save_over(
        &mut self,
        id: u64,
        bytes: Vec<u8>,
        from: Option<u64>,
        log: &mut Log,
    ) -> Option<u64> {
        // What is written over a WAV is all of it, its take gone too.
        if matches!(
            self.edits.get(&id),
            Some(Held {
                made: Made::Laid { .. },
                ..
            })
        ) {
            self.let_go_edit(id);
        }
        self.replace_bytes(id, bytes, Cause::Follow, log);
        let unsaved = self.get(id).filter(|entity| entity.is_unsaved());
        let Some(stamp) = unsaved.map(|entity| entity.stamp) else {
            return from;
        };
        self.mark_saved(id);
        self.replaced.insert(id);
        if let Some(leaving) = from.and_then(|from| self.leaving(from)) {
            self.saving_over.insert(id, (leaving, stamp));
        }
        None
    }

    /// [`Workspace::save_over`] for a piano library built again over the asset `id`. Says
    /// whether it asked for a save: bytes the asset holds already, or an asset with no
    /// file of its own, ask none.
    pub fn save_rebuilt(&mut self, id: u64, bytes: Vec<u8>, log: &mut Log) -> bool {
        let asked = self.file_asks.len();
        self.save_over(id, bytes, None, log);
        self.file_asks[asked..].contains(&FileAsk::Save(id))
    }

    /// The asset an overwrite of `id` came from, once a save of `id` has answered: a save
    /// of the stamp the overwrite wrote, or a later one, landed with `landed`, or failed
    /// without. `None` while the overwrite's save is still to answer.
    pub fn saved_over(&mut self, id: u64, saved: u64, landed: bool) -> Option<Leaving> {
        let (_, stamp) = self.saving_over.get(&id)?;
        if saved < *stamp {
            return None;
        }
        let (leaving, _) = self.saving_over.remove(&id)?;
        landed.then_some(leaving)
    }

    /// Copy `from` in again for an asset whose copy did not land.
    pub fn arrive_again(&mut self, id: u64, from: CopyOf) {
        if self.get(id).is_some() {
            self.arriving.insert(id, from);
        }
    }

    /// What an asset's copy is a copy of, while it is arriving.
    pub fn arriving(&self, id: u64) -> Option<&CopyOf> {
        self.arriving.get(&id)
    }

    /// Each arriving asset, with what its copy is a copy of, by id.
    pub fn arrivals(&self) -> impl Iterator<Item = (u64, &CopyOf)> {
        self.arriving.iter().map(|(id, from)| (*id, from))
    }

    /// The arriving assets whose copies are of the file `id` rests in.
    pub fn copies_of(&self, id: u64) -> impl Iterator<Item = u64> + '_ {
        let copies = self.arriving.iter();
        copies
            .filter(move |(_, from)| {
                matches!(from, CopyOf::Asset(source) | CopyOf::Edited { source, .. } if *source == id)
            })
            .map(|(copy, _)| *copy)
    }

    /// An asset's copy has answered: it no longer arrives.
    pub fn arrived(&mut self, id: u64) -> Option<CopyOf> {
        self.arriving.remove(&id)
    }

    /// What a copy of an asset resting in its file is a copy of: the file with the edit
    /// held of it written through, or the file as it is. `None` for one that does not
    /// rest in a file, or holds an edit that does not apply to it.
    pub fn copy_of(&self, id: u64) -> Option<CopyOf> {
        let file = self.get(id)?.rests()?;
        let Some(held) = self.edits.get(&id) else {
            return Some(CopyOf::Asset(id));
        };
        let Some(rewrite) = held.edit.over(file).ok()? else {
            return Some(CopyOf::Asset(id));
        };
        let pieces = Arc::new(rewrite.pieces(file).ok()?);
        Some(CopyOf::Edited {
            source: id,
            edit: held.edit.clone(),
            over: file.serial,
            pieces,
        })
    }

    /// Let go of what an asset holds, unread again as a file of `len` bytes under a new
    /// stamp, for a file that holds something else now.
    pub fn relist(&mut self, id: u64, len: u64) {
        let stamp = self.stamp();
        self.swap(id, |held| {
            let (name, origin) = (held.name.clone(), held.origin.clone());
            LocalEntity::listed(id, name, origin, len, stamp)
        });
    }

    /// Read the directory of the bundle at `from`, to be unpacked into a new folder in
    /// `dir` once it answers; see [`Workspace::take_unbundled`].
    pub fn unbundle(&self, from: Outside, dir: LibPath, name: String) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        spawn(async move {
            let members = crate::bundle::members(&from)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Incoming::Unbundled(Unbundled {
                from,
                dir,
                name,
                members,
            }));
            ctx.request_repaint();
        });
    }

    /// Write `export` wherever the user picks, each member streamed from where it is.
    pub fn export_bundle(&self, export: crate::bundle::Export) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let name = export.name.clone();
        spawn(async move {
            let _ = tx.send(match crate::bundle::write(export).await {
                Ok(note) => Incoming::Note(note),
                Err(e) => Incoming::Failed(format!("{name}: {e}")),
            });
            ctx.request_repaint();
        });
    }

    /// Write `ids` as a bundle once every slot the gather sent with it reports has been
    /// copied to this computer: see [`Workspace::bundle_ready`]. A later request replaces
    /// this one. `gathered` says the slots are what `ids` need.
    /// Returns the request the gather carries, which [`Workspace::bundle_gathered`]
    /// matches.
    pub fn bundle_after(&mut self, ids: Vec<u64>, gathered: bool) -> u64 {
        let after = self.next_id;
        self.bundling = Some(Bundling {
            ids,
            slots: None,
            after,
            gathered,
        });
        after
    }

    /// The slots a gather found, which the waiting bundle waits on if the gather was its
    /// own.
    pub fn bundle_gathered(&mut self, request: u64, slots: Vec<(ObjectClass, Location)>) {
        let own = |w: &&mut Bundling| w.after == request && w.slots.is_none();
        if let Some(waiting) = self.bundling.as_mut().filter(own) {
            waiting.slots = Some(slots);
        }
    }

    /// Stop waiting to write a bundle, and say whether one was waiting.
    pub fn give_up_bundle(&mut self) -> bool {
        self.bundling.take().is_some()
    }

    /// The assets to write as the bundle [`Workspace::bundle_after`] waits on, once every
    /// slot it waits on has become an asset on this computer, and whether those slots were
    /// what the assets need.
    pub fn bundle_ready(&mut self) -> Option<(Vec<u64>, bool)> {
        let waiting = self.bundling.as_ref()?;
        let mut ids = waiting.ids.clone();
        for &(class, at) in waiting.slots.as_ref()? {
            let copied = self.entities.iter().find(|e| {
                e.id >= waiting.after
                    && e.origin.slot() == Some((class, at))
                    && !self.arriving.contains_key(&e.id)
            })?;
            ids.push(copied.id);
        }
        let gathered = waiting.gathered;
        self.bundling = None;
        Some((ids, gathered))
    }

    /// The bundles whose directories have been read since the last call.
    pub fn take_unbundled(&mut self) -> Vec<Unbundled> {
        std::mem::take(&mut self.unbundled)
    }

    /// Read the file outside the library at `from` whole, and open it as a file kept
    /// nowhere yet, as a library that cannot take a copy of it holds it.
    pub fn read_outside(&self, name: String, from: Outside) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        spawn(async move {
            let _ = tx.send(match read_outside(&from).await {
                Ok(bytes) => Incoming::Opened { name, bytes },
                Err(e) => Incoming::Failed(format!("{name}: {e}")),
            });
            ctx.request_repaint();
        });
    }

    /// Take `bytes` onto this computer, and say so.
    pub fn ingest(&mut self, name: String, origin: Origin, bytes: Vec<u8>, log: &mut Log) -> u64 {
        let (id, arrival) = self.add(name.clone(), origin, bytes, log);
        match arrival {
            Arrival::Unreadable => {
                crate::telemetry::fault("format", "unreadable");
                log.trouble(format!("“{name}” is not a file this app understands."))
            }
            Arrival::Read => log.say(format!("“{name}” is on this computer.")),
            Arrival::Unverified => log.say(format!(
                "“{name}” opened, but it does not re-save byte for byte."
            )),
        }
        id
    }

    /// Bump the revision and return it as the stamp for a new set of bytes.
    fn stamp(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    /// The stamp a baseline of `bytes` takes under `id`: the asset's current stamp if it
    /// holds those same bytes, and a new stamp otherwise.
    ///
    /// ⚠️ Compares two bodies, so it runs only when a baseline moves and never per frame.
    fn stamp_for(&mut self, id: u64, bytes: &[u8]) -> u64 {
        match self
            .get(id)
            .map(|entity| (entity.stamp, entity.holds(bytes)))
        {
            Some((stamp, true)) => stamp,
            _ => self.stamp(),
        }
    }

    /// How many times [`Workspace::poll`] has run.
    #[cfg(test)]
    pub(crate) fn polls(&self) -> u64 {
        self.frame
    }

    /// Drain whatever the pickers finished with, fold in the checks, reads and decodes
    /// that have answered and start the next, and return the files picked to open, by
    /// name. Call once per frame.
    pub fn poll(&mut self, log: &mut Log) -> Vec<(String, Vec<u8>)> {
        self.frame += 1;
        let mut opened = Vec::new();
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Incoming::Opened { name, bytes } => opened.push((name, bytes)),
                Incoming::Picked(from) => self.picked.push(from),
                Incoming::Unbundled(read) => self.unbundled.push(read),
                Incoming::Wavs { making, files } => self.draft = Draft::plan(making, files),
                Incoming::PianoWavs { sheet, files } => {
                    let setup = self.piano_setup.as_mut();
                    if let Some(setup) = setup.filter(|setup| setup.token() == sheet) {
                        setup.add(files);
                    }
                }
                Incoming::Demos(files) => self.demos = Some(files),
                Incoming::Note(text) => log.say(text),
                Incoming::Failed(text) => log.trouble(text),
            }
        }
        self.start_checks();
        if let Some(check) = &self.checking {
            let answer = check.job.poll();
            self.checked(answer, log);
        }
        self.decode(log);
        opened
    }

    /// Wait for every check, read and decode in flight, and fold them in.
    #[cfg(test)]
    pub fn settle_files(&mut self, log: &mut Log) {
        self.start_checks();
        loop {
            self.next_decodes();
            let Some(Decode { ids, job }) = self.decoding.pop() else {
                break;
            };
            let answer = job.wait();
            self.decodes(ids, answer, log);
        }
        while let Some(check) = &self.checking {
            let answer = check.job.wait();
            self.checked(answer, log);
        }
    }

    pub fn open_dialog(&self) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        spawn(async move {
            let picked = rfd::AsyncFileDialog::new()
                .set_title("Import Nord files")
                .pick_files()
                .await;
            for handle in picked.unwrap_or_default() {
                let _ = tx.send(Incoming::Picked(handle.inner().to_owned()));
            }
            ctx.request_repaint();
        });
    }

    /// Fetch the demo sounds, to be filed once they arrive; see [`Workspace::take_demos`].
    pub fn fetch_demos(&self) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        spawn(async move {
            let _ = tx.send(match crate::demo::fetch().await {
                Ok(files) => Incoming::Demos(files),
                Err(why) => Incoming::Failed(why),
            });
            ctx.request_repaint();
        });
    }

    /// The demo files a fetch brought back, once nothing that might already hold one is
    /// still to be read. Until then each such asset is asked of the library.
    pub fn take_demos(&mut self) -> Option<Vec<(String, Vec<u8>)>> {
        let unsure = crate::demo::unsure(self.demos.as_ref()?, self);
        for id in &unsure {
            self.hurry(*id);
        }
        unsure.is_empty().then(|| self.demos.take()).flatten()
    }

    /// Whether an asset on this computer holds `bytes`, or was last saved as them. An
    /// asset not read yet is not known to.
    pub fn holds(&self, bytes: &[u8]) -> bool {
        self.listed()
            .any(|e| (!e.unread() && *e.bytes == *bytes) || e.saved.holds(bytes))
    }

    /// The files File ▸ Import… picked since the last call.
    pub fn take_picked(&mut self) -> Vec<Outside> {
        std::mem::take(&mut self.picked)
    }

    /// Pick the WAVs a new project or instrument is laid out from.
    pub fn pick_wavs(&self, making: Making) {
        self.pick_wavs_for(making.label(), move |files| Incoming::Wavs {
            making,
            files,
        });
    }

    /// Ask for the build sheet `ask` names, which the next frame opens.
    pub(crate) fn ask_piano_build(&mut self, ask: crate::pianobuild::Ask) {
        self.piano_ask = Some(ask);
        self.ctx.request_repaint();
    }

    /// The build sheet asked for since the last call.
    pub(crate) fn take_piano_ask(&mut self) -> Option<crate::pianobuild::Ask> {
        self.piano_ask.take()
    }

    /// Open the New ▸ Piano from recordings… sheet with no WAVs yet, unless it is open.
    pub fn new_piano_setup(&mut self) {
        let token = self.frame;
        self.piano_setup
            .get_or_insert_with(|| crate::newpiano::Setup::new(token));
    }

    /// Ask for WAVs for the open New ▸ Piano from recordings… sheet, from any folder.
    pub fn pick_piano_wavs(&self) {
        let Some(sheet) = self.piano_setup.as_ref().map(|setup| setup.token()) else {
            return;
        };
        self.pick_wavs_for("session", move |files| Incoming::PianoWavs { sheet, files });
    }

    /// Read `paths` dropped on the open New ▸ Piano from recordings… sheet off the window's
    /// thread, a folder as the WAVs directly in it, and add them to the sheet.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn drop_piano_wavs(&self, paths: Vec<std::path::PathBuf>) {
        let sheet = self.piano_setup.as_ref().map(|setup| setup.token());
        let Some(sheet) = sheet.filter(|_| !paths.is_empty()) else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            for path in paths {
                let wavs = match dropped_wavs(&path) {
                    Ok(wavs) if wavs.is_empty() => Err("holds no WAVs".to_string()),
                    found => found,
                };
                let wavs = wavs.unwrap_or_else(|why| {
                    let _ = tx.send(Incoming::Failed(format!("{}: {why}", path.display())));
                    Vec::new()
                });
                for wav in wavs {
                    let leaf = wav.file_name().map(|n| n.to_string_lossy().into_owned());
                    match (leaf, std::fs::read(&wav)) {
                        (Some(leaf), Ok(bytes)) => files.push((leaf, bytes)),
                        (_, Err(e)) => {
                            let _ = tx.send(Incoming::Failed(format!("{}: {e}", wav.display())));
                        }
                        (None, Ok(_)) => {}
                    }
                }
            }
            let _ = tx.send(Incoming::PianoWavs { sheet, files });
            ctx.request_repaint();
        });
    }

    fn pick_wavs_for(
        &self,
        what: &'static str,
        into: impl FnOnce(Vec<(String, Vec<u8>)>) -> Incoming + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        spawn(async move {
            let picked = rfd::AsyncFileDialog::new()
                .set_title(format!("Pick the WAVs for a {what}"))
                .add_filter("WAV", &["wav"])
                .pick_files()
                .await;
            let mut files = Vec::new();
            for handle in picked.unwrap_or_default() {
                let bytes = handle.read().await;
                files.push((handle.file_name(), bytes));
            }
            let _ = tx.send(into(files));
            ctx.request_repaint();
        });
    }

    /// Start a draft of `making` from `files` held already, as if picked from disk.
    #[cfg(test)]
    pub(crate) fn draft_from(&mut self, making: Making, files: Vec<(String, Vec<u8>)>) {
        self.draft = Draft::plan(making, files);
    }

    /// The picked WAVs waiting on their root keys, for the dialog to edit.
    pub fn draft_mut(&mut self) -> Option<&mut Draft> {
        self.draft.as_mut()
    }

    /// Take the draft away, whether it is about to be made or abandoned.
    pub fn take_draft(&mut self) -> Option<Draft> {
        self.draft.take()
    }

    /// The open New ▸ Piano from recordings… sheet's WAVs.
    pub fn piano_setup_mut(&mut self) -> Option<&mut crate::newpiano::Setup> {
        self.piano_setup.as_mut()
    }

    /// Whether an open New sheet holds picked WAVs, which are only in memory until what it
    /// makes is made.
    pub fn holds_picked_wavs(&self) -> bool {
        let setup = self.piano_setup.as_ref();
        self.draft.is_some() || setup.is_some_and(crate::newpiano::Setup::has_wavs)
    }

    /// Take the sheet's WAVs away, whether they are about to be made or abandoned.
    pub fn take_piano_setup(&mut self) -> Option<crate::newpiano::Setup> {
        self.piano_setup.take()
    }

    /// The filename an export suggests.
    ///
    /// ⚠️ Only filenames are made path-safe. Everywhere else the name is kept as the
    /// instrument or the user wrote it, spaces and all, and a rename sends that spelling
    /// back to the instrument.
    pub fn export_name(&self, id: u64) -> Option<String> {
        let entity = self.get(id)?;
        Some(match entity.rests() {
            Some(file) => tagged_filename(&entity.name, || file.index.tag().to_string()),
            None => export_filename(&entity.name, &entity.bytes),
        })
    }

    pub fn export(&self, id: u64, log: &mut Log) {
        let Some(entity) = self.get(id) else {
            return;
        };
        let name = match self.export_name(id) {
            Some(name) => name,
            None => return,
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = entity.rests() {
            let (tx, ctx, file) = (self.tx.clone(), self.ctx.clone(), file.clone());
            spawn(async move {
                let _ = tx.send(save_file(name, file).await);
                ctx.request_repaint();
            });
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(file) = entity.rests() {
            let _ = self.tx.send(save_file(&name, file));
            self.ctx.request_repaint();
            return;
        }
        match self.whole(id) {
            Ok(bytes) => self.save_bytes(name, bytes.into_owned()),
            Err(e) => {
                log.error(format!("{}: {e}", entity.name));
                log.trouble(format!("“{}” could not be exported.", entity.name));
            }
        }
    }

    /// Hand bytes to the user under `name`, through this target's way of saving a file.
    pub fn save_bytes(&self, name: String, bytes: Vec<u8>) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        spawn(async move {
            let _ = tx.send(save(name, bytes).await);
            ctx.request_repaint();
        });
    }

    /// What an asset holds, where the workspace holds it: `None` for one unread. A WAV
    /// whose take is held over its bytes works on its take.
    pub fn working(&self, id: u64) -> Option<Working> {
        let entity = self.get(id).filter(|entity| !entity.unread())?;
        if entity.rests().is_some() {
            return Some(Working::Edit {
                over: entity.saved.stamp,
                edit: self.edit(id).cloned(),
            });
        }
        Some(match self.laid(id) {
            Some((over, take)) => Working::Edit {
                over,
                edit: Some(Edit::Wav(take.clone())),
            },
            None => Working::Body(entity.bytes.clone()),
        })
    }

    /// The take held of a WAV over the bytes it holds now, and the stamp of the bytes
    /// whose audio it is over.
    fn laid(&self, id: u64) -> Option<(u64, &Take)> {
        let stamp = self.get(id)?.stamp;
        match self.edits.get(&id)? {
            Held {
                edit: Edit::Wav(take),
                made: Made::Laid { over, at, .. },
                ..
            } if *at == stamp => Some((*over, take)),
            _ => None,
        }
    }

    /// The take held of a WAV over the bytes it holds now, and its stamp, which moves
    /// whenever it does.
    pub fn take(&self, id: u64) -> Option<(&Take, u64)> {
        self.laid(id)?;
        let held = self.edits.get(&id)?;
        match &held.edit {
            Edit::Wav(take) => Some((take, held.stamp)),
            Edit::Sample(_) | Edit::Piano(_) => None,
        }
    }

    /// What a WAV's `take` over the audio of the bytes stamped `over` can lie over, where
    /// it can: the bytes it holds, given as `None`, or bytes put back in their place: its
    /// saved bytes, or those `take` carries from the change that replaced them. A take
    /// with neither lies over the body the asset holds only where that is the body the
    /// take's first edit was made over.
    fn ground(&self, id: u64, over: u64, take: &Take) -> Option<Option<Bytes>> {
        let entity = self.get(id).filter(|entity| entity.rests().is_none())?;
        let (at, first) = match self.edits.get(&id).map(|held| &held.made) {
            Some(Made::Laid {
                over: held,
                at,
                ground,
                ..
            }) if *held == over => (*at, Some(ground)),
            _ => (over, None),
        };
        let saved =
            matches!(entity.saved.content, Content::Resident { .. }) && at == entity.saved.stamp;
        match (at == entity.stamp, saved, &take.ground.0) {
            (true, ..) => Some(None),
            (false, true, _) => Some(Some(entity.saved.bytes().clone())),
            (false, false, Some(carried)) => Some(Some(carried.clone())),
            (false, false, None) => first
                .filter(|first| entity.bytes.sound_as(first))
                .map(|_| None),
        }
    }

    /// Whether a WAV can be made to hold `take` over the audio of the bytes stamped
    /// `over`.
    pub fn holds_ground(&self, id: u64, over: u64, take: &Take) -> bool {
        self.ground(id, over, take).is_some()
    }

    /// Hold `take` as a WAV's marks and settings over the bytes it holds, over the audio
    /// its take is already over. A take they already mark and state, with none held over
    /// them, holds nothing.
    pub fn hold_take(&mut self, id: u64, take: Take, cause: Cause) {
        let Some(entity) = self.get(id).filter(|entity| entity.rests().is_none()) else {
            return;
        };
        let over = match self.laid(id) {
            Some((over, _)) => over,
            None if Take::of(&entity.bytes).as_ref() == Ok(&take) => return,
            None => entity.stamp,
        };
        self.lay_over(id, over, take, cause);
    }

    /// Hold `take` over the bytes a WAV holds, which hold the audio stamped `over`.
    fn lay_over(&mut self, id: u64, over: u64, take: Take, cause: Cause) {
        let first = match self.edits.get(&id).map(|held| &held.made) {
            Some(Made::Laid {
                over: held, ground, ..
            }) if *held == over => Some(ground.clone()),
            _ => None,
        };
        self.lay_from(id, over, take, cause, first);
    }

    /// [`Workspace::lay_over`], the take's first edit made over `first` where it is given,
    /// and over the bytes held where not.
    fn lay_from(
        &mut self,
        id: u64,
        over: u64,
        take: Take,
        cause: Cause,
        first: Option<std::sync::Weak<[u8]>>,
    ) {
        self.noted(id, cause, false);
        let Some(entity) = self.get(id) else {
            return;
        };
        let (at, changes) = (entity.stamp, Take::of(&entity.bytes).as_ref() != Ok(&take));
        let ground = first.unwrap_or_else(|| entity.bytes.weak());
        let stamp = self.stamp();
        let made = Made::Laid {
            over,
            at,
            changes,
            ground,
        };
        let edit = Edit::Wav(take);
        self.edits.insert(id, Held { edit, stamp, made });
        self.mark_pending(id, false);
        self.revision += 1;
    }

    /// Lay the take held of a WAV into its bytes where it changes them, as a save writes
    /// it. It stays held over the same audio. Why not, where its bytes do not take it.
    pub fn lay_take(&mut self, id: u64) -> Result<(), String> {
        let Some((over, take)) = self.laid(id) else {
            return Ok(());
        };
        let pends = self.edits.get(&id).is_some_and(|held| match held.made {
            Made::Laid { changes, .. } => changes,
            _ => false,
        });
        let Some(entity) = self.get(id).filter(|_| pends) else {
            return Ok(());
        };
        let (take, laid) = (take.clone(), take.lay(&entity.bytes)?);
        self.respell(id, laid.into());
        self.lay_over(id, over, take, Cause::Follow);
        Ok(())
    }

    /// Lay the take held of a WAV into its bytes and let it go, so the asset holds them
    /// as a body. One whose bytes do not take it keeps it.
    fn lay_body(&mut self, id: u64) {
        let laid = match self.body(id) {
            Ok(Cow::Owned(laid)) => Some(laid),
            Ok(Cow::Borrowed(_)) => None,
            Err(_) => return,
        };
        if self.laid(id).is_none() {
            return;
        }
        self.edits.remove(&id);
        if let Some(laid) = laid {
            self.respell(id, laid.into());
        }
        self.mark_pending(id, false);
        self.revision += 1;
    }

    /// The bytes an asset's working copy makes: the bytes it holds, a WAV's take laid into
    /// them where it holds one apart from them. Empty while it rests in its file.
    ///
    /// ⚠️ Laying a take in copies every byte.
    pub fn body(&self, id: u64) -> Result<Cow<'_, [u8]>, String> {
        let entity = self.get(id).ok_or_else(|| "it is gone".to_string())?;
        let pends = self
            .edits
            .get(&id)
            .is_some_and(|held| held.pends(entity.stamp));
        match self.laid(id) {
            Some((_, take)) if pends => take.lay(&entity.bytes).map(Cow::Owned),
            _ => Ok(Cow::Borrowed(&entity.bytes)),
        }
    }

    /// The whole body an asset's working copy makes: [`Workspace::body`], or a read of
    /// the file it rests in. See [`LocalEntity::whole`].
    pub fn whole(&self, id: u64) -> std::io::Result<Cow<'_, [u8]>> {
        if self.laid(id).is_some() {
            return self.body(id).map_err(std::io::Error::other);
        }
        let entity = self
            .get(id)
            .ok_or_else(|| std::io::Error::other("it is gone"))?;
        entity.whole()
    }

    /// Put back what an asset held, and return whether it holds exactly that now. An edit
    /// over another baseline than the asset's is refused.
    pub fn hold(&mut self, id: u64, working: &Working, log: &mut Log) -> bool {
        match working {
            Working::Body(bytes) => {
                self.replace_bytes(id, bytes.clone(), Cause::Follow, log);
                if self.laid(id).is_some() {
                    self.let_go_edit(id);
                }
            }
            Working::Edit {
                over,
                edit: Some(Edit::Wav(take)),
            } => {
                let Some(ground) = self.ground(id, *over, take) else {
                    return false;
                };
                if let Some(ground) = ground {
                    self.respell(id, ground);
                }
                let take = Take::new(take.marks.clone(), take.settings.clone());
                self.lay_over(id, *over, take, Cause::Follow);
            }
            Working::Edit { over, edit } => {
                let Some(entity) = self.get(id).filter(|entity| entity.saved.stamp == *over) else {
                    return false;
                };
                let file = (entity.saved.file().cloned()).filter(|_| entity.rests().is_none());
                if let Some(file) = file {
                    self.rest(id, file, *over);
                }
                self.hold_edit(id, edit.clone(), Cause::Follow);
            }
        }
        self.working(id).as_ref() == Some(working)
    }

    /// Note what an asset holds before the user changes it, unless it was noted since the
    /// notes were last taken. `revert` marks the note as a revert's.
    fn noted(&mut self, id: u64, cause: Cause, revert: bool) {
        if cause == Cause::Follow {
            return;
        }
        if let Some(note) = self.notes.iter_mut().find(|note| note.id == id) {
            note.revert |= revert;
            return;
        }
        if let Some(before) = self.working(id) {
            self.notes.push(Note { id, before, revert });
        }
    }

    /// Note `before` as what a document held before the user changed it, where its editor
    /// holds what the workspace does not, unless it was noted since the notes were last
    /// taken. `revert` marks the note as a revert's.
    pub fn note(&mut self, id: u64, before: Working, revert: bool) {
        match self.notes.iter_mut().find(|note| note.id == id) {
            Some(note) => note.revert |= revert,
            None => self.notes.push(Note { id, before, revert }),
        }
    }

    /// What each document the user changed held before, since the last call.
    pub fn take_notes(&mut self) -> Vec<Note> {
        std::mem::take(&mut self.notes)
    }

    /// [`Workspace::drop_edits`] as the user's, and say so where it changed anything.
    pub fn revert(&mut self, id: u64, log: &mut Log) {
        if !self.drop_edits(id, Cause::User) {
            return;
        }
        if let Some(entity) = self.get(id) {
            log.say(format!("“{}” is back as it was last saved.", entity.name));
        }
    }

    /// Restore the bytes this asset was last saved as, and drop any pending edit an
    /// editor held of it. Returns whether that changed anything.
    ///
    /// ⚠️ A pending edit has not reached the bytes, so restoring them changes nothing.
    /// Reverting a piano library's plan only clears the flag.
    pub fn drop_edits(&mut self, id: u64, cause: Cause) -> bool {
        self.noted(id, cause, true);
        self.carry_ground(id);
        let Some(entity) = self.get(id) else {
            return false;
        };
        let (resting, file, stamp) = (
            entity.rests().is_some(),
            entity.saved.file().cloned(),
            entity.saved.stamp,
        );
        let saved = match &entity.saved.content {
            Content::Resident { bytes, .. } => Some(bytes.clone()),
            Content::Unread { .. } | Content::Remembered { .. } | Content::Resting { .. } => None,
        };
        // A take over the saved bytes stays over their audio, as they mark and state it.
        let laid = (self.laid(id).map(|(over, _)| over)).filter(|_| {
            let at = self.edits.get(&id).map(|held| &held.made);
            matches!(at, Some(Made::Laid { at, .. }) if *at == stamp)
        });
        let kept = laid.zip(saved.as_deref().and_then(|saved| Take::of(saved).ok()));
        let first = match self.edits.get(&id).map(|held| &held.made) {
            Some(Made::Laid { ground, .. }) => Some(ground.clone()),
            _ => None,
        };
        let pended = self
            .edits
            .get(&id)
            .is_some_and(|held| held.pends(entity.stamp));
        let let_go = self.let_go_edit(id) && (pended || kept.is_none());
        let dropped = self.mark_pending(id, false) || let_go;
        let restored = match (resting, file, saved) {
            (false, Some(file), _) => {
                self.rest(id, file, stamp);
                true
            }
            (false, None, Some(saved)) => self.respell(id, saved).is_some(),
            _ => false,
        };
        if let Some((over, take)) = kept {
            self.lay_from(id, over, take, Cause::Follow, first);
        }
        restored || dropped
    }

    /// Record whether an editor holds an edit of this asset that its bytes do not, and
    /// return whether that changed. See [`LocalEntity::is_unsaved`]. An asset holding an
    /// edit over the file it rests in counts as holding one whatever the editor says.
    ///
    /// ⚠️ Only the editor holding the edit can tell, so it must call this on every frame
    /// the answer might change. The bytes are the saved ones either way.
    pub fn mark_pending(&mut self, id: u64, pending: bool) -> bool {
        let Some(stamp) = self.get(id).map(|entity| entity.stamp) else {
            return false;
        };
        let pending = pending || self.edits.get(&id).is_some_and(|held| held.pends(stamp));
        let Some(entity) = self.get_mut(id) else {
            return false;
        };
        if std::mem::replace(&mut entity.pending, pending) == pending {
            return false;
        }
        self.revision += 1;
        true
    }

    /// Hold `plan`, the plan a document holds of the piano library `id` held whole that its
    /// bytes do not hold yet, made over the body stamped `over`, or let it go with `None`.
    /// The library's draft keeps it where that body is the one its file is known to hold.
    pub fn hold_plan(&mut self, id: u64, plan: Option<(crate::document::piano::Plan, u64)>) {
        let Some((plan, over)) = plan else {
            self.plans.remove(&id);
            return;
        };
        let edit = Edit::Piano(plan.unmarked());
        let held = self.plans.get(&id);
        if held.is_some_and(|held| held.over == over && held.edit == edit) {
            return;
        }
        let stamp = self.stamp();
        self.plans.insert(id, Planned { edit, over, stamp });
    }

    /// Hold the edit an editor made of an asset resting in its file, made over that file,
    /// or let it go with `None`. An edit that changes nothing there is let go.
    ///
    /// ⚠️ A save already sent carries on with the edit it was sent with. An edit made
    /// since is made over the file the save leaves, and `None` leaves that save's edit
    /// held.
    pub fn hold_edit(&mut self, id: u64, edit: Option<Edit>, cause: Cause) {
        if let Some(Edit::Wav(take)) = edit {
            return self.hold_take(id, take, cause);
        }
        self.noted(id, cause, false);
        let saving =
            (self.edits.get(&id)).is_some_and(|held| matches!(held.made, Made::Saving { .. }));
        let Some(edit) = edit else {
            if !saving {
                self.let_go_edit(id);
            }
            return;
        };
        let stamp = self.stamp();
        let asked = match self.edits.get_mut(&id) {
            Some(Held {
                made: Made::Over { asked, .. },
                ..
            }) => *asked,
            Some(held) => {
                (held.edit, held.stamp) = (edit, stamp);
                self.revision += 1;
                return;
            }
            None => false,
        };
        let Some(over) = self.get(id).and_then(LocalEntity::rests).cloned() else {
            return;
        };
        self.make_edit(id, edit, stamp, over, asked);
    }

    /// Hold `edit` of an asset made over `over`, the file it rests in, or let it go where
    /// it changes nothing there. A save is asked only of an edit that applies.
    fn make_edit(&mut self, id: u64, edit: Edit, stamp: u64, over: Arc<OnDisk>, asked: bool) {
        let rewrite = match edit.over(&over) {
            Ok(None) => {
                self.let_go_edit(id);
                return;
            }
            Ok(Some(rewrite)) => Ok(Arc::new(rewrite)),
            Err(why) => Err(why),
        };
        let asked = asked && rewrite.is_ok();
        let made = Made::Over {
            over,
            rewrite,
            asked,
        };
        self.edits.insert(id, Held { edit, stamp, made });
        self.mark_pending(id, true);
        self.revision += 1;
    }

    /// Make the edit held of an asset over the file it rests in, where it is made over
    /// another file or none and no save is out. A save asked over another file is asked
    /// again only once someone asks, since the file it would write over is not the one it
    /// was asked of.
    fn follow_edit(&mut self, id: u64) {
        let Some(file) = self.get(id).and_then(LocalEntity::rests).cloned() else {
            return;
        };
        let Some(held) = self.edits.get(&id) else {
            return;
        };
        let asked = match &held.made {
            Made::Over { over, .. } if Arc::ptr_eq(over, &file) => return,
            Made::Saving { .. } => return,
            Made::Over { .. } | Made::Laid { .. } => false,
            Made::Unmade { asked } => *asked,
        };
        let (edit, stamp) = (held.edit.clone(), held.stamp);
        self.make_edit(id, edit, stamp, file, asked);
    }

    /// Let go of the edit held of an asset, and return whether there was one.
    fn let_go_edit(&mut self, id: u64) -> bool {
        if self.edits.remove(&id).is_none() {
            return false;
        }
        self.mark_pending(id, false);
        self.revision += 1;
        true
    }

    /// The edit an editor made of an asset resting in its file, whether or not it applies
    /// to the file it rests in now.
    pub fn edit(&self, id: u64) -> Option<&Edit> {
        let stamp = self.get(id)?.stamp;
        let held = self.edits.get(&id)?;
        let lies = !matches!(held.made, Made::Laid { at, .. } if at != stamp);
        lies.then_some(&held.edit)
    }

    /// Why the edit held of an asset does not apply to the file it rests in, where it
    /// does not.
    pub fn unapplied(&self, id: u64) -> Option<&str> {
        match &self.edits.get(&id)?.made {
            Made::Over {
                rewrite: Err(why), ..
            } => Some(why),
            _ => None,
        }
    }

    /// The assets an edit is held of.
    pub fn edited(&self) -> impl Iterator<Item = u64> + '_ {
        self.edits.keys().copied()
    }

    /// The edit held of an asset, whether or not it applies, and its stamp, which moves
    /// whenever the edit does: what a working copy keeps of it.
    ///
    /// A WAV's take is kept only where it is over the bytes it was saved as; one over
    /// other bytes is kept laid into them.
    pub(crate) fn kept_edit(&self, id: u64) -> Option<(&Edit, u64)> {
        let Some(held) = self.edits.get(&id) else {
            return self.kept_plan(id);
        };
        if let Made::Laid { at, .. } = held.made {
            let saved = self.get(id).map(|entity| entity.saved.stamp);
            self.laid(id).filter(|_| saved == Some(at))?;
        }
        Some((&held.edit, held.stamp))
    }

    /// The plan held of a piano library held whole, and its stamp, where the library
    /// holds it apart from its bytes and it is over the body its file is known to hold;
    /// see [`Workspace::filed`].
    fn kept_plan(&self, id: u64) -> Option<(&Edit, u64)> {
        let planned = self.plans.get(&id)?;
        self.get(id)
            .filter(|entity| entity.pending && entity.holds_body())?;
        let filed = self.filed(id)?.stamp;
        (planned.over == filed).then_some((&planned.edit, planned.stamp))
    }

    /// The stamp of what a working copy keeps of an asset, which moves whenever it does:
    /// the edit's, or its bytes'.
    pub(crate) fn kept_stamp(&self, id: u64) -> Option<u64> {
        match self.kept_edit(id) {
            Some((_, stamp)) => Some(stamp),
            None => match self.take(id) {
                Some((_, stamp)) => Some(stamp),
                None => self.get(id).map(|entity| entity.stamp),
            },
        }
    }

    /// The edit held of an asset resting in its file, where it is made over that file and
    /// applies there: the file, and the rewrite that writes it.
    pub fn edit_of(&self, id: u64) -> Option<(&Arc<OnDisk>, &Arc<Rewrite>)> {
        match &self.edits.get(&id)?.made {
            Made::Over {
                over,
                rewrite: Ok(rewrite),
                ..
            } => Some((over, rewrite)),
            _ => None,
        }
    }

    /// Ask the store to save the edit held of an asset resting in its file into that
    /// file, or into the file a save already out leaves. Returns whether there is an edit
    /// that applies to save.
    pub fn save_edit(&mut self, id: u64) -> bool {
        let Some(held) = self.edits.get_mut(&id) else {
            return false;
        };
        match &mut held.made {
            Made::Over {
                rewrite: Ok(_),
                asked,
                ..
            }
            | Made::Saving { again: asked, .. } => *asked = true,
            Made::Over { .. } | Made::Unmade { .. } | Made::Laid { .. } => return false,
        }
        self.revision += 1;
        true
    }

    /// Whether a save of an asset's edit is asked for and not yet answered.
    pub fn saving_edit(&self, id: u64) -> bool {
        self.edits.get(&id).is_some_and(|held| match held.made {
            Made::Over { asked, .. } => asked,
            Made::Saving { .. } => true,
            Made::Unmade { .. } | Made::Laid { .. } => false,
        })
    }

    /// The assets whose edits the store is asked to save and has not sent.
    pub(crate) fn edits_to_save(&self) -> Vec<u64> {
        let asked = self
            .edits
            .iter()
            .filter(|(_, held)| matches!(held.made, Made::Over { asked: true, .. }));
        asked.map(|(id, _)| *id).collect()
    }

    /// Take an edit the store is asked to save, as it sends the save.
    pub(crate) fn send_edit(&mut self, id: u64) -> Option<(Arc<OnDisk>, Arc<Rewrite>)> {
        let held = self.edits.get_mut(&id)?;
        let Made::Over {
            over,
            rewrite: Ok(rewrite),
            ..
        } = &held.made
        else {
            return None;
        };
        let sent = (over.clone(), rewrite.clone());
        held.made = Made::Saving {
            sent: held.stamp,
            again: false,
        };
        Some(sent)
    }

    /// An edit's save did not land. The edit stays, made over the file the asset rests in
    /// now, and is saved again only when asked.
    pub fn edit_not_saved(&mut self, id: u64) {
        self.answer_edit(id, false);
        self.follow_edit(id);
    }

    /// Whether an edit's save landed is not known. The edit stays, made over no file
    /// until the asset rests in the file as it is read again.
    pub fn edit_unheard(&mut self, id: u64) {
        self.answer_edit(id, true);
    }

    /// An edit's save landed in `file`, which the asset now rests in. An edit made since
    /// the save was sent stays, made again over that file, and is saved there where a
    /// save was asked since.
    pub fn edit_saved(&mut self, id: u64, file: Arc<OnDisk>) {
        let stamp = self.edits.get(&id).map(|held| held.stamp);
        if let Some(sent) = self.answer_edit(id, true) {
            if Some(sent) == stamp {
                self.let_go_edit(id);
            }
        }
        self.adopt_file(id, file);
    }

    /// Answer the save out of an asset's edit, leaving the edit made over no file and
    /// asked again where `again` and a save was asked since. Returns the stamp sent, where
    /// a save was out. One asked and not sent is no longer asked.
    fn answer_edit(&mut self, id: u64, again: bool) -> Option<u64> {
        let held = self.edits.get_mut(&id)?;
        self.revision += 1;
        match &mut held.made {
            Made::Saving { sent, again: asked } => {
                let sent = *sent;
                held.made = Made::Unmade {
                    asked: again && *asked,
                };
                Some(sent)
            }
            Made::Over { asked, .. } | Made::Unmade { asked } => {
                *asked = false;
                None
            }
            Made::Laid { .. } => None,
        }
    }

    /// Make the current bytes the saved baseline, a WAV's take laid into them first. A
    /// take they do not take leaves it unsaved; see [`Workspace::lay_take`].
    ///
    /// ⚠️ Bytes no take is laid into do not change, so the stamp stays and caches over them
    /// stay valid. The list revision moves, so the store is written again without the
    /// unsaved copy.
    pub fn mark_saved(&mut self, id: u64) {
        if self.lay_take(id).is_err() {
            return;
        }
        if let Some(displaced) = self.settle_saved(id) {
            self.ask_save(id, displaced);
        }
    }

    /// Ask for a write of an asset's file with its saved baseline, which moved from
    /// `displaced`, where it is kept and has a file.
    fn ask_save(&mut self, id: u64, displaced: Baseline) {
        let kept = self.get(id).filter(|entity| entity.kept);
        if kept.is_some_and(|entity| entity.path.is_some()) {
            self.file_asks.push(FileAsk::Save(id));
            // One kept already is older, and still what the file holds.
            self.on_file.entry(id).or_insert(displaced);
        }
    }

    /// [`Workspace::mark_saved`] for bytes the asset's file already holds, asking for no
    /// write. Returns the baseline it moved from, where it moved.
    fn settle_saved(&mut self, id: u64) -> Option<Baseline> {
        let entity = self.get_mut(id)?;
        // Resting in its file, it holds what it was saved as, and only an editor's pending
        // edit, which the bytes do not hold, can make it unsaved.
        if !entity.is_unsaved() || entity.rests().is_some() {
            return None;
        }
        let saved = entity.baseline();
        let displaced = entity.resave(saved);
        self.revision += 1;
        Some(displaced)
    }

    /// Note what the asset `id` is saved as, as a write of the bytes it holds is queued.
    /// One resting in its file sends the file.
    pub fn queue_write(&mut self, id: u64) {
        let held = self.get(id).filter(|it| it.rests().is_none());
        if let Some(stamp) = held.map(|it| it.saved.stamp) {
            self.writing.insert(id, stamp);
        }
    }

    /// Record a write that reached a slot: the bytes it carried become the saved
    /// baseline.
    ///
    /// ⚠️ The baseline is the bytes the send carried, never the bytes held now. An edit
    /// made while the write was in flight exists only on this computer, and calling it
    /// saved would let it be discarded with its tab. One saved since the write was
    /// queued ([`Workspace::queue_write`]) keeps that save.
    pub fn landed(&mut self, id: u64, sent: Vec<u8>) {
        let over = self.writing.remove(&id);
        let resting = self
            .get(id)
            .filter(|entity| entity.rests().is_some())
            .map(|entity| entity.saved.reports(&sent));
        match resting {
            Some(true) => {
                self.revision += 1;
                return;
            }
            // The file changed under the send, and what the instrument now holds is what
            // was sent.
            Some(false) => {
                self.respell(id, sent.clone().into());
            }
            None if self.get(id).is_some_and(|it| it.settled(&sent, over)) => {
                self.revision += 1;
                return;
            }
            None => {}
        }
        let stamp = self.stamp_for(id, &sent);
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        let sent = match stamp == entity.stamp {
            true => entity.bytes.clone(),
            false => sent.into(),
        };
        // ⚠️ Where the asset rests in a file that already holds `sent` and its check has
        // not answered, its bytes are empty, so this saves it as empty bytes: its size
        // reads 0, and the file it rests in is dropped.
        let displaced = entity.resave(Baseline::read(sent, stamp));
        self.ask_save(id, displaced);
        self.revision += 1;
    }

    /// Record a write that sent the file `file` to a slot, read from it a chunk at a time,
    /// whose body has the checksum `crc32`.
    ///
    /// ⚠️ An asset resting in another file now, as one whose edit was saved while the
    /// file was sent does, keeps resting there: the edit is on disk, and the slot holds
    /// what it was saved as before. One holding bytes in memory instead is saved as the
    /// file again, under a stamp of its own, for the reason [`Workspace::landed`] gives.
    pub fn landed_file(&mut self, id: u64, file: Arc<OnDisk>, crc32: u32) {
        let moved = self.get(id).is_some_and(|entity| {
            let saved = &entity.saved;
            let other = saved.size() != file.len || saved.crc32() != Some(crc32);
            entity.rests().is_none() && other
        });
        let stamp = match moved {
            true => Some(self.stamp()),
            false => None,
        };
        let Some(entity) = self.get_mut(id) else {
            return;
        };
        if let Some(stamp) = stamp {
            let check = Check::Checking {
                reported: Some(crc32),
            };
            entity.resave(Baseline::new(Content::Resting { file, check }, stamp));
        }
        self.revision += 1;
    }

    /// Swap in edited bytes, keeping the entity's identity.
    ///
    /// The decode and the verify run again, as they do for a file from disk.
    pub fn replace_bytes(&mut self, id: u64, bytes: impl Into<Bytes>, cause: Cause, log: &mut Log) {
        self.noted(id, cause, false);
        self.carry_ground(id);
        let Some(verify) = self.respell(id, bytes.into()) else {
            return;
        };
        let formatless = self.get(id).is_some_and(LocalEntity::has_no_format);
        if formatless || matches!(verify, VerifyState::Ok) {
            return;
        }
        log.warn(format!(
            "after editing, verify {}: {}",
            verify.badge(),
            verify.detail()
        ));
    }

    /// Let the take noted of a WAV whose bytes are about to be replaced carry them, so the
    /// undo of the change puts them back under it.
    fn carry_ground(&mut self, id: u64) {
        let Some(bytes) = self
            .laid(id)
            .and(self.get(id))
            .map(|entity| entity.bytes.clone())
        else {
            return;
        };
        let note = self.notes.iter_mut().find(|note| note.id == id);
        if let Some(Note {
            before:
                Working::Edit {
                    edit: Some(Edit::Wav(take)),
                    ..
                },
            ..
        }) = note
        {
            take.ground = crate::document::wav::Ground(Some(bytes));
        }
    }

    /// Put bytes derived from an asset's working copy under it, which change nothing the
    /// user holds: [`Workspace::replace_bytes`], noting nothing.
    pub fn lay_out(&mut self, id: u64, bytes: impl Into<Bytes>, log: &mut Log) {
        self.replace_bytes(id, bytes, Cause::Follow, log);
    }

    /// Put back a body an asset held under `stamp`, under that stamp again, so an edit
    /// made over it is over it still. Notes nothing.
    pub fn put_back(&mut self, id: u64, body: Bytes, stamp: u64) {
        self.respell(id, body);
        if let Some(entity) = self.get_mut(id) {
            if entity.stamp != entity.saved.stamp {
                entity.stamp = stamp;
            }
        }
        self.revision += 1;
    }

    /// Put different bytes under one id, rebuild everything derived from them, and return
    /// the verify result.
    ///
    /// ⚠️ The saved baseline is kept: it moves only when the asset is saved, so an edit
    /// and its revert are measured against the same bytes. The links are kept too: an
    /// edit here says nothing about a slot.
    fn respell(&mut self, id: u64, bytes: Bytes) -> Option<VerifyState> {
        if self.get(id).is_none_or(|entity| entity.holds(&bytes)) {
            return None;
        }
        // The baseline of an asset still being decoded stays, and is read here. One whose
        // file was never read keeps a baseline only that file holds.
        if let Some(entity) = self
            .get_mut(id)
            .filter(|entity| entity.reading() && !entity.unread())
        {
            let saved = entity.saved.bytes().clone();
            entity.resave(Baseline::read(saved, entity.saved.stamp));
        }
        let fresh = self.stamp();
        // The baseline stays, but whether the asset holds it may change. A revert, or an
        // edit made and then undone, puts back what it was saved as, under the stamp it
        // was saved with: a baseline whose stamp moved would be written to its file again.
        let held = self
            .get(id)
            .is_some_and(|entity| entity.saved.holds(&bytes));
        let entity = self.get_mut(id)?;
        let (kept, pending) = (entity.kept, entity.pending);
        let path = entity.path.take();
        let slot_name = entity.slot_name.take();
        let links = std::mem::take(&mut entity.links);
        let mut saved = entity.saved.clone();
        saved.under_edit();
        let (bytes, stamp) = match held {
            true => (saved.bytes().clone(), saved.stamp),
            false => (bytes, fresh),
        };
        let replaced =
            LocalEntity::new(id, entity.name.clone(), entity.origin.clone(), bytes, stamp);
        let verify = replaced.verify();
        *entity = LocalEntity {
            kept,
            slot_name,
            saved,
            links,
            pending,
            path,
            modified: entity.modified,
            seen: entity.seen.clone(),
            ..replaced
        };
        // A take held over the bytes before lies over nothing now.
        if matches!(
            self.edits.get(&id),
            Some(Held {
                made: Made::Laid { .. },
                ..
            })
        ) {
            self.mark_pending(id, false);
        }
        Some(verify)
    }

    pub fn duplicate(&mut self, id: u64, log: &mut Log) -> Option<u64> {
        let source = self.get(id)?;
        let name = crate::strings::tagged(
            &source.name,
            &format!("{} copy", crate::strings::display_name(&source.name)),
        );
        let bytes = match self.whole(id) {
            Ok(bytes) => bytes.into_owned(),
            Err(e) => {
                log.error(format!("{}: {e}", source.name));
                log.trouble(format!(
                    "“{}” could not be read, so it was not copied.",
                    source.name
                ));
                return None;
            }
        };
        let origin = source.origin.clone();
        Some(self.ingest(name, origin, bytes, log))
    }

    pub fn remove(&mut self, id: u64, log: &mut Log) {
        if let Some(gone) = self.forget(id) {
            log.say(format!("Removed “{}” from this computer.", gone.name));
        }
    }

    /// Let go of an asset without a word, as when it turns out to be another asset's
    /// file.
    pub fn forget(&mut self, id: u64) -> Option<LocalEntity> {
        self.arriving.remove(&id);
        self.built_asks.remove(&id);
        self.moving_over.remove(&id);
        self.keeping.remove(&id);
        self.saving_over.remove(&id);
        self.writing.remove(&id);
        self.edits.remove(&id);
        self.plans.remove(&id);
        self.forget_saves(id);
        let at = self.position(id)?;
        let gone = self.entities.remove(at);
        if let (true, Some(path)) = (gone.kept, &gone.path) {
            let path = path.clone();
            self.file_asks.push(FileAsk::Delete { id, path });
        }
        self.moved();
        Some(gone)
    }

    /// Let go of every asset on this computer, as another library takes its place, and
    /// return their ids. The views of slots stay.
    pub fn close_library(&mut self) -> Vec<u64> {
        let gone = self.listed().map(|entity| entity.id).collect();
        self.entities.retain(|entity| !entity.kept);
        self.built_asks.clear();
        self.built.clear();
        self.let_go();
        self.moved();
        gone
    }

    /// Drop the checks, reads and decodes waiting on assets no longer held, so that the
    /// files' handles close.
    ///
    /// ⚠️ A check or read already running holds its file until it answers.
    fn let_go(&mut self) {
        let entities = &self.entities;
        let held = |id: u64| entities.iter().any(|entity| entity.id == id);
        self.checks.retain(|(id, _)| held(*id));
        self.edits.retain(|id, _| held(*id));
        self.plans.retain(|id, _| held(*id));
        self.on_file.retain(|id, _| held(*id));
        self.sent.retain(|id, _| held(*id));
        self.replaced.retain(|id| held(*id));
        self.moving_over.retain(|id, _| held(*id));
        self.keeping.retain(|id, _| held(*id));
        self.saving_over.retain(|id, _| held(*id));
        self.writing.retain(|id, _| held(*id));
        self.undecoded.retain(|id| held(*id));
        self.hurried.get_mut().retain(|id| held(*id));
        self.wanted.get_mut().retain(|id, _| held(*id));
        self.asked.retain(|id| held(*id));
        self.selected.retain(|id| held(*id));
        if self.checking.as_ref().is_some_and(|check| !held(check.id)) {
            self.checking = None;
        }
        self.next_check();
    }

    /// The next id a new asset would take, for the store to carry over.
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Give no new asset an id below `next`, which a library opening has handed out.
    pub fn reserve(&mut self, next: u64) {
        self.next_id = self.next_id.max(next);
    }

    /// Restore what a previous session held, and return how many assets were refused.
    ///
    /// Every asset is verified on the way in, as bytes from a disk are. One held whole is
    /// decoded and re-encoded off the frame, and is [`VerifyState::Reading`] until then;
    /// one holding an unsaved edit is decoded here; one resting in its file has its
    /// checksum checked off the frame (see [`Workspace::poll`]); one unread holds nothing
    /// until [`Workspace::took`]. An id is refused if it leaves no room for the next id
    /// or is already in the list.
    pub fn restore(&mut self, saved: Vec<Saved>, next_id: Option<u64>, log: &mut Log) -> usize {
        let mut refused = 0;
        // Kept current with each asset restored, so an id is looked up, not searched for.
        let mut held = std::mem::take(&mut *self.positions());
        for Saved {
            id,
            name,
            path,
            origin,
            content,
            unsaved,
        } in saved
        {
            let Some(next) = id.checked_add(1) else {
                refused += 1;
                continue;
            };
            // Every id held is below the next one, so only an id below it can be held.
            if id < self.next_id && held.1.contains_key(&id) {
                refused += 1;
                continue;
            }
            let stamp = self.stamp();
            let entity = match (content, unsaved) {
                (Content::Resident { bytes, .. }, None) => {
                    self.undecoded.push_back(id);
                    LocalEntity::undecoded(id, name, origin, bytes, stamp)
                }
                (Content::Resting { file, .. }, None) => {
                    LocalEntity::resting(id, name, origin, file, stamp)
                }
                (content, None) => LocalEntity::listed_as(id, name, origin, content, stamp),
                (content, Some(edit)) => {
                    let edit = Bytes::from(edit);
                    // The saved and held bytes share a stamp, and are held once, only when
                    // they are the same bytes.
                    let (saved, bytes) = match content {
                        Content::Resident { bytes, .. } if bytes == edit => {
                            (Baseline::read(bytes.clone(), stamp), bytes)
                        }
                        Content::Resident { bytes, .. } => {
                            (Baseline::read(bytes, self.stamp()), edit)
                        }
                        content => {
                            let mut saved = Baseline::new(content, self.stamp());
                            saved.under_edit();
                            (saved, edit)
                        }
                    };
                    if let Some(file) = saved.file() {
                        self.checks.push_back((id, file.clone()));
                    }
                    LocalEntity {
                        saved,
                        ..LocalEntity::new(id, name, origin, bytes, stamp)
                    }
                }
            };
            let entity = LocalEntity { path, ..entity };
            if let Some(e) = entity
                .parse_error
                .as_ref()
                .filter(|_| !entity.has_no_format())
            {
                log.warn(format!("{}: {e}", entity.name));
            }
            self.next_id = self.next_id.max(next);
            held.1.insert(id, self.entities.len());
            self.entities.push(entity);
        }
        if let Some(next) = next_id {
            self.next_id = self.next_id.max(next);
        }
        self.moved();
        held.0 = self.layout;
        *self.at.get_mut() = held;
        self.next_check();
        refused
    }

    /// Make one of the fresh defaults and add it to the list.
    pub fn create(&mut self, kind: Fresh, log: &mut Log) -> Option<u64> {
        match kind.bytes() {
            Ok(bytes) => {
                let name = format!("untitled.{}", kind.tag());
                Some(self.ingest(name, Origin::Fresh, bytes, log))
            }
            Err(e) => {
                log.error(format!("new {}: {e}", kind.label()));
                log.trouble(format!("Could not make a new {}.", kind.label()));
                None
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn read_outside(from: &Outside) -> std::io::Result<Vec<u8>> {
    std::fs::read(from)
}

#[cfg(target_arch = "wasm32")]
async fn read_outside(from: &Outside) -> std::io::Result<Vec<u8>> {
    let buffer = wasm_bindgen_futures::JsFuture::from(from.array_buffer())
        .await
        .map_err(|e| std::io::Error::other(format!("{e:?}")))?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

/// Hand `bytes` to the user under `name`, however this target saves a file.
#[cfg(not(target_arch = "wasm32"))]
async fn save(name: String, bytes: Vec<u8>) -> Incoming {
    save_from(name, bytes.len() as u64, bytes.as_slice()).await
}

/// [`save`] for an asset resting in its file: the file is copied across, never held.
#[cfg(not(target_arch = "wasm32"))]
async fn save_file(name: String, file: Arc<OnDisk>) -> Incoming {
    save_from(name, file.len, file.reader()).await
}

#[cfg(not(target_arch = "wasm32"))]
async fn save_from(name: String, len: u64, source: impl std::io::Read) -> Incoming {
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_file_name(&name)
        .save_file()
        .await
    else {
        return Incoming::Note(format!("{name}: save canceled"));
    };
    match write_beside(handle.path(), source) {
        Ok(()) => Incoming::Note(format!("wrote {} ({len} bytes)", handle.file_name())),
        Err(e) => Incoming::Failed(format!("{name}: {e}")),
    }
}

/// Write what `source` yields to a sibling of `path` and rename it over `path`.
///
/// ⚠️ A library is hundreds of megabytes, and a write that stopped halfway would leave
/// the chosen file as neither the old nor the new one. The rename is the only moment the
/// chosen path changes, and the temp file is removed if anything fails.
#[cfg(not(target_arch = "wasm32"))]
fn write_beside(path: &std::path::Path, mut source: impl std::io::Read) -> std::io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = std::path::PathBuf::from(temp);
    let wrote = std::fs::File::create(&temp)
        .and_then(|mut out| std::io::copy(&mut source, &mut out))
        .and_then(|_| std::fs::rename(&temp, path));
    if wrote.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    wrote
}

/// The browser has no save picker: the bytes become a Blob behind an object URL, and
/// a synthetic anchor click hands that to the downloader.
#[cfg(target_arch = "wasm32")]
async fn save(name: String, bytes: Vec<u8>) -> Incoming {
    match download(&name, &bytes) {
        Ok(()) => Incoming::Note(format!("downloaded {name} ({} bytes)", bytes.len())),
        Err(e) => Incoming::Failed(format!("{name}: {e:?}")),
    }
}

/// [`save`] for an asset resting in its file: the browser hands the file over itself, and
/// nothing of it is read into this tab.
#[cfg(target_arch = "wasm32")]
fn save_file(name: &str, file: &OnDisk) -> Incoming {
    let Some(snapshot) = file.snapshot() else {
        return Incoming::Failed(format!("{name}: drawbar no longer reads its file"));
    };
    match hand_over(name, &snapshot) {
        Ok(()) => Incoming::Note(format!("downloaded {name} ({} bytes)", file.len)),
        Err(e) => Incoming::Failed(format!("{name}: {e:?}")),
    }
}

#[cfg(target_arch = "wasm32")]
fn download(name: &str, bytes: &[u8]) -> Result<(), wasm_bindgen::JsValue> {
    // `Uint8Array::from` copies into the JS heap, so the Blob does not alias Rust
    // memory that is about to be freed.
    let parts = js_sys::Array::new();
    parts.push(&js_sys::Uint8Array::from(bytes).into());
    let options = web_sys::BlobPropertyBag::new();
    options.set_type("application/octet-stream");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)?;
    hand_over(name, &blob)
}

/// Hand `blob` to the downloader under `name`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn hand_over(name: &str, blob: &web_sys::Blob) -> Result<(), wasm_bindgen::JsValue> {
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::JsValue;

    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let url = web_sys::Url::create_object_url_with_blob(blob)?;
    let anchor: web_sys::HtmlAnchorElement = document.create_element("a")?.unchecked_into();
    anchor.set_href(&url);
    anchor.set_download(name);
    anchor.click();
    // ⚠️ A browser may read the URL after the click returns, so it is let go of later.
    let revoke = wasm_bindgen::closure::Closure::once_into_js(move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
    web_sys::window()
        .ok_or_else(|| JsValue::from_str("no window"))?
        .set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 60_000)?;
    Ok(())
}

/// The same body under the shorter type-0 header the Electro 5's factory banks carry:
/// no CRC-32 word, and a CRC-16 over the whole file in the last two bytes.
#[cfg(test)]
pub(crate) fn as_type_0(bytes: &[u8]) -> Vec<u8> {
    let mut file = drawbar_usb::envelope::unwrap(bytes).expect("a CBIN file with a body");
    file.header.generation = Generation::V0;
    let mut out = std::io::Cursor::new(Vec::new());
    file.write_to(&mut out).expect("a type-0 container writes");
    out.into_inner()
}

/// The WAVs a drop of `path` brings: the file itself, or a folder's WAVs directly in
/// it, in name order, or why the folder did not read.
#[cfg(not(target_arch = "wasm32"))]
fn dropped_wavs(path: &std::path::Path) -> Result<Vec<std::path::PathBuf>, String> {
    let is_wav = |path: &std::path::Path| {
        path.is_file()
            && path
                .file_name()
                .is_some_and(|name| crate::newproject::is_wav_name(&name.to_string_lossy()))
    };
    if !path.is_dir() {
        return Ok(vec![path.to_path_buf()]);
    }
    let entries = std::fs::read_dir(path).map_err(|e| e.to_string())?;
    let mut wavs: Vec<std::path::PathBuf> = (entries.filter_map(|entry| Some(entry.ok()?.path())))
        .filter(|path| is_wav(path))
        .collect();
    wavs.sort();
    Ok(wavs)
}

/// Run a task that outlives the frame that started it.
///
/// ⚠️ wasm has one thread and cannot block: the future has to go to the microtask
/// queue, never to a thread, or the picker never resolves.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn spawn<F: std::future::Future<Output = ()> + Send + 'static>(future: F) {
    std::thread::Builder::new()
        .name("task".to_string())
        .spawn(move || drawbar_usb::block_on(future))
        .expect("failed to spawn thread");
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn spawn<F: std::future::Future<Output = ()> + 'static>(future: F) {
    wasm_bindgen_futures::spawn_local(future);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_dropped_folder_brings_the_wavs_directly_in_it_in_name_order() {
        let dir = crate::testing::Temp::new();
        for leaf in ["b.wav", "a.WAV", "notes.txt", "sub/c.wav"] {
            let path = dir.at(leaf);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        }
        let leaves: Vec<String> = (dropped_wavs(&dir.0).unwrap().iter())
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leaves, ["a.WAV", "b.wav"]);
        let file = dir.at("sub/c.wav");
        assert_eq!(dropped_wavs(&file), Ok(vec![file.clone()]));
    }

    #[test]
    fn wavs_picked_for_a_closed_sheet_do_not_join_the_next_one() {
        let mut workspace = Workspace::new(crate::testing::context());
        let mut log = Log::default();
        workspace.new_piano_setup();
        let first = workspace.piano_setup_mut().unwrap().token();
        workspace.take_piano_setup();
        workspace.poll(&mut log);
        workspace.new_piano_setup();
        let second = workspace.piano_setup_mut().unwrap().token();
        assert_ne!(first, second);
        let wav = || vec![("Grand-C3.wav".to_string(), Vec::new())];
        let _ = workspace.tx.send(Incoming::PianoWavs {
            sheet: first,
            files: wav(),
        });
        workspace.poll(&mut log);
        let setup = workspace.piano_setup_mut().unwrap();
        assert!(!setup.has_wavs(), "a late pick is let go");
        let _ = workspace.tx.send(Incoming::PianoWavs {
            sheet: second,
            files: wav(),
        });
        workspace.poll(&mut log);
        assert!(workspace.piano_setup_mut().unwrap().has_wavs());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_check_of_a_file_swapped_for_the_other_generation_is_refused() {
        use drawbar_format::cbin::{Cbin, RawBody};

        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let indexed = file.index.header().clone();
        assert_eq!(indexed.generation, Generation::V1);

        let mut body = drawbar_usb::envelope::unwrap(&bytes).unwrap().body.0;
        body.resize(body.len() + 0x2c - 0x18 - 2, 0);
        let swapped = Cbin {
            header: Header {
                generation: Generation::V0,
                ..indexed
            },
            body: RawBody(body),
        };
        let mut other = std::io::Cursor::new(Vec::new());
        swapped.write_to(&mut other).unwrap();
        let other = other.into_inner();
        assert_eq!(other.len(), bytes.len(), "a same-length swap");
        let path = dir.at("Marimba.nsmp");
        let time = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, &other).unwrap();
        let written = std::fs::File::options().write(true).open(&path);
        written.and_then(|file| file.set_modified(time)).unwrap();

        let ctx = crate::testing::context();
        let crate::work::Answer::Answered(Ok(sums)) = file.verify(&ctx).wait() else {
            panic!("the pass reads the swapped file");
        };
        assert!(sums.info.checksum_ok, "the swapped file is sound");
        let refused = Container::of_file(&file, sums).err();
        assert_eq!(
            refused.as_deref(),
            Some("the file changed while it was read")
        );
    }

    fn ingest(name: &str, bytes: Vec<u8>) -> LocalEntity {
        LocalEntity::new(1, name.into(), Origin::Fresh, bytes.into(), 0)
    }

    /// A workspace holding one program whole.
    fn program() -> (Workspace, u64, Log) {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let bytes = Fresh::Program.bytes().unwrap();
        let id = workspace.ingest("Grand.ne5p".into(), Origin::Fresh, bytes, &mut log);
        (workspace, id, log)
    }

    /// `bytes` with `tail` after them.
    fn and(bytes: &[u8], tail: u8) -> Vec<u8> {
        [bytes, &[tail]].concat()
    }

    fn body(workspace: &Workspace, id: u64) -> Vec<u8> {
        workspace.get(id).unwrap().bytes.to_vec()
    }

    fn renamed(name: &str) -> Edit {
        Edit::Sample(vec![("name".into(), name.into())])
    }

    #[test]
    fn an_asset_held_whole_works_on_its_body() {
        let (workspace, id, _) = program();
        let bytes = workspace.get(id).unwrap().bytes.clone();
        assert_eq!(workspace.working(id), Some(Working::Body(bytes)));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn an_asset_resting_in_its_file_works_on_an_edit_over_its_baseline() {
        let dir = crate::testing::Temp::new();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &crate::testing::sample_bytes());
        let mut workspace = Workspace::new(egui::Context::default());
        let id = crate::testing::rest(&mut workspace, "Marimba.nsmp", file);
        let over = workspace.get(id).unwrap().saved.stamp();
        let edit = None;
        assert_eq!(workspace.working(id), Some(Working::Edit { over, edit }));

        workspace.hold_edit(id, Some(renamed("Vibes")), Cause::User);
        let edit = Some(renamed("Vibes"));
        assert_eq!(workspace.working(id), Some(Working::Edit { over, edit }));
    }

    #[test]
    fn a_users_change_notes_what_the_asset_held_first_in_a_frame() {
        let (mut workspace, id, mut log) = program();
        let before = workspace.working(id).unwrap();
        let bytes = body(&workspace, id);
        workspace.replace_bytes(id, and(&bytes, 1), Cause::User, &mut log);
        workspace.replace_bytes(id, and(&bytes, 2), Cause::User, &mut log);
        let revert = false;
        assert_eq!(workspace.take_notes(), [Note { id, before, revert }]);
        assert_eq!(workspace.take_notes(), [], "the notes were taken");
    }

    #[test]
    fn a_change_that_follows_notes_nothing() {
        let (mut workspace, id, mut log) = program();
        let bytes = and(&body(&workspace, id), 1);
        workspace.replace_bytes(id, bytes, Cause::Follow, &mut log);
        assert_eq!(workspace.take_notes(), []);
    }

    #[test]
    fn a_reverts_note_says_it_is_a_revert() {
        let (mut workspace, id, mut log) = program();
        let bytes = and(&body(&workspace, id), 1);
        workspace.replace_bytes(id, bytes, Cause::Follow, &mut log);
        let before = workspace.working(id).unwrap();
        workspace.revert(id, &mut log);
        let revert = true;
        assert_eq!(workspace.take_notes(), [Note { id, before, revert }]);
    }

    #[test]
    fn holding_a_body_puts_back_its_allocation_and_notes_nothing() {
        let (mut workspace, id, mut log) = program();
        let bytes = body(&workspace, id);
        workspace.replace_bytes(id, and(&bytes, 1), Cause::Follow, &mut log);
        let held = workspace.working(id).unwrap();
        workspace.replace_bytes(id, and(&bytes, 2), Cause::Follow, &mut log);

        assert!(workspace.hold(id, &held, &mut log));
        assert!(
            workspace.working(id).unwrap().shares(&held),
            "one allocation"
        );
        assert_eq!(workspace.take_notes(), []);
    }

    #[test]
    fn holding_what_an_asset_works_on_changes_nothing() {
        let (mut workspace, id, mut log) = program();
        let held = workspace.working(id).unwrap();
        let stamp = workspace.get(id).unwrap().stamp;
        assert!(workspace.hold(id, &held, &mut log));
        assert_eq!(workspace.working(id), Some(held));
        assert_eq!(workspace.get(id).unwrap().stamp, stamp);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn holding_an_edit_over_another_baseline_is_refused() {
        let dir = crate::testing::Temp::new();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &crate::testing::sample_bytes());
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = crate::testing::rest(&mut workspace, "Marimba.nsmp", file);
        let held = workspace.working(id);
        let over = workspace.get(id).unwrap().saved.stamp() + 1;
        let edit = Some(renamed("Vibes"));

        assert!(!workspace.hold(id, &Working::Edit { over, edit }, &mut log));
        assert_eq!(workspace.working(id), held);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn holding_no_edit_while_a_save_of_the_edit_is_sent_is_refused() {
        let dir = crate::testing::Temp::new();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &crate::testing::sample_bytes());
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = crate::testing::rest(&mut workspace, "Marimba.nsmp", file);
        let unedited = workspace.working(id).unwrap();
        workspace.hold_edit(id, Some(renamed("Vibes")), Cause::User);
        assert!(workspace.save_edit(id));
        workspace.send_edit(id).expect("the store takes it");

        assert!(!workspace.hold(id, &unedited, &mut log));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_body_over_a_file_and_the_file_are_held_in_turn() {
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = crate::testing::rest(&mut workspace, "Marimba.nsmp", file);
        workspace.replace_bytes(id, and(&bytes, 1), Cause::Follow, &mut log);
        let whole = workspace.working(id).unwrap();
        workspace.revert(id, &mut log);
        let resting = workspace.working(id).unwrap();
        assert!(matches!(resting, Working::Edit { edit: None, .. }));

        assert!(workspace.hold(id, &whole, &mut log), "the body back");
        assert_eq!(workspace.working(id).as_ref(), Some(&whole));
        assert!(workspace.hold(id, &resting, &mut log), "the file again");
        assert_eq!(workspace.working(id).as_ref(), Some(&resting));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn an_edit_made_during_its_save_is_kept_over_the_file_the_save_wrote() {
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut workspace = Workspace::new(egui::Context::default());
        let id = crate::testing::rest(&mut workspace, "Marimba.nsmp", file);
        let named = |names: &[&str]| {
            let sets = names
                .iter()
                .map(|name| ("name".to_string(), name.to_string()));
            Edit::Sample(sets.collect())
        };
        workspace.hold_edit(id, Some(named(&["Vibes"])), Cause::User);
        assert!(workspace.save_edit(id));
        let (from, rewrite) = workspace.send_edit(id).expect("the store takes it");
        workspace.hold_edit(id, Some(named(&["Vibes", "Bells"])), Cause::User);

        let (out, _) = crate::testing::streamed(&rewrite.pieces(&from).unwrap(), &bytes);
        std::fs::write(dir.at("Saved.nsmp"), out.unwrap()).unwrap();
        let saved = crate::testing::on_disk(&dir, "Saved.nsmp", &dir.read("Saved.nsmp"));
        workspace.edit_saved(id, saved.clone());

        assert_eq!(workspace.edit(id), Some(&named(&["Vibes", "Bells"])));
        let (over, _) = workspace.edit_of(id).expect("it applies to the saved file");
        assert!(Arc::ptr_eq(over, &saved));
        assert!(workspace.get(id).unwrap().is_unsaved());
        assert!(!workspace.saving_edit(id), "and waits to be saved again");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn an_edit_back_to_the_file_made_during_a_save_that_fails_leaves_nothing_unsaved() {
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut workspace = Workspace::new(egui::Context::default());
        let id = crate::testing::rest(&mut workspace, "Marimba.nsmp", file);
        let named = |names: &[&str]| {
            let sets = names
                .iter()
                .map(|name| ("name".to_string(), name.to_string()));
            Edit::Sample(sets.collect())
        };
        workspace.hold_edit(id, Some(named(&["Vibes"])), Cause::User);
        assert!(workspace.save_edit(id));
        workspace.send_edit(id).expect("the store takes it");
        workspace.hold_edit(id, Some(named(&["Vibes", "Marimba"])), Cause::User);
        assert!(
            workspace.get(id).unwrap().is_unsaved(),
            "held while the save is out"
        );

        workspace.edit_not_saved(id);

        assert_eq!(workspace.edit(id), None);
        assert!(!workspace.get(id).unwrap().is_unsaved());
    }

    /// The write records the checksum of the file the slot took.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_send_landing_after_an_edit_was_saved_keeps_the_saved_edit() {
        let dir = crate::testing::Temp::new();
        let sent = crate::testing::on_disk(&dir, "Upright.npno", &crate::testing::piano(4));
        let edited = crate::testing::on_disk(&dir, "Edited.npno", &crate::testing::piano(5));
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = crate::testing::rest(&mut workspace, "Upright.npno", sent.clone());
        workspace.settle_files(&mut log);
        let crc32 = workspace.get(id).unwrap().saved.crc32().expect("checked");

        workspace.edit_saved(id, edited.clone());
        workspace.settle_files(&mut log);
        workspace.landed_file(id, sent, crc32);

        let entity = workspace.get(id).unwrap();
        assert!(entity
            .rests()
            .is_some_and(|file| Arc::ptr_eq(file, &edited)));
        assert!(!entity.is_unsaved(), "the edit is saved");
        assert_ne!(entity.saved.crc32(), Some(crc32), "so the slot is behind");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn an_asset_sent_from_a_file_reads_as_what_its_slot_reports_before_the_file_is_checked() {
        let dir = crate::testing::Temp::new();
        let now = crate::testing::piano(5);
        let sent = crate::testing::on_disk(&dir, "Sent.npno", &now);
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let piano = crate::testing::piano(4);
        let id = workspace.ingest("Upright.npno".into(), Origin::Fresh, piano, &mut log);
        let reported = print_of(&now).expect("a piano is a container");

        workspace.landed_file(id, sent, reported.crc);

        assert_eq!(workspace.get(id).unwrap().saved_print(), Some(reported));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_decode_after_the_check_leaves_the_checksum_the_check_took() {
        let dir = crate::testing::Temp::new();
        let theirs = crate::testing::on_disk(&dir, "Upright.npno", &crate::testing::piano(4));
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let bytes = Fresh::Program.bytes().unwrap();
        workspace.restore(
            vec![Saved {
                id: 1,
                name: "Mine.ne5p".into(),
                path: None,
                origin: Origin::Fresh,
                content: Content::whole(bytes.clone()),
                unsaved: None,
            }],
            None,
            &mut log,
        );
        assert!(workspace.get(1).unwrap().reading(), "not decoded yet");

        workspace.rebase_file(1, theirs);
        while let Some(check) = &workspace.checking {
            let answer = check.job.wait();
            workspace.checked(answer, &mut log);
        }
        let checked = workspace.get(1).unwrap().saved.crc32();
        assert!(checked.is_some(), "the check took the file's checksum");
        workspace.settle_files(&mut log);

        let entity = workspace.get(1).unwrap();
        assert!(!entity.reading(), "decoded");
        assert_eq!(entity.saved.crc32(), checked);
    }

    #[test]
    fn a_decode_gives_a_file_not_read_no_checksum() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        workspace.restore(unread_assets(1, 10), None, &mut log);
        workspace.unsave(1);
        workspace.read_now([1], &mut log);

        let entity = workspace.get(1).unwrap();
        assert!(!entity.reading(), "its empty bytes are decoded");
        assert_eq!(entity.saved.whole_crc(), None);
        assert_eq!(entity.saved.size(), 10);
    }

    /// Closing a library lets go of the files its assets rested in, checks still waiting
    /// their turn included, so no handle to the library it left stays open.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn closing_the_library_lets_go_of_the_files_its_assets_rest_in() {
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::sample_bytes();
        let mut workspace = Workspace::new(egui::Context::default());
        let files: Vec<Arc<OnDisk>> = ["First.nsmp", "Second.nsmp", "Third.nsmp"]
            .into_iter()
            .map(|name| {
                let file = crate::testing::on_disk(&dir, name, &bytes);
                crate::testing::rest(&mut workspace, name, file.clone());
                file
            })
            .collect();
        workspace.poll(&mut Log::default());
        let waiting = &files[2];
        assert!(Arc::strong_count(waiting) > 2, "its check waits its turn");

        workspace.close_library();
        assert_eq!(workspace.listed().count(), 0);
        assert_eq!(Arc::strong_count(waiting), 1, "only this test holds it");
    }

    /// The number a file and a slot are compared on is the CRC-32 of the wire body, and
    /// the word a type-1 header stores at `0x18` is that same number.
    #[test]
    fn the_body_checksum_is_the_word_a_type_1_header_stores() {
        let bytes = Fresh::Program.bytes().unwrap();
        let entity = ingest("untitled.ne5p", bytes.clone());
        let container = entity
            .container
            .as_ref()
            .expect("a fresh program is a CBIN file");
        assert_eq!(container.header.generation, Generation::V1);
        let body = drawbar_usb::envelope::unwrap(&bytes).expect("a file the wire takes");
        let hashed = drawbar_format::crc::crc32(&body.body.0);
        assert_eq!(container.body_crc32, hashed);
        assert_eq!(
            container.body_crc32,
            u32::from_le_bytes(bytes[0x18..0x1c].try_into().unwrap()),
        );
        assert_eq!(entity.saved.crc32(), Some(hashed));
    }

    /// ⚠️ A type-0 container stores no body checksum, only a CRC-16 over the whole file.
    /// The number the instrument reports for a slot is computed from the body, not read
    /// from the header, which is the only way an Electro 5 factory program can be
    /// compared with the slot holding it.
    #[test]
    fn a_type_0_file_has_the_body_checksum_its_header_does_not_carry() {
        let bytes = as_type_0(&Fresh::Program.bytes().unwrap());
        let entity = ingest("Circling Bells.ne5p", bytes.clone());
        let container = entity.container.as_ref().expect("still a CBIN file");
        assert_eq!(container.header.generation, Generation::V0);
        assert!(container.checksum_ok);
        assert_eq!(container.checksum_label, "crc16:");

        let body = drawbar_usb::envelope::unwrap(&bytes).expect("a file the wire takes");
        let hashed = drawbar_format::crc::crc32(&body.body.0);
        assert_eq!(container.body_crc32, hashed);
        assert_eq!(entity.saved.crc32(), Some(hashed));
    }

    /// The New menu claims no more than this about a zeroed body.
    #[test]
    fn every_fresh_default_round_trips_under_its_own_tag() {
        for kind in Fresh::ALL.iter().filter(|kind| **kind != Fresh::Text) {
            let entity = ingest("untitled", kind.bytes().unwrap());
            assert!(entity.parse_error.is_none(), "{kind:?}");
            assert_eq!(entity.tag(), kind.tag(), "{kind:?}");
            assert!(matches!(entity.verify(), VerifyState::Ok), "{kind:?}");
            assert!(
                entity.container.expect("a CBIN file").checksum_ok,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_new_note_is_an_empty_file_that_is_already_a_note() {
        let entity = ingest("untitled.txt", Fresh::Text.bytes().unwrap());
        assert!(entity.bytes.is_empty());
        assert!(entity.container.is_none(), "a note is under no container");
        assert_eq!(entity.tag(), Fresh::Text.tag());
        assert_eq!(
            crate::browser::Kind::of(&entity),
            crate::browser::Kind::Text
        );
    }

    /// A kind on no menu cannot be found, and one on two is offered twice. The Electro 7's
    /// live slot is held back on purpose.
    #[test]
    fn every_kind_but_the_one_held_back_is_offered_exactly_once() {
        let mut seen: Vec<Fresh> = Fresh::FAMILIES
            .iter()
            .flat_map(|family| family.kinds.iter().copied())
            .chain(Fresh::LOOSE)
            .collect();
        assert_eq!(seen.len(), Fresh::ALL.len() - 1);
        for kind in Fresh::ALL {
            if kind == Fresh::Electro7Live {
                continue;
            }
            let at = seen.iter().position(|held| *held == kind);
            seen.remove(at.unwrap_or_else(|| panic!("{kind:?} is on no menu")));
        }
        assert!(seen.is_empty());
    }

    #[test]
    fn a_new_file_that_is_mostly_zeros_says_so() {
        assert!(!Fresh::Program.zeroed() && Fresh::Program.note().is_none());
        for kind in Fresh::ALL.iter().filter(|kind| kind.zeroed()) {
            let note = kind.note().unwrap_or_else(|| panic!("{kind:?}"));
            assert!(note.contains("zero"), "{kind:?}: {note}");
        }
        let electro7 = Fresh::FAMILIES
            .iter()
            .find(|family| family.label == "Electro 7")
            .unwrap();
        for kind in electro7.kinds {
            let note = kind.note().unwrap_or_else(|| panic!("{kind:?}"));
            let note = note.to_lowercase();
            assert!(note.contains("almost every"), "{kind:?}: {note}");
        }
    }

    #[test]
    fn no_new_live_slot_is_offered_for_an_electro_7() {
        let offered: Vec<Fresh> = Fresh::FAMILIES
            .iter()
            .flat_map(|family| family.kinds.iter().copied())
            .collect();
        assert!(!offered.contains(&Fresh::Electro7Live));
        assert!(offered.contains(&Fresh::Electro7Program));
        assert!(offered.contains(&Fresh::Electro7Settings));
        assert!(offered.contains(&Fresh::Live), "an Electro 5 takes one");
    }

    /// Two tags the same would be two menu entries making the same file.
    #[test]
    fn no_two_kinds_share_a_tag() {
        let mut tags: Vec<&str> = Fresh::ALL.iter().map(|kind| kind.tag()).collect();
        tags.sort_unstable();
        let held = tags.len();
        tags.dedup();
        assert_eq!(tags.len(), held);
    }

    /// ⚠️ `Africa Split.ne5p copy` puts the tag in the middle of the name, where nothing
    /// reads it: an export then stacks a second one on the end.
    #[test]
    fn a_duplicate_is_a_copy_of_the_name_under_the_same_tag() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        for (name, copied, exported) in [
            ("untitled.txt", "untitled copy.txt", "untitled-copy.txt"),
            (
                "Africa Split.ne5p",
                "Africa Split copy.ne5p",
                "Africa-Split-copy.ne5p",
            ),
            // No tag to keep, so the export takes one from the bytes, which are words.
            (
                "no tag at all",
                "no tag at all copy",
                "no-tag-at-all-copy.txt",
            ),
        ] {
            let id = workspace.ingest(
                name.to_string(),
                Origin::Fresh,
                b"Set 1\n".to_vec(),
                &mut log,
            );
            let copy = workspace
                .duplicate(id, &mut log)
                .expect("it is on the list");
            let copy = workspace.get(copy).expect("the copy");
            assert_eq!(copy.name, copied);
            assert_eq!(
                export_filename(&copy.name, &copy.bytes),
                exported,
                "and an export does not stack a second tag on it"
            );
        }
    }

    /// ⚠️ Whether an asset is text is computed once, when its bytes land. A value that
    /// outlived its bytes would leave a document editing a file that is no longer there.
    #[test]
    fn whether_an_asset_is_words_follows_its_bytes() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let id = workspace.ingest("held".into(), Origin::Fresh, b"Set 1\n".to_vec(), &mut log);
        assert!(workspace.get(id).expect("held").is_text());

        workspace.replace_bytes(id, vec![0x00, 0xff, 0x01, 0xfe], Cause::User, &mut log);
        let held = workspace.get(id).expect("held");
        assert!(!held.is_text(), "these bytes are no longer words");
        assert_eq!(crate::browser::Kind::of(held), crate::browser::Kind::Other);

        workspace.revert(id, &mut log);
        assert!(workspace.get(id).expect("held").is_text(), "and back again");
    }

    #[test]
    fn a_view_is_not_on_this_computer_until_it_is_kept() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let at = Location { bank: 6, slot: 3 };
        let device = || Origin::Device {
            class: ObjectClass::Program,
            at,
        };

        let viewed = workspace.view(
            "Africa-Split.ne5p".into(),
            device(),
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );
        let copied = workspace.ingest(
            "Squabble-B.ne5p".into(),
            device(),
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );

        assert!(workspace.is_view(viewed) && !workspace.is_view(copied));
        let listed: Vec<u64> = workspace.listed().map(|e| e.id).collect();
        assert_eq!(listed, vec![copied], "a view is not in the local list");
        // It is still an entity in every other way: a tab and a send both find it.
        assert!(workspace.get(viewed).is_some());
        assert_eq!(workspace.entities().len(), 2);

        // Edited, it stays a view; kept, it stops being one and keeps its edit.
        let edited = workspace.get(viewed).unwrap().bytes.to_vec();
        workspace.replace_bytes(viewed, [edited, vec![]].concat(), Cause::User, &mut log);
        assert!(workspace.is_view(viewed));
        workspace.keep(viewed, &mut log);
        assert!(!workspace.is_view(viewed));
        assert_eq!(workspace.listed().count(), 2);
    }

    /// ⚠️ A view is not on this computer, and the activity log records where a slot's
    /// bytes went, so the log must not say it was kept.
    #[test]
    fn viewing_a_slot_says_that_and_not_that_it_was_kept() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = workspace.view(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at: Location { bank: 6, slot: 3 },
            },
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );

        assert!(workspace.is_view(id));
        assert!(log.status().1.starts_with("Viewing "), "{}", log.status().1);
        assert!(
            !log.iter()
                .any(|entry| entry.text.contains("is on this computer.")),
            "a view was never taken onto this computer"
        );
        // The detail of what arrived is still recorded, view or not.
        assert!(log.iter().any(|entry| entry.text.contains("verified")));
    }

    #[test]
    fn a_view_goes_when_the_last_tab_on_it_closes() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let at = Location { bank: 6, slot: 3 };
        let viewed = workspace.view(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at,
            },
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );
        let local = workspace.create(Fresh::Program, &mut log).unwrap();

        let queue = Queue::default();
        workspace.close_views(|id| id == viewed, &queue, &mut log);
        assert!(workspace.get(viewed).is_some(), "its tab is still open");

        workspace.close_views(|_| false, &queue, &mut log);
        assert!(workspace.get(viewed).is_none());
        assert!(workspace.get(local).is_some(), "kept is kept");
    }

    /// ⚠️ A view is the only copy of what it holds, and the × on its tab has no undo.
    #[test]
    fn a_view_with_changes_in_it_is_kept_rather_than_dropped() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let at = |slot| Location { bank: 6, slot };
        let view = |workspace: &mut Workspace, slot, log: &mut Log| {
            workspace.view(
                format!("view-{slot}.ne5p"),
                Origin::Device {
                    class: ObjectClass::Program,
                    at: at(slot),
                },
                Fresh::Program.bytes().unwrap(),
                log,
            )
        };

        let edited = view(&mut workspace, 0, &mut log);
        let owed = view(&mut workspace, 1, &mut log);
        let untouched = view(&mut workspace, 2, &mut log);

        let bytes = workspace.get(edited).unwrap().bytes.to_vec();
        workspace.replace_bytes(edited, [bytes, vec![0]].concat(), Cause::User, &mut log);
        let mut queue = Queue::default();
        crate::queue::enqueue(
            &workspace,
            &mut crate::device::Device::new(workspace.ctx().clone()),
            &mut queue,
            &mut log,
            owed,
            ObjectClass::Program,
            at(1),
        );
        assert!(precious(workspace.get(edited).unwrap(), &queue));
        assert!(precious(workspace.get(owed).unwrap(), &queue));
        assert!(!precious(workspace.get(untouched).unwrap(), &queue));

        // Every tab closes at once.
        workspace.close_views(|_| false, &queue, &mut log);

        assert!(workspace.get(untouched).is_none(), "the slot still has it");
        let listed: Vec<u64> = workspace.listed().map(|e| e.id).collect();
        assert_eq!(listed, vec![edited, owed], "and the changes survive");
        assert!(!workspace.is_view(edited) && !workspace.is_view(owed));
        // Promoting it does not take it out of the queue.
        assert!(queue.holds(owed));
        assert!(log.status().1.contains("kept on this computer"));
    }

    /// ⚠️ An edit not yet applied to the bytes is the same loss: a piano library's plan
    /// is held by the document, not the file, and dropping the view would silently
    /// discard it.
    #[test]
    fn a_view_whose_edit_is_still_a_plan_is_kept_rather_than_dropped() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let planning = workspace.view(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at: Location { bank: 6, slot: 3 },
            },
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );
        let queue = Queue::default();
        assert!(!precious(workspace.get(planning).unwrap(), &queue));

        workspace.mark_pending(planning, true);
        assert!(precious(workspace.get(planning).unwrap(), &queue));
        workspace.close_views(|_| false, &queue, &mut log);
        assert!(workspace.get(planning).is_some(), "the plan survives");
        assert!(!workspace.is_view(planning), "and is listed");
    }

    /// ⚠️ A library is hundreds of megabytes, so the chosen file is replaced only by a
    /// rename.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_save_lands_whole_and_leaves_no_temporary_beside_it() {
        let dir = std::env::temp_dir().join("drawbar-save-beside");
        std::fs::create_dir_all(&dir).expect("a directory to save into");
        let path = dir.join("Royal Grand.npno");
        std::fs::write(&path, b"what was there before").expect("a file to replace");

        write_beside(&path, &b"the bytes the editor made"[..]).expect("it writes");
        assert_eq!(
            std::fs::read(&path).expect("it is there"),
            b"the bytes the editor made"
        );
        let left: Vec<std::ffi::OsString> = std::fs::read_dir(&dir)
            .expect("it is still a directory")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(left, [path.file_name().expect("a name")], "{left:?}");

        let nowhere = dir.join("no-such-folder").join("Royal Grand.npno");
        assert!(write_beside(&nowhere, &b"anything"[..]).is_err());
        assert!(!nowhere.with_extension("npno.tmp").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_slot_has_at_most_one_view() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let at = Location { bank: 6, slot: 3 };
        let elsewhere = Location { bank: 6, slot: 4 };
        let class = ObjectClass::Program;

        assert_eq!(workspace.view_of(class, at), None);
        let id = workspace.view(
            "Africa-Split.ne5p".into(),
            Origin::Device { class, at },
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );
        assert_eq!(workspace.view_of(class, at), Some(id));
        assert_eq!(workspace.view_of(class, elsewhere), None);
        assert_eq!(workspace.view_of(ObjectClass::SetList, at), None);

        // A copy on this computer is not a view of the slot, however it got here.
        workspace.ingest(
            "Africa-Split.ne5p".into(),
            Origin::Device { class, at },
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );
        assert_eq!(workspace.view_of(class, at), Some(id));
        // And once the view is kept, the slot has none.
        workspace.keep(id, &mut log);
        assert_eq!(workspace.view_of(class, at), None);
    }

    /// The raw-body export is the file without its container: for a type-1 file,
    /// everything from `body_start` on.
    #[test]
    fn the_raw_body_export_drops_the_container_header() {
        let entity = ingest("untitled.ne5p", Fresh::Program.bytes().unwrap());
        let body = entity.raw_body().expect("a CBIN file has a body");
        assert_eq!(body.len(), ne5::program::BODY_LEN);
        assert_eq!(
            body.as_slice(),
            &entity.bytes[Generation::V1.body_start() as usize..],
        );
    }

    /// The name is kept as written everywhere; only the export dialog sees a path-safe
    /// form, with the extension taken from the bytes when the name carries none.
    #[test]
    fn an_export_sanitizes_the_name_and_supplies_the_extension() {
        let bytes = Fresh::Program.bytes().unwrap();
        let file = |name: &str| export_filename(name, &bytes);
        assert_eq!(file("Big strings"), "Big-strings.ne5p");
        assert_eq!(file("patch.ne5p"), "patch.ne5p", "a carried tag is kept");
        assert_eq!(file("Bass 2.0"), "Bass-2.0.ne5p", "a dot is not a tag");
        assert_eq!(file("../../etc/passwd"), "etc-passwd.ne5p");
        assert_eq!(file("  "), "unnamed.ne5p");
        assert_eq!(
            export_filename("Big strings", &[0x00, 0xff, 0x01, 0xfe]),
            "Big-strings.bin",
        );
        assert_eq!(
            export_filename("Set 1", b"Set 1\n"),
            "Set-1.txt",
            "words are a note, and a note is exported as one"
        );
    }

    #[test]
    fn bytes_carry_a_stamp_that_changes_only_when_they_do() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();

        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let opened = workspace.get(id).unwrap().bytes.to_vec();
        let stamp = |workspace: &Workspace| workspace.get(id).unwrap().stamp;
        let first = stamp(&workspace);

        workspace.rename(id, "Africa-Split".into());
        assert_eq!(stamp(&workspace), first, "the bytes did not move");

        let (_, edited) =
            crate::fields::apply(&opened, &[("center_panel.gain".into(), "96".into())]).unwrap();
        workspace.replace_bytes(id, edited, Cause::User, &mut log);
        let second = stamp(&workspace);
        assert_ne!(second, first);

        workspace.revert(id, &mut log);
        assert_eq!(
            stamp(&workspace),
            first,
            "the saved bytes are back under the stamp they were saved with"
        );

        // Reverting to the bytes already held changes nothing, stamp included.
        workspace.revert(id, &mut log);
        assert_eq!(stamp(&workspace), first);
    }

    #[test]
    fn an_asset_is_unsaved_while_it_holds_something_its_baseline_does_not() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();

        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let opened = workspace.get(id).unwrap().bytes.to_vec();
        let unsaved = |workspace: &Workspace| workspace.get(id).unwrap().is_unsaved();
        assert!(!unsaved(&workspace), "a fresh asset starts saved");

        let (_, edited) =
            crate::fields::apply(&opened, &[("center_panel.gain".into(), "96".into())]).unwrap();
        workspace.replace_bytes(id, edited.clone(), Cause::User, &mut log);
        assert!(unsaved(&workspace));
        assert_eq!(*workspace.get(id).unwrap().saved.bytes(), opened);

        // Saving moves the baseline onto what it holds; the bytes do not move.
        workspace.mark_saved(id);
        assert!(!unsaved(&workspace));
        assert_eq!(*workspace.get(id).unwrap().saved.bytes(), edited);
        assert_eq!(workspace.get(id).unwrap().bytes, edited);

        // Reverting moves the bytes back onto the baseline, which stays where it is.
        let (_, again) =
            crate::fields::apply(&edited, &[("center_panel.gain".into(), "12".into())]).unwrap();
        workspace.replace_bytes(id, again, Cause::User, &mut log);
        assert!(unsaved(&workspace));
        workspace.revert(id, &mut log);
        assert!(!unsaved(&workspace));
        assert_eq!(workspace.get(id).unwrap().bytes, edited);

        // An edit undone by hand is back at the baseline too.
        let (_, away) =
            crate::fields::apply(&edited, &[("center_panel.gain".into(), "12".into())]).unwrap();
        workspace.replace_bytes(id, away, Cause::User, &mut log);
        assert!(unsaved(&workspace));
        workspace.replace_bytes(id, edited, Cause::User, &mut log);
        assert!(!unsaved(&workspace), "it holds what it was saved as again");
    }

    /// ⚠️ The other half of unsaved. A piano library's plan is an edit its bytes do not
    /// hold, because nothing is copied until something needs the bytes. An asset reading
    /// as saved while a plan stood would offer no revert, show no star, and be discarded
    /// with the view it was edited in.
    #[test]
    fn an_asset_is_unsaved_while_an_editor_holds_an_edit_its_bytes_do_not() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let queue = Queue::default();

        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        assert!(!workspace.get(id).unwrap().is_unsaved());

        assert!(workspace.mark_pending(id, true), "the edit is news");
        assert!(!workspace.mark_pending(id, true), "and is news only once");
        let held = workspace.get(id).unwrap();
        assert!(held.is_unsaved());
        assert_eq!(
            held.bytes,
            *held.saved.bytes(),
            "with no body copied for it"
        );
        assert!(precious(held, &queue));

        workspace.revert(id, &mut log);
        assert!(
            !workspace.get(id).unwrap().is_unsaved(),
            "and reverting an edit the bytes never held only drops the edit",
        );
        assert!(
            log.status().1.contains("back as it was last saved"),
            "{}",
            log.status().1,
        );
    }

    /// An edit made while the write was in flight exists only on this computer.
    #[test]
    fn a_write_that_landed_saves_what_it_carried_rather_than_a_later_edit() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let sent = workspace.get(id).unwrap().bytes.to_vec();

        let (_, edited) =
            crate::fields::apply(&sent, &[("center_panel.gain".into(), "96".into())]).unwrap();
        workspace.replace_bytes(id, edited.clone(), Cause::User, &mut log);
        workspace.landed(id, sent.clone());
        assert!(
            workspace.get(id).unwrap().is_unsaved(),
            "the edit made in flight is still owed"
        );
        assert_eq!(*workspace.get(id).unwrap().saved.bytes(), sent);

        workspace.landed(id, edited);
        assert!(
            !workspace.get(id).unwrap().is_unsaved(),
            "a write of what it holds leaves nothing owed"
        );
    }

    #[test]
    fn a_write_that_landed_saves_an_asset_whose_save_did_not_land() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let sent = workspace.get(id).unwrap().bytes.to_vec();
        workspace.unsave(id);
        assert!(workspace.get(id).unwrap().is_unsaved());

        workspace.landed(id, sent);
        assert!(
            !workspace.get(id).unwrap().is_unsaved(),
            "a write of what it holds leaves nothing owed"
        );
    }

    /// A project is text, so the bytes at the CBIN tag offset mean nothing. The export
    /// must not read a tag out of the prose, and the long extension counts as carried.
    #[test]
    fn a_project_export_keeps_its_own_extension() {
        let project = drawbar_format::formats::nsmpproj::Project::new(
            "One",
            &[drawbar_format::formats::nsmpproj::NewZone {
                path: "one.wav".into(),
                sample_rate: 44100,
                frames: 44100,
                root_key: 60,
            }],
            0,
        )
        .unwrap();
        let bytes = drawbar_format::to_bytes(&Entity::SampleProject(project)).unwrap();
        assert_eq!(
            export_filename("proj.nsmpproj", &bytes),
            "proj.nsmpproj",
            "a carried project extension is kept"
        );
        assert_eq!(export_filename("My Kit", &bytes), "My-Kit.nsmpproj");
    }

    #[test]
    fn bytes_that_do_not_decode_are_kept_with_their_error() {
        let entity = ingest("junk.bin", vec![0x00, 0xff, 0x01, 0xfe]);
        assert!(entity.entity.is_none());
        assert!(entity.parse_error.is_some());
        assert!(entity.container.is_none());
        assert!(matches!(entity.verify(), VerifyState::NotApplicable(_)));
        assert_eq!(entity.tag(), "?");
    }

    /// What the log says of a file imported as `name` holding `bytes`.
    fn imported(name: &str, bytes: Vec<u8>) -> Vec<String> {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        workspace.ingest(name.into(), Origin::File(name.into()), bytes, &mut log);
        log.iter().map(|entry| entry.text.clone()).collect()
    }

    #[test]
    fn a_cut_off_file_is_reported_in_words() {
        let whole = Fresh::Program.bytes().unwrap();
        for kept in [12, 20, whole.len() / 2, whole.len() - 1] {
            let said = imported("truncated.ne5p", whole[..kept].to_vec());
            let line = "truncated.ne5p: it is shorter than a Nord file should be, so it may be \
                        cut off";
            assert!(
                said.iter().any(|text| text == line),
                "{kept} of {} bytes: {said:?}",
                whole.len()
            );
        }
    }

    #[test]
    fn an_empty_file_is_reported_as_empty() {
        let said = imported("empty.ne5p", Vec::new());
        assert!(
            said.iter().any(|text| text == "empty.ne5p: it is empty"),
            "{said:?}"
        );
    }

    #[test]
    fn an_unknown_file_is_reported_in_words() {
        for bytes in [
            vec![0xd9, 0x00, 0x01],
            b"CBOX\0\0\0\0\x01\x02\x03\x04".to_vec(),
        ] {
            let said = imported("garbage.ne5p", bytes);
            assert!(
                said.iter()
                    .any(|text| text == "garbage.ne5p: it is not a file drawbar recognizes"),
                "{said:?}"
            );
        }
    }

    #[test]
    fn a_malformed_sample_editor_project_keeps_its_error_and_is_not_a_note() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let bytes = b"SMACEditorProject {\n  m_fileFormatVersion = oops\n".to_vec();
        let id = workspace.ingest("broken.nsmpproj".into(), Origin::Fresh, bytes, &mut log);

        let held = workspace.get(id).expect("held");
        let error = held
            .parse_error
            .clone()
            .expect("the project did not decode");
        assert!(!held.is_text());
        assert_eq!(crate::browser::Kind::of(held), crate::browser::Kind::Other);
        assert!(
            log.iter()
                .any(|entry| entry.level == crate::log::Level::Error && entry.text.contains(&error)),
            "the decode error is logged"
        );
    }

    #[test]
    fn words_longer_than_a_note_holds_stay_a_record() {
        let words = "Set 1\n".repeat(crate::document::text::MAX_BYTES / 6 + 1);
        let held = ingest("a long log.txt", words.into_bytes());
        assert!(!held.is_text());
        assert_eq!(crate::browser::Kind::of(&held), crate::browser::Kind::Other);
        assert!(matches!(held.verify(), VerifyState::NotApplicable(_)));
    }

    /// The name is this app's metadata and the only record of what an object is called,
    /// since a file stores none. It must survive the whole way: off the instrument, into
    /// a tab, through an edit, and out to a filename.
    #[test]
    fn a_name_survives_being_fetched_opened_edited_and_exported() {
        use drawbar_usb::{Location, ObjectClass};

        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        let at = Location { bank: 6, slot: 3 };

        // As a read from the instrument arrives: only the device supplies the name.
        let id = workspace.ingest(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at,
            },
            Fresh::Program.bytes().unwrap(),
            &mut log,
        );
        assert_eq!(workspace.get(id).unwrap().name, "Africa-Split.ne5p");

        // An edit: new bytes, same name.
        let bytes = workspace.get(id).unwrap().bytes.to_vec();
        let (_, edited) =
            crate::fields::apply(&bytes, &[("center_panel.gain".into(), "96".into())]).unwrap();
        workspace.replace_bytes(id, edited, Cause::User, &mut log);
        assert_eq!(workspace.get(id).unwrap().name, "Africa-Split.ne5p");
        assert!(workspace.get(id).unwrap().is_unsaved());

        // Reverting is not renaming either.
        workspace.revert(id, &mut log);
        assert_eq!(workspace.get(id).unwrap().bytes, bytes);
        assert_eq!(workspace.get(id).unwrap().name, "Africa-Split.ne5p");

        // The filename an export offers is that same name, not one derived from the
        // bytes.
        assert_eq!(
            workspace.export_name(id).as_deref(),
            Some("Africa-Split.ne5p")
        );
    }

    /// What a previous session held is decoded and checked off the frame.
    #[test]
    fn a_restored_asset_keeps_what_it_was() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx);
        let mut log = Log::default();
        workspace.restore(
            vec![Saved {
                id: 9,
                name: "Africa-Split.ne5p".into(),
                path: None,
                origin: Origin::Fresh,
                content: Content::whole(Fresh::Program.bytes().unwrap()),
                unsaved: None,
            }],
            Some(10),
            &mut log,
        );
        let entity = workspace.get(9).expect("restored under its own id");
        assert_eq!(entity.name, "Africa-Split.ne5p");
        assert!(entity.reading());
        assert_eq!(
            crate::browser::Kind::of(entity),
            crate::browser::Kind::Program,
            "what its name says"
        );
        assert!(!entity.is_unsaved());
        workspace.settle_files(&mut log);
        let entity = workspace.get(9).unwrap();
        assert!(matches!(entity.verify(), VerifyState::Ok));
        assert_eq!(
            crate::browser::Kind::of(entity),
            crate::browser::Kind::Program
        );
        assert!(!entity.is_unsaved());
        // A new asset cannot land on an id something restored is already using.
        let fresh = workspace.create(Fresh::Live, &mut log).unwrap();
        assert!(fresh >= 10);
    }

    /// An id already held is refused, in the same restore or a later one; a free id
    /// below the next one is not.
    #[test]
    fn a_restore_refuses_only_the_ids_already_held() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let saved = |id| Saved {
            id,
            name: format!("{id}.ne5p"),
            path: None,
            origin: Origin::Fresh,
            content: Content::whole(Fresh::Program.bytes().unwrap()),
            unsaved: None,
        };
        assert_eq!(
            workspace.restore(vec![saved(5), saved(5)], None, &mut log),
            1
        );
        assert_eq!(
            workspace.restore(vec![saved(5), saved(3)], None, &mut log),
            1
        );
        let ids: Vec<u64> = workspace.listed().map(|entity| entity.id).collect();
        assert_eq!(ids, [5, 3]);
    }

    /// A restore in parts, as a listing brings a library back, looks each id up rather
    /// than searching the list for it, however many assets it already holds.
    #[test]
    fn a_restore_in_parts_never_searches_the_list_per_asset() {
        const PARTS: u64 = 8;
        const PART: u64 = 256;
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let listed = |id| Saved {
            id,
            name: format!("{id}.ne5p"),
            path: None,
            origin: Origin::Fresh,
            content: Content::unread(10),
            unsaved: None,
        };
        // Ids arrive out of order, each below the next id the listing has given out.
        for part in 0..PARTS {
            let ids = (0..PART).map(|n| 1 + n * PARTS + part);
            let refused =
                workspace.restore(ids.map(listed).collect(), Some(1 + PARTS * PART), &mut log);
            assert_eq!(refused, 0);
        }
        assert_eq!(workspace.listed().count() as u64, PARTS * PART);
        let searched = workspace.searched.get();
        assert!(searched <= PARTS as usize, "searched {searched} times");
    }

    #[test]
    fn an_asset_hurried_is_decoded_before_the_others() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let bytes = Fresh::Program.bytes().unwrap();
        let held = DECODES * DECODE.0 + 1;
        let saved = (1..=held as u64).map(|id| Saved {
            id,
            name: format!("{id}.ne5p"),
            path: None,
            origin: Origin::Fresh,
            content: Content::whole(bytes.clone()),
            unsaved: None,
        });
        workspace.restore(saved.collect(), None, &mut log);
        let last = held as u64;
        workspace.hurry(last);
        workspace.next_decodes();
        assert!(
            workspace.flying.contains(&last),
            "the last to arrive goes first"
        );
        assert!(
            !workspace.flying.contains(&(last - 1)),
            "one more than fits waits"
        );
        workspace.settle_files(&mut log);
        assert_eq!(workspace.reading(), 0);
    }

    /// Unread assets 1 to `n`, each `len` bytes long, in the root of the library.
    fn unread_assets(n: u64, len: u64) -> Vec<Saved> {
        (1..=n)
            .map(|id| Saved {
                id,
                name: format!("Sound {id:03}.ne5p"),
                path: Some(LibPath::root().join(&format!("Sound {id:03}.ne5p"))),
                origin: Origin::Fresh,
                content: Content::unread(len),
                unsaved: None,
            })
            .collect()
    }

    #[test]
    fn the_library_is_asked_for_what_is_open_then_selected_then_in_view() {
        let mut workspace = Workspace::new(egui::Context::default());
        workspace.restore(unread_assets(100, 1), None, &mut Log::default());
        workspace.in_view(1..=60);
        workspace.select([70]);
        workspace.hurry(80);
        workspace.in_view([80]);

        assert_eq!(workspace.take_wanted(), [80], "open, alone");
        assert_eq!(workspace.take_wanted(), [70], "then selected");
        let rows: Vec<u64> = (1..=60).collect();
        assert_eq!(
            workspace.take_wanted(),
            rows[..READ.0],
            "then a read of rows"
        );
        assert_eq!(workspace.take_wanted(), rows[READ.0..]);
        assert!(!workspace.wants());
    }

    #[test]
    fn a_selected_asset_stays_wanted_until_it_is_read() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        workspace.restore(unread_assets(3, 1), None, &mut log);
        let made = workspace.create(Fresh::Program, &mut log).unwrap();
        let summary = Summary::of(workspace.get(made).unwrap()).unwrap();
        workspace.remember(1, summary.clone());
        workspace.remember(3, summary);
        workspace.select([1, 2]);
        workspace.in_view([3]);
        assert_eq!(workspace.take_wanted(), [1, 2], "remembered or not");
        assert!(!workspace.wanted(3), "a row drawn from what is remembered");

        workspace.unasked(2);
        assert!(workspace.wants(), "a read refused for room");
        assert_eq!(workspace.take_wanted(), [2]);

        for _ in 0..3 {
            workspace.poll(&mut log);
        }
        let entity = workspace.get(1).unwrap();
        assert!(
            workspace.needed_now(entity),
            "needed while it stays selected"
        );
        workspace.select([]);
        let entity = workspace.get(1).unwrap();
        assert!(!workspace.needed_now(entity));
    }

    /// A selected asset drawn from what is remembered of it, whose read was refused for
    /// room, is asked for again, as one with nothing remembered is.
    #[test]
    fn a_remembered_selected_asset_refused_for_room_is_wanted_again() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        workspace.restore(unread_assets(1, 1), None, &mut log);
        let made = workspace.create(Fresh::Program, &mut log).unwrap();
        let summary = Summary::of(workspace.get(made).unwrap()).unwrap();
        workspace.remember(1, summary);
        workspace.select([1]);
        assert_eq!(workspace.take_wanted(), [1]);

        workspace.unasked(1);
        assert!(workspace.wants(), "a read refused for room");
        assert_eq!(workspace.take_wanted(), [1]);
    }

    #[test]
    fn a_read_of_large_files_in_view_stops_at_its_bytes() {
        let mut workspace = Workspace::new(egui::Context::default());
        let len = READ.1 / 2;
        workspace.restore(unread_assets(5, len), None, &mut Log::default());
        workspace.in_view(1..=5);
        assert_eq!(workspace.take_wanted(), [1, 2]);
        assert_eq!(workspace.take_wanted(), [3, 4]);
        assert_eq!(workspace.take_wanted(), [5]);
    }

    #[test]
    fn a_row_scrolled_out_of_view_before_its_read_is_not_read() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        workspace.restore(unread_assets(10, 1), None, &mut log);
        workspace.in_view(1..=5);
        workspace.select([9]);
        workspace.poll(&mut log);
        workspace.in_view(4..=8);
        workspace.poll(&mut log);

        assert_eq!(workspace.take_wanted(), [9], "selected stays wanted");
        assert_eq!(
            workspace.take_wanted(),
            [4, 5, 6, 7, 8],
            "the rows drawn last frame"
        );
        for id in 1..=3 {
            assert!(!workspace.wanted(id), "row {id} left the view");
        }
        assert!(!workspace.wants());
        workspace.in_view([2]);
        assert_eq!(workspace.take_wanted(), [2], "back in view, wanted again");
    }

    /// A note read from the library, or restored with an unsaved edit, is words and not
    /// a file that failed to decode, so it logs no problem.
    #[test]
    fn a_note_read_from_the_library_logs_no_problem() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let words = b"Smoke note 1\n".to_vec();
        let note = |id: u64, unread: Option<u64>, unsaved: Option<Vec<u8>>| Saved {
            id,
            name: format!("Note {id}.txt"),
            path: Some(LibPath::root().join(&format!("Note {id}.txt"))),
            origin: Origin::Fresh,
            content: match unread {
                Some(len) => Content::unread(len),
                None => Content::whole(words.clone()),
            },
            unsaved,
        };
        let edited = b"Smoke note 1, edited\n".to_vec();
        let saved = vec![
            note(1, Some(words.len() as u64), None),
            note(2, None, Some(edited)),
        ];
        workspace.restore(saved, None, &mut log);
        workspace.hurry(1);
        assert_eq!(workspace.take_wanted(), vec![1]);
        workspace.took(1, Some(words), None);
        workspace.settle_files(&mut log);

        for id in [1, 2] {
            let entity = workspace.get(id).expect("listed");
            assert!(entity.is_text(), "Note {id} is a note");
        }
        assert_eq!(log.problems(), 0, "{:?}", log.status());
    }

    /// A flipped body byte is reported: the container's checksum no longer matches, and
    /// the decode fails.
    #[test]
    fn a_tampered_body_byte_is_reported() {
        let mut bytes = Fresh::Program.bytes().unwrap();
        let at = Generation::V1.body_start() as usize + 0x30;
        bytes[at] ^= 0xff;
        let entity = ingest("tampered.ne5p", bytes);
        assert!(entity.parse_error.is_some());
        assert!(!entity.container.expect("still a CBIN file").checksum_ok);
    }

    /// One asset restored under id 1, saved as `content` with `unsaved` kept over it.
    fn restored(content: Content, unsaved: Option<Vec<u8>>) -> (Workspace, Log) {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let saved = Saved {
            id: 1,
            name: "asset".into(),
            path: None,
            origin: Origin::Fresh,
            content,
            unsaved,
        };
        assert_eq!(workspace.restore(vec![saved], None, &mut log), 0);
        (workspace, log)
    }

    /// The checksum a slot holding `bytes` reports.
    fn slot_of(bytes: &[u8]) -> Option<u32> {
        Container::read(bytes).map(|held| held.body_crc32)
    }

    /// A piano library whose last body byte no longer matches its stored checksum.
    #[cfg(not(target_arch = "wasm32"))]
    fn broken_piano() -> Vec<u8> {
        let mut bytes = crate::testing::piano(4);
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        bytes
    }

    type Then = fn(&mut Workspace, &mut Log, &Summary);

    /// Unread, reading, rests, size, verify badge, slot checksum.
    type Reads = (bool, bool, bool, u64, &'static str, Option<u32>);

    /// What each content an asset can be saved as reads as, through the accessors that
    /// draw its row and decide what may act on it.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn each_saved_content_reads_as_what_it_holds() {
        let dir = crate::testing::Temp::new();
        let program = Fresh::Program.bytes().unwrap();
        let sample = crate::testing::sample_bytes();
        let broken = broken_piano();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &sample);
        let unsound = crate::testing::on_disk(&dir, "Broken.npno", &broken);
        let summary = Summary::of(&ingest("P.ne5p", program.clone())).unwrap();
        let len = program.len() as u64;
        let nothing: Then = |_, _, _| {};
        let settle: Then = |workspace, log, _| workspace.settle_files(log);
        let checking: Then = |workspace, _, _| {
            workspace.check_soon(1);
            workspace.start_checks();
        };
        let checked: Then = |workspace, log, _| {
            workspace.check_soon(1);
            workspace.settle_files(log);
        };
        let rows: [(&str, Content, Then, Reads); 9] = [
            (
                "a file not read",
                Content::unread(len),
                nothing,
                (true, true, false, len, "reading…", None),
            ),
            (
                "a file whose read failed",
                Content::unread(len),
                |workspace, log, _| workspace.unreadable(1, "gone".into(), log),
                (true, false, false, len, "not read", None),
            ),
            (
                "a file remembered",
                Content::unread(len),
                |workspace, _, summary| workspace.remember(1, summary.clone()),
                (true, false, false, len, "ok", slot_of(&program)),
            ),
            (
                "bytes still to be decoded",
                Content::whole(program.clone()),
                nothing,
                (false, true, false, len, "reading…", None),
            ),
            (
                "bytes decoded",
                Content::whole(program.clone()),
                settle,
                (false, false, false, len, "ok", slot_of(&program)),
            ),
            (
                "a file nothing has checked",
                Content::resting(file.clone()),
                settle,
                (false, false, true, sample.len() as u64, "not checked", None),
            ),
            (
                "a file still being checked",
                Content::resting(file.clone()),
                checking,
                (false, false, true, sample.len() as u64, "checking…", None),
            ),
            (
                "a file checked",
                Content::resting(file.clone()),
                checked,
                (
                    false,
                    false,
                    true,
                    sample.len() as u64,
                    "ok",
                    slot_of(&sample),
                ),
            ),
            (
                "a file that failed its check",
                Content::resting(unsound.clone()),
                checked,
                (false, false, true, broken.len() as u64, "failed", None),
            ),
        ];
        for (what, content, then, expected) in rows {
            let (mut workspace, mut log) = restored(content, None);
            then(&mut workspace, &mut log, &summary);
            let entity = workspace.get(1).unwrap();
            let reads = (
                entity.unread(),
                entity.reading(),
                entity.rests().is_some(),
                entity.size(),
                entity.verify().badge(),
                entity.saved.crc32(),
            );
            assert_eq!(
                reads, expected,
                "{what}: (unread, reading, rests, size, badge, slot)"
            );
        }
    }

    /// Every shape a store hands an asset back in restores as what it holds: the asset's
    /// bytes, whether they are what it was saved as, how much it holds whole, and the slot
    /// checksum known of it. Bytes under an edit take their slot checksum from their header
    /// at once; bytes that are the asset's own wait for their decode.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn every_shape_a_store_hands_back_restores_as_what_it_holds() {
        let dir = crate::testing::Temp::new();
        let program = Fresh::Program.bytes().unwrap();
        let edit = Fresh::Stage3Synth.bytes().unwrap();
        let sample = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &sample);
        let (len, edit_len) = (program.len() as u64, edit.len() as u64);
        let slot = slot_of(&program);
        let rows = [
            (
                "bytes",
                Content::whole(program.clone()),
                None,
                (false, false, false, true, len, None, len),
            ),
            (
                "bytes under an edit",
                Content::whole(program.clone()),
                Some(edit.clone()),
                (false, false, true, false, edit_len, slot, edit_len + len),
            ),
            (
                "bytes under the same bytes",
                Content::whole(program.clone()),
                Some(program.clone()),
                (false, false, false, false, len, slot, len),
            ),
            (
                "a file not read",
                Content::unread(len),
                None,
                (true, false, false, true, len, None, 0),
            ),
            (
                "a file not read under an edit",
                Content::unread(len),
                Some(edit.clone()),
                (false, false, true, false, edit_len, None, edit_len),
            ),
            (
                "a file",
                Content::resting(file.clone()),
                None,
                (false, true, false, false, sample.len() as u64, None, 0),
            ),
            (
                "a file under an edit",
                Content::resting(file.clone()),
                Some(edit.clone()),
                (false, false, true, false, edit_len, None, edit_len),
            ),
        ];
        for (what, content, unsaved, expected) in rows {
            let (workspace, _) = restored(content, unsaved);
            let entity = workspace.get(1).unwrap();
            let reads = (
                entity.unread(),
                entity.rests().is_some(),
                entity.is_unsaved(),
                entity.reading(),
                entity.size(),
                entity.saved.crc32(),
                entity.held_whole(),
            );
            assert_eq!(
                reads, expected,
                "{what}: (unread, rests, unsaved, reading, size, slot, held whole)"
            );
        }
    }

    /// ⚠️ A send is refused by generation, and bytes can be sent before their decode has
    /// finished, so the header answers until the decode does.
    #[test]
    fn a_samples_generation_is_known_before_its_decode_finishes() {
        let v4 = include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp4");
        let (mut workspace, mut log) = restored(Content::unread(v4.len() as u64), None);
        assert_eq!(workspace.get(1).unwrap().generation(), None, "unread");

        workspace.took(1, Some(v4.to_vec()), None);
        let read = workspace.get(1).unwrap();
        assert!(read.reading(), "not decoded yet");
        assert_eq!(read.generation(), Some("v4"));

        workspace.settle_files(&mut log);
        assert_eq!(workspace.get(1).unwrap().generation(), Some("v4"));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_sample_resting_in_its_file_names_its_generation() {
        let v4 = include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp4");
        let dir = crate::testing::Temp::new();
        let file = crate::testing::on_disk(&dir, "Pad.nsmp4", v4);
        let mut workspace = Workspace::new(egui::Context::default());
        let id = crate::testing::rest_unchecked(&mut workspace, "Pad.nsmp4", file);
        let resting = workspace.get(id).unwrap();
        assert!(resting.rests().is_some(), "it rests in its file");
        assert_eq!(resting.bytes.len(), 0, "no bytes held");
        assert_eq!(resting.generation(), Some("v4"));
    }

    #[test]
    fn a_sample_past_the_known_generations_is_not_called_v4() {
        let mut bytes =
            include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp4").to_vec();
        bytes[0x14..0x18].copy_from_slice(&nsmp::codec::V5_FROM_VERSION.to_le_bytes());
        let (mut workspace, mut log) = restored(Content::unread(bytes.len() as u64), None);

        workspace.took(1, Some(bytes), None);
        assert_eq!(workspace.get(1).unwrap().generation(), None, "undecoded");
        workspace.settle_files(&mut log);
        let decoded = workspace.get(1).unwrap();
        assert!(matches!(decoded.entity.as_deref(), Some(Entity::Sample(_))));
        assert_eq!(decoded.generation(), None);
    }

    #[test]
    fn an_asset_let_go_reads_as_it_did_and_the_same_once_read_again() {
        let program = Fresh::Program.bytes().unwrap();
        let len = program.len() as u64;
        let (mut workspace, mut log) = restored(Content::unread(len), None);
        workspace.took(1, Some(program.clone()), None);
        workspace.settle_files(&mut log);
        let read = workspace.get(1).unwrap();
        let (slot, summary) = (read.saved.crc32(), Summary::of(read));
        assert!(slot.is_some() && summary.is_some(), "a read program");
        let bytes = read.bytes_stamp;

        assert!(workspace.evict(1).is_some(), "a clean asset nothing needs");
        assert_eq!(
            workspace.get(1).unwrap().bytes_stamp,
            bytes,
            "the same bytes"
        );
        let evicted = workspace.get(1).unwrap();
        assert!(evicted.unread() && !evicted.reading());
        assert_eq!((evicted.size(), evicted.held_whole()), (len, 0));
        assert_eq!(evicted.saved.crc32(), slot, "it still matches its slot");
        assert_eq!(Summary::of(evicted), summary, "and draws as it did");

        workspace.took(1, Some(program), None);
        workspace.settle_files(&mut log);
        let again = workspace.get(1).unwrap();
        assert!(!again.unread() && !again.reading());
        assert_eq!(again.saved.crc32(), slot);
        assert_eq!(Summary::of(again), summary);
        assert_eq!(again.bytes_stamp, bytes, "read again, still the same bytes");
    }

    /// A file whose read fails after a summary of it was remembered says it was not read
    /// and draws nothing remembered, but still matches its slot by the checksum the
    /// summary gave, also once it is asked for again.
    #[test]
    fn a_failed_read_of_a_remembered_file_keeps_its_slot_checksum() {
        let program = Fresh::Program.bytes().unwrap();
        let summary = Summary::of(&ingest("P.ne5p", program.clone())).unwrap();
        let (mut workspace, mut log) = restored(Content::unread(program.len() as u64), None);
        workspace.remember(1, summary);
        workspace.unreadable(1, "gone".into(), &mut log);

        let entity = workspace.get(1).unwrap();
        assert!(entity.unread());
        assert_eq!(entity.verify().badge(), "not read");
        assert!(entity.remembered().is_none() && Summary::of(entity).is_none());
        assert_eq!(entity.saved.crc32(), slot_of(&program));

        workspace.retry(1);
        let entity = workspace.get(1).unwrap();
        assert!(entity.reading(), "asked for again");
        assert_eq!(entity.saved.crc32(), slot_of(&program));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_check_answers_only_for_the_file_the_asset_still_rests_in() {
        let dir = crate::testing::Temp::new();
        let first = crate::testing::on_disk(&dir, "Marimba.nsmp", &crate::testing::sample_bytes());
        let piano = crate::testing::piano(5);
        let second = crate::testing::on_disk(&dir, "Upright.npno", &piano);
        let (mut workspace, mut log) = restored(Content::resting(first.clone()), None);
        workspace.check_soon(1);
        workspace.start_checks();
        workspace.adopt_file(1, second.clone());

        let running = workspace.checking.as_ref().expect("the first file's check");
        assert!(Arc::ptr_eq(&running.file, &first));
        let answer = running.job.wait();
        workspace.checked(answer, &mut log);
        let entity = workspace.get(1).unwrap();
        assert!(entity
            .rests()
            .is_some_and(|file| Arc::ptr_eq(file, &second)));
        assert_eq!(entity.verify().badge(), "checking…");
        assert_eq!(
            entity.saved.crc32(),
            None,
            "the first file's checksum is not taken"
        );

        workspace.settle_files(&mut log);
        let entity = workspace.get(1).unwrap();
        assert_eq!(entity.verify().badge(), "ok");
        assert_eq!(entity.saved.crc32(), slot_of(&piano));
    }

    /// The slot it reached becomes its link, for bytes held in memory or for the file it
    /// rests in once that file's check has passed.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_write_that_landed_saves_the_asset_as_what_it_sent() {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let opened = workspace.get(id).unwrap().bytes.to_vec();
        let (_, edited) =
            crate::fields::apply(&opened, &[("center_panel.gain".into(), "96".into())]).unwrap();
        workspace.replace_bytes(id, edited.clone(), Cause::User, &mut log);
        workspace.landed(id, edited.clone());
        let entity = workspace.get(id).unwrap();
        assert!(!entity.is_unsaved());
        assert_eq!(*entity.saved.bytes(), edited);
        assert_eq!(entity.saved.crc32(), slot_of(&edited));

        let dir = crate::testing::Temp::new();
        let sample = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &sample);
        let (mut workspace, mut log) = restored(Content::resting(file.clone()), None);
        workspace.check_soon(1);
        workspace.settle_files(&mut log);
        workspace.landed(1, sample.clone());
        let entity = workspace.get(1).unwrap();
        assert!(entity.rests().is_some_and(|held| Arc::ptr_eq(held, &file)));
        assert!(!entity.is_unsaved());
    }

    /// The bytes the asset holds stay, now unsaved against that file.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_send_of_a_file_that_landed_saves_the_asset_as_that_file() {
        let dir = crate::testing::Temp::new();
        let piano = crate::testing::piano(5);
        let file = crate::testing::on_disk(&dir, "Upright.npno", &piano);
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let held = workspace.get(id).unwrap().bytes.to_vec();
        let crc32 = slot_of(&piano).expect("a piano library is a container");
        workspace.landed_file(id, file.clone(), crc32);

        let entity = workspace.get(id).unwrap();
        assert!(entity
            .saved
            .file()
            .is_some_and(|saved| Arc::ptr_eq(saved, &file)));
        assert_eq!(entity.saved.crc32(), Some(crc32));
        assert_eq!(entity.bytes, held);
        assert!(entity.is_unsaved());
    }

    /// A revert puts back the bytes, held once with the baseline, or the file the asset
    /// rests in, checked again.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_revert_returns_to_what_the_asset_was_saved_as() {
        let program = Fresh::Program.bytes().unwrap();
        let edit = Fresh::Stage3Synth.bytes().unwrap();
        let (mut workspace, mut log) =
            restored(Content::whole(program.clone()), Some(edit.clone()));
        workspace.revert(1, &mut log);
        let entity = workspace.get(1).unwrap();
        assert!(!entity.is_unsaved());
        assert_eq!(entity.bytes, program);
        assert!(entity.bytes.shares(entity.saved.bytes()), "held once");
        assert_eq!(entity.verify().badge(), "ok");

        let dir = crate::testing::Temp::new();
        let sample = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &sample);
        let (mut workspace, mut log) = restored(Content::resting(file.clone()), Some(edit));
        workspace.check_soon(1);
        workspace.start_checks();
        workspace.revert(1, &mut log);
        let entity = workspace.get(1).unwrap();
        assert!(entity.rests().is_some_and(|held| Arc::ptr_eq(held, &file)));
        assert!(!entity.is_unsaved());
        assert_eq!(entity.verify().badge(), "checking…");
        workspace.settle_files(&mut log);
        let entity = workspace.get(1).unwrap();
        assert_eq!(entity.verify().badge(), "ok");
        assert_eq!(entity.saved.crc32(), slot_of(&sample));
    }

    fn electro(serial: &str) -> Keyboard {
        Keyboard {
            model: "Nord Electro 5".into(),
            serial: Some(serial.into()),
            kind: None,
        }
    }

    fn program_at(slot: u32) -> link::Held {
        let base = Print { crc: 7, len: 121 };
        link::Held::new(ObjectClass::Program, Location { bank: 0, slot }, "", base).unwrap()
    }

    fn two_programs() -> (Workspace, Log, [u64; 2]) {
        let mut workspace = Workspace::new(egui::Context::default());
        let mut log = Log::default();
        let program = Fresh::Program.bytes().unwrap();
        let ids = ["A.ne5p", "B.ne5p"]
            .map(|name| workspace.ingest(name.into(), Origin::Fresh, program.clone(), &mut log));
        (workspace, log, ids)
    }

    #[test]
    fn linking_a_second_asset_to_a_slot_unlinks_the_first_on_that_keyboard_only() {
        let (mut workspace, _, [first, second]) = two_programs();
        let (here, there) = (electro("A1"), electro("B2"));
        workspace.link(first, &here, program_at(6));
        workspace.link(first, &there, program_at(6));
        workspace.take_link_asks();
        workspace.link(second, &here, program_at(6));

        let linked = |id: u64, keyboard| workspace.get(id).unwrap().held_on(keyboard).cloned();
        assert_eq!(linked(first, &here), None);
        assert_eq!(linked(first, &there), Some(program_at(6)));
        assert_eq!(linked(second, &here), Some(program_at(6)));
        let asked = workspace.take_link_asks();
        let on_here = [(first, [here.clone()].into()), (second, [here].into())];
        assert_eq!(
            asked,
            on_here.into(),
            "both are kept, on that keyboard alone"
        );
    }

    #[test]
    fn an_asset_has_one_link_per_keyboard_and_unlinking_apart_keeps_it_off() {
        let (mut workspace, _, [id, _]) = two_programs();
        let here = electro("A1");
        workspace.link(id, &here, program_at(6));
        workspace.link(id, &here, program_at(7));
        let entity = workspace.get(id).unwrap();
        assert_eq!(entity.links.len(), 1);
        assert_eq!(entity.held_on(&here), Some(&program_at(7)));

        workspace.unlink(id, &here);
        let entity = workspace.get(id).unwrap();
        assert_eq!((entity.links.len(), entity.kept_off(&here)), (0, false));
        workspace.keep_off(id, &here);
        let entity = workspace.get(id).unwrap();
        assert_eq!(
            (entity.held_on(&here), entity.kept_off(&here)),
            (None, true)
        );
        workspace.link(id, &here, program_at(6));
        assert!(
            !workspace.get(id).unwrap().kept_off(&here),
            "a link replaces it"
        );
    }

    fn of_kind(kind: Option<u16>) -> Keyboard {
        Keyboard {
            model: "Nord Electro 7".into(),
            serial: None,
            kind,
        }
    }

    #[test]
    fn two_keyboards_of_one_name_and_different_kinds_have_links_of_their_own() {
        let (mut workspace, _, [first, second]) = two_programs();
        let (small, hammer) = (of_kind(Some(0)), of_kind(Some(2)));
        workspace.link(first, &small, program_at(6));
        assert_eq!(workspace.get(first).unwrap().link_on(&hammer), None);

        workspace.link(second, &hammer, program_at(6));
        workspace.link(first, &hammer, program_at(7));
        workspace.unlink(second, &small);
        let held = |id: u64, keyboard| workspace.get(id).unwrap().held_on(keyboard).cloned();
        assert_eq!(held(first, &small), Some(program_at(6)));
        assert_eq!(held(first, &hammer), Some(program_at(7)));
        assert_eq!(held(second, &hammer), Some(program_at(6)));
    }

    #[test]
    fn a_link_stored_without_a_kind_is_any_kinds_until_one_takes_it() {
        let (mut workspace, _, [id, other]) = two_programs();
        let (small, hammer) = (of_kind(Some(0)), of_kind(Some(2)));
        workspace.link(id, &of_kind(None), program_at(6));
        workspace.keep_off(other, &of_kind(None));
        workspace.take_link_asks();
        let entity = workspace.get(id).unwrap();
        assert_eq!(entity.held_on(&small), Some(&program_at(6)));
        assert_eq!(entity.held_on(&hammer), Some(&program_at(6)));

        workspace.claim_link(id, &small);
        workspace.claim_link(other, &small);
        let entity = workspace.get(id).unwrap();
        assert_eq!(entity.links.len(), 1);
        assert_eq!(entity.held_on(&small), Some(&program_at(6)));
        assert_eq!(entity.link_on(&hammer), None);
        let kept_off = workspace.get(other).unwrap();
        assert!(kept_off.kept_off(&small) && kept_off.kept_off(&hammer));

        workspace.link(other, &small, program_at(7));
        let entity = workspace.get(other).unwrap();
        assert_eq!(entity.held_on(&small), Some(&program_at(7)));
        assert_eq!(entity.held_on(&of_kind(None)), Some(&program_at(7)));
        assert!(entity.kept_off(&hammer), "a keep-off is lost to neither");
    }

    #[test]
    fn linking_on_a_keyboard_whose_kind_was_not_read_leaves_the_files_of_each_kind_linked() {
        let (mut workspace, mut log, [first, second]) = two_programs();
        let (small, hammer, unread) = (of_kind(Some(0)), of_kind(Some(2)), of_kind(None));
        let program = Fresh::Program.bytes().unwrap();
        let third = workspace.ingest("C.ne5p".into(), Origin::Fresh, program, &mut log);
        workspace.link(first, &small, program_at(6));
        workspace.link(second, &hammer, program_at(6));
        workspace.link(first, &unread, program_at(6));
        workspace.link(third, &unread, program_at(6));
        let held = |id: u64, keyboard| workspace.get(id).unwrap().held_on(keyboard).cloned();
        assert_eq!(held(first, &small), Some(program_at(6)));
        assert_eq!(held(second, &hammer), Some(program_at(6)));
    }

    #[test]
    fn a_file_linked_on_two_kinds_shows_neither_link_where_the_kind_was_not_read() {
        let (mut workspace, _, [id, _]) = two_programs();
        workspace.link(id, &of_kind(Some(0)), program_at(6));
        workspace.link(id, &of_kind(Some(2)), program_at(7));
        assert_eq!(workspace.get(id).unwrap().link_on(&of_kind(None)), None);
        assert_eq!(workspace.kinds_of(&of_kind(None)), [0, 2].into());
    }

    #[test]
    fn a_keyboard_whose_kind_was_not_read_uses_the_link_of_its_model_and_keeps_its_kind() {
        let (mut workspace, _, [id, _]) = two_programs();
        let (small, unread) = (of_kind(Some(0)), of_kind(None));
        workspace.link(id, &small, program_at(6));
        let entity = workspace.get(id).unwrap();
        assert_eq!(entity.held_on(&unread), Some(&program_at(6)));

        workspace.link(id, &unread, program_at(7));
        let entity = workspace.get(id).unwrap();
        assert_eq!(entity.links.len(), 1);
        assert_eq!(entity.held_on(&small), Some(&program_at(7)));
        assert_eq!(entity.link_on(&of_kind(Some(2))), None);

        workspace.unlink(id, &unread);
        assert_eq!(workspace.get(id).unwrap().links, []);
    }

    #[test]
    fn an_edit_keeps_the_links_and_a_duplicate_or_a_view_has_none() {
        let (mut workspace, mut log, [id, _]) = two_programs();
        let here = electro("A1");
        workspace.link(id, &here, program_at(6));
        let gain = [("center_panel.gain".into(), "40".into())];
        let edited = crate::fields::apply(&workspace.get(id).unwrap().bytes, &gain);
        let edited = edited.expect("the gain is a field").1;
        workspace.replace_bytes(id, edited, Cause::User, &mut log);
        assert_eq!(
            workspace.get(id).unwrap().held_on(&here),
            Some(&program_at(6))
        );

        let copy = workspace.duplicate(id, &mut log).expect("a copy");
        assert_eq!(workspace.get(copy).unwrap().links, []);

        let program = Fresh::Program.bytes().unwrap();
        let at = Location::from_user(1, 7);
        let origin = Origin::Device {
            class: ObjectClass::Program,
            at,
        };
        let view = workspace.view("Slot.ne5p".into(), origin, program, &mut log);
        workspace.take_link_asks();
        workspace.link(view, &here, program_at(6));
        assert_eq!(workspace.get(view).unwrap().links, []);
        assert_eq!(workspace.take_link_asks(), LinkAsks::new());
    }

    /// The print of the saved bytes is what a walk reports for a slot holding the body
    /// they wrap, whether the bytes are held whole, let go of, or rest in their file.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_saved_print_is_what_a_slot_holding_the_same_body_reports() {
        let reported = |file: &[u8]| {
            let body = drawbar_usb::envelope::unwrap(file).unwrap().body.0;
            let len = u32::try_from(body.len()).unwrap();
            Print {
                crc: drawbar_format::crc::crc32(&body),
                len,
            }
        };
        let program = Fresh::Program.bytes().unwrap();
        let (mut workspace, mut log) = restored(Content::unread(program.len() as u64), None);
        assert_eq!(workspace.get(1).unwrap().saved_print(), None, "unread");
        workspace.took(1, Some(program.clone()), None);
        workspace.settle_files(&mut log);
        assert_eq!(
            workspace.get(1).unwrap().saved_print(),
            Some(reported(&program))
        );
        workspace.evict(1).expect("a clean asset nothing needs");
        let evicted = workspace.get(1).unwrap();
        assert_eq!(evicted.saved_print(), Some(reported(&program)), "let go of");

        let dir = crate::testing::Temp::new();
        let sample = crate::testing::sample_bytes();
        let file = crate::testing::on_disk(&dir, "Marimba.nsmp", &sample);
        let id = crate::testing::rest(&mut workspace, "Marimba.nsmp", file);
        workspace.settle_files(&mut log);
        let resting = workspace.get(id).unwrap();
        assert!(resting.rests().is_some());
        assert_eq!(resting.saved_print(), Some(reported(&sample)), "resting");
    }
}
