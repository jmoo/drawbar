//! The operations that talk to an attached instrument, each parameterized by object
//! class. The mutating ones describe what they will change, then refuse to proceed
//! without `--yes`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use drawbar_format::accept::{Acceptance, Family};
use drawbar_format::cbin::{Generation, Header};
use drawbar_format::formats::nsmp::{self, codec::Layout};
use drawbar_usb::envelope::{self, Positional};
use drawbar_usb::op;
use drawbar_usb::transport::{Transport, UsbTransport};
use drawbar_usb::wire::{Bank, Location, ProgramInfo, Status};
use drawbar_usb::{op as usb_op, Device, FileSource, Geometry, ObjectClass, ReadOnly, Session};

use crate::shell::{quoted, survives};
use crate::slot::{addr, noun, shown};
use crate::ui::Ui;

#[derive(clap::Args)]
pub struct ControlsArgs {
    /// Lowest bRequest to try.
    #[arg(long, default_value_t = 0)]
    from: u8,

    /// Highest bRequest to try, inclusive.
    #[arg(long, default_value_t = 15)]
    to: u8,

    /// Bytes to request from each. A control transfer's wLength is 16 bits.
    #[arg(long, default_value_t = 64)]
    len: u16,

    /// Address the interface instead of the device.
    #[arg(long)]
    interface: bool,

    /// wValue sent with each request.
    #[arg(long, default_value_t = 0)]
    value: u16,

    /// wIndex sent with each request. For --interface this is the interface number.
    #[arg(long, default_value_t = 0)]
    index: u16,
}

#[derive(clap::Args)]
pub struct ProbeArgs {
    /// Command code, decimal or 0x-prefixed, e.g. 0x20.
    #[arg(value_name = "OP", value_parser = parse_u32)]
    op: u32,

    /// Argument words, appended in order as big-endian u32s: --arg 1 --arg 0.
    #[arg(long = "arg", value_name = "N", value_parser = parse_u32)]
    args: Vec<u32>,

    /// Seconds to wait for a reply before giving up.
    #[arg(long, default_value_t = 5)]
    wait: u64,

    /// Required. A probe is not read-only: the instrument's response to an unknown
    /// code is unknown.
    #[arg(long)]
    yes: bool,

    /// Send with no session: no HELLO, no session open, no close.
    ///
    /// A wedged instrument refuses to open a session, so an ordinary probe fails
    /// before its command is sent. This is the only way to reach a command then.
    #[arg(long)]
    bare: bool,

    /// Service number. 12 is the object/file service, 6 the UI session.
    #[arg(long, default_value_t = 12)]
    service: u32,

    /// Subsystem number. 10 for service 12, 1 for service 6.
    #[arg(long, default_value_t = 10)]
    subsystem: u32,
}

/// Accepts `0x2a` as well as `42`, since command codes are usually written in hex.
fn parse_u32(s: &str) -> Result<u32, String> {
    let s = s.trim();
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => s.parse(),
    }
    .map_err(|e| format!("{s}: {e}"))
}

/// Where to get the exchange from.
pub enum Source {
    /// A real instrument over USB.
    Usb,
    /// A recorded exchange, which runs the whole path with no hardware. This is how the
    /// command is exercised under Wine, QEMU and CI.
    Replay(PathBuf),
}

pub fn status(ui: &Ui, source: Source, json: bool) -> Result<(), String> {
    let (report, classes) = match source {
        Source::Usb => inventory(&mut open_usb()?)?,
        Source::Replay(path) => {
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let transport = drawbar_usb::ReplayTransport::from_script(&text)
                .map_err(|e| e.to_string())?
                .lenient();
            let mut device = Device::new(transport);
            drawbar_usb::block_on(async {
                let classes = device.geometry().await?.classes().clone();
                let report = op::inventory(device.transport(), &classes).await?;
                Ok::<_, drawbar_usb::Error>((report, classes))
            })
            .map_err(|e| e.to_string())?
        }
    };

    // An empty report means every class refused, not that every class is empty: a
    // failed connection is an error of its own and never arrives here.
    if report.is_empty() {
        return Err(
            "every object class refused: the instrument is not in a usable session \
             state, and a power cycle clears it. `drawbar-cli device info` shows what is \
             attached."
                .into(),
        );
    }

    if json {
        ui.json(&status_json(&report, &classes))?;
    } else {
        print_table(ui, &report);
    }
    Ok(())
}

/// Every class's counters, with the partition table that places each class.
fn inventory<T: Transport + Recorded>(
    device: &mut Device<T>,
) -> Result<(Vec<Status>, drawbar_usb::Classes), String> {
    let classes = geometry_of(device).map_err(refused)?.classes().clone();
    let report = transact(device, "device status", |d| {
        drawbar_usb::block_on(op::inventory(d.transport(), &classes))
    })
    .map_err(refused)?;
    Ok((report, classes))
}

/// [`described`] for the inventory walk, which skips a class whose open or `STATUS` is
/// refused: a status that reaches here refused the partition table, the `HELLO`, or the
/// closing exchanges. Status 0x1 names the recovery.
///
/// After an interrupted write, `device status` failed with status 0x1, and
/// `drawbar-cli device recover` cleared it. Confirmed on hardware; which exchange was refused
/// was not recorded.
fn refused(e: drawbar_usb::Error) -> String {
    match e {
        drawbar_usb::Error::DeviceStatus(0x1) => format!(
            "the instrument refused the request, as it does while it still holds a \
             session from an interrupted run; run `drawbar-cli device recover`, then try again \
             ({e})"
        ),
        other => described(other),
    }
}

/// Report the attached instrument itself, not what it stores.
///
/// This reads only the USB descriptors and endpoint 0, so it opens no transaction and
/// is the first thing to run when nothing else responds.
pub fn info(ui: &Ui) -> Result<(), String> {
    let devices = drawbar_usb::transport::usb::list().map_err(|e| e.to_string())?;
    if devices.is_empty() {
        return Err("no Clavia device found".into());
    }
    let mut unreachable = None;
    for (i, d) in devices.iter().enumerate() {
        if i > 0 {
            ui.out("");
        }
        ui.out(format!(
            "  product:   {}",
            d.product_string().unwrap_or("(none reported)")
        ));
        ui.out(format!(
            "  vendor:    {} ({:#06x})",
            d.manufacturer_string().unwrap_or("(none reported)"),
            d.vendor_id(),
        ));
        ui.out(format!("  product id: {:#06x}", d.product_id()));
        ui.out(format!(
            "  serial:    {}",
            d.serial_number().unwrap_or("(none reported)")
        ));
        // The protocol requires the vendor-specific interface, not USB-MIDI alone.
        let vendor_iface = d.interfaces().any(|i| i.class() == 0xff);
        ui.out(format!(
            "  protocol:  {}",
            if vendor_iface {
                "vendor interface present"
            } else {
                "no vendor interface; this tool cannot drive it"
            }
        ));

        // Endpoint 0, so this needs no transaction and still answers on an instrument
        // that has stopped serving the bulk protocol.
        if vendor_iface {
            match drawbar_usb::transport::UsbTransport::open(d).and_then(|t| t.identity()) {
                Ok(id) => {
                    ui.out(format!(
                        "  firmware:  {}",
                        crate::summary::version_label(u32::from(id.firmware))
                    ));
                    ui.out(format!("  build:     {}", id.build));
                    ui.out(format!("  max xfer:  {} bytes", id.max_transfer));
                }
                Err(e) => {
                    ui.out(format!("  firmware:  {}", ui.dim(e.to_string())));
                    unreachable.get_or_insert_with(|| e.to_string());
                }
            }
        }
    }
    // A caller runs this to learn whether the instrument can be reached at all, so the
    // exit code carries that answer as well as the printed lines.
    match unreachable {
        Some(e) => Err(format!("could not identify the instrument: {e}")),
        None => Ok(()),
    }
}

fn print_table(ui: &Ui, report: &[Status]) {
    ui.out(ui.dim(format!(
        "{:<10} {:>20} {:>7} {:>14}  {}",
        "class", "used", "full", "free", "of"
    )));
    let mut any_dirty = false;
    for s in report {
        let (used, free, of) = match s.slots() {
            Some(slots) => (
                format!("{} / {} slots", s.count, slots),
                u64::from(slots)
                    .saturating_sub(u64::from(s.count))
                    .to_string(),
                format!("{} bytes each", s.bytes_per_item().unwrap_or(0)),
            ),
            // ⚠️ What a write can reach is `available`, not `free`: a delete parks its
            // blocks in the dirty pool, and a partition reporting no free space at all
            // is still writable once the cleaning pass has run.
            None => {
                let unit = if s.class.is_library() {
                    "blocks"
                } else {
                    "bytes"
                };
                (
                    format!("{} / {} {unit}", s.used, s.total()),
                    match s.dirty {
                        0 => s.available().to_string(),
                        dirty => {
                            any_dirty = true;
                            format!("{} ({dirty} dirty)", s.available())
                        }
                    },
                    format!("{} items", s.count),
                )
            }
        };
        ui.out(format!(
            "{:<10} {:>20} {:>6.1}% {:>14}  {}",
            s.class.label(),
            used,
            s.used_percent(),
            free,
            ui.dim(of),
        ));
    }
    let mut footnotes: Vec<&str> = Vec::new();
    if report.iter().any(|s| s.class.is_library()) {
        footnotes.push("a block is the library partition's own allocation unit, and");
        footnotes
            .push("`drawbar-cli device geometry` reports its size; the slot classes count bytes");
    }
    if any_dirty {
        footnotes.push("dirty blocks hold deleted content and are not free yet; a write that");
        footnotes.push("needs them reclaims only the shortfall first");
    }
    if !footnotes.is_empty() {
        ui.note("");
        let last = footnotes.len() - 1;
        for (i, line) in footnotes.iter().enumerate() {
            let open = if i == 0 { "(" } else { "" };
            let close = if i == last { ")" } else { "" };
            ui.note(format!("{open}{line}{close}"));
        }
    }
}

/// One class's counters, as `device status --json` prints them.
#[derive(serde::Serialize)]
struct ClassJson {
    class: String,
    code: u32,
    items: u32,
    used: u32,
    free: u32,
    dirty: u32,
    available: u64,
    capacity: u64,
}

fn status_json(report: &[Status], classes: &drawbar_usb::Classes) -> Vec<ClassJson> {
    report
        .iter()
        .map(|s| ClassJson {
            class: s.class.label(),
            code: classes
                .index(s.class)
                .expect("an inventoried class has a partition"),
            items: s.count,
            used: s.used,
            free: s.free,
            dirty: s.dirty,
            available: s.available(),
            capacity: s.total(),
        })
        .collect()
}

/// Turn the instrument's bare status code into something actionable.
pub(crate) fn explain(e: drawbar_usb::Error, at: Location) -> String {
    match e {
        drawbar_usb::Error::DeviceStatus(usb_op::VACANT) => {
            format!("{} is empty", shown(at))
        }
        drawbar_usb::Error::DeviceStatus(usb_op::OUT_OF_RANGE) => {
            format!("{} is out of range for this instrument", shown(at))
        }
        drawbar_usb::Error::DeviceStatus(usb_op::OCCUPIED) => {
            format!(
                "{} is occupied, and the instrument does not overwrite in place",
                shown(at)
            )
        }
        drawbar_usb::Error::DeviceStatus(usb_op::NAME_TAKEN) => {
            "something in the library already has this name, and the instrument keeps \
             one object per name"
                .to_string()
        }
        other => described(other),
    }
}

/// [`explain`] for a verb with a source and a destination: an empty slot can only be
/// the source, an occupied one only the destination.
fn explain_pair(e: drawbar_usb::Error, from: Location, to: Location) -> String {
    match e {
        drawbar_usb::Error::DeviceStatus(usb_op::VACANT) => explain(e, from),
        drawbar_usb::Error::DeviceStatus(usb_op::OCCUPIED) => explain(e, to),
        drawbar_usb::Error::DeviceStatus(usb_op::OUT_OF_RANGE) => format!(
            "{} or {} is out of range for this instrument",
            shown(from),
            shown(to)
        ),
        other => described(other),
    }
}

/// Turn a refusal from the enumeration walk into something actionable.
///
/// There is no slot to name: the failing command is the walk itself.
pub(crate) fn explain_walk(e: drawbar_usb::Error) -> String {
    match e {
        drawbar_usb::Error::DeviceStatus(usb_op::ENUMERATION_DISABLED) => {
            "the instrument refused the enumeration request as malformed (status 0x11). \
             After any write since power-up, it refuses a cursor request without the \
             direction word; drawbar-cli sends the full form, so this should not happen. \
             Per-slot `info` still works"
                .into()
        }
        other => described(other),
    }
}

/// A failure of an exchange with the instrument, in terms of what to do about it.
///
/// A run interrupted mid-session leaves the instrument answering out of step until
/// `drawbar-cli device recover` releases the session. Confirmed on hardware.
pub(crate) fn described(e: drawbar_usb::Error) -> String {
    match e {
        drawbar_usb::Error::UnexpectedResponse { .. } => format!(
            "the instrument answered out of step, as it does while it still holds a \
             session from an interrupted run; run `drawbar-cli device recover`, then try again \
             ({e})"
        ),
        other => other.to_string(),
    }
}

/// Where `--record` writes, for the one transport this process opens.
static RECORDING: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Set once, from the parsed global flag, before any command runs.
pub fn set_recording(path: Option<PathBuf>) {
    let _ = RECORDING.set(path);
}

/// Where `--rescue-dir` points, for the writes this process makes.
static RESCUE_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Set once, from the parsed global flag, before any command runs.
pub fn set_rescue_dir(dir: Option<PathBuf>) {
    let _ = RESCUE_DIR.set(dir);
}

/// Where a write keeps the occupant it replaces: `--rescue-dir`, else the folder
/// `DRAWBAR_RESCUE_DIR` names, else the working directory. Never the system's temporary
/// folder, which may be emptied under a slot's only copy.
fn rescue_dir() -> PathBuf {
    rescue_dir_of(
        RESCUE_DIR.get().cloned().flatten(),
        std::env::var_os("DRAWBAR_RESCUE_DIR"),
    )
}

fn rescue_dir_of(flag: Option<PathBuf>, env: Option<std::ffi::OsString>) -> PathBuf {
    flag.filter(|dir| !dir.as_os_str().is_empty())
        .or_else(|| env.filter(|dir| !dir.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

/// What a transaction needs from its transport beyond moving frames: the `--record`
/// bracket, and the product string the acceptance table reads.
///
/// A [`UsbTransport`] provides both. This trait lets [`send`], the one path that holds a
/// slot's only copy, be driven by a script as well as by an instrument.
pub(crate) trait Recorded {
    fn mark_intent(&mut self, intent: &str);
    fn mark_expect(&mut self, e: &drawbar_usb::Error);
    fn finish_recording(&mut self) -> drawbar_usb::Result<()>;
    fn product(&self) -> Option<&str>;
}

/// A replayed exchange records nothing and names no product: the script is the
/// recording, and it does not include the instrument's product string.
#[cfg(test)]
impl Recorded for drawbar_usb::ReplayTransport {
    fn mark_intent(&mut self, _intent: &str) {}

    fn mark_expect(&mut self, _e: &drawbar_usb::Error) {}

    fn finish_recording(&mut self) -> drawbar_usb::Result<()> {
        Ok(())
    }

    fn product(&self) -> Option<&str> {
        None
    }
}

impl Recorded for UsbTransport {
    fn mark_intent(&mut self, intent: &str) {
        UsbTransport::mark_intent(self, intent);
    }

    fn mark_expect(&mut self, e: &drawbar_usb::Error) {
        UsbTransport::mark_expect(self, e);
    }

    fn finish_recording(&mut self) -> drawbar_usb::Result<()> {
        UsbTransport::finish_recording(self)
    }

    fn product(&self) -> Option<&str> {
        UsbTransport::product(self)
    }
}

/// Run one transaction on the instrument, recording what it was for and, if it failed,
/// what it produced.
///
/// A recording is replayable only if the script says both, and they are written at
/// different times: the intent before the frames, and the outcome once the frames are
/// on disk. A success writes no outcome, because a section without one expects `ok`.
///
/// A recording that lost frames is reported once the transaction has closed, so a script
/// is never silently short. The transaction's own failure takes precedence, because that
/// is what the user asked about.
pub(crate) fn transact<T: Transport + Recorded, R>(
    device: &mut Device<T>,
    intent: impl std::fmt::Display,
    run: impl FnOnce(&mut Device<T>) -> drawbar_usb::Result<R>,
) -> drawbar_usb::Result<R> {
    device.transport().mark_intent(&intent.to_string());
    let outcome = run(device);
    if let Err(e) = &outcome {
        device.transport().mark_expect(e);
    }
    let recorded = device.transport().finish_recording();
    outcome.and_then(|value| recorded.map(|()| value))
}

/// One read-only operation on one slot, in its own session, recorded under the intent
/// `<noun> <verb> <slot>`.
fn read_at<T: Transport + Recorded, R>(
    device: &mut Device<T>,
    class: ObjectClass,
    verb: &str,
    at: Location,
    op: impl AsyncFnOnce(&mut Session<'_, T, ReadOnly>, Location) -> drawbar_usb::Result<R>,
) -> drawbar_usb::Result<R> {
    transact(
        device,
        format!("{} {verb} {}", noun(class), addr(at)),
        |d| drawbar_usb::block_on(d.read(class, async |s| op(s, at).await)),
    )
}

pub(crate) fn open_usb() -> Result<Device<UsbTransport>, String> {
    let transport = UsbTransport::open_first().map_err(|e| e.to_string())?;
    let transport = match RECORDING.get().and_then(Option::as_deref) {
        Some(path) => transport.recording_to(path).map_err(|e| e.to_string())?,
        None => transport,
    };
    Ok(Device::new(transport))
}

/// [`geometry_of`], with its failure [described].
fn read_geometry<T: Transport + Recorded>(device: &mut Device<T>) -> Result<&Geometry, String> {
    geometry_of(device).map_err(described)
}

/// Cache geometry in its own intent so later recordings contain only their own frames.
/// Once read, it records nothing again.
fn geometry_of<T: Transport + Recorded>(device: &mut Device<T>) -> drawbar_usb::Result<&Geometry> {
    if !device.has_geometry() {
        transact(device, "device geometry", |d| {
            drawbar_usb::block_on(d.geometry()).map(|_| ())
        })?;
    }
    drawbar_usb::block_on(device.geometry())
}

/// The attached instrument with its partition table read, which places every session,
/// and `class` as that table holds it.
pub(crate) fn open_instrument(
    class: ObjectClass,
) -> Result<(Device<UsbTransport>, ObjectClass), String> {
    let mut device = open_usb()?;
    let class = read_geometry(&mut device)?.classes().resolve(class);
    Ok((device, class))
}

fn declared_banks(
    device: &mut Device<UsbTransport>,
    class: ObjectClass,
) -> Result<Vec<Bank>, String> {
    read_geometry(device)?
        .banks(class)
        .map(<[Bank]>::to_vec)
        .map_err(|e| e.to_string())
}

/// One read in its own session: the slot's metadata, then its bytes.
///
/// `body` returns the body as sent over USB; otherwise the bytes are a whole CBIN file.
fn read_object(
    device: &mut Device<UsbTransport>,
    at: Location,
    class: ObjectClass,
    body: bool,
) -> Result<(ProgramInfo, Vec<u8>), String> {
    let verb = if body { "get-body" } else { "get" };
    transact(
        device,
        format!("{} {verb} {}", noun(class), addr(at)),
        |d| {
            drawbar_usb::block_on(d.read(class, async |s| {
                let info = usb_op::info(s, at).await?;
                let file = if body {
                    usb_op::read_body(s, at).await?
                } else {
                    usb_op::read_program(s, at).await?
                };
                Ok((info, file))
            }))
        },
    )
    .map_err(|e| explain(e, at))
}

/// Read one object off the instrument. Read-only.
///
/// With `out` set, writes the file; otherwise decodes and prints a summary.
///
/// `body` writes the body without a CBIN header, for classes whose header layout is
/// unknown, where a header would be wrong.
pub fn get(
    ui: &Ui,
    at: Location,
    out: Option<PathBuf>,
    class: ObjectClass,
    body: bool,
) -> Result<(), String> {
    // Checked before the transport opens: a piano read takes minutes, and failing at the
    // end would waste them.
    if body && out.is_none() {
        return Err("--body writes a file; give -o a path".into());
    }
    let (mut device, class) = open_instrument(class)?;
    if let (Some(path), false) = (&out, body) {
        return get_into(ui, &mut device, at, class, path);
    }
    let (info, file) = read_object(&mut device, at, class, body)?;

    if let Some(path) = out {
        crate::edit::replace_file(&path, &file)?;
        ui.note(format!(
            "read {:?} ({} bytes) from {} -> {}",
            info.name,
            file.len(),
            shown(at),
            path.display(),
        ));
        return Ok(());
    }

    let entity = drawbar_format::from_stream(&mut std::io::Cursor::new(&file)).map_err(|e| {
        format!(
            "{} was read from the instrument but did not parse: {e}",
            shown(at)
        )
    })?;

    ui.out(format!(
        "{} {} {:?}  ({}, version {})",
        shown(at),
        ui.dash(),
        info.name,
        info.format,
        info.version
    ));
    crate::summary::print(ui, &entity);
    Ok(())
}

/// [`get`] into a file, written a transfer chunk at a time as it arrives, so that a piano
/// is never held whole.
fn get_into<T: Transport + Recorded>(
    ui: &Ui,
    device: &mut Device<T>,
    at: Location,
    class: ObjectClass,
    path: &Path,
) -> Result<(), String> {
    let mut read = None;
    crate::edit::replace_with(path, |file| {
        let received = transact(device, format!("{} get {}", noun(class), addr(at)), |d| {
            drawbar_usb::block_on(d.read(class, async |s| {
                usb_op::info(s, at).await?;
                usb_op::read_into(s, at, file).await
            }))
        })
        .map_err(|e| explain(e, at))?;
        read = Some(received);
        Ok(())
    })?;
    let info = read.expect("a written file was read").info;
    ui.note(format!(
        "read {:?} ({} bytes) from {} -> {}",
        info.name,
        u64::from(info.body_len) + drawbar_format::cbin::Generation::V1.body_start(),
        shown(at),
        path.display(),
    ));
    Ok(())
}

/// Read the same slot once per change the user makes on the panel, saving each capture
/// under the user's description of the change. Read-only.
///
/// ⚠️ The read happens after the answer. The answer means the instrument is now in the
/// state to capture; reading first would save every capture under the next change's
/// name.
///
/// A failed read is reported and the sweep continues: one bad step should not end the
/// session, and nothing already written is at risk.
///
/// ⚠️ The prompt sits between sessions, never inside one. Ctrl-C there ends the process
/// at once ([`Ui::ask`]), and an interrupt mid-session would leave the instrument showing
/// its progress label until a power cycle.
pub fn sweep(
    ui: &Ui,
    at: Location,
    dir: PathBuf,
    class: ObjectClass,
    body: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (mut device, class) = open_instrument(class)?;
    ui.note(format!(
        "sweeping {} ({}) into {}",
        shown(at),
        class.label(),
        dir.display()
    ));
    ui.note("change one thing on the instrument, then say what it was");
    ui.note("each prompt reopens with your last answer, editable; clear it to finish");

    let mut captured = 0usize;
    // Reuse the last answer because adjacent captures usually differ by one value.
    let mut previous = String::new();
    while let Some(label) = ui.ask("what changed", &previous)? {
        previous = label.clone();
        let stem = match stem(&label) {
            Ok(s) => s,
            Err(e) => {
                ui.warn(e);
                continue;
            }
        };
        // Refuse duplicates before the slow device read.
        if taken(&dir, &stem)? {
            ui.warn(format!(
                "{stem:?} is already captured; give this one another name"
            ));
            continue;
        }

        let (info, file) = match read_object(&mut device, at, class, body) {
            Ok(read) => read,
            Err(e) => {
                ui.warn(e);
                continue;
            }
        };
        // The extension says what the bytes are: a wrapped file takes the instrument's
        // format tag, and a `--body` dump is a fragment with no format.
        let path = dir.join(match body {
            true => format!("{stem}.bin"),
            false => format!("{stem}.{}", info.format),
        });
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        output
            .write_all(&file)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        captured += 1;
        ui.note(format!("  {} ({} bytes)", path.display(), file.len()));
    }

    ui.note(format!("captured {captured} file(s) in {}", dir.display()));
    Ok(())
}

/// Turn what the user typed into a file name stem.
///
/// The answer is free text, such as `split point C4` or `vol 5 -> 6`, and it is the only
/// record of what the bytes mean, so it stays readable: each run of whitespace or
/// path-unsafe characters becomes one `-`, and control characters are dropped.
fn stem(label: &str) -> Result<String, String> {
    // Defer separators so runs collapse and trailing punctuation disappears.
    let mut owed = false;
    let mut out = String::with_capacity(label.len());
    for c in label.chars() {
        match c {
            '-' => owed = !out.is_empty(),
            _ if c.is_whitespace() => owed = !out.is_empty(),
            // The corpus must remain readable on Windows.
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
    // Trim leading and trailing dots and dashes, which make hidden files, shell options,
    // or names invalid on some platforms.
    let out = out.trim_matches(['.', '-']);
    if out.is_empty() {
        return Err(format!("{label:?} leaves nothing usable as a filename"));
    }
    let device = out.split('.').next().unwrap_or(out).to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || device
            .strip_prefix("COM")
            .or_else(|| device.strip_prefix("LPT"))
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"));
    if reserved {
        return Err(format!("{label:?} is a reserved filename on Windows"));
    }
    Ok(out.to_string())
}

/// Whether a capture under this name already exists, whatever extension it took.
fn taken(dir: &Path, stem: &str) -> Result<bool, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let same = Path::new(&entry.file_name())
            .file_stem()
            .is_some_and(|held| held.to_string_lossy().eq_ignore_ascii_case(stem));
        if same {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What the acceptance table says about writing a file into a class on the attached
/// instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admit {
    Takes,
    /// The write goes ahead, and this is what has not been checked.
    Warn(String),
    /// A file of a kind the class does not store, another family's file, or a sample
    /// instrument of a generation the instrument does not play. Nothing is written.
    Refuse(String),
}

/// The class that stores `tag` files, whichever family's they are. `None` for a tag the
/// acceptance table places in no class.
fn home(tag: &str) -> Option<ObjectClass> {
    ObjectClass::NAMED.into_iter().find(|class| {
        class.storage().is_some_and(|slot| {
            Family::ALL.into_iter().any(|family| {
                matches!(
                    family.accepts(slot, tag),
                    Acceptance::Confirmed | Acceptance::Inferred
                )
            })
        })
    })
}

/// A `tag` file as a sentence names one: its family, where one family's files carry the
/// tag, and its kind, or the tag itself where the table gives it no kind.
fn described_file(tag: &str) -> String {
    let words = match (Family::of_tag(tag), home(tag)) {
        (Some(family), Some(class)) => format!("{} {} file", family.label(), kind(class)),
        (None, Some(class)) => format!("{} file", kind(class)),
        (Some(family), None) => format!("{} file ({tag})", family.label()),
        (None, None) => format!("file ({tag})"),
    };
    with_article(&words)
}

/// The kind of file `class` stores, as in "a live slot file".
fn kind(class: ObjectClass) -> String {
    match class {
        ObjectClass::Live => "live slot".into(),
        ObjectClass::OrganPreset => "organ preset".into(),
        ObjectClass::PianoPreset => "piano preset".into(),
        ObjectClass::SynthPreset => "synth preset".into(),
        other => spoken(other),
    }
}

fn with_article(words: &str) -> String {
    let article = match words.starts_with(['A', 'E', 'I', 'O', 'U', 'a', 'e', 'i', 'o', 'u']) {
        true => "an",
        false => "a",
    };
    format!("{article} {words}")
}

/// Why `class` does not store a `tag` file on any instrument, or `None` where it does or
/// where nothing says: a tag the acceptance table does not know, or a partition this
/// crate cannot name.
fn wrong_kind(class: ObjectClass, tag: &str) -> Option<String> {
    class.storage()?;
    let known = home(tag).is_some() || Family::of_tag(tag).is_some();
    (known && home(tag) != Some(class)).then(|| {
        format!(
            "this is {}, and this command takes {}",
            described_file(tag),
            with_article(&format!("{} file", kind(class)))
        )
    })
}

/// Whether the instrument `product` names takes a `tag` file in `class`. `sample` is the
/// file's generation where it is a sample instrument.
///
/// ⚠️ Only a tag another class stores, a tag another family carries, or a sample
/// generation the family does not play, is evidence that a file is in the wrong place.
/// Anything less (a product string the table does not name, a class it says nothing
/// about, or no product string at all) warns and lets the write proceed. Refusing what is
/// merely unmeasured would block the next measurement.
pub fn admit(
    product: Option<&str>,
    class: ObjectClass,
    tag: &str,
    sample: Option<Layout>,
) -> Admit {
    if let Some(why) = wrong_kind(class, tag) {
        return Admit::Refuse(why);
    }
    let Some(product) = product else {
        return Admit::Warn(format!(
            "this transport reports no product string, so nothing here says whether \
             the instrument takes {tag} files"
        ));
    };
    let family = Family::from_product(product);
    match (sample, family.and_then(Family::sample_layout)) {
        (Some(held), Some(plays)) if held != plays => {
            return Admit::Refuse(format!(
                "this is a {} sample and a {product} plays {} (.{})",
                held.generation(),
                plays.generation(),
                plays.extension()
            ));
        }
        _ => {}
    }
    let (Some(slot), Some(family)) = (class.storage(), family) else {
        return Admit::Warn(format!(
            "{product} is not in the acceptance table, so nothing here says whether it \
             takes {tag} files"
        ));
    };
    match family.accepts(slot, tag) {
        Acceptance::Confirmed => Admit::Takes,
        Acceptance::Inferred => Admit::Warn(format!(
            "this is {} and the instrument is a {product}, but no file of this kind has \
             ever been written to one: this write is untried",
            described_file(tag)
        )),
        Acceptance::Unknown if !family.written(slot) => Admit::Warn(format!(
            "nothing of this kind has ever been written to a {product}: this write is untried"
        )),
        Acceptance::Unknown => Admit::Warn(format!(
            "nothing here says whether a {product} takes {tag} files"
        )),
        Acceptance::Refused => Admit::Refuse(format!(
            "this is {} and the instrument is a {product}",
            described_file(tag)
        )),
    }
}

/// What a write calls the slot.
#[derive(Clone, Copy)]
pub enum SlotName<'a> {
    /// What the slot is already called.
    Kept,
    /// A name [`given`] as the class takes it.
    Fitted(&'a str),
    /// The name an instrument listed for the object, sent back unchanged or not at all.
    Original {
        name: &'a str,
        /// Whether the file is the rescue of an object that had this name in this slot, so
        /// the slot takes it even where [`ObjectClass::slot_name`] would change it.
        rescued: bool,
    },
}

/// Write a file into a slot, overwriting it. `original` is the name the slot had when the
/// file was read from it, where the command gives one.
pub fn put(
    ui: &Ui,
    path: PathBuf,
    at: Location,
    class: ObjectClass,
    original: Option<String>,
    confirmed: bool,
) -> Result<(), String> {
    let (mut file, name, stamp) = open_put(&path, class)?;
    send(
        ui,
        &mut file,
        at,
        class,
        confirmed,
        &path.display().to_string(),
        match &original {
            Some(original) => SlotName::Original {
                name: original,
                rescued: rescues(&path, at, original),
            },
            None => SlotName::Fitted(&name),
        },
        stamp,
    )
}

/// Whether `path` is named as the rescue of an object called `name` in the slot `at`. A
/// rescue whose file name cannot carry its object's name fits any such name.
fn rescues(path: &Path, at: Location, name: &str) -> bool {
    let named = |file: &str| envelope::Rescued::parse(file);
    let expected = named(&envelope::rescue_name_for(&ProgramInfo {
        location: at,
        body_len: 0,
        format: String::new(),
        version: 0,
        crc32: None,
        modified: None,
        aux: 0,
        name: name.to_string(),
    }));
    let found = path.file_name().and_then(|file| file.to_str());
    expected.is_some() && found.and_then(named) == expected
}

/// The file a `put` sends, checked whole against its checksum, read a transfer chunk at a
/// time, before anything touches the device. With it, the name the slot takes, and the
/// file's modification time, as Nord Sound Manager sends.
///
/// A file of a kind `class` does not store is refused here. A partition given by its index
/// has its class only once the instrument is open, and [`send`] checks that one.
///
/// The name is the one a [rescue](envelope::Rescued) carries, where the file is one and
/// carries one, so a slot put back takes its own name again; any other file names the
/// slot by its stem.
fn open_put(
    path: &Path,
    class: ObjectClass,
) -> Result<(Positional<std::fs::File>, String, Option<u32>), String> {
    let at_path = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = std::fs::File::open(path)
        .and_then(Positional::new)
        .map_err(at_path)?;
    drawbar_usb::block_on(envelope::verify(&mut file)).map_err(|e| match e {
        drawbar_usb::Error::Io(e) => at_path(e),
        e => e.to_string(),
    })?;
    let tag = head(&mut file).map_err(at_path)?;
    if let Some(why) = tag.and_then(|(tag, _)| wrong_kind(class, &tag)) {
        return Err(format!("{}: {why}", path.display()));
    }
    let rescued = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(envelope::Rescued::parse);
    let name = match rescued.map(|rescued| rescued.name) {
        Some(name) if !name.is_empty() => name,
        _ => stem_of(path)?,
    };
    let stamp = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| u32::try_from(d.as_secs()))
        .transpose()
        .map_err(|_| {
            format!(
                "{}: modification time does not fit the protocol",
                path.display()
            )
        })?;
    Ok((file, name, stamp))
}

/// The name a file that holds none gives the slot it is written to: its stem.
fn stem_of(path: &Path) -> Result<String, String> {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty() && !s.starts_with('.'))
        .ok_or_else(|| {
            format!(
                "{}: the slot takes its name from the file's stem, and this file has none",
                path.display()
            )
        })
}

/// Send an already validated file into a slot, describing the target first, reading it a
/// transfer chunk at a time. `edit` shares this, passing bytes instead of a file.
///
/// ⚠️ On most classes an occupied destination is replaced, not overwritten. The
/// instrument answers status 4 to a write aimed at an occupied slot, so this reads the
/// occupant, deletes it, writes, and puts the occupant back if the write fails. The slot
/// is empty in between, and the only copy of its contents is the synced file it was read
/// into, which is deleted once the write lands. The classes that [overwrite in
/// place](ObjectClass::overwrites_in_place) skip the delete and keep the same
/// backup-and-restore guard.
#[allow(clippy::too_many_arguments)]
pub fn send(
    ui: &Ui,
    file: &mut impl FileSource,
    at: Location,
    class: ObjectClass,
    confirmed: bool,
    what: &str,
    name: SlotName,
    // `None` means now; the device can refuse a timestamp it considers future.
    stamp: Option<u32>,
) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    send_with(
        ui,
        &mut device,
        &rescue_dir(),
        file,
        at,
        class,
        confirmed,
        what,
        name,
        stamp,
    )
}

/// [`send`] against an already open device, spilling a rescue into `spill_into`.
///
/// The replay tests drive this: every step between the first `INFO` and the write can
/// fail, and how this handles the occupant it holds decides whether a failed write loses
/// the slot.
#[allow(clippy::too_many_arguments)]
fn send_with<T: Transport + Recorded>(
    ui: &Ui,
    device: &mut Device<T>,
    spill_into: &Path,
    file: &mut impl FileSource,
    at: Location,
    class: ObjectClass,
    confirmed: bool,
    what: &str,
    name: SlotName,
    stamp: Option<u32>,
) -> Result<(), String> {
    send_linking(
        ui,
        device,
        spill_into,
        file,
        at,
        class,
        confirmed,
        what,
        name,
        stamp,
        |from, to| std::fs::hard_link(from, to),
    )
}

/// [`send_with`], keeping a rescue by `link`, which makes a second name for a file.
#[allow(clippy::too_many_arguments)]
fn send_linking<T: Transport + Recorded>(
    ui: &Ui,
    device: &mut Device<T>,
    spill_into: &Path,
    file: &mut impl FileSource,
    at: Location,
    class: ObjectClass,
    confirmed: bool,
    what: &str,
    name: SlotName,
    stamp: Option<u32>,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    // The file names its kind and its model in its tag, and the instrument names its own
    // in the product string, so a file in the wrong place is refused before any frame.
    // Bytes with no tag cannot be checked, and `put` has already refused those.
    let unchecked = match head(file).map_err(|e| format!("{what}: {e}"))? {
        Some((tag, sample)) => match admit(device.transport().product(), class, &tag, sample) {
            Admit::Takes => None,
            Admit::Warn(why) => Some(why),
            Admit::Refuse(why) => return Err(format!("{what}: {why}")),
        },
        None => None,
    };

    // Check geometry before the transfer starts.
    let bad = transact(
        device,
        format!("{} check-address {}", noun(class), addr(at)),
        |d| drawbar_usb::block_on(d.read(class, async |s| usb_op::check_address(s, at).await)),
    )
    .map_err(|e| explain(e, at))?;
    if let Some(reason) = bad {
        return Err(format!("{}: {reason}", shown(at)));
    }

    let timestamp = match stamp {
        Some(stamp) => stamp,
        None => crate::edit::unix_seconds_now()?,
    };

    // Name what is about to be destroyed before destroying it. An empty destination is
    // not a failure: status 1 means the slot is vacant, so there is nothing to report.
    let existing = peek_info(device, class, at);

    let existing = match existing {
        Ok(info) => Some(info),
        Err(drawbar_usb::Error::DeviceStatus(usb_op::VACANT)) => None,
        Err(e) => return Err(explain(e, at)),
    };

    // A name the slot already has is one it takes.
    let held = existing.as_ref().map(|info| info.name.as_str());
    if let SlotName::Original {
        name,
        rescued: false,
    } = name
    {
        if held != Some(name) && class.slot_name(name).as_deref() != Some(name) {
            return Err(format!(
                "{} was left alone: a {} keeps up to {} English letters, numbers, spaces and \
                 hyphens, not {name:?}, and {what} is not the rescue of one that had that name \
                 there",
                shown(at),
                spoken(class),
                drawbar_usb::wire::SLOT_NAME_LEN,
            ));
        }
    }

    // The command that restores the occupant names this folder, and runs in any other.
    let spill_into = &match existing {
        Some(_) => {
            std::path::absolute(spill_into).map_err(|e| format!("{}: {e}", spill_into.display()))?
        }
        None => spill_into.to_path_buf(),
    };
    if existing.is_some() && !spill_into.to_str().is_some_and(survives) {
        return Err(format!(
            "a command cannot name the folder {spill_into:?}, where a copy of {} would be kept, \
             so it was left alone; pass another with --rescue-dir",
            shown(at),
        ));
    }

    let in_place = class.overwrites_in_place();
    match &existing {
        Some(info) => {
            ui.note(format!(
                "about to {} {} (currently {:?}) with {what}",
                ui.danger("overwrite"),
                shown(at),
                info.name,
            ));
            let room = match in_place {
                true => format!(
                    "the instrument overwrites {} in place, so nothing is deleted.",
                    shown(at)
                ),
                // The user consents to the slot being empty for a moment, so the delete
                // must be part of the question.
                false => format!(
                    "{} the instrument will not overwrite in place, so {} is deleted first.",
                    ui.danger("note:"),
                    shown(at),
                ),
            };
            ui.note(format!(
                "  {room} Its {} bytes are read back beforehand and put back if the \
                 write fails.",
                info.body_len,
            ));
        }
        None => ui.note(format!("{} is empty; writing {what}", shown(at))),
    }
    let named = match name {
        SlotName::Kept => None,
        SlotName::Fitted(name) if !name.is_empty() && held != Some(name) => {
            Some(given(ui, class, name)?)
        }
        SlotName::Fitted(name) | SlotName::Original { name, .. } => Some(name.to_string()),
    };
    let name = named.as_deref();
    // The write carries the slot's name, so say it up front, and say when the
    // instrument will discard it.
    match name.filter(|n| !n.is_empty()) {
        Some(name) if class.names_its_slots() => {
            ui.note(format!("the slot will be named {name:?}"))
        }
        Some(_) => ui.note(format!(
            "{} keeps its fixed name: this class stores none, so the device discards \
             the write's name argument",
            shown(at),
        )),
        None => {}
    }
    if class == ObjectClass::Settings {
        // Confirmed on hardware.
        ui.warn(
            "a settings write reloads the selected program: panel state that has not \
             been stored is lost, so reselect and reapply afterward",
        );
    }
    if let Some(why) = unchecked {
        ui.warn(why);
    }
    ui.confirm(confirmed)?;

    // After consent: for a piano this read takes minutes, and nobody should wait through
    // it only to be asked whether they meant it.
    let backup = match &existing {
        // Nothing is deleted until the backup is in hand.
        Some(info) => {
            let unkept = |remedy: &'static str| {
                move |e: String| {
                    format!(
                        "could not keep a rescue copy of {} in {} ({e}), so it was left \
                         alone; run from a folder {remedy}, or pass --rescue-dir",
                        shown(at),
                        spill_into.display(),
                    )
                }
            };
            let writable = unkept("you can write to");
            let name = envelope::rescue_name_for(info);
            let (partial, file) = rescue_file(spill_into, &name).map_err(&writable)?;
            let file = probe_links(spill_into, &name, &partial, file, &link)
                .map_err(unkept("that takes hard links"))?;
            back_up(ui, device, class, info, &partial, file).map_err(|e| {
                format!(
                    "could not read {} back before replacing it, so it was left alone: {e}",
                    shown(at),
                )
            })?;
            Some(keep(spill_into, &name, &partial, &link).map_err(writable)?)
        }
        None => None,
    };

    // Read before deletion so geometry failure leaves the occupant intact.
    let partition = match read_geometry(device) {
        Ok(geometry) => geometry.classes().index(class),
        Err(e) => {
            discard(ui, backup.as_ref());
            return Err(e);
        }
    };
    let occupant = Occupant {
        class,
        partition,
        at,
        name: existing.as_ref().map_or("", |info| &info.name),
    };

    if let (Some(backup), false) = (&backup, in_place) {
        ui.note(format!("deleting {} to make room", shown(at)));
        let mut deleted = false;
        if let Err(e) = transact(
            device,
            format!("{} delete {}", noun(class), addr(at)),
            |d| drawbar_usb::block_on(delete_for_replacement(d, class, at, &mut deleted)),
        ) {
            // ⚠️ The occupant is known to be there still only where the instrument answered
            // with a status before the DELETE landed. After any other failure, and after a
            // status that refuses the session's close, the backup file may be the only copy
            // of the slot's contents.
            if let (drawbar_usb::Error::DeviceStatus(_), false) = (&e, deleted) {
                discard(ui, Some(backup));
                return Err(format!("deleting {}: {}", shown(at), explain(e, at)));
            }
            let lost = match deleted {
                true => "was deleted, but the command stopped there",
                false => "may have been deleted",
            };
            return Err(spill(
                backup,
                &occupant,
                format!("{} {lost}: {}", shown(at), explain(e, at)),
            ));
        }
    }

    // What the slot ends up called: the caller's choice, else the occupant's name.
    let write_name = name
        .map(str::to_string)
        .or_else(|| existing.as_ref().map(|i| i.name.clone()))
        .unwrap_or_default();

    let written = if fail_after_delete() {
        // The backup is in hand and the write never happens: the state the restore path
        // exists for, reached without a real transport failure.
        Err(drawbar_usb::Error::Transport(
            "DRAWBAR_FAIL_AFTER_DELETE was set, so the write was not attempted".into(),
        ))
    } else {
        transact(
            device,
            put_intent(class, what, at, &write_name, timestamp),
            |d| drawbar_usb::block_on(d.write_from(class, at, file, &write_name, timestamp)),
        )
    };

    match (written, backup) {
        (Ok(()), backup) => {
            discard(ui, backup.as_ref());
            ui.note(format!("wrote {what} -> {}", shown(at)));
            Ok(())
        }
        (Err(e), None) => Err(explain(e, at)),
        // Getting the occupant back matters more than reporting the original error, which
        // is carried along and reported once the slot is whole again.
        (Err(e), Some(backup)) => {
            ui.warn(format!(
                "the write failed and {}; putting the original back",
                aftermath(class, at)
            ));
            // Restoring puts back what the slot was called, not what the caller wanted
            // the replacement named.
            let restore_name = existing
                .as_ref()
                .map(|i| i.name.clone())
                .unwrap_or_else(|| write_name.clone());
            let restore = transact(
                device,
                put_intent(class, &backup.file_name(), at, &restore_name, timestamp),
                |d| {
                    let mut kept = std::fs::File::open(&backup.0).and_then(Positional::new)?;
                    drawbar_usb::block_on(d.write_from(
                        class,
                        at,
                        &mut kept,
                        &restore_name,
                        timestamp,
                    ))
                },
            );
            match restore {
                Ok(()) => {
                    discard(ui, Some(&backup));
                    ui.note(format!("restored {}", shown(at)));
                    Err(format!(
                        "{} ({} was restored, and is unchanged)",
                        explain(e, at),
                        shown(at)
                    ))
                }
                Err(restore) => {
                    ui.warn("restoring failed too");
                    Err(spill(
                        &backup,
                        &occupant,
                        format!(
                            "{} (restoring failed as well: {}) {}",
                            explain(e, at),
                            explain(restore, at),
                            aftermath(class, at),
                        ),
                    ))
                }
            }
        }
    }
}

/// The format tag in the first bytes of `file`, where they hold one, and the generation
/// [`nsmp::layout_of`] reads from a whole header there. A file too short to hold a tag
/// has neither.
fn head(file: &mut impl FileSource) -> std::io::Result<Option<(String, Option<Layout>)>> {
    let len = file.len().min(Generation::V1.body_start());
    let mut head = vec![0; len as usize];
    drawbar_usb::block_on(file.read_at(0, &mut head))?;
    let layout = Header::from_prefix(&head)
        .ok()
        .and_then(|header| nsmp::layout_of(&header));
    Ok(envelope::unchecked_tag(&head).map(|tag| (tag, layout)))
}

/// What a replace keeps of a slot's occupant until the new object has landed: a synced
/// file named as its rescue would be, deleted once it is not needed.
struct Backup(PathBuf);

impl Backup {
    /// The name the restore's recording gives the file it writes.
    fn file_name(&self) -> String {
        self.0
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }
}

/// A new file in `dir` that no other run writes, for the rescue to be [kept](keep) as
/// `name`, under the first free [partial](envelope::PARTIAL) form of that name.
fn rescue_file(dir: &Path, name: &str) -> Result<(PathBuf, std::fs::File), String> {
    if !dir.exists() {
        return Err("the folder does not exist".into());
    }
    let partial = format!("{name}{}", envelope::PARTIAL);
    claim(dir, &partial, |path| {
        std::fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
    })
}

/// Refuses a `dir` that cannot [keep] a backup, because it makes no second name for a
/// file, before anything is read into the still-empty `partial`: `link` gives it a name no
/// rescue has, which is then removed. A refusal closes `file` and removes `partial`.
fn probe_links(
    dir: &Path,
    name: &str,
    partial: &Path,
    file: std::fs::File,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<std::fs::File, String> {
    let probe = format!("{name}.link{}", envelope::PARTIAL);
    match claim(dir, &probe, |path| link(partial, path)) {
        Ok((path, ())) => {
            let _ = std::fs::remove_file(path);
            Ok(file)
        }
        Err(e) => {
            drop(file);
            let _ = std::fs::remove_file(partial);
            Err(e)
        }
    }
}

/// Read the occupant of `info.location` so it can be put back, into `file`, a new file
/// at `partial` to be [kept](keep), a transfer chunk at a time. It is synced and checked
/// whole before this returns. A read that fails leaves no file behind.
fn back_up<T: Transport + Recorded>(
    ui: &Ui,
    device: &mut Device<T>,
    class: ObjectClass,
    info: &ProgramInfo,
    partial: &Path,
    mut file: std::fs::File,
) -> Result<(), String> {
    let at = info.location;
    let intent = format!("{} read {}", noun(class), addr(at));
    ui.note(format!(
        "reading {} into {} to put back if the write fails",
        shown(at),
        partial.display()
    ));
    let read = transact(device, intent, |d| {
        drawbar_usb::block_on(d.read(class, async |s| {
            let received = usb_op::read_into(s, at, &mut file).await?;
            file.sync_all()?;
            usb_op::verify_read(&mut Positional::new(&file)?, &received).await
        }))
    });
    drop(file);
    read.map_err(|e| {
        let _ = std::fs::remove_file(partial);
        explain(e, at)
    })
}

/// Give a whole backup at `partial` the first free form of `name` in `dir` by `link`, and
/// sync that name in `dir`, so the backup survives a power cut. One that cannot be kept
/// leaves no file behind.
fn keep(
    dir: &Path,
    name: &str,
    partial: &Path,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<Backup, String> {
    // ⚠️ A rename would replace a rescue another run has kept under the same name.
    let linked = claim(dir, name, |path| link(partial, path));
    let _ = std::fs::remove_file(partial);
    let (path, ()) = linked?;
    match sync_dir(dir) {
        Ok(()) => Ok(Backup(path)),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(format!("{}: {e}", dir.display()))
        }
    }
}

/// Make a new entry in `dir` survive a power cut, not only a crash. Does nothing off
/// Unix, where a folder cannot be opened to sync.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// The first path in `dir` that `take` makes, trying `name`, then `name` with a number
/// before its extension, and passing over each a file already has.
fn claim<T>(
    dir: &Path,
    name: &str,
    mut take: impl FnMut(&Path) -> std::io::Result<T>,
) -> Result<(PathBuf, T), String> {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    for n in 1..=100 {
        let path = match n {
            1 => dir.join(name),
            n => dir.join(format!("{stem}-{n}.{extension}")),
        };
        match take(&path) {
            Ok(taken) => return Ok((path, taken)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Err(format!(
        "a hundred files named like {name} are already there"
    ))
}

/// Let a backup go once the slot holds what it should. A file that cannot be deleted is
/// reported, and left.
fn discard(ui: &Ui, backup: Option<&Backup>) {
    if let Some(Backup(path)) = backup {
        if let Err(e) = std::fs::remove_file(path) {
            ui.warn(format!("{} is no longer needed: {e}", path.display()));
        }
    }
}

/// Whether to skip the write and report a failure, so the restore and rescue paths can
/// be exercised against a real instrument. Test tool: otherwise a transport failure at
/// this point is only reachable by pulling the cable mid-operation.
///
/// ⚠️ It leaves the slot deleted, so point it at a scratch slot with a copy on disk.
#[cfg(feature = "fault-injection")]
fn fail_after_delete() -> bool {
    std::env::var_os("DRAWBAR_FAIL_AFTER_DELETE").is_some()
}

#[cfg(not(feature = "fault-injection"))]
fn fail_after_delete() -> bool {
    false
}

/// What a rescue holds, and where it came from.
struct Occupant<'a> {
    class: ObjectClass,
    /// The position of the partition holding `class`.
    partition: Option<u32>,
    at: Location,
    /// The name the instrument listed.
    name: &'a str,
}

impl Occupant<'_> {
    /// The command that writes `backup` back where it came from, under its own name, and
    /// keeps its own rescue in the same folder. `None` where no command can say it.
    fn restore_command(&self, backup: &Backup) -> Option<String> {
        use ObjectClass::{Piano, Program, Sample, SetList};

        let put = match (self.class, self.partition) {
            (Piano | Program | Sample | SetList, _) => format!("{} put", noun(self.class)),
            // No other noun has a `put`.
            (_, Some(index)) => format!("raw --class {index} put"),
            (_, None) => return None,
        };
        let file = backup.0.to_str()?;
        let dir = backup.0.parent()?.to_str()?;
        if ![file, dir, self.name].into_iter().all(survives) {
            return None;
        }
        Some(format!(
            "drawbar-cli --rescue-dir={} {put} --original-name={} {} {}",
            quoted(dir),
            quoted(self.name),
            quoted(file),
            addr(self.at),
        ))
    }
}

/// Last resort: the slot's former contents exist only in the file they were read into,
/// which is left where it is. Say where, and how to send them back.
fn spill(backup: &Backup, occupant: &Occupant, lost: String) -> String {
    let saved = format!(
        "{lost}; its former contents were saved to {}",
        backup.0.display()
    );
    match occupant.restore_command(backup) {
        Some(command) => format!("{saved}; send them back with:\n  {command}"),
        None => format!(
            "{saved}; send them back with `put`, to a slot that was named {:?}",
            occupant.name
        ),
    }
}

/// Validate the write allocation before removing an occupant that may need restoring.
/// `deleted` is set once the instrument has accepted the delete, whatever fails after it.
async fn delete_for_replacement<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    at: Location,
    deleted: &mut bool,
) -> drawbar_usb::Result<()> {
    device.geometry().await?.allocation_unit(class)?;
    device
        .destructive(class, async |s| {
            usb_op::delete(s, at).await?;
            *deleted = true;
            Ok(())
        })
        .await
}

/// What a failed write left in the slot, for the line that reports it.
///
/// The two write paths fail differently: delete-then-write leaves the slot empty, and an
/// in-place overwrite leaves whatever the interrupted write put there. Naming the wrong
/// one sends the user to the wrong next step.
fn aftermath(class: ObjectClass, at: Location) -> String {
    match class.overwrites_in_place() {
        true => format!("{} may hold a partly written body", shown(at)),
        false => format!("{} is empty", shown(at)),
    }
}

/// Read one slot's metadata in a short read-only session.
fn peek_info<T: Transport + Recorded>(
    device: &mut Device<T>,
    class: ObjectClass,
    at: Location,
) -> drawbar_usb::Result<ProgramInfo> {
    read_at(device, class, "info", at, usb_op::info)
}

/// The same, reduced to the name and the refusal a caller prints.
fn peek<T: Transport + Recorded>(
    device: &mut Device<T>,
    class: ObjectClass,
    at: Location,
) -> Result<String, String> {
    peek_info(device, class, at)
        .map(|info| info.name)
        .map_err(|e| explain(e, at))
}

/// What the operation does to whatever occupies the destination slot.
enum DestFate {
    /// Replaced, and lost.
    Overwritten,
    /// Exchanged with the source slot's contents. Nothing is lost.
    Swapped,
}

/// Describe what occupies a destination slot, for the pre-flight line.
///
/// ⚠️ The two fates need different words. Saying "overwriting" for a swap invites the
/// reader to delete the destination first to protect it, which destroys what the swap
/// would have kept.
///
/// Unlike [`peek`], this never fails: `INFO` answers status 1 on an empty destination,
/// which is the normal case here, and the operation itself reports anything worse a
/// moment later.
///
/// ⚠️ Only that status means the slot is empty. Reporting a fault as emptiness would
/// have the reader expect a write when a swap is coming.
fn peek_dest<T: Transport + Recorded>(
    ui: &Ui,
    device: &mut Device<T>,
    class: ObjectClass,
    at: Location,
    fate: DestFate,
) -> String {
    match (peek_info(device, class, at), fate) {
        (Ok(info), DestFate::Overwritten) => {
            format!("{} {:?}", ui.danger("OVERWRITING"), info.name)
        }
        (Ok(info), DestFate::Swapped) => format!("{} {:?}", ui.bold("SWAPPING WITH"), info.name),
        (Err(drawbar_usb::Error::DeviceStatus(usb_op::VACANT)), _) => {
            "destination reads as empty".into()
        }
        (Err(e), _) => format!("destination could not be read: {}", explain(e, at)),
    }
}

/// The set lists affected by moving or swapping the target programs.
fn referring_set_lists(
    device: &mut Device<UsbTransport>,
    targets: &[Location],
) -> Result<Vec<op::Referrer>, String> {
    let class = ObjectClass::SetList;
    // An instrument with no set list partition has no set list to rewrite.
    if read_geometry(device)?.classes().index(class).is_none() {
        return Ok(Vec::new());
    }
    let banks = declared_banks(device, class)?;
    let where_: Vec<String> = targets.iter().map(|&at| addr(at)).collect();
    let intent = format!("{} referrers {}", noun(class), where_.join(" "));
    transact(device, intent, |d| {
        drawbar_usb::block_on(d.read(class, async |s| {
            usb_op::set_lists_referencing(s, &banks, targets).await
        }))
    })
    .map_err(described)
}

/// The pre-flight lines naming set lists a program move will rewrite.
fn set_list_rewrite_lines(ui: &Ui, found: &[op::Referrer]) -> Vec<String> {
    if found.is_empty() {
        return vec!["no set list references either slot".into()];
    }
    let mut lines = vec![format!(
        "the instrument will also rewrite {} set list{} that reference these slots:",
        found.len(),
        if found.len() == 1 { "" } else { "s" }
    )];
    for r in found {
        let refs: Vec<String> = r.programs.iter().map(|&l| addr(l)).collect();
        lines.push(format!(
            "  setlist {} {:?} points at {}",
            addr(r.at),
            r.name,
            refs.join(", "),
        ));
        // ⚠️ Keep the irreversible migration beside the affected set list.
        if r.version == 0 {
            lines.push(format!(
                "    {} {} the rewrite migrates it to version 1, and moving the program",
                ui.danger("VERSION 0"),
                ui.dash(),
            ));
            lines.push("    back does not migrate the set list back".into());
        }
    }
    lines
}

/// Say what a program move will do to the set lists that point at it.
fn describe_set_list_rewrites(
    ui: &Ui,
    device: &mut Device<UsbTransport>,
    targets: &[Location],
) -> Result<(), String> {
    let found = referring_set_lists(device, targets).map_err(|e| {
        format!(
            "could not read which set lists reference these slots ({e}); the move was \
             not attempted"
        )
    })?;
    for line in set_list_rewrite_lines(ui, &found) {
        ui.note(line);
    }
    Ok(())
}

/// Move an object from one slot to another. Requires confirmation: it changes both slots,
/// though an occupied destination is swapped, not destroyed.
///
/// For programs, the pre-flight also names the set lists the instrument will rewrite,
/// which are objects of another class that the command line never mentions.
pub fn move_object(
    ui: &Ui,
    from: Location,
    to: Location,
    class: ObjectClass,
    confirmed: bool,
) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    let name = peek(&mut device, class, from)?;
    let dest = peek_dest(ui, &mut device, class, to, DestFate::Swapped);
    ui.note(format!(
        "moving {:?} from {} to {} {} {}",
        name,
        shown(from),
        shown(to),
        ui.dash(),
        dest
    ));
    // Only programs are referenced by slot. A set list's own move disturbs nothing that
    // points at it, and the library classes are referenced by content id, not address.
    if class == ObjectClass::Program {
        describe_set_list_rewrites(ui, &mut device, &[from, to])?;
    }
    ui.confirm(confirmed)?;
    transact(
        &mut device,
        format!("{} move {} {}", noun(class), addr(from), addr(to)),
        |d| {
            drawbar_usb::block_on(
                d.destructive(class, async |s| usb_op::move_object(s, from, to).await),
            )
        },
    )
    .map_err(|e| explain_pair(e, from, to))?;
    ui.note(format!("moved {} -> {}", shown(from), shown(to)));
    Ok(())
}

/// Delete one or more slots. Destructive; requires confirmation. All items run in one
/// session, as Nord Sound Manager batches a multi-delete.
pub fn delete(
    ui: &Ui,
    slots: &[Location],
    class: ObjectClass,
    confirmed: bool,
) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    for &at in slots {
        let name = peek(&mut device, class, at)?;
        ui.note(format!(
            "{} {:?} at {}",
            ui.danger("deleting"),
            name,
            shown(at)
        ));
    }
    ui.confirm(confirmed)?;
    let addresses: Vec<String> = slots.iter().map(|&at| addr(at)).collect();
    // Each delete lands on the instrument as it is sent: a failure partway leaves the
    // earlier ones gone, and the report has to say which.
    let mut done = 0;
    let outcome = transact(
        &mut device,
        format!("{} delete {}", noun(class), addresses.join(" ")),
        |d| {
            drawbar_usb::block_on(d.destructive(class, async |s| {
                for &at in slots {
                    usb_op::delete(s, at).await?;
                    done += 1;
                }
                Ok(())
            }))
        },
    );
    if let Err(e) = outcome {
        // The slot the failure was about: the first one not deleted, or the last slot
        // when the session would not close after the last delete.
        let at = slots[done.min(slots.len() - 1)];
        let gone: Vec<String> = slots[..done].iter().map(|&at| shown(at)).collect();
        return Err(match done {
            0 => format!("deleting {}: {}", shown(at), explain(e, at)),
            _ => format!(
                "deleting {}: {}; {} already deleted ({}), {} left alone",
                shown(at),
                explain(e, at),
                done,
                gone.join(", "),
                slots.len().saturating_sub(done + 1)
            ),
        });
    }
    ui.note(format!("deleted {} item(s)", slots.len()));
    Ok(())
}

/// The name a slot of `class` holds after being given `name`, saying so where the two
/// differ. An error where the slot can be given nothing of it.
fn given(ui: &Ui, class: ObjectClass, name: &str) -> Result<String, String> {
    let given = class.slot_name(name).ok_or_else(|| {
        format!(
            "a {} cannot be named {name:?}: a name needs an English letter or a number",
            spoken(class)
        )
    })?;
    if given != name {
        ui.warn(format!(
            "the instrument keeps up to {} letters, numbers, spaces and hyphens, so \
             {name:?} becomes {given:?}",
            drawbar_usb::wire::SLOT_NAME_LEN
        ));
    }
    Ok(given)
}

/// The guide's section on programs whose slot reads as empty.
const HIDDEN_GUIDE: &str =
    "https://drawbar.app/docs/drawbar/recovery.html#a-program-is-hidden-in-its-slot";

/// What a rename does with a program or set list slot the instrument lists as empty.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EmptySlot {
    /// Leave it alone.
    Stop,
    /// Rename it, to bring back an object hidden there by its name.
    Recover,
}

/// Rename the object in a slot. Destructive; requires confirmation.
pub fn rename(
    ui: &Ui,
    at: Location,
    name: String,
    class: ObjectClass,
    empty: EmptySlot,
    confirmed: bool,
) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    // After the open: a class given by its number is known only from the instrument.
    let name = given(ui, class, &name)?;
    let done = rename_with(ui, &mut device, at, &name, class, empty, confirmed)?;
    ui.note(done);
    Ok(())
}

/// Rename over an open device, returning the report of what was done. `name` is one the
/// slot can hold.
fn rename_with<T: Transport + Recorded>(
    ui: &Ui,
    device: &mut Device<T>,
    at: Location,
    name: &str,
    class: ObjectClass,
    empty: EmptySlot,
    confirmed: bool,
) -> Result<String, String> {
    ui.note(match renameable(device, class, at, empty)? {
        Some(info) => format!("renaming {} from {:?} to {name:?}", shown(at), info.name),
        None => before_recovery(at, name, class),
    });
    ui.confirm(confirmed)?;
    // The slot can change while the prompt waits.
    let listed = renameable(device, class, at, empty)?.is_some();
    // Whether the slot may have been renamed: the RENAME was sent, and not refused.
    let mut sent = false;
    transact(
        device,
        format!("{} rename {} {name:?}", noun(class), addr(at)),
        |d| {
            drawbar_usb::block_on(d.destructive(class, async |s| {
                sent = true;
                let answer = usb_op::rename(s, at, name).await;
                sent = !matches!(answer, Err(drawbar_usb::Error::DeviceStatus(_)));
                answer
            }))
        },
    )
    .map_err(|e| match sent {
        true => unchecked_rename(at, name, class, listed, e),
        false => explain(e, at),
    })?;
    if listed {
        return Ok(format!("renamed {} -> {:?}", shown(at), name));
    }
    // The rename's own answer does not say what the slot now lists.
    match peek_info(device, class, at) {
        Ok(info) => recovered(at, name, class, &info),
        Err(e @ drawbar_usb::Error::DeviceStatus(usb_op::VACANT)) => Err(explain(e, at)),
        Err(e) => Err(unchecked_rename(at, name, class, listed, e)),
    }
}

/// What the slot lists, or `None` where it lists nothing and `empty` lets the rename go
/// ahead. Any other empty slot is an error.
fn renameable<T: Transport + Recorded>(
    device: &mut Device<T>,
    class: ObjectClass,
    at: Location,
    empty: EmptySlot,
) -> Result<Option<ProgramInfo>, String> {
    let hides = matches!(class, ObjectClass::Program | ObjectClass::SetList);
    match peek_info(device, class, at) {
        Ok(info) => Ok(Some(info)),
        Err(drawbar_usb::Error::DeviceStatus(usb_op::VACANT)) if hides => match empty {
            EmptySlot::Recover => Ok(None),
            EmptySlot::Stop => Err(format!(
                "the instrument lists {} as empty; if a {} was hidden there by a name \
                 with symbols in it, pass --hidden to bring it back (see {HIDDEN_GUIDE})",
                shown(at),
                spoken(class)
            )),
        },
        Err(e) => Err(explain(e, at)),
    }
}

/// The class as a sentence names one of its objects, where [`noun`] is the word typed.
fn spoken(class: ObjectClass) -> String {
    match class {
        ObjectClass::SetList => "set list".into(),
        other => noun(other),
    }
}

/// The command that removes what a rename made in an empty slot.
fn delete_command(at: Location, class: ObjectClass) -> String {
    format!("`drawbar-cli {} delete {}`", noun(class), addr(at))
}

/// What renaming a slot listed as empty can do, said before it is confirmed.
fn before_recovery(at: Location, name: &str, class: ObjectClass) -> String {
    let spoken = spoken(class);
    format!(
        "the instrument lists {} as empty; if a {spoken} is hidden there, it comes back as \
         {name:?}; if nothing is, the instrument makes an empty {spoken} with that name, \
         which {} removes",
        shown(at),
        delete_command(at, class)
    )
}

/// What a slot that was listed as empty holds after its rename to `asked`, now that it
/// lists `info`. An error unless an object came back under that name.
fn recovered(
    at: Location,
    asked: &str,
    class: ObjectClass,
    info: &ProgramInfo,
) -> Result<String, String> {
    let spoken = spoken(class);
    if made_by_rename(info) {
        return Err(format!(
            "no {spoken} was hidden in {}, so the instrument made an empty one there, named \
             {:?}; {} removes it",
            shown(at),
            info.name,
            delete_command(at, class)
        ));
    }
    if info.name != asked {
        return Err(format!(
            "{} now lists a {spoken} named {:?}, not the {asked:?} asked for",
            shown(at),
            info.name
        ));
    }
    Ok(format!(
        "brought back the {spoken} in {} as {asked:?}",
        shown(at)
    ))
}

/// Whether `info` describes the object a rename makes in an empty slot: see
/// [`usb_op::rename`].
fn made_by_rename(info: &ProgramInfo) -> bool {
    // ⚠️ The factory set lists are version 0 as well, so the body has to be zeros too.
    info.version == 0
        && info.crc32.is_none_or(|crc| {
            let mut zeros = drawbar_format::crc::Crc32Stream::new();
            (0..info.body_len).for_each(|_| zeros.update(&[0]));
            zeros.value() == crc
        })
}

/// A rename that was sent, whose outcome `e` left unknown. `listed` is whether the slot
/// listed an object before it.
fn unchecked_rename(
    at: Location,
    name: &str,
    class: ObjectClass,
    listed: bool,
    e: drawbar_usb::Error,
) -> String {
    let mut out = format!(
        "the rename of {} to {name:?} may have been sent, but could not be checked: {}; \
         `drawbar-cli {} info {}` shows what the slot lists",
        shown(at),
        described(e),
        noun(class),
        addr(at)
    );
    // ⚠️ Never offered for a slot that listed an object, which the delete would destroy.
    if !listed {
        out.push_str(&format!(
            "; if no {} was hidden there, it is an empty one the instrument made, and {} \
             removes it",
            spoken(class),
            delete_command(at, class)
        ));
    }
    out
}

/// Duplicate an object into another slot, copied on the instrument. Destructive;
/// requires confirmation.
pub fn duplicate(
    ui: &Ui,
    from: Location,
    to: Location,
    class: ObjectClass,
    confirmed: bool,
) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    let name = peek(&mut device, class, from)?;
    let dest = peek_dest(ui, &mut device, class, to, DestFate::Overwritten);
    ui.note(format!(
        "duplicating {:?} from {} to {} {} {}",
        name,
        shown(from),
        shown(to),
        ui.dash(),
        dest
    ));
    ui.confirm(confirmed)?;
    transact(
        &mut device,
        format!("{} duplicate {} {}", noun(class), addr(from), addr(to)),
        |d| {
            drawbar_usb::block_on(
                d.destructive(class, async |s| usb_op::duplicate(s, from, to).await),
            )
        },
    )
    .map_err(|e| explain_pair(e, from, to))?;
    ui.note(format!("duplicated {} -> {}", shown(from), shown(to)));
    Ok(())
}

/// Load an object live on the instrument, as a double-click in Nord Sound Manager does.
/// It changes nothing stored, so no confirmation is needed.
pub fn select(ui: &Ui, at: Location, class: ObjectClass) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    read_at(&mut device, class, "select", at, usb_op::select).map_err(|e| explain(e, at))?;
    ui.note(format!("selected {} on the instrument", shown(at)));
    Ok(())
}

/// Adds thousands separators, so a nine-digit byte count is readable at a glance.
pub(crate) fn grouped(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Rounded binary size, or `None` below a kibibyte, where the byte count is already
/// readable.
pub(crate) fn human_size(n: u32) -> Option<String> {
    const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
    if n < 1024 {
        return None;
    }
    let mut value = n as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    Some(format!("{value:.1} {}", UNITS[unit]))
}

/// List the piano and sample library objects an object depends on. Read-only.
pub fn deps(ui: &Ui, at: Location, class: ObjectClass) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    if !class.reports_dependencies() {
        let bytes = read_at(&mut device, class, "read", at, usb_op::read_program)
            .map_err(|e| explain(e, at))?;
        let entity = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes))
            .map_err(|e| format!("{}: {e}", shown(at)))?;
        let note = format!(
            "(ids only: the instrument names no dependencies for {})",
            class.label()
        );
        return crate::file::stored_deps(ui, &shown(at), &entity, &note);
    }
    let deps = read_at(&mut device, class, "deps", at, usb_op::dependencies)
        .map_err(|e| explain(e, at))?;

    // Unrouted sections still report rows, but they are not live dependencies.
    let (live, idle): (Vec<_>, Vec<_>) = deps.iter().partition(|d| d.flag == 1);
    // Null ids describe unassigned routed sections, not library objects.
    let (live, unassigned): (Vec<_>, Vec<_>) = live.into_iter().partition(|d| d.is_required());

    if live.is_empty() {
        ui.note(format!("{} depends on nothing", shown(at)));
    } else {
        ui.out(ui.dim(format!("{:<8} {:<10} name", "class", "id")));
        for d in &live {
            // Library objects report no slot, so most rows carry no location at all.
            let loc = match d.location.map(shown) {
                Some(at) => format!("  {}", ui.dim(at)),
                None => String::new(),
            };
            ui.out(format!(
                "{:<8} {:<10} {}{loc}",
                d.class.label(),
                crate::summary::dep_id(d.id),
                d.name.trim_end(),
            ));
        }
    }

    if !unassigned.is_empty() {
        let which: Vec<String> = unassigned
            .iter()
            .map(|d| d.class.label().to_string())
            .collect();
        ui.note("");
        ui.note(format!("routed but nothing assigned: {}", which.join(", ")));
    }

    if !idle.is_empty() {
        ui.note("");
        ui.note(format!(
            "{} more row(s) reported but not in use: the section is not routed to a \
             keyboard part, so this object does not depend on what they name:",
            idle.len()
        ));
        for d in &idle {
            let named = if d.name.trim_end().is_empty() {
                "(no name)".to_string()
            } else {
                d.name.trim_end().to_string()
            };
            ui.note(format!(
                "  {} {} {named}",
                d.class.label(),
                crate::summary::dep_id(d.id)
            ));
        }
    }
    Ok(())
}

/// Release anything an interrupted run left open on the instrument.
pub fn recover(ui: &Ui) -> Result<(), String> {
    let mut device = open_usb()?;
    transact(&mut device, "device recover", |d| {
        drawbar_usb::block_on(usb_op::recover(d.transport()))
    })
    .map_err(|e| e.to_string())?;
    ui.note("released any session the instrument was still holding");
    ui.note("if slots were reading as empty, re-check them now");
    Ok(())
}

/// Report the instrument's storage layout, from the device's own tables. Read-only.
pub fn geometry(ui: &Ui) -> Result<(), String> {
    let mut device = open_usb()?;
    let geometry = read_geometry(&mut device)?;

    ui.out(ui.dim(format!(
        "{:<4} {:<18} {:<11} {:>6} {:>7} {:>10}  banks",
        "code", "partition", "holds", "banks", "slots", "unit"
    )));
    for (p, banks) in geometry.entries() {
        // The sentinel is not a capacity and must not be summed into one.
        let bounded: Vec<&Bank> = banks.iter().filter(|b| b.is_bounded()).collect();
        let slots = match bounded.len() == banks.len() {
            true => bounded
                .iter()
                .map(|bank| u64::from(bank.slots))
                .sum::<u64>()
                .to_string(),
            false => "—".to_string(),
        };
        let names: Vec<&str> = banks.iter().map(|b| b.name.as_str()).collect();
        // The allocation granularity is what `device status` counts in for this
        // partition: a storage block for the libraries, one byte everywhere else.
        let unit = match p.allocation_unit() {
            Ok(unit) if unit.is_bytes() => "byte".to_string(),
            Ok(unit) => format!("{} B", unit.get()),
            Err(e) => e.to_string(),
        };
        let holds = match geometry.classes().at(p.index) {
            ObjectClass::Unknown(_) => "—".to_string(),
            class => class.label(),
        };
        ui.out(format!(
            "{:<4} {:<18} {:<11} {:>6} {:>7} {:>10}  {}",
            p.index,
            p.name,
            holds,
            banks.len(),
            slots,
            unit,
            ui.dim(names.join(", ")),
        ));
    }
    ui.note("");
    ui.note("holds is the class a partition's name gives it, and — marks a name with none;");
    ui.note("(Native) partitions are a second view of the same library, so their capacity");
    ui.note("is a sentinel, not a size");
    ui.note("the unit is net of the block's own overhead");
    Ok(())
}

/// Abandon an open session, wedging the instrument, so recovery can be tested against a
/// known wedge. Test tool, behind the `wedge` feature.
///
/// Opens a transaction and drops it without the closing exchanges, leaving a half-open
/// `HELLO`. The instrument then answers "empty" for every slot in every class, and
/// reopening does not clear it. Nothing stored is harmed, but until `drawbar-cli device
/// recover` clears it, every read returns a wrong answer with no error.
#[cfg(feature = "wedge")]
pub fn wedge(ui: &Ui, class: ObjectClass, yes: bool) -> Result<(), String> {
    if !yes {
        return Err("refusing to wedge the instrument without --yes; \
             clear it afterward with `drawbar-cli device recover`"
            .into());
    }
    let mut device = open_usb()?;
    drawbar_usb::block_on(async {
        let s = Session::open(device.transport(), &drawbar_usb::Classes::default(), class).await?;
        s.abort();
        Ok::<(), drawbar_usb::Error>(())
    })
    .map_err(|e| e.to_string())?;

    ui.note("session abandoned with no GOODBYE; the instrument is now wedged");
    ui.note("every slot will read as empty, with no error, until you run");
    ui.note("`drawbar-cli device recover`");
    Ok(())
}

/// Try each vendor control request on endpoint 0. For reverse engineering.
///
/// Read-only and outside the bulk protocol: no session is opened, so nothing here can
/// desynchronize or wedge one. A request the instrument does not implement stalls the
/// endpoint, which arrives as an error and is shown as a dash.
///
/// `len` is the transfer's 16-bit `wLength`.
pub fn controls(ui: &Ui, args: ControlsArgs) -> Result<(), String> {
    let ControlsArgs {
        from,
        to,
        len,
        interface,
        value,
        index,
    } = args;
    if from > to {
        return Err(format!(
            "--from {from:#04x} is above --to {to:#04x}; nothing to sweep"
        ));
    }
    let mut device = open_usb()?;
    let recipient = if interface {
        drawbar_usb::transport::usb::Recipient::Interface
    } else {
        drawbar_usb::transport::usb::Recipient::Device
    };

    ui.out(ui.dim(format!("{:<9} {:>5}  {}", "bRequest", "bytes", "response")));
    let mut answered = 0;
    for request in from..=to {
        let got = device.transport().vendor_control_in(
            recipient,
            request,
            value,
            index,
            usize::from(len),
            std::time::Duration::from_millis(500),
        );
        match got {
            Ok(data) if data.is_empty() => {
                answered += 1;
                ui.out(format!(
                    "{request:#04x} ({request:>3}) {:>5}  (accepted, no data)",
                    0
                ));
            }
            Ok(data) => {
                answered += 1;
                // A sweep asks which requests answer at all; the row states the whole
                // length and shows as much of it as one line holds.
                let (hex, text) = dump(&data[..data.len().min(24)]);
                ui.out(format!(
                    "{request:#04x} ({request:>3}) {:>5}  {hex}",
                    data.len(),
                ));
                ui.out(format!("{:>16}  {}", "", ui.dim(text)));
            }
            Err(_) => ui.out(ui.dim(format!("{request:#04x} ({request:>3})     -  —"))),
        }
    }
    ui.note("");
    ui.note(format!(
        "{answered} of {} request(s) answered",
        u16::from(to) - u16::from(from) + 1
    ));
    Ok(())
}

/// Report which object the panel has loaded in this class. Read-only.
pub fn focus(ui: &Ui, class: ObjectClass) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    let (at, info) = transact(&mut device, format!("{} focus", noun(class)), |d| {
        drawbar_usb::block_on(d.read(class, async |s| {
            let at = usb_op::focus(s).await?;
            // An empty focused slot is possible and is not an error.
            let info = match usb_op::info(s, at).await {
                Ok(i) => Some(i),
                Err(drawbar_usb::Error::DeviceStatus(usb_op::VACANT)) => None,
                Err(e) => return Err(e),
            };
            Ok((at, info))
        }))
    })
    .map_err(described)?;

    match info {
        Some(info) => ui.out(format!("{}  {:?}", addr(at), info.name)),
        None => ui.out(format!("{}  (empty)", addr(at))),
    }
    Ok(())
}

/// List every occupied slot in a class, with each object's name. Read-only.
///
/// The cursor walk and every `info` share one session, so a few hundred items take a few
/// hundred exchanges, not a few hundred sessions.
pub fn list(ui: &Ui, class: ObjectClass) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    let banks = declared_banks(&mut device, class)?;
    let rows = transact(&mut device, format!("{} walk", noun(class)), |d| {
        drawbar_usb::block_on(d.read(class, async |s| {
            let mut rows = Vec::new();
            for at in usb_op::occupied_slots(s, &banks).await? {
                // The cursor may return an empty starting address; status 1 is harmless.
                match usb_op::info(s, at).await {
                    Ok(info) => rows.push((at, info)),
                    Err(drawbar_usb::Error::DeviceStatus(usb_op::VACANT)) => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(rows)
        }))
    })
    .map_err(explain_walk)?;

    if rows.is_empty() {
        ui.note(format!("no {} on the instrument", class.label()));
        return Ok(());
    }

    ui.out(ui.dim(format!(
        "{:<8} {:<6} {:>9}  name",
        "slot", "format", "bytes"
    )));
    for (at, info) in &rows {
        ui.out(format!(
            "{:<8} {:<6} {:>9}  {}",
            addr(*at),
            info.format,
            info.body_len,
            info.name.trim_end(),
        ));
    }
    ui.note("");
    ui.note(format!("{} {}", rows.len(), class.label()));
    Ok(())
}

/// Send a raw command code and print the reply as received. For reverse engineering.
///
/// Nothing is interpreted: for an unknown command, the status word and payload are the
/// result, so both are printed as they arrived. An instrument that ignores the command
/// is reported as a timeout.
pub fn probe(ui: &Ui, class: ObjectClass, request: ProbeArgs) -> Result<(), String> {
    let ProbeArgs {
        op,
        args,
        wait,
        yes,
        bare,
        service,
        subsystem,
    } = request;
    let mut words = Vec::with_capacity(args.len() * 4);
    for a in &args {
        words.extend_from_slice(&a.to_be_bytes());
    }

    // Codes above the answering range are not unused: one of them starts erasing and
    // cannot be stopped.
    if op > drawbar_usb::wire::cmd::HIGHEST_ANSWERING {
        ui.note(format!(
            "{op:#04x} is above {:#04x}, the highest command this instrument has been \
             seen to answer; codes up there are unexplored and at least one is \
             destructive",
            drawbar_usb::wire::cmd::HIGHEST_ANSWERING
        ));
    }

    ui.note(format!(
        "probing command {op:#04x} on {} with {} argument word(s)",
        class.label(),
        args.len()
    ));
    if !yes {
        return Err("refusing to probe without --yes".into());
    }

    if op == u32::MAX {
        return Err(format!(
            "{op:#x} has no `op + 1` reply code; the command space ends one below it"
        ));
    }

    let svc = drawbar_usb::Service::from_raw(service);
    let mut device = open_usb()?;

    // Bare probes bypass session machinery that may itself be refusing commands.
    if bare {
        let reply = drawbar_usb::block_on(async {
            let req = drawbar_usb::Message::new(svc, subsystem, op, words.clone());
            let t = device.transport();
            let limit = std::time::Duration::from_secs(wait);
            // ⚠️ `--bare` is for an instrument that already refuses commands, and a
            // stalled bulk endpoint blocks a plain write forever: the read timeout below
            // is never reached, and the caller hangs with no explanation.
            if !t.write_timeout(&req.encode(), limit).await? {
                return Err(drawbar_usb::Error::Transport(format!(
                    "the device did not accept command {op:#04x} within {wait}s: its bulk \
                     endpoints are stalled, and a power cycle is the only way out"
                )));
            }
            match t
                .read_timeout(drawbar_usb::transport::READ_BUFFER, limit)
                .await?
            {
                Some(raw) => drawbar_usb::Message::decode_probe(&raw).map(Some),
                None => Ok(None),
            }
        })
        .map_err(|e: drawbar_usb::Error| e.to_string())?;

        match reply {
            Some(reply) => report_reply(ui, &reply, op),
            None => ui.out(format!("no reply within {wait}s")),
        }
        return Ok(());
    }

    let classes = read_geometry(&mut device)?.classes().clone();
    let class = classes.resolve(class);
    let (reply, changed, close_failed) = drawbar_usb::block_on(async {
        let mut s = Session::open(device.transport(), &classes, class).await?;
        let r = s
            .probe(
                svc,
                subsystem,
                op,
                &words,
                std::time::Duration::from_secs(wait),
            )
            .await;
        let changed = s.instrument_changed();
        let closed = s
            .commit_with_read_limit(std::time::Duration::from_secs(wait))
            .await;
        // Preserve a probe reply even if that unknown command made the close fail.
        r.map(|reply| (reply, changed, closed.err()))
    })
    .map_err(|e| e.to_string())?;

    if changed {
        ui.note("the instrument reported a change during this session");
    }
    if let Some(e) = close_failed {
        ui.note(format!("the session would not close afterward: {e}"));
    }

    let Some(reply) = reply else {
        ui.out(format!(
            "no reply within {wait}s; the instrument ignored command {op:#04x}"
        ));
        return Ok(());
    };

    report_reply(ui, &reply, op);
    Ok(())
}

/// Print a probed reply as received: echoed command, status, and a hex and ASCII
/// payload dump.
///
/// On an unknown command the status is the result, and the payload of a nonzero status
/// is uninitialized device memory, so it is shown as bytes and never decoded.
fn report_reply(ui: &Ui, reply: &drawbar_usb::Message, op: u32) {
    // `command` is the instrument's echo: an unknown code may not answer with `op + 1`,
    // and the code it does answer with is part of the result.
    ui.out(format!(
        "reply command {:#04x}{}",
        reply.command,
        if reply.command == op + 1 {
            String::new()
        } else {
            format!(" (expected {:#04x} by the +1 rule)", op + 1)
        }
    ));
    match reply.status() {
        Some(0) => ui.out("status  0 (ok)".to_string()),
        Some(code) => ui.out(format!("status  {code} ({code:#x}), not success")),
        None => ui.out("status  absent: the reply is too short to carry one".to_string()),
    }

    let payload = reply.payload();
    ui.out(format!("payload {} bytes", payload.len()));
    for (i, chunk) in payload.chunks(16).enumerate() {
        let (hex, text) = dump(chunk);
        ui.out(format!("  {:04x}  {hex:<47}  {text}", i * 16));
    }
}

/// Bytes as hex pairs, and the same bytes as text with everything unprintable shown
/// as `.`.
///
/// ⚠️ Both columns must show the same bytes, or the reader would line up different
/// data.
fn dump(bytes: &[u8]) -> (String, String) {
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let text = bytes
        .iter()
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            }
        })
        .collect();
    (hex.join(" "), text)
}

/// Report everything the instrument knows about one slot. Read-only.
///
/// This is command `0x1e`: body length, format tag, version and CRC-32, the CBIN header
/// fields a transfer leaves out, plus the name, which no `.ne5p` or `.ne5t` file stores.
pub fn slot_info(ui: &Ui, at: Location, class: ObjectClass) -> Result<(), String> {
    let (mut device, class) = open_instrument(class)?;
    let info = peek_info(&mut device, class, at).map_err(|e| explain(e, at))?;

    let row = |label: &str, value: String| {
        ui.out(format!("  {}{value}", ui.dim(format!("{label:<11}"))));
    };
    row("location:", shown(info.location));
    row("name:", format!("{:?}", info.name));
    row("format:", info.format.clone());
    row("version:", info.version.to_string());
    row(
        "body:",
        format!(
            "{} bytes{}",
            grouped(info.body_len),
            match human_size(info.body_len) {
                Some(h) => format!("  {}", ui.dim(format!("({h})"))),
                None => String::new(),
            }
        ),
    );
    match info.crc32 {
        Some(crc) => row("crc32:", format!("{crc:#010x}")),
        None => row(
            "crc32:",
            format!("none {}", ui.dim("(not checksummed for this class)")),
        ),
    }
    Ok(())
}

/// Read one object's bytes with no printing, for `edit`'s read-modify-write.
pub fn fetch(at: Location, class: ObjectClass) -> Result<Vec<u8>, String> {
    let (mut device, class) = open_instrument(class)?;
    read_at(&mut device, class, "read", at, usb_op::read_program).map_err(|e| explain(e, at))
}

/// The intent line for a write: the file beside the script, the slot, and the two
/// `BEGIN_WRITE` arguments the file does not carry: the name the slot ends up with, and
/// the timestamp the instrument stores.
fn put_intent(class: ObjectClass, what: &str, at: Location, name: &str, stamp: u32) -> String {
    let file = Path::new(what)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| what.to_string());
    format!("{} put {file} {} {name:?} {stamp}", noun(class), addr(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_json_keeps_its_keys_and_derives_available_and_capacity() {
        let report = [Status {
            class: ObjectClass::Unknown(4),
            count: 3,
            free: 100,
            used: 20,
            dirty: 7,
            spare: 1,
        }];
        let text = serde_json::to_string(&status_json(&report, &Default::default())).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        let [class] = parsed.as_array().unwrap().as_slice() else {
            panic!("one class in, not one object out: {parsed}");
        };
        let class = class.as_object().unwrap();
        let mut keys: Vec<&str> = class.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut want = [
            "class",
            "code",
            "items",
            "used",
            "free",
            "dirty",
            "available",
            "capacity",
        ];
        want.sort_unstable();
        assert_eq!(keys, want);
        let n = |key: &str| {
            class[key]
                .as_u64()
                .unwrap_or_else(|| panic!("{key}: {class:?}"))
        };
        assert!(class["class"].is_string(), "{class:?}");
        assert_eq!(n("code"), 4);
        assert_eq!(n("items"), 3);
        assert_eq!(n("available"), 100 + 7);
        assert_eq!(n("capacity"), 100 + 20 + 7 + 1);
    }

    /// The reply a stale session gives `device status` after an interrupted write.
    #[test]
    fn an_out_of_step_reply_names_the_recovery() {
        let stale = || drawbar_usb::Error::UnexpectedResponse {
            expected: 0x1,
            got: 0x7,
        };
        let said = described(stale());
        assert_eq!(
            said,
            "the instrument answered out of step, as it does while it still holds a \
             session from an interrupted run; run `drawbar-cli device recover`, then try again \
             (expected a response to command 0x1, got 0x7)"
        );
        assert_eq!(explain_walk(stale()), said);
        assert_eq!(
            described(drawbar_usb::Error::DeviceStatus(0x5)),
            "device reported status 0x5"
        );
    }

    /// What `drawbar-cli` says when the instrument refuses a request with status 0x1.
    const REFUSED: &str = "the instrument refused the request, as it does while it still \
                           holds a session from an interrupted run; run `drawbar-cli device \
                           recover`, then try again (device reported status 0x1)";

    fn script(text: &str) -> Vec<drawbar_usb::transport::Step> {
        drawbar_usb::transport::Script::parse(text)
            .expect("a script parses")
            .steps()
    }

    /// `steps` with the reply at `i` turned into a refusal with `status`.
    fn refused_at(
        mut steps: Vec<drawbar_usb::transport::Step>,
        i: usize,
        status: u32,
    ) -> Vec<drawbar_usb::transport::Step> {
        let drawbar_usb::transport::Step::In(frame) = &mut steps[i] else {
            panic!("step {i} is not a reply");
        };
        let mut reply = drawbar_usb::wire::Message::decode_response(frame).expect("the reply");
        reply.args[..4].copy_from_slice(&status.to_be_bytes());
        *frame = reply.encode();
        steps
    }

    #[test]
    fn a_refused_hello_in_the_status_walk_names_the_recovery() {
        let geometry = script(include_str!(
            "../../drawbar-usb/tests/scripts/device/geometry.script"
        ));
        let hello = refused_at(
            script(include_str!(
                "../../drawbar-usb/tests/scripts/session/refused_hello.script"
            )),
            1,
            0x1,
        );
        let mut device = Device::new(drawbar_usb::transport::ReplayTransport::new(
            [geometry, hello].concat(),
        ));

        let said = inventory(&mut device).expect_err("the walk was refused");
        assert_eq!(said, REFUSED);
        assert!(device.transport().is_exhausted(), "the GOODBYE was sent");
    }

    #[test]
    fn a_refused_partition_table_in_the_status_walk_names_the_recovery() {
        let geometry = script(include_str!(
            "../../drawbar-usb/tests/scripts/device/geometry.script"
        ));
        let partitions = refused_at(geometry[..2].to_vec(), 1, 0x1);
        let mut device = Device::new(drawbar_usb::transport::ReplayTransport::new(partitions));

        let said = inventory(&mut device).expect_err("the walk was refused");
        assert_eq!(said, REFUSED);
        assert!(
            device.transport().is_exhausted(),
            "nothing followed the refusal"
        );
    }

    #[test]
    fn another_status_in_the_status_walk_is_described_without_the_recovery() {
        let geometry = script(include_str!(
            "../../drawbar-usb/tests/scripts/device/geometry.script"
        ));
        let partitions = refused_at(geometry[..2].to_vec(), 1, 0x3);
        let mut device = Device::new(drawbar_usb::transport::ReplayTransport::new(partitions));

        let said = inventory(&mut device).expect_err("the walk was refused");
        assert_eq!(said, described(drawbar_usb::Error::DeviceStatus(0x3)));
        assert!(!said.contains("recover"), "{said}");
    }

    #[test]
    fn replacement_refuses_unusable_geometry_before_deleting() {
        use drawbar_usb::transport::{ReplayTransport, Script, Step};
        use drawbar_usb::wire::{cmd, Message, Partition, Service};

        let script = Script::parse(include_str!(
            "../../drawbar-usb/tests/scripts/device/geometry.script"
        ))
        .unwrap();
        for class in [ObjectClass::Program, ObjectClass::Unknown(9)] {
            let mut steps = script.steps();
            for step in &mut steps {
                let Step::In(frame) = step else {
                    continue;
                };
                let mut reply = Message::decode_response(frame).unwrap();
                if reply.service != Service::Program || reply.command != cmd::PARTITIONS + 1 {
                    continue;
                }
                let partitions = Partition::decode_all(&reply).unwrap();
                reply.args = vec![0, 0, 0, 0, partitions.len() as u8];
                for mut partition in partitions {
                    if partition.name == "Program" {
                        partition.fields[..4].fill(0);
                    }
                    reply
                        .args
                        .extend_from_slice(&(partition.name.len() as u32).to_be_bytes());
                    reply.args.extend_from_slice(partition.name.as_bytes());
                    reply.args.extend_from_slice(&partition.fields);
                }
                *frame = reply.encode();
            }
            let mut device = Device::new(ReplayTransport::new(steps));
            drawbar_usb::block_on(async {
                device
                    .geometry()
                    .await
                    .expect("the tables themselves are readable");
                let mut deleted = false;
                let error = delete_for_replacement(
                    &mut device,
                    class,
                    Location { bank: 0, slot: 0 },
                    &mut deleted,
                )
                .await
                .expect_err("an unusable write allocation must leave the occupant alone");
                assert!(
                    matches!(
                        error,
                        drawbar_usb::Error::InvalidArgument(_) | drawbar_usb::Error::NoPartition(_)
                    ),
                    "{class:?}: {error}"
                );
                assert!(!deleted, "{class:?}: nothing was deleted");
            });
            assert!(
                device.transport().is_exhausted(),
                "{class:?}: the geometry session must close"
            );
        }
    }

    #[test]
    fn a_move_preflight_names_each_set_list_and_what_it_points_at() {
        let ui = Ui::new(crate::ui::ColorChoice::Never);
        let lines = set_list_rewrite_lines(
            &ui,
            &[
                op::Referrer {
                    at: Location { bank: 0, slot: 42 },
                    name: "Factory Set".into(),
                    version: 1,
                    programs: vec![Location { bank: 0, slot: 6 }],
                },
                op::Referrer {
                    at: Location { bank: 1, slot: 6 },
                    name: "Friday".into(),
                    version: 1,
                    programs: vec![Location { bank: 0, slot: 6 }, Location { bank: 6, slot: 9 }],
                },
            ],
        );
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("2 set lists"), "{}", lines[0]);
        assert!(
            lines[1].contains("setlist 1:43 \"Factory Set\""),
            "{}",
            lines[1]
        );
        assert!(lines[1].contains("points at 1:7"), "{}", lines[1]);
        assert!(lines[2].contains("points at 1:7, 7:10"), "{}", lines[2]);
        assert!(!lines.iter().any(|l| l.contains("VERSION 0")));
    }

    #[test]
    fn a_version_zero_set_list_says_the_rewrite_cannot_be_undone() {
        let ui = Ui::new(crate::ui::ColorChoice::Never);
        let lines = set_list_rewrite_lines(
            &ui,
            &[op::Referrer {
                at: Location { bank: 0, slot: 42 },
                name: "Factory Set".into(),
                version: 0,
                programs: vec![Location { bank: 0, slot: 6 }],
            }],
        );
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("1 set list "), "{}", lines[0]);
        assert!(
            lines[1].contains("setlist 1:43 \"Factory Set\""),
            "{}",
            lines[1]
        );
        assert!(lines[2].contains("VERSION 0"), "{}", lines[2]);
        assert!(
            lines[2].contains("migrates it to version 1"),
            "{}",
            lines[2]
        );
        assert!(
            lines[3].contains("does not migrate the set list back"),
            "{}",
            lines[3]
        );
    }

    #[test]
    fn no_referrer_is_stated_rather_than_left_silent() {
        let ui = Ui::new(crate::ui::ColorChoice::Never);
        assert_eq!(
            set_list_rewrite_lines(&ui, &[]),
            vec!["no set list references either slot".to_string()]
        );
    }

    #[test]
    fn a_failed_write_says_what_it_left_in_the_slot() {
        let at = Location { bank: 0, slot: 1 };
        assert_eq!(
            aftermath(ObjectClass::Program, at),
            "bank 1 slot 2 is empty"
        );
        assert_eq!(
            aftermath(ObjectClass::Live, at),
            "bank 1 slot 2 may hold a partly written body"
        );
        assert_eq!(
            aftermath(ObjectClass::Settings, at),
            "bank 1 slot 2 may hold a partly written body"
        );
    }

    /// ⚠️ A file of the right kind whose tag belongs to another family is refused: the
    /// instrument would take the write and store something it cannot play. Both models are
    /// named, because the user decides which of the two is wrong.
    #[test]
    fn a_write_of_another_familys_file_is_refused_and_names_both() {
        let refused = admit(Some("Nord Electro 5D"), ObjectClass::Program, "ns4p", None);
        let Admit::Refuse(why) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            why,
            "this is a Stage 4 program file and the instrument is a Nord Electro 5D"
        );
    }

    /// ⚠️ Anything short of another family's tag warns and writes. An unmeasured
    /// combination is not a wrong one, and refusing it would block the measurement.
    #[test]
    fn only_a_measured_write_is_silent_and_the_rest_warns() {
        let warning = |product, class, tag, sample| match admit(product, class, tag, sample) {
            Admit::Warn(why) => why,
            other => panic!("{other:?}"),
        };

        assert_eq!(
            admit(Some("Nord Electro 5D"), ObjectClass::Program, "ne5p", None),
            Admit::Takes,
            "a row written and read back says nothing"
        );
        assert_eq!(
            admit(
                Some("Nord Electro 5D"),
                ObjectClass::Sample,
                "nsmp",
                Some(Layout::V2)
            ),
            Admit::Takes,
            "a row written and read back says nothing"
        );

        let untried = warning(Some("Nord Stage 2 EX"), ObjectClass::Program, "ns2p", None);
        assert!(untried.contains("untried"), "{untried}");

        let unwritten = warning(
            Some("Nord Stage 4 88"),
            ObjectClass::Sample,
            "nsmp",
            Some(Layout::V4),
        );
        assert!(unwritten.contains("untried"), "{unwritten}");

        let e7 = Some("Nord Electro 7");
        for (class, tag) in [
            (ObjectClass::Program, "ne7p"),
            (ObjectClass::Settings, "ne7t"),
            (ObjectClass::Piano, "npno"),
        ] {
            assert_eq!(admit(e7, class, tag, None), Admit::Takes, "{tag}");
        }
        for (class, tag, sample) in [
            (ObjectClass::Live, "ne7l", None),
            (ObjectClass::Sample, "nsmp", Some(Layout::V4)),
        ] {
            let why = warning(e7, class, tag, sample);
            assert!(why.contains("untried"), "{why}");
        }

        let unnamed = warning(Some("Nord Modular G2"), ObjectClass::Program, "ne5p", None);
        assert!(unnamed.contains("not in the acceptance table"), "{unnamed}");

        let unread = warning(Some("Nord Electro 5D"), ObjectClass::Program, "zzzz", None);
        assert!(unread.contains("takes zzzz files"), "{unread}");

        let silent = warning(None, ObjectClass::Program, "ne5p", None);
        assert!(silent.contains("no product string"), "{silent}");
    }

    #[test]
    fn a_file_of_a_kind_the_class_does_not_store_is_refused_and_both_are_named() {
        use ObjectClass::{Live, Piano, Program, Sample, SetList, Settings};
        for (class, tag, said) in [
            (
                Program,
                "npno",
                "a piano file, and this command takes a program file",
            ),
            (
                SetList,
                "nsmp",
                "a sample file, and this command takes a set list file",
            ),
            (
                Sample,
                "npno",
                "a piano file, and this command takes a sample file",
            ),
            (
                Piano,
                "ne5p",
                "an Electro 5 program file, and this command takes a piano file",
            ),
            (
                Program,
                "ne5l",
                "an Electro 5 live slot file, and this command takes a program file",
            ),
            (
                Program,
                "ne5t",
                "an Electro 5 set list file, and this command takes a program file",
            ),
            (
                Program,
                "ne5s",
                "an Electro 5 settings file, and this command takes a program file",
            ),
            (
                Live,
                "ne5p",
                "an Electro 5 program file, and this command takes a live slot file",
            ),
            (
                Settings,
                "ns4o",
                "a Stage 4 organ preset file, and this command takes a settings file",
            ),
            (
                Program,
                "npip",
                "a C2 file (npip), and this command takes a program file",
            ),
        ] {
            for product in [Some("Nord Electro 5"), Some("Nord Modular G2"), None] {
                assert_eq!(
                    admit(product, class, tag, None),
                    Admit::Refuse(format!("this is {said}")),
                    "{tag} on {product:?}"
                );
            }
        }
    }

    #[test]
    fn a_kind_is_not_refused_where_nothing_places_the_tag_or_the_partition() {
        assert_eq!(wrong_kind(ObjectClass::Program, "zzzz"), None);
        assert_eq!(wrong_kind(ObjectClass::Unknown(9), "npno"), None);
        assert_eq!(wrong_kind(ObjectClass::Program, "ns4p"), None);
    }

    #[test]
    fn a_put_refuses_another_kind_of_file_as_it_opens_it() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../drawbar-format/tests/fixtures/demo/drawbar-tine.npno");
        assert!(open_put(&path, ObjectClass::Piano).is_ok());
        let refused = open_put(&path, ObjectClass::Program).err();
        assert_eq!(
            refused.expect("a piano is not a program"),
            format!(
                "{}: this is a piano file, and this command takes a program file",
                path.display()
            )
        );
    }

    #[test]
    fn a_sample_of_a_generation_the_instrument_does_not_play_is_refused() {
        let refusal =
            |product, sample| match admit(Some(product), ObjectClass::Sample, "nsmp", Some(sample))
            {
                Admit::Refuse(why) => why,
                other => panic!("{sample:?} on a {product}: {other:?}"),
            };

        let older = refusal("Nord Electro 7", Layout::V2);
        assert!(older.contains("v2 sample"), "{older}");
        assert!(
            older.contains("Nord Electro 7 plays v4 (.nsmp4)"),
            "{older}"
        );

        let between = refusal("Nord Stage 4 88", Layout::V3);
        assert!(between.contains("plays v4"), "{between}");

        let newer = refusal("Nord Electro 5D", Layout::V4);
        assert!(newer.contains("plays v2 (.nsmp)"), "{newer}");
    }

    /// The fixtures are files this project's tools built.
    #[test]
    fn a_files_tag_and_a_samples_generation_are_read_from_its_header() {
        let read = |mut file: &[u8]| head(&mut file).unwrap();
        let held = |tag: &str, layout| Some((tag.to_string(), layout));
        let v2 = include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp");
        let v3 = include_bytes!("../../drawbar-format/tests/fixtures/nsmp/tone.nsmp3");
        let v4 = include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp4");
        let piano = include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-tine.npno");
        let mut type_0 = b"CBIN".to_vec();
        type_0.extend(0u32.to_le_bytes());
        type_0.extend(b"nsmp");
        type_0.extend([0; 8]);
        type_0.extend(200u32.to_le_bytes());
        let mut past = v4.to_vec();
        past[0x14..0x18].copy_from_slice(&nsmp::codec::V5_FROM_VERSION.to_le_bytes());

        assert_eq!(read(v2), held("nsmp", Some(Layout::V2)));
        assert_eq!(read(v3), held("nsmp", Some(Layout::V3)));
        assert_eq!(read(v4), held("nsmp", Some(Layout::V4)));
        assert_eq!(read(&type_0), held("nsmp", Some(Layout::V2)), "type 0");
        assert_eq!(read(piano), held("npno", None), "not a sample");
        assert_eq!(read(&past), held("nsmp", None), "no generation claims it");
        assert_eq!(read(&v4[..0x2b]), held("nsmp", None), "a header cut short");
        assert_eq!(read(&v4[..12]), held("nsmp", None), "a tag alone");
        assert_eq!(read(&v4[..11]), None, "too short for a tag");
        assert_eq!(read(&[]), None, "no bytes");
    }

    #[test]
    fn a_sample_is_refused_by_generation_in_a_class_the_table_does_not_name() {
        let answer = admit(
            Some("Nord Electro 7"),
            ObjectClass::Unknown(9),
            "nsmp",
            Some(Layout::V2),
        );
        assert!(matches!(answer, Admit::Refuse(_)), "{answer:?}");
    }

    /// ⚠️ The Grand and the Grand 2 play different generations under one product name, so
    /// neither is refused a sample.
    #[test]
    fn a_sample_is_not_refused_where_the_model_names_no_one_generation() {
        for sample in Layout::ALL {
            let answer = admit(
                Some("Nord Grand"),
                ObjectClass::Sample,
                "nsmp",
                Some(sample),
            );
            assert!(matches!(answer, Admit::Warn(_)), "{sample:?}: {answer:?}");
        }
    }

    /// The classes an instrument stores, each at the position of its own partition.
    #[cfg(unix)]
    fn every_class() -> Vec<(ObjectClass, u32)> {
        let classes = [
            ObjectClass::Settings,
            ObjectClass::SynthPreset,
            ObjectClass::Piano,
            ObjectClass::OrganPreset,
            ObjectClass::Live,
            ObjectClass::Sample,
            ObjectClass::PianoPreset,
            ObjectClass::SetList,
            ObjectClass::Program,
        ];
        let mut partitions: Vec<drawbar_usb::wire::Partition> = (0..)
            .zip(classes)
            .map(|(index, class)| drawbar_usb::wire::Partition {
                index,
                name: class.partition_name().expect("a named class").to_string(),
                native: false,
                fields: Vec::new(),
            })
            .collect();
        partitions.push(drawbar_usb::wire::Partition {
            index: 9,
            name: "Pedal noise".into(),
            native: false,
            fields: Vec::new(),
        });
        let table = drawbar_usb::wire::Classes::of(&partitions);
        classes
            .into_iter()
            .chain([ObjectClass::Unknown(9)])
            .map(|class| (class, table.index(class).expect("a partition holds it")))
            .collect()
    }

    /// What a shell makes of the printed command: the class, the rescue folder, the name,
    /// the file and the slot.
    #[cfg(unix)]
    fn run_back(err: &str) -> (ObjectClass, PathBuf, String, PathBuf, Location) {
        use crate::{Cli, Command, PianoAction, ProgramAction, SampleAction, SetlistAction};
        use clap::Parser;

        let (_, command) = err.rsplit_once("\n  ").expect("a command on its own line");
        let cli = Cli::try_parse_from(crate::shell::read_back(command))
            .unwrap_or_else(|e| panic!("{command}: {e}"));
        let (class, action) = match cli.command {
            Command::Program {
                action: ProgramAction::Slot(action),
            } => (ObjectClass::Program, action),
            Command::Setlist {
                action: SetlistAction::Slot(action),
            } => (ObjectClass::SetList, action),
            Command::Sample {
                action: SampleAction::Slot(action),
            } => (ObjectClass::Sample, action),
            Command::Piano {
                action: PianoAction::Slot(action),
            } => (ObjectClass::Piano, action),
            Command::Raw { class, action } => (ObjectClass::Unknown(class), action),
            _ => panic!("no slot command: {command}"),
        };
        let crate::SlotAction::Put {
            file,
            at,
            original_name,
            yes,
        } = action
        else {
            panic!("not a put: {command}");
        };
        assert!(!yes, "the command still asks");
        (
            class,
            cli.rescue_dir.expect("a rescue folder"),
            original_name.expect("a name"),
            file,
            crate::slot::parse(&at).expect("a slot"),
        )
    }

    #[cfg(unix)]
    #[test]
    fn the_printed_restore_command_reaches_the_slot_of_every_class() {
        let at = Location::from_user(7, 10);
        for (class, index) in every_class() {
            let backup = Backup("/rescues/drawbar-rescued-7-10.bin".into());
            let occupant = Occupant {
                class,
                partition: Some(index),
                at,
                name: "Grand",
            };
            let (reached, dir, name, file, slot) =
                run_back(&spill(&backup, &occupant, "lost".into()));
            let noun = matches!(
                class,
                ObjectClass::Piano
                    | ObjectClass::Program
                    | ObjectClass::Sample
                    | ObjectClass::SetList
            );
            assert_eq!(
                reached,
                if noun {
                    class
                } else {
                    ObjectClass::Unknown(index)
                }
            );
            assert_eq!((dir, name.as_str()), (PathBuf::from("/rescues"), "Grand"));
            assert_eq!((file, slot), (backup.0, at), "{class:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_printed_restore_command_keeps_the_folder_and_the_name_through_a_shell() {
        let names = [
            "",
            "-rf",
            "Bass (2.0)",
            "A/B",
            r"back\slash",
            "it's $HOME `id`",
        ];
        let dirs = [
            "/a b",
            r"/a\b",
            "/it's",
            "/$HOME/`id`",
            "/-rescue",
            "/",
            "/Übung",
        ];
        for (dir, name) in dirs.iter().flat_map(|dir| names.map(|name| (dir, name))) {
            let backup = Backup(Path::new(dir).join("drawbar-rescued-1-1 (A, B & C).npno"));
            let occupant = Occupant {
                class: ObjectClass::OrganPreset,
                partition: Some(3),
                at: Location::from_user(1, 1),
                name,
            };
            let (_, kept, named, file, _) = run_back(&spill(&backup, &occupant, "lost".into()));
            assert_eq!(kept, Path::new(dir));
            assert_eq!(named, name);
            assert_eq!(file, backup.0);
        }
    }

    /// The printed command's file and name, as `put` judges them.
    #[test]
    fn a_rescue_vouches_for_the_name_its_object_had_in_its_slot() {
        let at = Location::from_user(7, 10);
        for name in ["Grand", "Bass 2.0", "Bass (2.0)", "A/B", "!!!", ""] {
            let info = ProgramInfo {
                location: at,
                body_len: 0,
                format: "ne5p".into(),
                version: 4,
                crc32: None,
                modified: None,
                aux: 0,
                name: name.into(),
            };
            let file = envelope::rescue_name_for(&info);
            assert!(
                rescues(&Path::new("/rescues").join(&file), at, name),
                "{file}"
            );
            let elsewhere = Location::from_user(7, 11);
            assert!(!rescues(Path::new(&file), elsewhere, name), "{file}");
        }
        for (file, name) in [
            ("valid.ne5p", "!!!"),
            ("drawbar-rescued-7-10 (Grand).ne5p", "!!!"),
            ("drawbar-rescued-7-10 (Grand).ne5p", "A/B"),
            ("drawbar-rescued-7-10.ne5p", "!!!"),
        ] {
            assert!(!rescues(Path::new(file), at, name), "{file} {name}");
        }
    }

    #[test]
    fn a_name_no_command_can_hold_is_said_instead() {
        let backup = Backup("/rescues/drawbar-rescued-1-1.npno".into());
        let occupant = Occupant {
            class: ObjectClass::Piano,
            partition: Some(0),
            at: Location::from_user(1, 1),
            name: "Gr\u{1b}and",
        };
        let said = spill(&backup, &occupant, "lost".into());
        assert!(said.contains(r#"named "Gr\u{1b}and""#), "{said}");
        assert!(!said.contains('\n'), "{said}");
    }

    /// The write path driven by the recorded `drawbar-cli program put`, with one step made to
    /// fail.
    ///
    /// Between the backup read and the write, the slot is empty and this process holds
    /// the only copy of its contents, so what `send` does with that copy decides whether
    /// a failed write loses the program.
    mod losing_the_occupant {
        use super::*;
        use drawbar_usb::transport::{ReplayTransport, Script, Step};
        use drawbar_usb::wire::Message;

        const PUT: &str =
            include_str!("../../drawbar-usb/tests/scripts/program/put_7-10_overwrite.script");
        const FILE: &[u8] =
            include_bytes!("../../drawbar-usb/tests/scripts/program/prog_8-14.ne5p");
        const GEOMETRY: &str =
            include_str!("../../drawbar-usb/tests/scripts/device/geometry.script");
        pub(super) const AT: Location = Location { bank: 6, slot: 9 };
        const NAME: &str = "prog-8-14";
        /// The rescue of the recorded occupant, which is also called `prog-8-14`.
        pub(super) const RESCUE: &str = "drawbar-rescued-7-10 (prog-8-14).ne5p";
        pub(super) const STAMP: u32 = 0x6a89_f433;

        /// The recorded transactions a put runs through: geometry, check-address, info,
        /// read, delete, write.
        ///
        /// ⚠️ The geometry read is spliced in from its own recording. The put was
        /// captured against a build that already held the partition table, so the
        /// capture has no frames for the transaction that places every session.
        pub(super) fn recorded() -> Vec<Vec<Step>> {
            let steps = |text| {
                Script::parse(text)
                    .expect("a recorded exchange parses")
                    .sections
                    .into_iter()
                    .map(|section| section.steps)
                    .filter(|steps: &Vec<Step>| !steps.is_empty())
                    .collect::<Vec<_>>()
            };
            let mut out = steps(PUT);
            out.splice(0..0, steps(GEOMETRY));
            out
        }

        /// The write transaction with its `BEGIN_WRITE` answered by `status`, and the
        /// data frames it would have carried dropped: a refusal leaves the session in
        /// step, so the client closes it and sends nothing else.
        fn refused_write(steps: &[Step], status: u32) -> Vec<Step> {
            let mut refusal = Message::decode_response(reply(&steps[6])).expect("the reply");
            refusal.args[..4].copy_from_slice(&status.to_be_bytes());
            let mut out = steps[..6].to_vec();
            out.push(Step::In(refusal.encode()));
            out.extend_from_slice(&steps[12..]);
            out
        }

        fn reply(step: &Step) -> &[u8] {
            match step {
                Step::In(frame) => frame,
                other => panic!("expected a device frame, found {other:?}"),
            }
        }

        fn send_over(steps: Vec<Step>, spill_into: &Path) -> Result<(), String> {
            let mut device = Device::new(ReplayTransport::new(steps));
            send_with(
                &Ui::piped(),
                &mut device,
                spill_into,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
            )
        }

        /// The recorded occupant is there to be deleted, and a refusal that came any
        /// later would have sent the frames that lead to it.
        #[test]
        fn a_put_of_another_kind_sends_nothing_to_an_occupied_slot() {
            let dir = crate::edit::tests::scratch("send-another-kind");
            let piano: &[u8] =
                include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-tine.npno");
            let sample: &[u8] =
                include_bytes!("../../drawbar-format/tests/fixtures/demo/drawbar-pad.nsmp");
            let recorded = recorded();
            let delete = recorded[4][5].frame().expect("the DELETE").to_vec();
            for mut file in [piano, sample] {
                let mut device = Device::new(ReplayTransport::new(recorded.concat()));
                let refused = send_with(
                    &Ui::piped(),
                    &mut device,
                    &dir,
                    &mut file,
                    AT,
                    ObjectClass::Program,
                    true,
                    "tone",
                    SlotName::Fitted(NAME),
                    Some(STAMP),
                );
                let sent = device.transport().sent();
                assert!(!sent.contains(&delete), "the occupant was deleted");
                assert!(sent.is_empty(), "{} frames were sent", sent.len());
                let why = refused.expect_err("another kind of file is refused");
                assert!(why.contains("takes a program file"), "{why}");
            }
            assert_eq!(rescued(&dir), Vec::<String>::new());
        }

        pub(super) fn rescued(dir: &Path) -> Vec<String> {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        }

        /// A refused write puts the occupant back, and the refusal reaches the user as
        /// what the status means, not as its number.
        #[test]
        fn a_refused_write_restores_the_occupant() {
            let dir = crate::edit::tests::scratch("send-restored");
            let put = recorded();
            let mut steps: Vec<Step> = put[..5].concat();
            steps.extend(refused_write(&put[5], 4));
            steps.extend(put[5].clone());

            let err = send_over(steps, &dir).unwrap_err();
            assert!(err.contains("is occupied"), "{err}");
            assert!(err.contains("was restored, and is unchanged"), "{err}");
            assert_eq!(rescued(&dir), Vec::<String>::new());
        }

        /// Nothing is left holding the program once the restore is refused too, so it
        /// has to reach the disk before the process exits.
        #[test]
        fn a_refused_restore_leaves_the_occupant_on_disk() {
            let dir = crate::edit::tests::scratch("send-rescued");
            let put = recorded();
            let refused = refused_write(&put[5], 4);
            let mut steps: Vec<Step> = put[..5].concat();
            steps.extend(refused.clone());
            steps.extend(refused);

            let err = send_over(steps, &dir).unwrap_err();
            assert!(err.contains("restoring failed as well"), "{err}");
            assert!(err.contains("were saved to"), "{err}");
            assert_eq!(rescued(&dir), [RESCUE]);
            let (_, command) = err.split_once('\n').expect("a command on its own line");
            let backup = Backup(std::path::absolute(dir.join(RESCUE)).unwrap());
            let occupant = Occupant {
                class: ObjectClass::Program,
                partition: None,
                at: AT,
                name: NAME,
            };
            assert_eq!(
                Some(command.trim()),
                occupant.restore_command(&backup).as_deref()
            );
            // `put` reads it this way before touching the instrument.
            let saved = std::fs::read(dir.join(RESCUE)).unwrap();
            assert!(drawbar_usb::envelope::unwrap(&saved).is_ok());
        }

        /// The refusal comes before the occupant is read, let alone deleted.
        #[test]
        fn a_folder_no_command_can_name_leaves_the_occupant_alone() {
            let dir = crate::edit::tests::scratch("send-unprintable");
            let steps: Vec<Step> = recorded()[..3].concat();
            let err = send_over(steps, &dir.join("a\nb")).unwrap_err();
            assert!(err.contains("was left alone"), "{err}");
            assert!(err.contains("--rescue-dir"), "{err}");
        }

        /// ⚠️ A delete step that fails after the `DELETE` landed leaves the slot empty,
        /// just as a failed write does, so the backup must be spilled here too. The
        /// restore path is never reached, because no write was attempted.
        #[test]
        fn a_delete_that_fails_after_it_landed_spills_the_occupant() {
            let dir = crate::edit::tests::scratch("send-delete-fails");
            let put = recorded();
            // Through the DELETE's own reply, and nothing for the close to read.
            let mut steps: Vec<Step> = put[..4].concat();
            steps.extend_from_slice(&put[4][..7]);

            let err = send_over(steps, &dir).unwrap_err();
            assert!(err.contains("slot 10 was deleted"), "{err}");
            assert!(err.contains("were saved to"), "{err}");
            assert_eq!(rescued(&dir), [RESCUE]);
        }

        /// A status that refuses the session's close, or its goodbye, says nothing of the
        /// `DELETE` before it, which landed.
        #[test]
        fn a_close_refused_after_the_delete_landed_spills_the_occupant() {
            let put = recorded();
            let closing: Vec<usize> = (7..put[4].len())
                .filter(|at| matches!(put[4][*at], Step::In(_)))
                .collect();
            assert_eq!(closing.len(), 2, "the close's reply and the goodbye's");
            for at in closing {
                let dir = crate::edit::tests::scratch(&format!("send-close-refused-{at}"));
                let mut delete = put[4].clone();
                let mut refusal = Message::decode_response(reply(&delete[at])).expect("the reply");
                refusal.args = 5u32.to_be_bytes().to_vec();
                delete[at] = Step::In(refusal.encode());
                let mut steps: Vec<Step> = put[..4].concat();
                steps.extend(delete);

                let err = send_over(steps, &dir).unwrap_err();
                assert_eq!(rescued(&dir), [RESCUE], "{err}");
                assert!(err.contains("slot 10 was deleted"), "{err}");
                assert!(err.contains("were saved to"), "{err}");
            }
        }

        /// The replay, recording what `dir` holds the first time `watch` is sent, or
        /// removing `dir` then where it `pulls`.
        struct Watched {
            replay: ReplayTransport,
            watch: Vec<u8>,
            dir: PathBuf,
            pulls: bool,
            seen: Option<Vec<(String, Vec<u8>)>>,
        }

        impl Transport for Watched {
            async fn write(&mut self, buf: &[u8]) -> drawbar_usb::Result<()> {
                if self.pulls && buf == self.watch {
                    self.pulls = false;
                    std::fs::remove_dir_all(&self.dir).unwrap();
                } else if self.seen.is_none() && buf == self.watch {
                    let mut seen: Vec<_> = rescued(&self.dir)
                        .into_iter()
                        .map(|name| {
                            let bytes = std::fs::read(self.dir.join(&name)).unwrap();
                            (name, bytes)
                        })
                        .collect();
                    seen.sort();
                    self.seen = Some(seen);
                }
                self.replay.write(buf).await
            }

            async fn read(&mut self, max: usize) -> drawbar_usb::Result<Vec<u8>> {
                self.replay.read(max).await
            }
        }

        impl Recorded for Watched {
            fn mark_intent(&mut self, _intent: &str) {}

            fn mark_expect(&mut self, _e: &drawbar_usb::Error) {}

            fn finish_recording(&mut self) -> drawbar_usb::Result<()> {
                Ok(())
            }

            fn product(&self) -> Option<&str> {
                None
            }
        }

        /// ⚠️ From the `DELETE` until the write lands, the slot is empty. A process that
        /// dies there runs no restore and no spill, so the occupant must already be a
        /// whole file on disk when the `DELETE` is sent, and gone once the write lands.
        #[test]
        fn the_occupant_is_on_disk_before_the_delete_is_sent() {
            let dir = crate::edit::tests::scratch("send-on-disk");
            let put = recorded();
            let delete = put[4][5].frame().expect("the DELETE").to_vec();
            let mut device = Device::new(Watched {
                replay: ReplayTransport::new(put.concat()),
                watch: delete,
                dir: dir.clone(),
                pulls: false,
                seen: None,
            });
            send_with(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
            )
            .unwrap();

            let seen = device
                .transport()
                .seen
                .clone()
                .expect("the DELETE was sent");
            let names: Vec<_> = seen.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(names, [RESCUE]);
            let (_, kept) = &seen[0];
            assert!(drawbar_usb::envelope::unwrap(kept).is_ok(), "a whole file");
            assert_eq!(rescued(&dir), Vec::<String>::new(), "let go once written");
        }

        /// A process that dies while the occupant is read back leaves a file that is not
        /// whole, and the slot as it was. That file must not look like a rescue.
        #[test]
        fn the_occupant_is_read_under_a_partial_name() {
            let dir = crate::edit::tests::scratch("send-partial");
            let put = recorded();
            let begin_read = put[3][7].frame().expect("the BEGIN_READ").to_vec();
            let mut device = Device::new(Watched {
                replay: ReplayTransport::new(put.concat()),
                watch: begin_read,
                dir: dir.clone(),
                pulls: false,
                seen: None,
            });
            send_with(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
            )
            .unwrap();

            let seen = device
                .transport()
                .seen
                .clone()
                .expect("the BEGIN_READ was sent");
            let names: Vec<_> = seen.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(names, [format!("{RESCUE}{}", envelope::PARTIAL)]);
            assert!(!envelope::is_rescue(names[0]));
        }

        /// A rescue folder removed while the occupant is read leaves nowhere to keep the
        /// copy, so the put stops before the `DELETE` and says the copy could not be kept.
        #[cfg(unix)]
        #[test]
        fn a_rescue_folder_gone_before_the_copy_is_kept_stops_the_put_before_the_delete() {
            let dir = crate::edit::tests::scratch("send-folder-gone");
            let put = recorded();
            let begin_read = put[3][7].frame().expect("the BEGIN_READ").to_vec();
            let delete = put[4][5].frame().expect("the DELETE").to_vec();
            let mut device = Device::new(Watched {
                replay: ReplayTransport::new(put.concat()),
                watch: begin_read,
                dir: dir.clone(),
                pulls: true,
                seen: None,
            });
            let err = send_with(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
            )
            .unwrap_err();

            assert!(
                err.starts_with(&format!(
                    "could not keep a rescue copy of {} in {} (",
                    shown(AT),
                    dir.display()
                )),
                "{err}"
            );
            assert!(err.contains("left alone"), "{err}");
            let sent = device.transport().replay.sent();
            assert!(!sent.contains(&delete), "the DELETE was never sent");
        }

        /// A put that has nowhere to keep the occupant touches nothing, and says how to give
        /// it somewhere.
        #[cfg(unix)]
        #[test]
        fn a_put_with_nowhere_to_keep_the_occupant_names_the_remedy() {
            use std::os::unix::fs::PermissionsExt;

            let dir = crate::edit::tests::scratch("send-unwritable");
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            if std::fs::write(dir.join("probe"), b"").is_ok() {
                // Permissions do not bind this user.
                return;
            }
            let put = recorded();
            let delete = put[4][5].frame().expect("the DELETE").to_vec();
            let mut device = Device::new(ReplayTransport::new(put.concat()));
            let err = send_with(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
            )
            .unwrap_err();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

            assert!(
                err.starts_with(&format!(
                    "could not keep a rescue copy of {} in {} (",
                    shown(AT),
                    dir.display()
                )),
                "{err}"
            );
            assert!(err.contains("left alone"), "{err}");
            assert!(err.contains("pass --rescue-dir"), "{err}");
            assert!(!device.transport().sent().contains(&delete));
        }

        /// A rescue folder that is not there is named as such, so a mistyped
        /// `--rescue-dir` is not taken for a folder that cannot be written.
        #[test]
        fn a_rescue_folder_that_does_not_exist_is_named() {
            let dir = crate::edit::tests::scratch("send-no-folder").join("missing");
            let mut device = Device::new(ReplayTransport::new(recorded().concat()));
            let err = send_with(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
            )
            .unwrap_err();
            assert_eq!(
                err,
                format!(
                    "could not keep a rescue copy of {} in {} (the folder does not exist), \
                     so it was left alone; run from a folder you can write to, or pass \
                     --rescue-dir",
                    shown(AT),
                    dir.display()
                )
            );
        }

        /// A folder that makes no hard link could not keep the rescue once read, so it is
        /// refused before the read begins, and nothing is left in it.
        #[test]
        fn a_rescue_folder_without_hard_links_is_refused_before_the_read() {
            let dir = crate::edit::tests::scratch("send-no-links");
            let put = recorded();
            let begin_read = put[3][7].frame().expect("the BEGIN_READ").to_vec();
            let mut device = Device::new(ReplayTransport::new(put.concat()));
            let err = send_linking(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
                |_, _| {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::Unsupported,
                        "Operation not supported",
                    ))
                },
            )
            .unwrap_err();
            assert_eq!(
                err,
                format!(
                    "could not keep a rescue copy of {} in {} ({}: Operation not supported), \
                     so it was left alone; run from a folder that takes hard links, or pass \
                     --rescue-dir",
                    shown(AT),
                    dir.display(),
                    dir.join(format!("{RESCUE}.link{}", envelope::PARTIAL))
                        .display(),
                )
            );
            assert!(!device.transport().sent().contains(&begin_read));
            assert_eq!(rescued(&dir), Vec::<String>::new());
        }

        /// A folder whose probe links but whose rescue does not keeps no copy: the put
        /// stops before the `DELETE`, and nothing is left in the folder.
        #[test]
        fn a_rescue_that_cannot_be_linked_after_the_probe_stops_the_put_before_the_delete() {
            let dir = crate::edit::tests::scratch("send-unlinked");
            let put = recorded();
            let begin_read = put[3][7].frame().expect("the BEGIN_READ").to_vec();
            let delete = put[4][5].frame().expect("the DELETE").to_vec();
            let mut device = Device::new(ReplayTransport::new(put.concat()));
            let probe = format!(".link{}", envelope::PARTIAL);
            let err = send_linking(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
                |from, to| match to.to_string_lossy().ends_with(&probe) {
                    true => std::fs::hard_link(from, to),
                    false => Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "Permission denied",
                    )),
                },
            )
            .unwrap_err();
            assert!(
                err.starts_with(&format!(
                    "could not keep a rescue copy of {} in {} (",
                    shown(AT),
                    dir.display()
                )),
                "{err}"
            );
            let sent = device.transport().sent();
            assert!(sent.contains(&begin_read), "the probe let the read begin");
            assert!(!sent.contains(&delete), "the DELETE was never sent");
            assert_eq!(rescued(&dir), Vec::<String>::new());
        }

        /// A rescue folder that is a file fails as a rescue copy that could not be
        /// kept: the slot's read never started.
        #[test]
        fn a_rescue_folder_that_is_a_file_keeps_no_copy_and_touches_nothing() {
            let dir = crate::edit::tests::scratch("send-file-folder").join("a-file");
            std::fs::write(&dir, b"").unwrap();
            let put = recorded();
            let delete = put[4][5].frame().expect("the DELETE").to_vec();
            let mut device = Device::new(ReplayTransport::new(put.concat()));
            let err = send_with(
                &Ui::piped(),
                &mut device,
                &dir,
                &mut { FILE },
                AT,
                ObjectClass::Program,
                true,
                "prog_8-14.ne5p",
                SlotName::Fitted(NAME),
                Some(STAMP),
            )
            .unwrap_err();
            assert!(
                err.starts_with(&format!(
                    "could not keep a rescue copy of {} in {} (",
                    shown(AT),
                    dir.display()
                )),
                "{err}"
            );
            assert!(!device.transport().sent().contains(&delete));
        }

        /// `--rescue-dir` wins over `DRAWBAR_RESCUE_DIR`, which wins over the working
        /// directory; an empty one names nothing.
        #[test]
        fn the_rescue_folder_is_the_flag_then_the_environment_then_the_working_directory() {
            let flag = Some(PathBuf::from("/flag"));
            let env = Some(std::ffi::OsString::from("/env"));
            assert_eq!(rescue_dir_of(flag, env.clone()), PathBuf::from("/flag"));
            assert_eq!(rescue_dir_of(None, env.clone()), PathBuf::from("/env"));
            assert_eq!(rescue_dir_of(Some("".into()), env), PathBuf::from("/env"));
            let cwd = std::env::current_dir().unwrap();
            assert_eq!(rescue_dir_of(None, Some("".into())), cwd);
            assert_eq!(rescue_dir_of(None, None), cwd);
        }

        /// A status from the delete step is the instrument declining before the `DELETE`
        /// landed: the occupant is still in the slot, and spilling a copy to disk would
        /// invite the user to put back what never left.
        #[test]
        fn a_refused_delete_leaves_the_occupant_where_it_is() {
            let dir = crate::edit::tests::scratch("send-delete-refused");
            let put = recorded();
            let mut delete = put[4][..7].to_vec();
            let mut refusal = Message::decode_response(reply(&delete[6])).expect("the reply");
            refusal.args[..4].copy_from_slice(&3u32.to_be_bytes());
            delete[6] = Step::In(refusal.encode());
            delete.extend_from_slice(&put[4][7..]);
            let mut steps: Vec<Step> = put[..4].concat();
            steps.extend(delete);

            let err = send_over(steps, &dir).unwrap_err();
            assert!(err.contains("out of range"), "{err}");
            assert!(!err.contains("saved to"), "{err}");
            assert_eq!(rescued(&dir), Vec::<String>::new());
        }
    }

    /// Large objects stream: a put reads its file a transfer chunk at a time, and an
    /// occupant too large to hold is read into a file and put back from it. Each exchange
    /// is the recorded put's, with its occupant and file made large.
    mod streaming {
        use super::losing_the_occupant::{recorded, rescued, AT, STAMP};
        use super::*;
        use drawbar_usb::transport::{ReplayTransport, Step};
        use drawbar_usb::wire::{cmd, ui, Message, Service};

        /// The body bytes one transfer frame carries.
        const CHUNK: usize = 32720;

        /// A body whose every chunk differs, so a chunk at the wrong offset is caught.
        fn body(len: usize) -> Vec<u8> {
            (0..len as u32)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
                .collect()
        }

        fn ask(command: u32, args: Vec<u8>) -> Step {
            Step::Out(Message::program(command, args).encode())
        }

        fn answer(command: u32, status: u32, payload: &[u8]) -> Step {
            let args = [&status.to_be_bytes()[..], payload].concat();
            Step::In(Message::new(Service::Program, cmd::SUBSYSTEM, command + 1, args).encode())
        }

        fn tell(msg: Message) -> Step {
            Step::Out(msg.encode())
        }

        fn words(of: &[u32]) -> Vec<u8> {
            of.iter().flat_map(|w| w.to_be_bytes()).collect()
        }

        fn slot() -> Vec<u8> {
            words(&[AT.bank, AT.slot])
        }

        /// One transaction: the recorded open, `steps`, the recorded close.
        fn session(steps: Vec<Step>) -> Vec<Step> {
            let write = recorded().pop().expect("the recorded write");
            let mut out = write[..4].to_vec();
            out.extend(steps);
            out.extend_from_slice(&write[12..]);
            out
        }

        /// The occupant's `INFO` reply: a program of `len` body bytes with checksum `crc`.
        fn info(len: usize, crc: u32) -> Step {
            info_named("Big", len, crc)
        }

        /// The same, for a program named `name`.
        fn info_named(name: &str, len: usize, crc: u32) -> Step {
            info_of(name, 4, len, crc)
        }

        /// The same, at `version`.
        fn info_of(name: &str, version: u32, len: usize, crc: u32) -> Step {
            let mut p = words(&[AT.bank, AT.slot, len as u32]);
            p.extend_from_slice(b"ne5p");
            p.extend_from_slice(&words(&[version, u32::MAX, u32::MAX, name.len() as u32]));
            p.extend_from_slice(name.as_bytes());
            p.extend_from_slice(&crc.to_be_bytes());
            answer(cmd::INFO, 0, &p)
        }

        /// The read of `body`, as `op::read_into` asks for it.
        fn read(body: &[u8]) -> Vec<Step> {
            let mut steps = vec![
                ask(cmd::INFO, slot()),
                info(body.len(), drawbar_format::crc::crc32(body)),
                tell(ui::label("Uploading...").unwrap()),
                ask(cmd::BEGIN_READ, slot()),
                answer(cmd::BEGIN_READ, 0, &slot()),
            ];
            let mut painted = None;
            for (i, chunk) in body.chunks(CHUNK).enumerate() {
                let asked = words(&[AT.bank, AT.slot, (i * CHUNK) as u32, chunk.len() as u32]);
                steps.push(ask(cmd::READ, asked.clone()));
                steps.push(answer(cmd::READ, 0, &[&asked[..], chunk].concat()));
                let pct = ((i * CHUNK + chunk.len()) * 100 / body.len()) as u16;
                if painted != Some(pct) {
                    steps.push(tell(ui::percent(pct)));
                    painted = Some(pct);
                }
            }
            steps.push(ask(cmd::END_TRANSFER, slot()));
            steps.push(answer(cmd::END_TRANSFER, 0, &slot()));
            steps
        }

        /// The write of `body` named `name`, answered `refused` at `BEGIN_WRITE` when set.
        fn write(body: &[u8], name: &str, refused: Option<u32>) -> Vec<Step> {
            let begin =
                op::begin_write_args(AT, body.len(), b"ne5p", STAMP, u32::MAX, name).unwrap();
            let mut steps = vec![
                tell(ui::label("Downloading...").unwrap()),
                ask(cmd::BEGIN_WRITE, begin),
            ];
            if let Some(status) = refused {
                steps.push(answer(cmd::BEGIN_WRITE, status, &[]));
                return steps;
            }
            steps.push(answer(cmd::BEGIN_WRITE, 0, &slot()));
            let mut painted = None;
            for (i, chunk) in body.chunks(CHUNK).enumerate() {
                let end = i * CHUNK + chunk.len();
                steps.push(ask(
                    cmd::WRITE_DATA,
                    op::write_data_args(AT, i * CHUNK, chunk).unwrap(),
                ));
                if end == body.len() {
                    steps.push(answer(cmd::WRITE_DATA, 0, &slot()));
                }
                let pct = (end * 100 / body.len()) as u16;
                if painted != Some(pct) {
                    steps.push(tell(ui::percent(pct)));
                    painted = Some(pct);
                }
            }
            steps.push(ask(cmd::END_TRANSFER, slot()));
            steps.push(answer(cmd::END_TRANSFER, 0, &slot()));
            steps
        }

        /// The geometry and the address check, then the `INFO` that finds `occupant`, or
        /// finds the slot empty without one.
        fn checked(occupant: Option<&[u8]>) -> Vec<Step> {
            let put = recorded();
            let mut steps = put[..2].concat();
            steps.extend(session(match occupant {
                Some(body) => vec![
                    ask(cmd::INFO, slot()),
                    info(body.len(), drawbar_format::crc::crc32(body)),
                ],
                None => vec![
                    ask(cmd::INFO, slot()),
                    answer(cmd::INFO, usb_op::VACANT, &[]),
                ],
            }));
            steps
        }

        /// The recorded delete.
        fn deleted() -> Vec<Step> {
            recorded()[4].clone()
        }

        /// A file served through the trait, as a disk serves one, recording each read's
        /// length.
        struct Served {
            bytes: Vec<u8>,
            reads: Vec<usize>,
        }

        impl FileSource for Served {
            fn len(&self) -> u64 {
                self.bytes.len() as u64
            }

            async fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
                self.reads.push(buf.len());
                let start = offset as usize;
                let bytes = self
                    .bytes
                    .get(start..start + buf.len())
                    .ok_or(std::io::ErrorKind::UnexpectedEof)?;
                buf.copy_from_slice(bytes);
                Ok(())
            }
        }

        /// A rescue put back under its original name is sent that name unchanged, where
        /// any other name is made one the slot takes.
        #[test]
        fn an_original_name_reaches_the_instrument_unchanged() {
            let dir = crate::edit::tests::scratch("put-original-name");
            let body = body(100);
            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &body).unwrap();
            for (name, sent) in [
                (original("Bass 2-0", false), "Bass 2-0"),
                (original("Bass (2.0)", true), "Bass (2.0)"),
                (original("", true), ""),
                (SlotName::Fitted("Bass (2.0)"), "Bass 2-0"),
            ] {
                let mut steps = checked(None);
                steps.extend(session(write(&body, sent, None)));
                let (done, exhausted) = send_named(steps, &dir, &mut file.as_slice(), name);
                assert_eq!(done, Ok(()), "{sent}");
                assert!(exhausted, "{sent}");
            }
        }

        fn original(name: &str, rescued: bool) -> SlotName<'_> {
            SlotName::Original { name, rescued }
        }

        /// The exchange ends where the slot's occupant is known, so nothing was read back,
        /// deleted or written.
        #[test]
        fn a_name_that_would_hide_a_program_is_refused_before_anything_changes() {
            let dir = crate::edit::tests::scratch("put-hiding-name");
            let body = body(100);
            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &body).unwrap();
            for occupant in [None, Some(&body[..])] {
                for name in ["!!!", "Bass (2.0)", "ABCDEFGHIJKLMNOPQ", "Bass ", ""] {
                    let (done, exhausted) = send_named(
                        checked(occupant),
                        &dir,
                        &mut file.as_slice(),
                        original(name, false),
                    );
                    let err = done.unwrap_err();
                    assert!(err.contains("was left alone"), "{err}");
                    assert!(err.contains(&format!("{name:?}")), "{err}");
                    assert!(exhausted, "{name:?}");
                }
            }
            assert!(rescued(&dir).is_empty());
        }

        #[test]
        fn a_slot_keeps_a_name_it_holds_whatever_is_in_it() {
            let dir = crate::edit::tests::scratch("put-held-name");
            let body = body(100);
            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &body).unwrap();
            let mut steps = recorded()[..2].concat();
            steps.extend(session(vec![
                ask(cmd::INFO, slot()),
                info_named("Bass 2.0", 100, drawbar_format::crc::crc32(&body)),
            ]));
            let (done, _) = send_named(
                steps,
                &dir,
                &mut file.as_slice(),
                original("Bass 2.0", false),
            );
            // The script ends at the read of the occupant, past the check of the name.
            let err = done.unwrap_err();
            assert!(err.contains("could not read"), "{err}");
        }

        #[test]
        fn a_write_to_an_empty_slot_needs_no_rescue_folder() {
            let body = body(100);
            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &body).unwrap();
            for folder in ["", "a\nb"] {
                let mut steps = checked(None);
                steps.extend(session(write(&body, "big", None)));
                let sent = send_over(steps, Path::new(folder), &mut file.as_slice());
                assert_eq!(sent, (Ok(()), true), "{folder:?}");
            }
        }

        fn send_over(
            steps: Vec<Step>,
            spill_into: &Path,
            file: &mut impl FileSource,
        ) -> (Result<(), String>, bool) {
            send_named(steps, spill_into, file, SlotName::Fitted("big"))
        }

        fn send_named(
            steps: Vec<Step>,
            spill_into: &Path,
            file: &mut impl FileSource,
            name: SlotName,
        ) -> (Result<(), String>, bool) {
            let mut device = Device::new(ReplayTransport::new(steps));
            let sent = send_with(
                &Ui::piped(),
                &mut device,
                spill_into,
                file,
                AT,
                ObjectClass::Program,
                true,
                "big.ne5p",
                name,
                Some(STAMP),
            );
            (sent, device.transport().is_exhausted())
        }

        /// A file of many chunks reaches an empty slot with the frames its bytes make,
        /// and the file is never asked for more than one chunk at a time.
        #[test]
        fn a_large_file_is_put_a_chunk_at_a_time() {
            let dir = crate::edit::tests::scratch("put-streams");
            let body = body(40 * CHUNK + 1234);
            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &body).unwrap();
            let mut steps = checked(None);
            steps.extend(session(write(&body, "big", None)));

            let mut served = Served {
                bytes: file,
                reads: Vec::new(),
            };
            let (sent, exhausted) = send_over(steps, &dir, &mut served);
            sent.unwrap();
            assert!(exhausted, "the exchange ran to its end");
            let widest = served.reads.iter().max().copied();
            assert!(
                widest.is_some_and(|widest| widest <= CHUNK),
                "the widest read was {widest:?} bytes"
            );
            assert_eq!(rescued(&dir), Vec::<String>::new());
        }

        /// A rescue names the slot it is put into as the slot was named, and one that
        /// carries no name names it by its stem, as any other file does.
        #[test]
        fn a_rescue_put_back_names_its_slot_as_it_was_named() {
            let dir = crate::edit::tests::scratch("put-rescue-name");
            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &body(10)).unwrap();
            for (rescue, slot) in [
                ("drawbar-rescued-7-10 (Bass 2.0).ne5p", "Bass 2.0"),
                ("drawbar-rescued-7-10 (Grand)-2.ne5p", "Grand"),
                ("drawbar-rescued-7-10.ne5p", "drawbar-rescued-7-10"),
                ("Grand Piano.ne5p", "Grand Piano"),
            ] {
                let path = dir.join(rescue);
                std::fs::write(&path, &file).unwrap();
                let (_, name, _) =
                    open_put(&path, ObjectClass::Program).expect("an intact file opens");
                assert_eq!(name, slot, "{rescue}");
            }
        }

        /// ⚠️ A slot given a name it cannot hold reads as empty.
        #[test]
        fn a_slot_is_given_only_a_name_it_can_hold() {
            let given = |name| given(&Ui::piped(), ObjectClass::Program, name);
            assert_eq!(given("J.Bach").as_deref(), Ok("J-Bach"));
            assert_eq!(given("Warm Pad").as_deref(), Ok("Warm Pad"));
            let refused = given("...").unwrap_err();
            assert!(refused.contains("cannot be named"), "{refused}");
        }

        /// The `INFO` that finds the slot empty.
        fn listed_empty() -> Vec<Step> {
            session(vec![
                ask(cmd::INFO, slot()),
                answer(cmd::INFO, usb_op::VACANT, &[]),
            ])
        }

        /// The rename of the slot to `name`, answered `status`.
        fn renamed(name: &str, status: u32) -> Vec<Step> {
            let args = [&slot()[..], &words(&[name.len() as u32]), name.as_bytes()].concat();
            session(vec![
                ask(cmd::RENAME, args),
                answer(cmd::RENAME, status, &slot()),
            ])
        }

        /// The `INFO` that finds the slot listing `name`.
        fn lists(name: &str) -> Vec<Step> {
            session(vec![ask(cmd::INFO, slot()), info_named(name, 10, 0)])
        }

        /// The `INFO` of the program an Electro 5 makes when an empty slot is renamed.
        fn lists_made(name: &str) -> Vec<Step> {
            let info = info_of(name, 0, 121, 0x7731_079c);
            session(vec![ask(cmd::INFO, slot()), info])
        }

        /// The replay, with a recording that loses frames in transaction `lost`.
        struct Lossy {
            replay: ReplayTransport,
            transactions: usize,
            lost: Option<usize>,
        }

        impl Transport for Lossy {
            async fn write(&mut self, buf: &[u8]) -> drawbar_usb::Result<()> {
                self.replay.write(buf).await
            }

            async fn read(&mut self, max: usize) -> drawbar_usb::Result<Vec<u8>> {
                self.replay.read(max).await
            }
        }

        impl Recorded for Lossy {
            fn mark_intent(&mut self, _intent: &str) {}

            fn mark_expect(&mut self, _e: &drawbar_usb::Error) {}

            fn finish_recording(&mut self) -> drawbar_usb::Result<()> {
                self.transactions += 1;
                match self.lost == Some(self.transactions) {
                    true => Err(drawbar_usb::Error::Transport("disk full".into())),
                    false => Ok(()),
                }
            }

            fn product(&self) -> Option<&str> {
                None
            }
        }

        fn rename_losing(
            sessions: &[Vec<Step>],
            class: ObjectClass,
            empty: EmptySlot,
            lost: Option<usize>,
        ) -> (Result<String, String>, ReplayTransport) {
            let steps = [recorded().remove(0), sessions.concat()].concat();
            let mut device = Device::new(Lossy {
                replay: ReplayTransport::new(steps),
                transactions: 0,
                lost,
            });
            let renamed = rename_with(&Ui::piped(), &mut device, AT, "Big", class, empty, true);
            (renamed, device.into_transport().replay)
        }

        fn rename_over(
            sessions: &[Vec<Step>],
            class: ObjectClass,
            empty: EmptySlot,
        ) -> (Result<String, String>, ReplayTransport) {
            rename_losing(sessions, class, empty, None)
        }

        /// A hidden program comes back with its own version and body.
        #[test]
        fn a_recovery_says_the_program_was_brought_back() {
            let steps = [
                listed_empty(),
                listed_empty(),
                renamed("Big", 0),
                lists("Big"),
            ];
            let (renamed, transport) =
                rename_over(&steps, ObjectClass::Program, EmptySlot::Recover);
            assert_eq!(
                renamed.unwrap(),
                "brought back the program in bank 7 slot 10 as \"Big\""
            );
            assert!(transport.is_exhausted(), "the slot was read again");
        }

        #[test]
        fn a_recovery_that_found_nothing_fails_and_says_how_to_remove_what_it_made() {
            let steps = [
                listed_empty(),
                listed_empty(),
                renamed("Big", 0),
                lists_made("Big"),
            ];
            let (renamed, transport) =
                rename_over(&steps, ObjectClass::Program, EmptySlot::Recover);
            assert_eq!(
                renamed.unwrap_err(),
                "no program was hidden in bank 7 slot 10, so the instrument made an empty one \
                 there, named \"Big\"; `drawbar-cli program delete 7:10` removes it"
            );
            assert!(transport.is_exhausted(), "nothing was sent after the read");
        }

        /// ⚠️ A factory set list is version 0, like the one a rename makes in an empty slot.
        /// The checksum is that of an Electro 5's empty set list: 18 zero bytes.
        #[test]
        fn a_version_zero_set_list_with_a_body_was_brought_back() {
            let report = |crc32| {
                let info = ProgramInfo {
                    location: AT,
                    body_len: 18,
                    format: "ne5t".into(),
                    version: 0,
                    crc32: Some(crc32),
                    modified: None,
                    aux: u32::MAX,
                    name: "Big".into(),
                };
                recovered(AT, "Big", ObjectClass::SetList, &info)
            };
            assert_eq!(
                report(0x1234_5678).unwrap(),
                "brought back the set list in bank 7 slot 10 as \"Big\""
            );
            let err = report(0x671b_cf4d).unwrap_err();
            assert!(err.starts_with("no set list was hidden"), "{err}");
            assert!(err.contains("`drawbar-cli setlist delete 7:10`"), "{err}");
        }

        #[test]
        fn a_recovery_fails_when_the_slot_lists_another_name() {
            let steps = [
                listed_empty(),
                listed_empty(),
                renamed("Big", 0),
                lists("Grand"),
            ];
            let (renamed, transport) =
                rename_over(&steps, ObjectClass::Program, EmptySlot::Recover);
            assert_eq!(
                renamed.unwrap_err(),
                "bank 7 slot 10 now lists a program named \"Grand\", not the \"Big\" asked for"
            );
            assert!(transport.is_exhausted(), "the slot was read again");
        }

        fn assert_unchecked(err: &str) {
            assert!(
                err.starts_with(
                    "the rename of bank 7 slot 10 to \"Big\" may have been sent, but could not \
                     be checked: "
                ),
                "{err}"
            );
            assert!(err.contains("`drawbar-cli program info 7:10`"), "{err}");
        }

        /// The rename's answer is lost, the recording of it fails, or the slot cannot be
        /// read again.
        #[test]
        fn a_recovery_that_cannot_be_checked_says_it_may_have_been_sent() {
            let mut unanswered = renamed("Big", 0);
            unanswered[5] = Step::InTimeout;
            let refused = session(vec![
                ask(cmd::INFO, slot()),
                answer(cmd::INFO, usb_op::OUT_OF_RANGE, &[]),
            ]);
            for (rename, reread, lost) in [
                (unanswered, Vec::new(), None),
                (renamed("Big", 0), Vec::new(), Some(3)),
                (renamed("Big", 0), refused, None),
                (renamed("Big", 0), Vec::new(), None),
                (renamed("Big", 0), lists("Big"), Some(4)),
            ] {
                let steps = [listed_empty(), listed_empty(), rename, reread];
                let (renamed, _) =
                    rename_losing(&steps, ObjectClass::Program, EmptySlot::Recover, lost);
                let err = renamed.unwrap_err();
                assert_unchecked(&err);
                assert!(err.contains("`drawbar-cli program delete 7:10`"), "{err}");
            }
        }

        /// ⚠️ The program is the user's own, so nothing suggests deleting it.
        #[test]
        fn a_lost_rename_of_a_listed_program_offers_no_delete() {
            let steps = [lists("Grand"), lists("Grand"), renamed("Big", 0)];
            let (renamed, _) =
                rename_losing(&steps, ObjectClass::Program, EmptySlot::Stop, Some(3));
            let err = renamed.unwrap_err();
            assert_unchecked(&err);
            assert!(!err.contains("delete"), "{err}");
        }

        /// The slot is listed as empty from the start, or emptied before the write.
        #[test]
        fn a_rename_of_a_slot_listed_as_empty_stops_unless_it_is_asked_for() {
            for first in [listed_empty(), lists("Grand")] {
                let rename = renamed("Big", 0);
                let frame = rename[4].frame().expect("the RENAME").to_vec();
                let steps = [first, listed_empty(), rename, lists("Big")];
                let (renamed, transport) =
                    rename_over(&steps, ObjectClass::Program, EmptySlot::Stop);
                assert!(!transport.sent().contains(&frame), "the RENAME was sent");
                let err = renamed.unwrap_err();
                assert!(err.contains("lists bank 7 slot 10 as empty"), "{err}");
                assert!(err.contains("--hidden"), "{err}");
                assert!(err.contains(HIDDEN_GUIDE), "{err}");
            }
        }

        /// The instrument renames no sample or piano, so asking changes nothing there.
        #[test]
        fn a_recovery_of_an_empty_sample_or_piano_slot_stops() {
            for (class, index) in [(ObjectClass::Piano, 1), (ObjectClass::Sample, 3)] {
                let program = ask(cmd::SESSION_OPEN, words(&[4]));
                let mut steps = listed_empty();
                let open = steps
                    .iter_mut()
                    .find(|step| step.frame() == program.frame())
                    .expect("the SESSION_OPEN");
                *open = ask(cmd::SESSION_OPEN, words(&[index]));
                let (renamed, transport) = rename_over(&[steps], class, EmptySlot::Recover);
                assert_eq!(renamed.unwrap_err(), "bank 7 slot 10 is empty");
                assert!(transport.is_exhausted(), "nothing followed the INFO");
            }
        }

        #[test]
        fn a_rename_of_a_listed_program_goes_ahead_either_way() {
            for empty in [EmptySlot::Stop, EmptySlot::Recover] {
                let steps = [lists("Grand"), lists("Grand"), renamed("Big", 0)];
                let (renamed, transport) = rename_over(&steps, ObjectClass::Program, empty);
                assert_eq!(renamed.unwrap(), "renamed bank 7 slot 10 -> \"Big\"");
                assert!(transport.is_exhausted());
            }
        }

        #[test]
        fn the_note_before_a_recovery_gives_both_outcomes() {
            assert_eq!(
                before_recovery(AT, "Big", ObjectClass::SetList),
                "the instrument lists bank 7 slot 10 as empty; if a set list is hidden there, \
                 it comes back as \"Big\"; if nothing is, the instrument makes an empty set \
                 list with that name, which `drawbar-cli setlist delete 7:10` removes"
            );
        }

        /// A slot that lists nothing afterwards fails, whether the instrument refuses the
        /// rename or answers success.
        #[test]
        fn a_recovery_that_leaves_the_slot_empty_says_so() {
            for (status, reread) in [(usb_op::VACANT, Vec::new()), (0, listed_empty())] {
                let steps = [
                    listed_empty(),
                    listed_empty(),
                    renamed("Big", status),
                    reread,
                ];
                let (renamed, transport) =
                    rename_over(&steps, ObjectClass::Program, EmptySlot::Recover);
                assert_eq!(renamed.unwrap_err(), "bank 7 slot 10 is empty");
                assert!(transport.is_exhausted(), "the rename was tried");
            }
        }

        /// A damaged file is refused before the device is opened, by its path.
        #[test]
        fn a_damaged_file_is_refused_before_the_put_begins() {
            let dir = crate::edit::tests::scratch("put-damaged");
            let path = dir.join("big.ne5p");
            let mut file = envelope::wrap("ne5p", AT, 4, u32::MAX, &body(3 * CHUNK)).unwrap();
            std::fs::write(&path, &file).unwrap();
            let (_, stem, _) = open_put(&path, ObjectClass::Program).expect("an intact file opens");
            assert_eq!(stem, "big");

            *file.last_mut().unwrap() ^= 1;
            std::fs::write(&path, &file).unwrap();
            let refused = open_put(&path, ObjectClass::Program)
                .err()
                .expect("a damaged file is refused");
            assert!(refused.contains("checksum"), "{refused}");
        }

        /// An occupant too large to hold is read into a file beside the rescues, put back
        /// from it when the write is refused, and the file is deleted once it has.
        #[test]
        fn a_large_occupant_is_put_back_from_the_file_it_was_read_into() {
            let dir = crate::edit::tests::scratch("put-kept-restored");
            let occupant = body(64 * CHUNK + 99);
            let new = body(2 * CHUNK);
            let mut steps = checked(Some(&occupant));
            steps.extend(session(read(&occupant)));
            steps.extend(deleted());
            steps.extend(session(write(&new, "big", Some(4))));
            steps.extend(session(write(&occupant, "Big", None)));

            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &new).unwrap();
            let (sent, exhausted) = send_over(steps, &dir, &mut file.as_slice());
            let err = sent.unwrap_err();
            assert!(err.contains("was restored, and is unchanged"), "{err}");
            assert!(exhausted, "the restore sent the occupant's own frames");
            assert_eq!(rescued(&dir), Vec::<String>::new(), "the backup is let go");
        }

        /// When the restore is refused too, the file the occupant was read into is the
        /// rescue, already on disk, and a whole file that `put` takes back.
        #[test]
        fn a_large_occupant_whose_restore_is_refused_stays_in_its_file() {
            let dir = crate::edit::tests::scratch("put-kept-rescued");
            let occupant = body(64 * CHUNK + 99);
            let new = body(2 * CHUNK);
            let mut steps = checked(Some(&occupant));
            steps.extend(session(read(&occupant)));
            steps.extend(deleted());
            steps.extend(session(write(&new, "big", Some(4))));
            steps.extend(session(write(&occupant, "Big", Some(4))));

            let file = envelope::wrap("ne5p", AT, 4, u32::MAX, &new).unwrap();
            let (sent, exhausted) = send_over(steps, &dir, &mut file.as_slice());
            let err = sent.unwrap_err();
            assert!(err.contains("restoring failed as well"), "{err}");
            assert!(err.contains("were saved to"), "{err}");
            assert!(exhausted);
            let rescue = "drawbar-rescued-7-10 (Big).ne5p";
            assert_eq!(rescued(&dir), [rescue]);
            let saved = std::fs::read(dir.join(rescue)).unwrap();
            assert!(
                saved == envelope::wrap("ne5p", AT, 4, u32::MAX, &occupant).unwrap(),
                "the rescue is the occupant's file"
            );
            let (_, name, _) =
                open_put(&dir.join(rescue), ObjectClass::Program).expect("the rescue opens");
            assert_eq!(name, "Big", "put back, the slot takes the occupant's name");
        }

        /// A `get` into a file writes the file as the read arrives, and the file is the
        /// one the instrument's bytes make.
        #[test]
        fn a_large_get_is_written_to_its_file() {
            let dir = crate::edit::tests::scratch("get-streams");
            let occupant = body(64 * CHUNK + 99);
            let mut steps = vec![
                ask(cmd::INFO, slot()),
                info(occupant.len(), drawbar_format::crc::crc32(&occupant)),
            ];
            steps.extend(read(&occupant));
            let geometry = recorded().remove(0);
            let mut device = Device::new(ReplayTransport::new([geometry, session(steps)].concat()));
            let path = dir.join("big.ne5p");

            get_into(&Ui::piped(), &mut device, AT, ObjectClass::Program, &path).unwrap();
            assert!(device.transport().is_exhausted());
            assert!(
                std::fs::read(&path).unwrap()
                    == envelope::wrap("ne5p", AT, 4, u32::MAX, &occupant).unwrap(),
                "the file is the occupant's"
            );
            assert_eq!(rescued(&dir), ["big.ne5p"], "no temporary is left");
        }

        /// A backup kept whole under `name` in `dir`, holding `bytes`.
        fn kept(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
            use std::io::Write;
            let (partial, mut file) = rescue_file(dir, name).unwrap();
            file.write_all(bytes).unwrap();
            drop(file);
            keep(dir, name, &partial, |from, to| std::fs::hard_link(from, to))
                .unwrap()
                .0
        }

        #[test]
        fn a_backup_never_takes_an_earlier_rescues_name() {
            let dir = crate::edit::tests::scratch("put-kept-beside");
            std::fs::write(dir.join("drawbar-rescued-7-10.ne5p"), b"earlier").unwrap();
            let path = kept(&dir, "drawbar-rescued-7-10.ne5p", b"later");
            assert_eq!(path, dir.join("drawbar-rescued-7-10-2.ne5p"));
            assert_eq!(std::fs::read(&path).unwrap(), b"later");
            assert_eq!(
                std::fs::read(dir.join("drawbar-rescued-7-10.ne5p")).unwrap(),
                b"earlier"
            );
        }

        /// A partial file is never a slot's only copy, and may belong to a run still
        /// reading, so one already there is left as it is, and the rescue still takes its
        /// own name.
        #[test]
        fn a_partial_backup_already_there_holds_back_no_rescue() {
            let dir = crate::edit::tests::scratch("put-kept-stale");
            std::fs::write(dir.join("drawbar-rescued-7-10.ne5p.partial"), b"stale").unwrap();
            let path = kept(&dir, "drawbar-rescued-7-10.ne5p", b"whole");
            assert_eq!(path, dir.join("drawbar-rescued-7-10.ne5p"));
            assert_eq!(std::fs::read(&path).unwrap(), b"whole");
            let mut left = rescued(&dir);
            left.sort();
            assert_eq!(
                left,
                [
                    "drawbar-rescued-7-10.ne5p",
                    "drawbar-rescued-7-10.ne5p.partial"
                ]
            );
            assert_eq!(
                std::fs::read(dir.join("drawbar-rescued-7-10.ne5p.partial")).unwrap(),
                b"stale"
            );
        }

        /// Two runs backing up the same slot into one folder each write and keep only
        /// their own bytes, whichever finishes first.
        #[test]
        fn backups_of_one_slot_by_two_runs_keep_their_own_bytes() {
            use std::io::Write;
            for first_finishes in [true, false] {
                let dir = crate::edit::tests::scratch("put-kept-twice");
                let name = "drawbar-rescued-7-10.ne5p";
                let mut runs = [b"first".as_slice(), b"second"].map(|bytes| {
                    let (partial, mut file) = rescue_file(&dir, name).unwrap();
                    file.write_all(bytes).unwrap();
                    (partial, file, bytes.to_vec())
                });
                if !first_finishes {
                    runs.reverse();
                }
                let [(early, early_file, early_bytes), (late, mut late_file, mut late_bytes)] =
                    runs;
                assert_ne!(early, late);
                let link = |from: &Path, to: &Path| std::fs::hard_link(from, to);
                drop(early_file);
                let Backup(early_kept) = keep(&dir, name, &early, link).unwrap();
                late_file.write_all(b", still being read").unwrap();
                late_bytes.extend(b", still being read");
                drop(late_file);
                let Backup(late_kept) = keep(&dir, name, &late, link).unwrap();

                assert_eq!(early_kept, dir.join(name), "{first_finishes}");
                assert_eq!(late_kept, dir.join("drawbar-rescued-7-10-2.ne5p"));
                assert_eq!(std::fs::read(&early_kept).unwrap(), early_bytes);
                assert_eq!(std::fs::read(&late_kept).unwrap(), late_bytes);
                assert_eq!(rescued(&dir).len(), 2, "{first_finishes}");
            }
        }
    }

    /// The answer is the only description these bytes will have, so it survives into
    /// the file name.
    #[test]
    fn a_swept_capture_keeps_the_words_it_was_described_with() {
        assert_eq!(stem("split point C4").unwrap(), "split-point-C4");
        assert_eq!(stem("  transpose +1  ").unwrap(), "transpose-+1");
        assert_eq!(stem("organ vol 5 -> 6").unwrap(), "organ-vol-5-6");
    }

    /// The stem is joined to the output directory, so nothing in it may climb out.
    #[test]
    fn a_swept_name_cannot_leave_the_output_directory() {
        assert_eq!(stem("../../etc/passwd").unwrap(), "etc-passwd");
        assert_eq!(stem("rotary:fast").unwrap(), "rotary-fast");
        assert_eq!(stem(".hidden").unwrap(), "hidden");
    }

    /// Refused instead of replaced by a default, because an unnamed capture cannot be
    /// told apart from the ones around it.
    #[test]
    fn an_answer_with_no_filename_in_it_is_refused() {
        for bad in ["...", "/", "  ", "?*", "-", "CON", "lpt1.txt"] {
            assert!(stem(bad).is_err(), "{bad:?}");
        }
    }
}
