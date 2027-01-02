//! The operations, generic over [`Transport`], so the browser and the desktop run the
//! same code and only the spawn glue is cfg'd.
//!
//! ⚠️ Every operation attempts explicit session cleanup, including after an error.
//! [`Device::read`] and [`Device::destructive`] own that contract here.

use std::num::NonZeroU32;
use std::sync::mpsc::Sender;
use std::time::Duration;

use drawbar_usb::device::Device;
use drawbar_usb::envelope;
use drawbar_usb::error::ErrKind;
use drawbar_usb::session::ReadWrite;
use drawbar_usb::transport::Transport;
use drawbar_usb::wire::{AllocationUnit, Bank, ProgramInfo, Status};
use drawbar_usb::{op, Error, Location, ObjectClass, Session};
use eframe::egui;

use super::scratch::{Kept, Scratch};
use super::{
    slot_name, DeviceCmd, DeviceEvent, Expect, Fetched, Outgoing, Partition, Payload, Purpose,
};
use crate::link::Print;
use crate::strings::shown;
use crate::workspace::Origin;

/// The event channel back to the UI thread, with the repaint that makes an event
/// visible before the next input arrives.
#[derive(Clone)]
pub struct Emit {
    tx: Sender<DeviceEvent>,
    ctx: egui::Context,
}

impl Emit {
    pub fn new(tx: Sender<DeviceEvent>, ctx: egui::Context) -> Emit {
        Emit { tx, ctx }
    }

    pub fn send(&self, event: DeviceEvent) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }
}

/// Whether the worker keeps its transport after this command, and why it does not.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    /// The operator asked for it back.
    Released,
    /// The transport failed, so nothing is on the other end anymore.
    Lost,
}

/// A device status is a reply; only transport failure means detachment.
fn hung_up(e: &Error) -> bool {
    matches!(e, Error::Transport(_))
}

/// Report the classes the instrument declares, from its own partition table.
///
/// The first thing a connection does. The table is read once and kept, and later
/// operations answer from it.
pub async fn announce<T: Transport>(device: &mut Device<T>, emit: &Emit) -> Flow {
    let started = crate::telemetry::now();
    let rows = match device.geometry().await {
        Ok(geometry) => geometry
            .entries()
            .map(|(partition, _)| Partition {
                class: geometry.classes().at(partition.index),
                name: partition.name.clone(),
                native: partition.native,
                unit: partition.allocation_unit().ok(),
            })
            .collect(),
        Err(e) => {
            let lost = hung_up(&e);
            let partitions = crate::telemetry::Op {
                name: "partitions",
                class: None,
                asked: false,
            };
            let took = crate::telemetry::now() - started;
            crate::telemetry::op(partitions, Some(e.expect_kind().to_string()), took);
            emit.send(DeviceEvent::OpFailed(format!("partitions: {e}")));
            return match lost {
                true => Flow::Lost,
                false => Flow::Continue,
            };
        }
    };
    emit.send(DeviceEvent::Partitions(rows));
    Flow::Continue
}

/// What one command's failures said, gathered as they are turned into sentences.
#[derive(Default)]
struct Fault {
    /// The instrument is no longer there.
    gone: bool,
    /// The first failure's kind. `None` when the command refused on its own account.
    kind: Option<ErrKind>,
}

impl Fault {
    fn saw(&mut self, e: &Error) {
        self.gone |= hung_up(e);
        self.named(e);
    }

    /// Record `e`'s kind without deciding whether the instrument is gone; the caller
    /// leaves that to the attempt that follows.
    fn named(&mut self, e: &Error) {
        self.kind.get_or_insert(e.expect_kind());
    }
}

/// Turn an error into the sentence for it, noting on the way whether the instrument is
/// still there. `at` is the slot the operation was aimed at, where it had one.
fn spoil(fault: &mut Fault, at: Option<Location>) -> impl FnOnce(Error) -> String + '_ {
    move |e| {
        fault.saw(&e);
        match at {
            Some(at) => explain(e, at),
            None => e.to_string(),
        }
    }
}

/// Run one command to completion.
///
/// Emits exactly one [`DeviceEvent::Started`] and one [`DeviceEvent::Finished`], so the
/// UI's in-flight marker cannot be left set by an operation that failed halfway, and at
/// most one [`DeviceEvent::OpOk`] or [`DeviceEvent::OpFailed`]: each is the outcome of one
/// command, and a second would be recorded against another entry of the send queue.
/// Steps within a command report through [`DeviceEvent::Note`].
pub async fn run<T: Transport>(
    device: &mut Device<T>,
    cmd: DeviceCmd,
    scratch: &Scratch,
    emit: &Emit,
) -> Flow {
    if matches!(cmd, DeviceCmd::Disconnect) {
        return Flow::Released;
    }
    let what = cmd.label();
    emit.send(DeviceEvent::Started(what.clone()));

    let metric = cmd.metric();
    let started = crate::telemetry::now();
    let mut fault = Fault::default();
    let result = execute(device, cmd, scratch, emit, &mut fault).await;
    if let Some(metric) = metric {
        let outcome = match &result {
            Ok(_) => None,
            Err(_) => Some(
                fault
                    .kind
                    .map_or("refused".to_string(), |kind| kind.to_string()),
            ),
        };
        crate::telemetry::op(metric, outcome, crate::telemetry::now() - started);
    }

    // State read during this command may already be stale, even when it failed.
    if device.take_changed() {
        emit.send(DeviceEvent::InstrumentChanged);
    }
    match result {
        Ok(Some(note)) => emit.send(DeviceEvent::OpOk(note)),
        Ok(None) => {}
        Err(e) => emit.send(DeviceEvent::OpFailed(format!("{what}: {e}"))),
    }
    emit.send(DeviceEvent::Finished);
    match fault.gone {
        true => Flow::Lost,
        false => Flow::Continue,
    }
}

/// The command bodies. `Ok(Some(note))` is a line for the log; `Ok(None)` means the
/// command's own event already said everything.
async fn execute<T: Transport>(
    device: &mut Device<T>,
    cmd: DeviceCmd,
    scratch: &Scratch,
    emit: &Emit,
    fault: &mut Fault,
) -> Result<Option<String>, String> {
    match cmd {
        // Handled by `run`; the transport is closed by the caller, which owns it.
        DeviceCmd::Disconnect => Ok(None),

        DeviceCmd::ScanBank { class, bank } => {
            let (status, slots) = scan_bank(device, class, bank)
                .await
                .map_err(spoil(fault, None))?;
            let filled = slots.iter().filter(|s| s.is_some()).count();
            emit.send(DeviceEvent::Detail(format!(
                "bank {bank}: {filled} of {} slots hold something",
                slots.len()
            )));
            emit.send(DeviceEvent::ClassStatus {
                class,
                status,
                banks: None,
            });
            emit.send(DeviceEvent::BankScanned { class, bank, slots });
            Ok(None)
        }

        DeviceCmd::ScanClass { class } => {
            let walked = scan_class(device, class, emit)
                .await
                .map_err(spoil(fault, None))?;
            Ok(Some(format!(
                "{}: {} banks, {} items",
                class.label(),
                walked.banks,
                walked.items,
            )))
        }

        DeviceCmd::Deps { class, at } => {
            let deps = match device
                .read(class, async |s| op::dependencies(s, at).await)
                .await
            {
                Ok(deps) => deps,
                // The user did not ask for this read, so a refusal is only logged.
                Err(e @ Error::DeviceStatus(_)) => return Ok(Some(explain(e, at))),
                Err(e) => return Err(spoil(fault, Some(at))(e)),
            };
            let note = format!("{}: {} dependencies", shown(at), deps.len());
            emit.send(DeviceEvent::Deps { class, at, deps });
            Ok(Some(note))
        }

        DeviceCmd::Get { class, at, why } => {
            let (info, bytes) = match read_object(device, class, at).await {
                Ok(read) => read,
                // Status 1 is a vacant slot, not a failure.
                Err(Error::DeviceStatus(op::VACANT)) => {
                    emit.send(DeviceEvent::Vacant { class, at, why });
                    return Ok(None);
                }
                Err(e) => return Err(spoil(fault, Some(at))(e)),
            };
            let note = format!(
                "read {:?} from {} ({} bytes)",
                info.name,
                shown(at),
                bytes.len()
            );
            emit.send(DeviceEvent::Got {
                info,
                origin: Origin::Device { class, at },
                bytes,
                why,
            });
            Ok(Some(note))
        }

        DeviceCmd::CopyAll { class, slots } => {
            copy_all(device, class, &slots, scratch, emit, fault).await
        }

        DeviceCmd::Gather {
            roots,
            also,
            request,
        } => gather(device, &roots, &also, request, scratch, emit, fault).await,

        DeviceCmd::Put {
            id,
            class,
            at,
            name,
            payload,
            expect,
        } => {
            let item = Outgoing {
                id,
                at,
                name,
                payload,
                expect,
            };
            let wrote = put_one(device, class, &item, scratch, emit, fault)
                .await
                .map_err(spoil(fault, Some(at)))??;
            // Reported as sent only once its session has closed.
            Ok(landed(class, item, wrote, emit))
        }

        DeviceCmd::SendAll { class, items } => {
            send_all(device, class, items, scratch, emit, fault).await
        }

        DeviceCmd::Select { class, at } => {
            device
                .read(class, async |s| op::select(s, at).await)
                .await
                .map_err(spoil(fault, Some(at)))?;
            // `select` puts the panel on the slot, so this is the answer a `FOCUS` read
            // would give, without walking the class.
            emit.send(DeviceEvent::Focus {
                class,
                at: Some(at),
            });
            Ok(Some(format!("selected {} on the instrument", shown(at))))
        }

        DeviceCmd::Reload { class, written } => {
            let focus = reload(device, class, &written)
                .await
                .map_err(spoil(fault, None))?;
            emit.send(DeviceEvent::Focus { class, at: focus });
            Ok(focus
                .filter(|at| written.contains(at))
                .map(|at| format!("selected {} again to play what was written", shown(at))))
        }

        DeviceCmd::Rename {
            class,
            at,
            name,
            expect,
        } => {
            let found = device
                .destructive(class, async |s| {
                    let found = Expect::of(occupant(s, at).await?.as_ref());
                    if expect.matches(&found) {
                        op::rename(s, at, &name).await?;
                    }
                    Ok(found)
                })
                .await
                .map_err(spoil(fault, Some(at)))?;
            if !expect.matches(&found) {
                emit.send(DeviceEvent::NotRenamed {
                    class,
                    at,
                    expect,
                    found,
                });
                return Ok(None);
            }
            Ok(Some(format!("renamed {} to {name:?}", shown(at))))
        }

        DeviceCmd::Move { class, from, to } => {
            device
                .destructive(class, async |s| op::move_object(s, from, to).await)
                .await
                .map_err(spoil(fault, Some(from)))?;
            Ok(Some(format!("moved {} -> {}", shown(from), shown(to))))
        }

        DeviceCmd::Duplicate { class, from, to } => {
            device
                .destructive(class, async |s| op::duplicate(s, from, to).await)
                .await
                .map_err(spoil(fault, Some(from)))?;
            Ok(Some(format!("duplicated {} -> {}", shown(from), shown(to))))
        }

        DeviceCmd::Delete { class, at } => {
            device
                .destructive(class, async |s| op::delete(s, at).await)
                .await
                .map_err(spoil(fault, Some(at)))?;
            Ok(Some(format!("deleted {}", shown(at))))
        }
    }
}

/// Why a slot's occupant could not be kept on this computer, and what to do about it.
fn unkeepable(e: &std::io::Error) -> String {
    match e
        .get_ref()
        .is_some_and(|e| e.is::<crate::store::Outdated>())
    {
        true => e.to_string(),
        false => format!("there was nowhere on this computer to keep it: {e}"),
    }
}

/// Read the occupant `info` describes into a new file from `scratch`, a transfer chunk
/// at a time, close it, check it whole, and only then give it its name as a rescue, so
/// it is on disk before anything is deleted. A read that fails leaves no file behind.
async fn back_up<T: Transport>(
    s: &mut Session<'_, T, ReadWrite>,
    scratch: &Scratch,
    info: &ProgramInfo,
    fault: &mut Fault,
) -> Result<Kept, String> {
    let at = info.location;
    let mut kept = scratch
        .create(&envelope::rescue_name_for(info))
        .await
        .map_err(|e| unkeepable(&e))?;
    let read: Result<(), Error> = async {
        let received = op::read_into(s, at, &mut kept).await?;
        kept.close().await?;
        op::verify_read(&mut kept.source().await?, &received).await?;
        Ok(kept.finish().await?)
    }
    .await;
    match read {
        Ok(()) => Ok(kept),
        Err(e) => {
            let _ = kept.remove().await;
            Err(spoil(fault, Some(at))(e))
        }
    }
}

/// Put a backup back into its slot.
async fn restore<T: Transport>(
    s: &mut Session<'_, T, ReadWrite>,
    unit: AllocationUnit,
    at: Location,
    backup: &Kept,
    name: &str,
    timestamp: u32,
) -> Result<(), Error> {
    let mut file = backup.source().await?;
    op::write_from(s, unit, at, &mut file, name, timestamp).await
}

/// Let a backup go once the slot holds what it should. A file that cannot be deleted is
/// said, and left.
async fn discard(backup: Option<Kept>, emit: &Emit) {
    if let Some(kept) = backup {
        let place = kept.place();
        if let Err(e) = kept.remove().await {
            emit.send(DeviceEvent::Warn(format!(
                "{place} is no longer needed, and could not be deleted: {e}"
            )));
        }
    }
}

/// Leave a backup where it is when the slot may have lost what it held, for the app to
/// put in the library. Returns where it is, in words for the failure.
async fn rescue(at: Location, backup: Kept, emit: &Emit) -> String {
    let place = backup.place();
    // A lock a failed request leaves held ends with the rescue worker.
    let _ = backup.leave().await;
    emit.send(DeviceEvent::Kept {
        at,
        place: place.clone(),
    });
    format!(
        "what it held is kept at {place}. Import that file and send it to {}",
        shown(at)
    )
}

/// How a [`put`] that did not fail ended.
enum Wrote {
    /// The note for the log.
    Done(String),
    /// The slot did not hold what the write expected, so nothing was written. What it
    /// holds instead, `None` where it is empty.
    Changed(Option<ProgramInfo>),
}

/// Report how one write ended, as [`DeviceEvent::Sent`] or [`DeviceEvent::Changed`], and
/// return the note for the log.
fn landed(class: ObjectClass, item: Outgoing, wrote: Wrote, emit: &Emit) -> Option<String> {
    let Outgoing {
        id,
        at,
        name,
        payload,
        ..
    } = item;
    match wrote {
        Wrote::Done(note) => {
            emit.send(DeviceEvent::Sent {
                id,
                class,
                at,
                name,
                sent: payload,
            });
            Some(note)
        }
        Wrote::Changed(holds) => {
            emit.send(DeviceEvent::Changed {
                id,
                class,
                at,
                holds,
            });
            None
        }
    }
}

/// Why a [`put`] stopped short of writing.
enum Stop {
    Said(String),
    /// The write failed after the occupant was read back, so the occupant is to be put
    /// back ([`put_back`]).
    Undo(Undo),
}

/// An occupant to put back into the slot a write into it failed.
struct Undo {
    at: Location,
    backup: Kept,
    /// The occupant's own name, which the slot takes back.
    name: String,
    timestamp: u32,
    /// Why the write failed.
    why: String,
}

/// What a stop says, leaving an occupant still to be put back in `undo`.
fn stopped(stop: Stop, undo: &mut Option<Undo>) -> String {
    match stop {
        Stop::Said(why) => why,
        Stop::Undo(held) => {
            let why = held.why.clone();
            *undo = Some(held);
            why
        }
    }
}

/// What a slot holds, `None` where it is empty.
async fn occupant<T: Transport>(
    s: &mut Session<'_, T, ReadWrite>,
    at: Location,
) -> Result<Option<ProgramInfo>, Error> {
    match op::info(s, at).await {
        Ok(info) => Ok(Some(info)),
        Err(Error::DeviceStatus(op::VACANT)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Replace a slot inside the caller's session. The caller checks the address against
/// the geometry first; this sends frames.
///
/// ⚠️ The slot is asked what it holds first, and a slot not holding what the item
/// expects is left alone. The occupant is then read back, into a file from `scratch`
/// that is on disk before the delete ([`back_up`]). If the write then fails, it is handed
/// back in [`Stop::Undo`], to be put back once this session has closed.
async fn put<T: Transport>(
    s: &mut Session<'_, T, ReadWrite>,
    unit: AllocationUnit,
    item: &Outgoing,
    scratch: &Scratch,
    emit: &Emit,
    fault: &mut Fault,
) -> Result<Result<Wrote, Stop>, Error> {
    let class = s.class();
    let timestamp = unix_now()?;
    let Outgoing {
        at,
        name: what,
        payload,
        expect,
        ..
    } = item;
    let at = *at;

    let existing = match occupant(s, at).await {
        Ok(existing) => existing,
        Err(e) => return Ok(Err(Stop::Said(spoil(fault, Some(at))(e)))),
    };
    if !expect.matches(&Expect::of(existing.as_ref())) {
        return Ok(Ok(Wrote::Changed(existing)));
    }
    // Confirmed on hardware.
    // Library slots take their name from `BEGIN_WRITE`; buffer classes discard it.
    let held = existing.as_ref().map(|info| info.name.as_str());
    let write_name = slot_name(class, what, held)
        .or_else(|| held.map(str::to_string))
        .unwrap_or_default();

    // Nothing is deleted until the backup is in hand.
    let backup = match &existing {
        Some(info) => match back_up(s, scratch, info, fault).await {
            Ok(backup) => Some(backup),
            Err(why) => {
                return Ok(Err(Stop::Said(format!(
                    "could not read {} back before replacing it, so it was left alone: {why}",
                    shown(at),
                ))))
            }
        },
        None => None,
    };

    if let (Some(_), false) = (&backup, class.overwrites_in_place()) {
        emit.send(DeviceEvent::Note(format!(
            "deleting {} to make room",
            shown(at)
        )));
        if let Err(e) = op::delete(s, at).await {
            let refused = matches!(e, Error::DeviceStatus(_));
            let cause = spoil(fault, Some(at))(e);
            // ⚠️ A status is the instrument declining before the delete landed, so the
            // occupant is still there. Any other failure may have come after it.
            return Ok(Err(Stop::Said(match (refused, backup) {
                (false, Some(backup)) => format!(
                    "{} may have been deleted: {cause}; {}",
                    shown(at),
                    rescue(at, backup, emit).await
                ),
                (true, backup) => {
                    discard(backup, emit).await;
                    format!("deleting {}: {cause}", shown(at))
                }
                (false, None) => format!("deleting {}: {cause}", shown(at)),
            })));
        }
    }

    let written = match payload {
        Payload::Bytes(bytes) => op::write(s, unit, at, bytes, &write_name, timestamp).await,
        Payload::File { file, .. } => {
            op::write_from(s, unit, at, &mut file.send(), &write_name, timestamp).await
        }
    };

    Ok(match (written, backup) {
        (Ok(()), backup) => {
            discard(backup, emit).await;
            Ok(Wrote::Done(wrote(class, at, what, &write_name)))
        }
        (Err(Error::Io(e)), None) => Err(Stop::Said(unreadable(what, &e))),
        (Err(e), None) => Err(Stop::Said(spoil(fault, Some(at))(e))),
        (Err(e), Some(backup)) => {
            fault.named(&e);
            Err(Stop::Undo(Undo {
                at,
                backup,
                name: existing.map(|info| info.name).unwrap_or_default(),
                timestamp,
                why: match e {
                    Error::Io(e) => unreadable(what, &e),
                    e => e.to_string(),
                },
            }))
        }
    })
}

/// Put an occupant back into the slot a write into it failed, and say how the failure
/// ended.
///
/// ⚠️ Called once the failed write's session has closed, never inside it. A write left
/// unfinished is dropped when its session closes, but a second write in that session makes
/// the Electro 5 keep the unfinished one, as an object of its own in another slot.
///
/// Confirmed on hardware.
async fn put_back<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    unit: AllocationUnit,
    undo: Undo,
    emit: &Emit,
    fault: &mut Fault,
) -> String {
    let Undo {
        at,
        backup,
        name,
        timestamp,
        why,
    } = undo;
    emit.send(DeviceEvent::Note(format!(
        "the write failed and {}; putting the original back",
        aftermath(class, at)
    )));
    let restored = device
        .destructive(class, async |s| {
            restore(s, unit, at, &backup, &name, timestamp).await
        })
        .await;
    match restored {
        Ok(()) => {
            discard(Some(backup), emit).await;
            format!("{why} ({} was restored, and is unchanged)", shown(at))
        }
        Err(restore) => {
            fault.saw(&restore);
            format!(
                "{why} (restoring failed as well: {restore}); {}, and {}",
                aftermath(class, at),
                rescue(at, backup, emit).await
            )
        }
    }
}

/// Why a write stopped when the file it was sending stopped reading partway.
fn unreadable(what: &str, e: &std::io::Error) -> String {
    format!(
        "“{what}” could not be read from its file while it was sent ({e}). The file may \
         have changed or moved on disk"
    )
}

fn aftermath(class: ObjectClass, at: Location) -> String {
    match class.overwrites_in_place() {
        true => format!("{} may be partly written", shown(at)),
        false => format!("{} is empty", shown(at)),
    }
}

/// Report a name only for classes that store one.
fn wrote(class: ObjectClass, at: Location, what: &str, name: &str) -> String {
    let wrote = format!("wrote {what} -> {}", shown(at));
    match class.names_its_slots() && !name.is_empty() {
        true => format!("{wrote}, named {name:?}"),
        false => wrote,
    }
}

async fn put_one<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    item: &Outgoing,
    scratch: &Scratch,
    emit: &Emit,
    fault: &mut Fault,
) -> Result<Result<Wrote, String>, Error> {
    let at = item.at;
    let geometry = device.geometry().await?;
    if let Some(why) = geometry.check_address(class, at)? {
        return Ok(Err(format!("{}: {why}", shown(at))));
    }
    let unit = geometry.allocation_unit(class)?;
    // Outside the session, so an occupant to put back survives a failed close.
    let mut undo = None;
    let outcome = device
        .destructive(class, async |s| {
            let put = put(s, unit, item, scratch, emit, fault).await?;
            Ok(put.map_err(|stop| stopped(stop, &mut undo)))
        })
        .await;
    match undo {
        Some(undo) => Ok(Err(put_back(device, class, unit, undo, emit, fault).await)),
        None => outcome,
    }
}

/// Send a batch until its first refusal; completed writes remain committed. An item whose
/// slot is not as it expects is skipped, and its event says so.
async fn send_all<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    items: Vec<Outgoing>,
    scratch: &Scratch,
    emit: &Emit,
    fault: &mut Fault,
) -> Result<Option<String>, String> {
    let total = items.len();
    let mut done = 0;
    let outcome = batch(
        device, class, &items, total, &mut done, scratch, emit, fault,
    )
    .await;
    let refusal = outcome.map_err(spoil(fault, None))?;
    match refusal {
        None if done < total => Ok(None),
        None => Ok(Some(format!(
            "wrote {done} of {total} to {}",
            class.label()
        ))),
        Some(why) => Err(format!(
            "{why}. {done} of {total} were written; the rest are still waiting"
        )),
    }
}

#[allow(clippy::too_many_arguments)]
async fn batch<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    items: &[Outgoing],
    total: usize,
    done: &mut usize,
    scratch: &Scratch,
    emit: &Emit,
    fault: &mut Fault,
) -> Result<Option<String>, Error> {
    let geometry = device.geometry().await?;
    let unit = geometry.allocation_unit(class)?;
    let mut refusals = Vec::with_capacity(items.len());
    for item in items {
        refusals.push(geometry.check_address(class, item.at)?);
    }
    // Outside the session, so an occupant to put back survives a failed close.
    let mut undo = None;
    let stopped_at = device
        .destructive(class, async |s| {
            for (item, refused) in items.iter().zip(&refusals) {
                emit.send(DeviceEvent::Note(format!(
                    "sending {:?} to {} ({} of {total})",
                    item.name,
                    shown(item.at),
                    *done + 1
                )));
                if let Some(why) = refused {
                    return Ok(Some(format!("{}: {why}", shown(item.at))));
                }
                match put(s, unit, item, scratch, emit, fault).await? {
                    Ok(wrote) => {
                        *done += usize::from(matches!(wrote, Wrote::Done(_)));
                        if let Some(note) = landed(class, item.clone(), wrote, emit) {
                            emit.send(DeviceEvent::Note(note));
                        }
                    }
                    Err(stop) => return Ok(Some(stopped(stop, &mut undo))),
                }
            }
            Ok(None)
        })
        .await;
    match undo {
        Some(undo) => Ok(Some(put_back(device, class, unit, undo, emit, fault).await)),
        None => stopped_at,
    }
}

/// The sentence for an error, in terms of the slot the operation was aimed at.
// Confirmed on hardware.
fn explain(e: Error, at: Location) -> String {
    match e {
        Error::DeviceStatus(op::VACANT) => format!("{} is empty", shown(at)),
        Error::DeviceStatus(op::OUT_OF_RANGE) => {
            format!("{} is out of range for this instrument", shown(at))
        }
        Error::DeviceStatus(op::OCCUPIED) => format!("{} is not empty", shown(at)),
        Error::DeviceStatus(op::NAME_TAKEN) => {
            format!("another slot already has the name sent to {}", shown(at))
        }
        other => other.to_string(),
    }
}

/// A shorter per-frame limit for metadata walks; transfers keep the session default.
const SCAN_READ_LIMIT: Duration = Duration::from_secs(10);

/// Host safety limit for one complete class scan, not an instrument capacity.
const MOST_OCCUPIED: u32 = op::ENUMERATION_LIMIT as u32;

/// Scan the slots the instrument declares for this bank, or up to the device boundary
/// where it declared the unbounded sentinel, with the class's counters read in the same
/// session, since whatever changed the bank changed them too.
///
/// The capacity comes from the [`Device`]'s geometry, not the UI's cache: a rescan after
/// a mutation can run before the class has been walked, and walking a bounded bank as if
/// it were open costs one `INFO` per address up to the host limit.
async fn scan_bank<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    bank: u32,
) -> Result<(Status, Vec<Option<ProgramInfo>>), Error> {
    let declared = device
        .geometry()
        .await?
        .banks(class)?
        .iter()
        .find(|held| super::user_bank(held.index) == Some(bank))
        .ok_or_else(|| {
            Error::InvalidArgument(format!(
                "the instrument declares no bank {bank} in {}",
                class.label()
            ))
        })?;
    let extent = Extent::of(declared);
    if matches!(extent, Extent::Known(slots) if slots > MOST_OCCUPIED) {
        return Err(scan_limit(bank.saturating_sub(1)));
    }
    device
        .read(class, async |s| {
            s.set_read_limit(SCAN_READ_LIMIT);
            let status = op::status(s).await?;
            Ok((status, walk(s, bank, extent, MOST_OCCUPIED).await?))
        })
        .await
}

/// `bank` is the zero-based index, as the error reports it.
fn scan_limit(bank: u32) -> Error {
    Error::ScanLimit {
        bank,
        limit: MOST_OCCUPIED,
    }
}

/// How many slots a bank holds, as its instrument declares it.
#[derive(Clone, Copy)]
enum Extent {
    Known(u32),
    /// The unbounded sentinel: the bank ends where the instrument refuses a slot.
    Open,
}

impl Extent {
    fn of(bank: &Bank) -> Extent {
        match bank.is_bounded() {
            true => Extent::Known(bank.slots),
            false => Extent::Open,
        }
    }
}

/// One bank a walk will read.
struct Planned {
    /// The bank number the panel labels it with.
    bank: NonZeroU32,
    extent: Extent,
}

struct Walked {
    banks: u32,
    items: usize,
}

/// Scan only the banks and capacities declared by the instrument.
async fn scan_class<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    emit: &Emit,
) -> Result<Walked, Error> {
    let declared = device.geometry().await?.banks(class)?.to_vec();
    let plan = planned(&declared)?;

    device
        .read(class, async |s| {
            // This also bounds the closing exchanges.
            s.set_read_limit(SCAN_READ_LIMIT);

            let status = op::status(s).await?;
            let held = status.count;
            emit.send(DeviceEvent::Geometry {
                class,
                banks: declared.clone(),
            });
            emit.send(DeviceEvent::ClassStatus {
                class,
                status,
                banks: Some(plan.len() as u32),
            });

            // Status 1 means supported but empty; other refusals mean no focus applies.
            match op::focus(s).await {
                Ok(at) => emit.send(DeviceEvent::Focus {
                    class,
                    at: Some(at),
                }),
                Err(Error::DeviceStatus(op::VACANT)) => {
                    emit.send(DeviceEvent::Focus { class, at: None })
                }
                Err(Error::DeviceStatus(_)) => {}
                Err(e) => return Err(e),
            }

            // Cursor enumeration wins for sparse or unbounded storage.
            let capacity = plan
                .iter()
                .try_fold(0u32, |sum, planned| match planned.extent {
                    Extent::Known(slots) => sum.checked_add(slots),
                    Extent::Open => None,
                });
            let sparse = capacity.is_none_or(|capacity| worth_the_cursor(held, capacity));
            let found = match sparse {
                true => occupied(s, &declared).await?,
                false => None,
            };

            let mut remaining = MOST_OCCUPIED;
            let mut items = 0;
            for planned in &plan {
                let slots = match &found {
                    Some(found) => shape(found, planned, remaining)?,
                    None => walk(s, planned.bank.get(), planned.extent, remaining).await?,
                };
                let taken = u32::try_from(slots.len()).unwrap_or(u32::MAX);
                remaining = remaining
                    .checked_sub(taken)
                    .ok_or_else(|| scan_limit(planned.bank.get() - 1))?;
                items += slots.iter().filter(|slot| slot.is_some()).count();
                emit.send(DeviceEvent::BankScanned {
                    class,
                    bank: planned.bank.get(),
                    slots,
                });
            }
            Ok(Walked {
                banks: plan.len() as u32,
                items,
            })
        })
        .await
}

fn planned(declared: &[Bank]) -> Result<Vec<Planned>, Error> {
    let mut total = 0u32;
    let mut plan = Vec::with_capacity(declared.len());
    for bank in declared {
        let extent = Extent::of(bank);
        if let Extent::Known(slots) = extent {
            total = total
                .checked_add(slots)
                .ok_or_else(|| scan_limit(bank.index))?;
            if total > MOST_OCCUPIED {
                return Err(scan_limit(bank.index));
            }
        }
        plan.push(Planned {
            bank: bank
                .index
                .checked_add(1)
                .and_then(NonZeroU32::new)
                .expect("a decoded bank index fits its panel number"),
            extent,
        });
    }
    Ok(plan)
}

/// Use cursor enumeration below half capacity, where its two exchanges per item win.
fn worth_the_cursor(held: u32, capacity: u32) -> bool {
    capacity > 0 && held.saturating_mul(2) < capacity
}

/// Return `None` when the device refuses cursor enumeration.
async fn occupied<T: Transport, C>(
    s: &mut Session<'_, T, C>,
    banks: &[Bank],
) -> Result<Option<Vec<(Location, ProgramInfo)>>, Error> {
    let found = match op::occupied_slots(s, banks).await {
        Ok(found) => found,
        Err(Error::DeviceStatus(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    if let Some(at) = found.iter().find(|at| at.slot >= MOST_OCCUPIED) {
        return Err(scan_limit(at.bank));
    }
    let mut out = Vec::with_capacity(found.len());
    for at in found {
        match op::info(s, at).await {
            Ok(info) => out.push((at, info)),
            // A cursor hit may be emptied before INFO; keep the rest of the scan.
            Err(Error::DeviceStatus(op::VACANT)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Some(out))
}

/// Shape cursor hits to the declared capacity, or through an open bank's last item.
///
/// [`op::occupied_slots`] has already refused a hit outside a bounded bank.
fn shape(
    found: &[(Location, ProgramInfo)],
    planned: &Planned,
    limit: u32,
) -> Result<Vec<Option<ProgramInfo>>, Error> {
    let bank = planned.bank.get() - 1;
    let mine: Vec<&(Location, ProgramInfo)> =
        found.iter().filter(|(at, _)| at.bank == bank).collect();
    let len = match planned.extent {
        Extent::Known(slots) => slots,
        Extent::Open => mine.iter().map(|(at, _)| at.slot + 1).max().unwrap_or(0),
    };
    if len > limit {
        return Err(scan_limit(bank));
    }
    let mut slots = vec![None; len as usize];
    for (at, info) in mine {
        if let Some(cell) = slots.get_mut(at.slot as usize) {
            *cell = Some(info.clone());
        }
    }
    Ok(slots)
}

/// Read a bank slot by slot, taking at most `limit` slots.
///
/// A bank of known extent that refuses one of its own slots is [`Error::Enumeration`].
/// An open bank ends at its first refused slot, less the empty slots before it, and one
/// that has not ended within `limit` is [`Error::ScanLimit`].
async fn walk<T: Transport, C>(
    s: &mut Session<'_, T, C>,
    bank: u32,
    extent: Extent,
    limit: u32,
) -> Result<Vec<Option<ProgramInfo>>, Error> {
    let last = match extent {
        Extent::Known(slots) if slots > limit => return Err(scan_limit(bank.saturating_sub(1))),
        Extent::Known(slots) => slots,
        Extent::Open => limit,
    };
    let mut out = Vec::new();
    for slot in 1..=last {
        let at = Location::from_user(bank, slot);
        match (op::info(s, at).await, extent) {
            (Ok(info), _) => out.push(Some(info)),
            (Err(Error::DeviceStatus(op::VACANT)), _) => out.push(None),
            (Err(Error::DeviceStatus(op::OUT_OF_RANGE)), Extent::Known(slots)) => {
                return Err(Error::Enumeration {
                    bank: at.bank,
                    answered: at,
                    slots,
                })
            }
            (Err(Error::DeviceStatus(op::OUT_OF_RANGE)), Extent::Open) => {
                while matches!(out.last(), Some(None)) {
                    out.pop();
                }
                return Ok(out);
            }
            (Err(e), _) => return Err(e),
        }
    }
    match extent {
        Extent::Known(_) => Ok(out),
        Extent::Open => Err(scan_limit(bank.saturating_sub(1))),
    }
}

/// An object whose body is at most this many bytes, such as a program, a set list or a
/// smaller sample, is copied to this computer as bytes. A larger one, a piano or most
/// samples, is read into a file from [`Scratch`] a transfer chunk at a time.
const HELD_COPY: u32 = 1 << 20;

/// Copy `slots` of `class` to this computer in one session: each small object as bytes,
/// and each larger one into a file from `scratch`, a transfer chunk at a time.
async fn copy_all<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    slots: &[Location],
    scratch: &Scratch,
    emit: &Emit,
    fault: &mut Fault,
) -> Result<Option<String>, String> {
    let mut copied = 0;
    let read = device
        .read(class, async |s| {
            for &at in slots {
                let info = match op::info(s, at).await {
                    Ok(info) => info,
                    Err(Error::DeviceStatus(op::VACANT)) => {
                        let why = Purpose::Copy;
                        emit.send(DeviceEvent::Vacant { class, at, why });
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if info.body_len <= HELD_COPY {
                    let bytes = op::read_program(s, at).await?;
                    let origin = Origin::Device { class, at };
                    let why = Purpose::Copy;
                    emit.send(DeviceEvent::Got {
                        info,
                        origin,
                        bytes,
                        why,
                    });
                } else {
                    let file = fetch(s, class, at, &info, scratch).await?;
                    emit.send(DeviceEvent::Fetched(file));
                }
                copied += 1;
            }
            Ok(())
        })
        .await;
    read.map_err(spoil(fault, None))?;
    Ok(Some(format!(
        "copied {copied} of {} from {} in one pass",
        slots.len(),
        class.label()
    )))
}

/// Walk `roots` to everything a bundle of them holds, then copy it all to this computer.
async fn gather<T: Transport>(
    device: &mut Device<T>,
    roots: &[(ObjectClass, Location)],
    also: &[(ObjectClass, Location)],
    request: u64,
    scratch: &Scratch,
    emit: &Emit,
    fault: &mut Fault,
) -> Result<Option<String>, String> {
    let closure = drawbar_usb::bundle::closure(device, roots)
        .await
        .map_err(spoil(fault, None))?;
    for (class, at, deps) in &closure.objects {
        let (class, at, deps) = (*class, *at, deps.clone());
        emit.send(DeviceEvent::Deps { class, at, deps });
    }
    let mut slots: Vec<(ObjectClass, Location)> = closure.slots().collect();
    for slot in also {
        if !slots.contains(slot) {
            slots.push(*slot);
        }
    }
    let unfound = closure
        .unfound
        .iter()
        .map(|row| format!("{} “{}”", row.class.label(), row.name.trim_end()))
        .collect();
    emit.send(DeviceEvent::Gathered {
        request,
        slots: slots.clone(),
        unfound,
    });
    for class in [
        ObjectClass::SetList,
        ObjectClass::Program,
        ObjectClass::Piano,
        ObjectClass::Sample,
    ] {
        let of: Vec<Location> = slots
            .iter()
            .filter(|(held, _)| *held == class)
            .map(|(_, at)| *at)
            .collect();
        if !of.is_empty() {
            copy_all(device, class, &of, scratch, emit, fault).await?;
        }
    }
    Ok(Some(format!(
        "gathered {} objects for a bundle",
        slots.len()
    )))
}

/// Read the object `info` describes into a new file from `scratch`. A read that fails
/// leaves no file behind.
async fn fetch<T: Transport, C>(
    s: &mut Session<'_, T, C>,
    class: ObjectClass,
    at: Location,
    info: &ProgramInfo,
    scratch: &Scratch,
) -> Result<Fetched, Error> {
    let extension = info.format.trim_end_matches('\0');
    let name = format!("fetched-{}-{}.{extension}", at.bank, at.slot);
    let mut kept = scratch.create(&name).await.map_err(Error::Io)?;
    let read: Result<u32, Error> = async {
        let received = op::read_into(s, at, &mut kept).await?;
        kept.close().await?;
        kept.finish().await?;
        Ok(received.body_crc32)
    }
    .await;
    let file = match read {
        Ok(crc) => kept
            .outside()
            .await
            .map_err(Error::Io)
            .map(|file| (file, crc)),
        Err(e) => Err(e),
    };
    match file {
        Ok((file, crc)) => Ok(Fetched {
            class,
            at,
            name: entity_name(info),
            tag: extension.to_string(),
            len: u64::from(info.body_len) + drawbar_format::cbin::Generation::V1.body_start(),
            file,
            print: Print {
                crc,
                len: info.body_len,
            },
        }),
        Err(e) => {
            let _ = kept.remove().await;
            Err(e)
        }
    }
}

/// Read a slot's metadata and a complete CBIN file of what it holds.
async fn read_object<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    at: Location,
) -> Result<(ProgramInfo, Vec<u8>), Error> {
    device
        .read(class, async |s| {
            let info = op::info(s, at).await?;
            let file = op::read_program(s, at).await?;
            Ok((info, file))
        })
        .await
}

/// Select the panel's slot again where it is one of `written`, and say where the
/// panel is.
async fn reload<T: Transport>(
    device: &mut Device<T>,
    class: ObjectClass,
    written: &[Location],
) -> Result<Option<Location>, Error> {
    device
        .read(class, async |s| {
            // Status 1 means supported but empty.
            let focus = match op::focus(s).await {
                Ok(at) => Some(at),
                Err(Error::DeviceStatus(op::VACANT)) => None,
                Err(e) => return Err(e),
            };
            if let Some(at) = focus.filter(|at| written.contains(at)) {
                op::select(s, at).await?;
            }
            Ok(focus)
        })
        .await
}

/// Unix seconds, for the timestamp word `BEGIN_WRITE` carries.
fn unix_now() -> Result<u32, Error> {
    crate::work::unix_seconds().ok_or_else(|| {
        Error::InvalidArgument("system time does not fit the device protocol".into())
    })
}

/// Name a fetched entity after the name its slot reports.
pub(super) fn entity_name(info: &ProgramInfo) -> String {
    let name = info.name.trim();
    match name.is_empty() {
        true => "unnamed".to_string(),
        false => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ⚠️ A page whose drawbar.app was updated cannot start the worker that keeps a
    /// slot's occupant, and only reloading lets it replace one again.
    #[test]
    fn an_occupant_an_updated_page_cannot_keep_says_to_reload() {
        let why = unkeepable(&std::io::Error::other(crate::store::Outdated));
        assert_eq!(why, "drawbar was updated. Reload the page");
        let why = unkeepable(&std::io::Error::other("the disk is full"));
        assert_eq!(
            why,
            "there was nowhere on this computer to keep it: the disk is full"
        );
    }

    /// A backup no longer needed that cannot be deleted is a problem the log lists.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_backup_that_cannot_be_deleted_is_warned_of() {
        let dir = crate::testing::Temp::new();
        let scratch = Scratch::shelved_in(dir.at("shelf"));
        let kept = drawbar_usb::block_on(scratch.create("Grand.npno")).unwrap();
        std::fs::remove_file(kept.place()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let emit = Emit::new(tx, egui::Context::default());
        drawbar_usb::block_on(discard(Some(kept), &emit));

        let mut bench = crate::testing::Bench::new();
        bench.device.pretend(rx.try_recv().expect("it is said"));
        bench.land();
        assert_eq!(bench.log.problems(), 1);
        let said = &bench.log.last().unwrap().text;
        assert!(said.contains("could not be deleted"), "{said}");
    }

    #[test]
    fn a_nameless_slot_still_gets_a_label() {
        let named = |name: &str| {
            entity_name(&ProgramInfo {
                location: Location { bank: 0, slot: 0 },
                body_len: 121,
                format: "ne5p".into(),
                version: 4,
                crc32: None,
                modified: None,
                aux: u32::MAX,
                name: name.into(),
            })
        };
        assert_eq!(named("  "), "unnamed");
        assert_eq!(named(" Africa Split "), "Africa Split");
    }

    #[test]
    fn a_cursor_hit_in_an_open_bank_shapes_it_through_its_last_item() {
        let at = Location { bank: 0, slot: 7 };
        let found = [(
            at,
            ProgramInfo {
                location: at,
                body_len: 121,
                format: "ne5p".into(),
                version: 4,
                crc32: None,
                modified: None,
                aux: u32::MAX,
                name: "Africa Split".into(),
            },
        )];
        let planned = Planned {
            bank: NonZeroU32::new(1).expect("bank 1"),
            extent: Extent::Open,
        };

        let open = shape(&found, &planned, MOST_OCCUPIED).expect("an open bank takes it");
        assert_eq!(open.len(), 8, "through the last item and no further");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod wire_tests {
    use std::collections::VecDeque;
    use std::mem::size_of;
    use std::sync::mpsc::Receiver;

    use super::*;
    use crate::device::Purpose;
    use crate::ondisk::OnDisk;
    use drawbar_usb::wire::{cmd, ui, Dependency, Message, Service};
    use drawbar_usb::Transport;
    use std::sync::Arc;

    /// Minimal instrument state for exercising complete worker commands.
    struct Puppet {
        heard: Vec<Message>,
        replies: VecDeque<Vec<u8>>,
        info: u32,
        deaf: bool,
        banks: Vec<(&'static str, u32)>,
        /// The partition names it declares, in table order.
        partitions: [&'static str; 8],
        reports_geometry: bool,
        garbles_geometry: bool,
        filled: Option<Vec<(Location, &'static str)>>,
        enumerates: bool,
        focus: Option<Location>,
        refuses_first_write: bool,
        refuses_every_write: bool,
        hangs_up_on_delete: bool,
        /// Whether the body bytes a write carries are kept in [`Puppet::heard`]. A
        /// forgetful one keeps only their checksum and length.
        keeps_data: bool,
        data: drawbar_format::crc::Crc32Stream<'static>,
        data_len: u64,
        /// What every occupied slot reports holding: its body's length and format tag.
        /// A read of it answers [`occupant_byte`]s.
        occupant: (u32, &'static str),
        /// The checksum every occupied slot reports, `u32::MAX` for none.
        crc: u32,
        /// A folder whose files are taken down, by name, when the first delete is heard,
        /// and whose names are taken down at every read.
        watched: Option<std::path::PathBuf>,
        at_delete: Option<Vec<(String, Vec<u8>)>>,
        at_reads: Vec<Vec<String>>,
        /// A folder whose files each have a body byte changed when the second read is
        /// heard, as a disk that does not keep what was written changes them.
        spoiled: Option<std::path::PathBuf>,
        /// A folder removed when the first read is heard.
        pulled: Option<std::path::PathBuf>,
        /// What it answers for a slot's dependencies: the rows, or the status it refuses
        /// with. A slot not in here needs nothing.
        needs: Vec<(ObjectClass, Location, Result<Vec<Dependency>, u32>)>,
    }

    /// The Electro 5's partition names, which a default Puppet declares.
    const ELECTRO5_PARTITIONS: [&str; 8] = [
        "Piano (Native)",
        "Piano",
        "Samp Lib (Native)",
        "Samp Lib",
        "Program",
        "Set List",
        "Live",
        "Settings",
    ];

    /// The Electro 5's bank division, which a default Puppet uses.
    const EIGHT_BANKS: [(&str, u32); 8] = [
        ("Bank 1", 50),
        ("Bank 2", 50),
        ("Bank 3", 50),
        ("Bank 4", 50),
        ("Bank 5", 50),
        ("Bank 6", 50),
        ("Bank 7", 50),
        ("Bank 8", 50),
    ];

    impl Puppet {
        fn new(info: u32) -> Puppet {
            Puppet {
                heard: Vec::new(),
                replies: VecDeque::new(),
                info,
                deaf: false,
                banks: EIGHT_BANKS.to_vec(),
                partitions: ELECTRO5_PARTITIONS,
                reports_geometry: true,
                garbles_geometry: false,
                filled: None,
                enumerates: true,
                focus: None,
                refuses_first_write: false,
                refuses_every_write: false,
                hangs_up_on_delete: false,
                keeps_data: true,
                data: drawbar_format::crc::Crc32Stream::new(),
                data_len: 0,
                occupant: (121, "ne5p"),
                crc: u32::MAX,
                watched: None,
                at_delete: None,
                at_reads: Vec::new(),
                spoiled: None,
                pulled: None,
                needs: Vec::new(),
            }
        }

        /// Removes `dir` when it hears the first read, so nothing in it can be synced.
        #[cfg(unix)]
        fn pulling(mut self, dir: &crate::testing::Temp) -> Puppet {
            self.pulled = Some(dir.0.clone());
            self
        }

        /// Every occupied slot reports `crc` as its body's checksum.
        fn checksummed(mut self, crc: u32) -> Puppet {
            self.crc = crc;
            self
        }

        /// Takes down what `dir` holds when it hears the first delete, in
        /// [`Puppet::at_delete`], and its names at every read, in [`Puppet::at_reads`].
        fn watching(mut self, dir: &crate::testing::Temp) -> Puppet {
            self.watched = Some(dir.0.clone());
            self
        }

        /// Changes a body byte of each file in `dir` when it hears the second read.
        fn spoiling(mut self, dir: &crate::testing::Temp) -> Puppet {
            self.spoiled = Some(dir.0.clone());
            self
        }

        /// Every occupied slot holds a body of `len` bytes, as a file tagged `format`.
        fn holding(mut self, len: u32, format: &'static str) -> Puppet {
            self.occupant = (len, format);
            self
        }

        /// Whether `msg` is a chunk of a write the instrument does not answer: every chunk
        /// but the one that ends the body `BEGIN_WRITE` announced.
        fn unacknowledged(&self, msg: &Message) -> bool {
            let word = |args: &[u8], at: usize| {
                u32::from_be_bytes(args[at..at + 4].try_into().expect("four bytes"))
            };
            let program =
                |command| msg.command == command && matches!(msg.service, Service::Program);
            if !program(cmd::WRITE_DATA) {
                return false;
            }
            let announced = self
                .heard
                .iter()
                .rev()
                .find(|heard| {
                    heard.command == cmd::BEGIN_WRITE && matches!(heard.service, Service::Program)
                })
                .map(|begin| word(&begin.args, 8));
            let end = word(&msg.args, 8) + word(&msg.args, 12);
            announced.is_some_and(|len| end < len)
        }

        /// Keep only the checksum and length of what each write carries, so a write
        /// as large as a library holds nothing of it.
        fn forgetful(mut self) -> Puppet {
            self.keeps_data = false;
            self
        }

        fn deaf() -> Puppet {
            Puppet {
                deaf: true,
                ..Puppet::new(1)
            }
        }

        fn stocked(banks: &[(&'static str, u32)], filled: &[(Location, &'static str)]) -> Puppet {
            Puppet {
                banks: banks.to_vec(),
                filled: Some(filled.to_vec()),
                ..Puppet::new(1)
            }
        }

        fn mute_about_geometry(mut self) -> Puppet {
            self.reports_geometry = false;
            self
        }

        /// Declares the Electro 5's partitions with Program and Set List traded.
        fn laid_out_otherwise(mut self) -> Puppet {
            self.partitions.swap(4, 5);
            self
        }

        fn garbling_geometry(mut self) -> Puppet {
            self.garbles_geometry = true;
            self
        }

        fn no_enumeration(mut self) -> Puppet {
            self.enumerates = false;
            self
        }

        fn focused_on(mut self, at: Location) -> Puppet {
            self.focus = Some(at);
            self
        }

        fn refusing_the_first_write(mut self) -> Puppet {
            self.refuses_first_write = true;
            self
        }

        /// Refuses the restore as well, which leaves the occupant in the file it was read
        /// into.
        fn refusing_every_write(mut self) -> Puppet {
            self.refuses_every_write = true;
            self
        }

        /// Stops answering once it hears a delete, which leaves the delete's fate unknown.
        fn hanging_up_on_delete(mut self) -> Puppet {
            self.hangs_up_on_delete = true;
            self
        }

        fn holds(&self, at: Location) -> Option<&'static str> {
            self.filled
                .as_ref()?
                .iter()
                .find(|(held, _)| *held == at)
                .map(|(_, name)| *name)
        }

        /// The class the session last opened is for.
        fn class(&self) -> Option<ObjectClass> {
            let mut heard = self.heard.iter().rev();
            let open = heard.find(|msg| {
                msg.command == cmd::SESSION_OPEN && matches!(msg.service, Service::Program)
            })?;
            let index = u32::from_be_bytes(open.args[..4].try_into().ok()?);
            ObjectClass::of_partition(self.partitions.get(index as usize)?)
        }

        /// Program and UI services reuse command numbers, so only answer Program frames.
        fn answer(&self, msg: &Message) -> Option<(u32, Vec<u8>)> {
            if !matches!(msg.service, Service::Program) {
                return None;
            }
            let at = || Location {
                bank: u32::from_be_bytes(msg.args[0..4].try_into().unwrap()),
                slot: u32::from_be_bytes(msg.args[4..8].try_into().unwrap()),
            };
            match msg.command {
                cmd::BEGIN_WRITE if self.refuses_every_write => Some((4, Vec::new())),
                cmd::BEGIN_WRITE
                    if self.refuses_first_write
                        && !self.heard.iter().any(|m| m.command == cmd::BEGIN_WRITE) =>
                {
                    Some((4, Vec::new()))
                }
                cmd::PARTITIONS => Some((0, partition_table(&self.partitions))),
                // Five words in the order `drawbar_usb::wire::Status` decodes them.
                cmd::STATUS => {
                    let count = self.filled.as_ref().map_or(0, Vec::len) as u32;
                    let total: u32 = self.banks.iter().map(|(_, slots)| slots).sum();
                    // One unit per item, so `Status::slots()` returns the total bank
                    // capacity.
                    Some((0, words(&[count, total.saturating_sub(count), count, 0, 0])))
                }
                cmd::BANKS if !self.reports_geometry => Some((2, Vec::new())),
                cmd::BANKS if self.garbles_geometry => Some((0, vec![0xff, 0xff])),
                cmd::BANKS => {
                    let mut p = msg.args[0..4].to_vec();
                    p.push(self.banks.len() as u8);
                    for (name, slots) in &self.banks {
                        p.extend_from_slice(&(name.len() as u32).to_be_bytes());
                        p.extend_from_slice(name.as_bytes());
                        p.extend_from_slice(&slots.to_be_bytes());
                    }
                    Some((0, p))
                }
                cmd::FOCUS => match self.focus {
                    Some(at) => Some((0, words(&[at.bank, at.slot]))),
                    None => Some((1, Vec::new())),
                },
                cmd::NEXT_SLOT if !self.enumerates => Some((op::ENUMERATION_DISABLED, Vec::new())),
                cmd::NEXT_SLOT => {
                    let from = at();
                    // Third word is the direction, which `op::next_occupied` always
                    // sends because the instrument answers its absence with
                    // `op::ENUMERATION_DISABLED`.
                    let Some(dir) = msg.args.get(8..12) else {
                        return Some((op::ENUMERATION_DISABLED, Vec::new()));
                    };
                    let backward = u32::from_be_bytes(dir.try_into().unwrap()) == 1;
                    let in_bank = self
                        .filled
                        .as_ref()
                        .into_iter()
                        .flatten()
                        .filter_map(|(held, _)| (held.bank == from.bank).then_some(held.slot));
                    let hit = if backward {
                        in_bank
                            .filter(|s| from.slot == op::SLOT_BOUNDARY || *s < from.slot)
                            .max()
                    } else {
                        in_bank
                            .filter(|s| from.slot == op::SLOT_BOUNDARY || *s > from.slot)
                            .min()
                    };
                    match hit {
                        Some(slot) => Some((0, words(&[from.bank, slot]))),
                        None => Some((1, words(&[from.bank, op::SLOT_BOUNDARY]))),
                    }
                }
                cmd::READ => {
                    let (offset, want) = (
                        u32::from_be_bytes(msg.args[8..12].try_into().unwrap()),
                        u32::from_be_bytes(msg.args[12..16].try_into().unwrap()),
                    );
                    let at = at();
                    let mut p = words(&[at.bank, at.slot, offset, want]);
                    p.extend((offset..offset + want).map(occupant_byte));
                    Some((0, p))
                }
                cmd::DEPENDENCIES => {
                    let at = at();
                    let class = self.class();
                    let mut needs = self.needs.iter();
                    let listed = needs.find(|(of, held, _)| Some(*of) == class && *held == at);
                    Some(match listed.map(|(.., answer)| answer) {
                        Some(Ok(rows)) => (0, dependency_list(at, rows)),
                        Some(Err(status)) => (*status, Vec::new()),
                        None => (0, dependency_list(at, &[])),
                    })
                }
                cmd::INFO => {
                    let at = at();
                    // Confirmed on hardware.
                    // Status 3 marks the address-space boundary for geometry-free walks.
                    let capacity = self.banks.get(at.bank as usize).map(|(_, slots)| *slots);
                    if capacity.is_none_or(|slots| at.slot >= slots) {
                        return Some((3, Vec::new()));
                    }
                    match &self.filled {
                        Some(_) => match self.holds(at) {
                            Some(name) => {
                                Some((0, info_payload(at, name, self.occupant, self.crc)))
                            }
                            None => Some((1, Vec::new())),
                        },
                        None => match self.info {
                            0 => Some((0, info_payload(at, "something", self.occupant, self.crc))),
                            status => Some((status, Vec::new())),
                        },
                    }
                }
                _ => None,
            }
        }

        /// Program and UI services reuse command numbers, so return Program frames only.
        fn commands(&self) -> Vec<u32> {
            self.heard
                .iter()
                .filter(|msg| matches!(msg.service, Service::Program))
                .map(|msg| msg.command)
                .collect()
        }

        fn first(&self, command: u32) -> Option<&Message> {
            self.heard.iter().find(|msg| msg.command == command)
        }
    }

    /// Where a type-1 file's body starts, behind its header.
    const BODY_START: usize = 0x2c;

    /// The names in `dir`, sorted.
    fn listed(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("the watched folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into()
            })
            .collect();
        names.sort();
        names
    }

    fn words(of: &[u32]) -> Vec<u8> {
        of.iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    /// Encode `names` as a partition table, each with the allocation unit its name's class
    /// reports.
    fn partition_table(names: &[&str]) -> Vec<u8> {
        const UNREAD_FIELDS: usize = 25;

        let mut p = vec![names.len() as u8];
        for name in names {
            p.extend_from_slice(&(name.len() as u32).to_be_bytes());
            p.extend_from_slice(name.as_bytes());
            let library = ObjectClass::of_partition(name).is_some_and(ObjectClass::is_library);
            let unit: u32 = match library {
                true => 131_064,
                false => 1,
            };
            p.extend_from_slice(&unit.to_be_bytes());
            p.resize(p.len() + UNREAD_FIELDS, 0);
        }
        p
    }

    /// Encode `rows` as the dependency list of the slot at `at`, each class by its row in
    /// [`ELECTRO5_PARTITIONS`].
    fn dependency_list(at: Location, rows: &[Dependency]) -> Vec<u8> {
        let mut p = words(&[at.bank, at.slot, rows.len() as u32]);
        for row in rows {
            let class = ELECTRO5_PARTITIONS
                .iter()
                .position(|name| ObjectClass::of_partition(name) == Some(row.class))
                .expect("a class the Electro 5 declares");
            p.push(row.flag);
            p.extend(words(&[0, class as u32, row.id, row.name.len() as u32]));
            p.extend_from_slice(row.name.as_bytes());
            let held = row.location.unwrap_or(Location { bank: 0, slot: 0 });
            p.extend(words(&[
                row.location.is_some().into(),
                held.bank,
                held.slot,
            ]));
        }
        p
    }

    /// The byte at `offset` of every occupant's body: every chunk differs, so a chunk put
    /// back at the wrong offset is caught.
    fn occupant_byte(offset: u32) -> u8 {
        (offset.wrapping_mul(2_654_435_761) >> 24) as u8
    }

    /// An occupant's body of `len` bytes, a chunk at a time, as its CRC-32.
    fn occupant_crc(len: u32) -> u32 {
        let mut crc = drawbar_format::crc::Crc32Stream::new();
        let mut chunk = Vec::with_capacity(1 << 16);
        for start in (0..len).step_by(1 << 16) {
            chunk.clear();
            chunk.extend((start..len.min(start + (1 << 16))).map(occupant_byte));
            crc.update(&chunk);
        }
        crc.value()
    }

    /// The schema version every occupant reports.
    const OCCUPANT_VERSION: u32 = 4;

    fn info_payload(at: Location, name: &str, (len, format): (u32, &str), crc: u32) -> Vec<u8> {
        let mut p = words(&[at.bank, at.slot, len]);
        p.extend_from_slice(format.as_bytes());
        p.extend_from_slice(&words(&[
            OCCUPANT_VERSION,
            u32::MAX,
            u32::MAX,
            name.len() as u32,
        ]));
        p.extend_from_slice(name.as_bytes());
        p.extend_from_slice(&crc.to_be_bytes());
        p
    }

    impl Transport for Puppet {
        async fn write(&mut self, buf: &[u8]) -> drawbar_usb::Result<()> {
            let msg = Message::decode(buf)?;
            let spoken = matches!(msg.service, Service::Ui)
                && matches!(msg.command, ui::LABEL | ui::PERCENT)
                || self.unacknowledged(&msg);
            let (status, payload) = match self.answer(&msg) {
                Some(answered) => answered,
                None => (0, vec![0; 32]),
            };
            if !spoken {
                let mut args = status.to_be_bytes().to_vec();
                args.extend_from_slice(&payload);
                self.replies.push_back(
                    Message::new(msg.service, msg.subsystem, msg.command + 1, args).encode(),
                );
            }
            let read = matches!(msg.service, Service::Program) && msg.command == cmd::READ;
            if let Some(dir) = self.pulled.take_if(|_| read) {
                std::fs::remove_dir_all(dir).expect("the pulled folder");
            }
            if let (true, Some(dir)) = (read, &self.watched) {
                self.at_reads.push(listed(dir));
            }
            let again = read
                && self.heard.iter().any(|heard| {
                    heard.command == cmd::READ && matches!(heard.service, Service::Program)
                });
            if let Some(dir) = self.spoiled.take_if(|_| again) {
                for name in listed(&dir) {
                    let path = dir.join(name);
                    let mut bytes = std::fs::read(&path).expect("a file reads");
                    if let Some(byte) = bytes.get_mut(BODY_START) {
                        *byte ^= 0xff;
                        std::fs::write(&path, bytes).expect("a file writes");
                    }
                }
            }
            let delete = matches!(msg.service, Service::Program) && msg.command == cmd::DELETE;
            self.deaf |= self.hangs_up_on_delete && delete;
            if let (true, Some(filled)) = (delete, &mut self.filled) {
                filled.retain(|(at, _)| msg.args[..8] != words(&[at.bank, at.slot])[..]);
            }
            if let (true, Some(dir), None) = (delete, &self.watched, &self.at_delete) {
                let mut held: Vec<_> = std::fs::read_dir(dir)
                    .expect("the watched folder")
                    .map(|entry| {
                        let path = entry.expect("an entry").path();
                        let name = path.file_name().unwrap().to_string_lossy().into_owned();
                        (name, std::fs::read(&path).expect("a file reads"))
                    })
                    .collect();
                held.sort();
                self.at_delete = Some(held);
            }
            let mut msg = msg;
            if msg.command == cmd::WRITE_DATA && matches!(msg.service, Service::Program) {
                // The address, the offset and the length, then the chunk.
                let chunk = &msg.args[16..];
                self.data.update(chunk);
                self.data_len += chunk.len() as u64;
                if !self.keeps_data {
                    msg.args.truncate(16);
                }
            }
            self.heard.push(msg);
            Ok(())
        }

        async fn read(&mut self, _max: usize) -> drawbar_usb::Result<Vec<u8>> {
            if self.deaf {
                return Err(Error::Transport("the device stopped answering".into()));
            }
            self.replies
                .pop_front()
                .ok_or_else(|| Error::Transport("nothing to read".into()))
        }
    }

    fn a_program() -> Vec<u8> {
        let ctx = egui::Context::default();
        let mut workspace = crate::workspace::Workspace::new(ctx);
        let mut log = crate::log::Log::default();
        let id = workspace
            .create(crate::workspace::Fresh::Program, &mut log)
            .expect("a fresh default");
        workspace.get(id).expect("just made").bytes.to_vec()
    }

    fn put_a_program(at: Location, expect: Expect) -> DeviceCmd {
        DeviceCmd::Put {
            id: 1,
            class: ObjectClass::Program,
            at,
            name: "Africa-Split.ne5p".into(),
            payload: Payload::Bytes(a_program()),
            expect,
        }
    }

    /// [`drive_keeping`], keeping occupants in a folder of the test's own.
    fn drive(puppet: &mut Puppet, cmd: DeviceCmd) -> (Flow, Receiver<DeviceEvent>) {
        let dir = crate::testing::Temp::new();
        drive_keeping(puppet, cmd, &scratch_in(&dir))
    }

    /// Run `cmd`, keeping a replaced occupant in `scratch`.
    fn drive_keeping(
        puppet: &mut Puppet,
        cmd: DeviceCmd,
        scratch: &Scratch,
    ) -> (Flow, Receiver<DeviceEvent>) {
        let (tx, events) = std::sync::mpsc::channel();
        let emit = Emit::new(tx, egui::Context::default());
        let lent = std::mem::replace(puppet, Puppet::new(1));
        let mut device = Device::new(lent);
        let flow = drawbar_usb::block_on(run(&mut device, cmd, scratch, &emit));
        *puppet = device.into_transport();
        (flow, events)
    }

    fn written_names(device: &Puppet) -> Vec<String> {
        device
            .heard
            .iter()
            .filter(|msg| msg.command == cmd::BEGIN_WRITE)
            .map(|msg| {
                let name_arg = &msg.args[6 * size_of::<u32>()..];
                let (len, name) = name_arg.split_at(size_of::<u32>());
                let len = u32::from_be_bytes(len.try_into().expect("four bytes")) as usize;
                assert_eq!(name.len(), len, "the name is length-prefixed");
                String::from_utf8(name.to_vec()).expect("a name is UTF-8")
            })
            .collect()
    }

    fn written_name(device: &Puppet) -> String {
        let mut names = written_names(device);
        assert_eq!(names.len(), 1, "one write");
        names.remove(0)
    }

    /// A read of a slot the instrument reports empty is an answer, not a fault: the
    /// queue needs to hear that the slot is empty to stop waiting on it.
    #[test]
    fn a_read_of_an_empty_slot_is_forwarded_as_vacant() {
        let at = Location { bank: 0, slot: 3 };
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[]);
        let (_, events) = drive(
            &mut device,
            DeviceCmd::Get {
                class: ObjectClass::Program,
                at,
                why: Purpose::Compare,
            },
        );

        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert!(
            said.iter().any(|event| matches!(
                event,
                DeviceEvent::Vacant {
                    at: empty,
                    why: Purpose::Compare,
                    ..
                } if *empty == at
            )),
            "the empty slot was reported"
        );
        assert!(
            !said
                .iter()
                .any(|event| matches!(event, DeviceEvent::OpFailed(_) | DeviceEvent::Got { .. })),
            "and neither failed nor handed anything back"
        );
    }

    #[test]
    fn a_put_names_the_slot_in_the_write_itself() {
        let at = Location { bank: 6, slot: 3 };
        for class in [ObjectClass::Program, ObjectClass::Sample] {
            let mut device = Puppet::new(1);
            let (flow, _) = drive(
                &mut device,
                DeviceCmd::Put {
                    id: 1,
                    class,
                    at,
                    name: "Africa-Split.ne5p".into(),
                    payload: Payload::Bytes(a_program()),
                    expect: Expect::Vacant,
                },
            );

            assert!(flow == Flow::Continue, "the instrument is still there");
            assert_eq!(written_name(&device), "Africa-Split", "{}", class.label());
            assert_eq!(
                counted(&device, cmd::RENAME),
                0,
                "no follow-up rename for {}",
                class.label()
            );
        }
    }

    #[test]
    fn a_select_reports_where_it_left_the_panel() {
        let at = Location { bank: 6, slot: 3 };
        let mut device = Puppet::new(1);
        let (flow, events) = drive(
            &mut device,
            DeviceCmd::Select {
                class: ObjectClass::Program,
                at,
            },
        );

        assert!(flow == Flow::Continue, "the instrument is still there");
        assert!(
            events.try_iter().any(|event| matches!(
                event,
                DeviceEvent::Focus {
                    class: ObjectClass::Program,
                    at: Some(loaded)
                } if loaded == at
            )),
            "the select said nothing about the panel"
        );
    }

    /// A reload selects the written slot only where the panel is still on it. A panel
    /// turned elsewhere since the last walk keeps its slot and the edits made there.
    #[test]
    fn a_reload_selects_only_the_written_slot_the_panel_is_on() {
        let written = Location { bank: 6, slot: 3 };
        let turned = Location { bank: 2, slot: 1 };

        let reloaded = |panel: Option<Location>| {
            let mut device = Puppet::new(1);
            if let Some(panel) = panel {
                device = device.focused_on(panel);
            }
            let (flow, events) = drive(
                &mut device,
                DeviceCmd::Reload {
                    class: ObjectClass::Program,
                    written: vec![Location { bank: 0, slot: 0 }, written],
                },
            );
            assert!(flow == Flow::Continue, "the instrument is still there");
            let focus = events.try_iter().find_map(|event| match event {
                DeviceEvent::Focus { at, .. } => Some(at),
                _ => None,
            });
            let selected = device.first(cmd::SELECT).map(|msg| Location {
                bank: u32::from_be_bytes(msg.args[0..4].try_into().unwrap()),
                slot: u32::from_be_bytes(msg.args[4..8].try_into().unwrap()),
            });
            (selected, focus)
        };

        assert_eq!(
            reloaded(Some(written)),
            (Some(written), Some(Some(written)))
        );
        assert_eq!(
            reloaded(Some(turned)),
            (None, Some(Some(turned))),
            "the panel was turned to another slot"
        );
        assert_eq!(
            reloaded(None),
            (None, Some(None)),
            "the panel has nothing loaded"
        );
    }

    #[test]
    fn a_restore_puts_the_occupants_own_name_back() {
        let at = Location { bank: 0, slot: 3 };
        let mut device =
            Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]).refusing_the_first_write();
        let (_, events) = drive(&mut device, put_a_program(at, holds("Squabble B", 121)));

        assert_eq!(written_names(&device), ["Africa-Split", "Squabble B"]);
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert_eq!(
            failures(&said).len(),
            1,
            "one refusal is one failure: {:?}",
            failures(&said)
        );
    }

    /// A write that fails and cannot be put back is still one failure, and the occupant
    /// it displaced is kept in one place only: the file it was read into, which goes into
    /// the library. Nothing hands it on a second time.
    #[test]
    fn an_occupant_that_cannot_be_restored_is_kept_once() {
        let at = Location { bank: 0, slot: 3 };
        let dir = crate::testing::Temp::new();
        let mut device =
            Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]).refusing_every_write();
        let (flow, events) = drive_keeping(
            &mut device,
            put_a_program(at, holds("Squabble B", 121)),
            &scratch_in(&dir),
        );
        assert!(flow == Flow::Continue, "a refusal is not a disconnection");

        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert_eq!(
            handed_on(&said),
            [dir.at("drawbar-rescued-1-4 (Squabble B).ne5p")]
        );
        assert_eq!(dir.names(""), ["drawbar-rescued-1-4 (Squabble B).ne5p"]);
        assert_eq!(
            failures(&said).len(),
            1,
            "one refusal is one failure: {:?}",
            failures(&said)
        );
    }

    /// Where each occupant a put displaced went: the file each [`DeviceEvent::Kept`]
    /// names.
    fn handed_on(said: &[DeviceEvent]) -> Vec<std::path::PathBuf> {
        said.iter()
            .filter_map(|event| match event {
                DeviceEvent::Kept { place, .. } => Some(place.into()),
                _ => None,
            })
            .collect()
    }

    /// ⚠️ From the delete until the write lands, the slot is empty. A process that dies
    /// there runs no restore and hands nothing on, so the occupant, however small, must
    /// already be a whole file on disk when the delete is sent, and gone once the write
    /// lands.
    #[test]
    fn a_program_is_on_disk_before_its_slot_is_emptied() {
        let at = Location { bank: 0, slot: 3 };
        let dir = crate::testing::Temp::new();
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]).watching(&dir);
        let (flow, _) = drive_keeping(
            &mut device,
            put_a_program(at, holds("Squabble B", 121)),
            &scratch_in(&dir),
        );
        assert!(flow == Flow::Continue);

        let held = device.at_delete.clone().expect("a delete was sent");
        let names: Vec<&str> = held.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["drawbar-rescued-1-4 (Squabble B).ne5p"]);
        let (len, format) = device.occupant;
        let occupant =
            envelope::wrap(format, at, OCCUPANT_VERSION, u32::MAX, &occupant_body(len)).unwrap();
        assert!(held[0].1 == occupant, "the file is the occupant's");
        assert_eq!(dir.names(""), Vec::<String>::new(), "let go once written");
    }

    /// ⚠️ A process that dies while the occupant is read back leaves part of it in a
    /// file, and the slot as it was. Until the read is whole that file has a partial name,
    /// which is never offered as the slot's copy, and the delete waits for it to take its
    /// own.
    #[test]
    fn the_slot_is_deleted_only_after_its_rescue_is_complete() {
        let len = 3 * 32720 + 5;
        let at = Location { bank: 0, slot: 3 };
        let dir = crate::testing::Temp::new();
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")])
            .holding(len, "ne5p")
            .watching(&dir);
        let (flow, _) = drive_keeping(
            &mut device,
            put_a_program(at, holds("Squabble B", len)),
            &scratch_in(&dir),
        );
        assert!(flow == Flow::Continue);

        assert_eq!(device.at_reads.len(), 4, "a read of four chunks");
        for names in &device.at_reads {
            assert_eq!(names, &["drawbar-rescued-1-4 (Squabble B).ne5p.partial"]);
        }
        let held = device.at_delete.clone().expect("a delete was sent");
        let names: Vec<&str> = held.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["drawbar-rescued-1-4 (Squabble B).ne5p"]);
        let occupant =
            envelope::wrap("ne5p", at, OCCUPANT_VERSION, u32::MAX, &occupant_body(len)).unwrap();
        assert!(held[0].1 == occupant, "the file is the occupant's, whole");
    }

    /// A backup that does not read back off the disk as it was read off the instrument is
    /// not a copy of the slot, so the slot is left alone and the file is let go.
    #[test]
    fn a_backup_that_does_not_read_back_whole_leaves_the_slot_alone() {
        let at = Location { bank: 0, slot: 3 };
        let dir = crate::testing::Temp::new();
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")])
            .holding(2 * 32720, "ne5p")
            .spoiling(&dir);
        let (flow, events) = drive_keeping(
            &mut device,
            put_a_program(at, holds("Squabble B", 2 * 32720)),
            &scratch_in(&dir),
        );
        assert!(flow == Flow::Continue);

        assert_eq!(counted(&device, cmd::DELETE), 0, "nothing was deleted");
        assert_eq!(counted(&device, cmd::BEGIN_WRITE), 0, "nothing was written");
        let said = refused(events);
        assert!(said.contains("left alone"), "{said}");
        assert_eq!(dir.names(""), Vec::<String>::new(), "the file is let go");
    }

    /// ⚠️ The backup's entry in its folder must reach the disk before the delete, or a
    /// power cut loses the file with it. A folder that cannot be synced leaves the slot
    /// alone.
    #[cfg(unix)]
    #[test]
    fn a_backup_whose_folder_cannot_be_synced_stops_the_put_before_the_delete() {
        let at = Location { bank: 0, slot: 3 };
        let dir = crate::testing::Temp::new();
        let scratch = Scratch::default();
        scratch.keep_in(Some(dir.at("tmp")));
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]).pulling(&dir);
        let (flow, events) = drive_keeping(
            &mut device,
            put_a_program(at, holds("Squabble B", 121)),
            &scratch,
        );
        assert!(flow == Flow::Continue);

        assert_eq!(counted(&device, cmd::DELETE), 0, "nothing was deleted");
        assert_eq!(counted(&device, cmd::BEGIN_WRITE), 0, "nothing was written");
        let said = refused(events);
        assert!(said.contains("left alone"), "{said}");
    }

    #[test]
    fn an_occupant_whose_delete_went_unanswered_is_kept() {
        let at = Location { bank: 0, slot: 3 };
        let mut device =
            Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]).hanging_up_on_delete();
        let dir = crate::testing::Temp::new();
        let (flow, events) = drive_keeping(
            &mut device,
            put_a_program(at, holds("Squabble B", 121)),
            &scratch_in(&dir),
        );
        assert!(flow == Flow::Lost, "the instrument stopped answering");

        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert_eq!(
            handed_on(&said),
            [dir.at("drawbar-rescued-1-4 (Squabble B).ne5p")]
        );
        let failed = failures(&said);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("may have been deleted"), "{}", failed[0]);
        assert_eq!(counted(&device, cmd::BEGIN_WRITE), 0, "nothing was written");
    }

    /// Every item logs its own line, but the batch reports success once.
    #[test]
    fn a_batch_succeeds_once_however_many_items_it_carries() {
        let bytes = a_program();
        let item = |slot, name: &str| Outgoing {
            id: slot as u64,
            at: Location { bank: 6, slot },
            name: name.into(),
            payload: Payload::Bytes(bytes.clone()),
            expect: Expect::Vacant,
        };
        let mut device = Puppet::new(1);
        let (flow, events) = drive(
            &mut device,
            DeviceCmd::SendAll {
                class: ObjectClass::Program,
                items: vec![item(3, "Africa-Split.ne5p"), item(4, "Squabble-B.ne5p")],
            },
        );
        assert!(flow == Flow::Continue);

        let said: Vec<DeviceEvent> = events.try_iter().collect();
        let landed: Vec<&str> = said
            .iter()
            .filter_map(|event| match event {
                DeviceEvent::OpOk(note) => Some(note.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(landed.len(), 1, "{landed:?}");
        assert!(landed[0].contains("wrote 2 of 2"), "{}", landed[0]);
        let sent = said
            .iter()
            .filter(|event| matches!(event, DeviceEvent::Sent { .. }))
            .count();
        assert_eq!(sent, 2, "each item was reported sent");
    }

    /// A slot given a name it cannot hold reads as empty, whatever it holds.
    #[test]
    fn a_program_is_written_under_a_name_its_slot_can_hold() {
        fn written(file: &str, held: Option<&'static str>) -> String {
            let at = Location { bank: 0, slot: 2 };
            let slots: Vec<_> = held.map(|held| (at, held)).into_iter().collect();
            let mut puppet = Puppet::stocked(&[("Bank 1", 50)], &slots);
            let put = DeviceCmd::Put {
                id: 1,
                class: ObjectClass::Program,
                at,
                name: file.into(),
                payload: Payload::Bytes(a_program()),
                expect: held.map_or(Expect::Vacant, |held| holds(held, 121)),
            };
            drive(&mut puppet, put);
            written_name(&puppet)
        }
        assert_eq!(written("Bass 2.0.ne5p", None), "Bass 2-0");
        assert_eq!(written("Grand (2).ne5p", None), "Grand 2");
        assert_eq!(written("\u{97f3}.ne5p", None), "", "listed, with no name");
        assert_eq!(written("\u{97f3}.ne5p", Some("Africa")), "Africa");
        let long = "Longer than sixteen";
        assert_eq!(written(long, Some("Africa")), "Longer than sixt");
        assert_eq!(written(long, Some(long)), long, "a name it already has");
    }

    #[test]
    fn a_put_into_a_buffer_class_never_deletes_the_slot() {
        let at = Location { bank: 0, slot: 2 };
        let put = |class, name| DeviceCmd::Put {
            id: 1,
            class,
            at,
            name: "Africa-Split.ne5p".into(),
            payload: Payload::Bytes(a_program()),
            expect: holds(name, 121),
        };

        let mut live = Puppet::stocked(&[("Live", 3)], &[(at, "Live 3")]);
        let (flow, _) = drive(&mut live, put(ObjectClass::Live, "Live 3"));
        assert!(flow == Flow::Continue, "the instrument is still there");
        assert_eq!(counted(&live, cmd::DELETE), 0, "nothing was emptied");
        assert_eq!(counted(&live, cmd::BEGIN_WRITE), 1, "and the bytes went");

        let mut program = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Africa")]);
        drive(&mut program, put(ObjectClass::Program, "Africa"));
        assert_eq!(
            counted(&program, cmd::DELETE),
            1,
            "a class that refuses an occupied slot still makes room"
        );
    }

    #[test]
    fn a_class_that_stores_no_name_is_not_reported_as_named() {
        let at = Location { bank: 0, slot: 2 };
        let mut device = Puppet::stocked(&[("Live", 3)], &[(at, "Live 3")]);
        let (flow, _) = drive(
            &mut device,
            DeviceCmd::Put {
                id: 1,
                class: ObjectClass::Live,
                at,
                name: "Africa-Split.ne5l".into(),
                payload: Payload::Bytes(a_program()),
                expect: holds("Live 3", 121),
            },
        );
        assert!(flow == Flow::Continue);
        assert!(device.first(cmd::WRITE_DATA).is_some(), "the bytes went");
        let told = wrote(ObjectClass::Live, at, "Africa-Split.ne5l", "Africa-Split");
        assert!(!told.contains("named"), "{told}");
    }

    #[test]
    fn a_nameless_asset_still_gets_its_bytes_written() {
        let mut device = Puppet::new(1);
        let (flow, _) = drive(
            &mut device,
            DeviceCmd::Put {
                id: 1,
                class: ObjectClass::Program,
                at: Location { bank: 6, slot: 3 },
                name: "   ".into(),
                payload: Payload::Bytes(a_program()),
                expect: Expect::Vacant,
            },
        );
        assert!(flow == Flow::Continue);
        assert!(device.first(cmd::WRITE_DATA).is_some(), "the bytes went");
        assert_eq!(written_name(&device), "", "nothing to name it");
    }

    #[test]
    fn a_nameless_asset_leaves_the_slots_name_alone() {
        let at = Location { bank: 0, slot: 3 };
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]);
        drive(
            &mut device,
            DeviceCmd::Put {
                id: 1,
                class: ObjectClass::Program,
                at,
                name: "   ".into(),
                payload: Payload::Bytes(a_program()),
                expect: holds("Squabble B", 121),
            },
        );

        assert_eq!(written_name(&device), "Squabble B");
    }

    #[test]
    fn every_item_of_a_batch_is_named() {
        let bytes = a_program();
        let item = |slot, name: &str| Outgoing {
            id: slot as u64,
            at: Location { bank: 6, slot },
            name: name.into(),
            payload: Payload::Bytes(bytes.clone()),
            expect: Expect::Vacant,
        };
        let mut device = Puppet::new(1);
        let (flow, _) = drive(
            &mut device,
            DeviceCmd::SendAll {
                class: ObjectClass::Program,
                items: vec![item(3, "Africa-Split.ne5p"), item(4, "Squabble-B.ne5p")],
            },
        );
        assert!(flow == Flow::Continue);
        assert_eq!(
            written_names(&device),
            ["Africa-Split", "Squabble-B"],
            "one name per item"
        );
        // The geometry read opens no session, and one destructive session holds the pair.
        let opens = device
            .commands()
            .into_iter()
            .filter(|command| *command == cmd::SESSION_OPEN)
            .count();
        assert_eq!(opens, 1);
    }

    /// A program write to `at` that expects to find `expect` there.
    fn put_expecting(at: Location, expect: Expect) -> DeviceCmd {
        DeviceCmd::Put {
            id: 1,
            class: ObjectClass::Program,
            at,
            name: "Africa-Split.ne5p".into(),
            payload: Payload::Bytes(a_program()),
            expect,
        }
    }

    /// Each [`DeviceEvent::Changed`] as the item's id and the name its slot holds now.
    fn changed(said: &[DeviceEvent]) -> Vec<(u64, Option<String>)> {
        said.iter()
            .filter_map(|event| match event {
                DeviceEvent::Changed { id, holds, .. } => {
                    Some((*id, holds.as_ref().map(|info| info.name.clone())))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_put_whose_slot_is_not_as_expected_changes_nothing_and_says_what_it_holds() {
        let at = Location { bank: 0, slot: 3 };
        let held = || Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]);
        let empty = || Puppet::stocked(&[("Bank 1", 50)], &[]);
        let summed = |crc| Expect::Holds {
            crc: Some(crc),
            len: 121,
            name: "Squabble B".into(),
        };
        let squabble = Some("Squabble B");
        let crc = occupant_crc(121);
        let cases = [
            (
                "another checksum",
                held().checksummed(crc),
                summed(!crc),
                squabble,
            ),
            ("another name", held(), holds("Squabble A", 121), squabble),
            ("another length", held(), holds("Squabble B", 120), squabble),
            ("emptied", empty(), holds("Squabble B", 121), None),
            ("filled", held(), Expect::Vacant, squabble),
        ];
        for (case, mut device, expect, now) in cases {
            let (flow, events) = drive(&mut device, put_expecting(at, expect));
            assert!(flow == Flow::Continue, "{case}");

            for (command, what) in [(cmd::READ, "read"), (cmd::DELETE, "deleted")] {
                assert_eq!(counted(&device, command), 0, "{case}: nothing was {what}");
            }
            assert_eq!(
                counted(&device, cmd::BEGIN_WRITE),
                0,
                "{case}: nothing written"
            );
            let said: Vec<DeviceEvent> = events.try_iter().collect();
            assert_eq!(changed(&said), [(1, now.map(String::from))], "{case}");
            assert!(failures(&said).is_empty(), "{case}: {:?}", failures(&said));
            let sent = said
                .iter()
                .any(|event| matches!(event, DeviceEvent::Sent { .. }));
            assert!(!sent, "{case}: nothing was reported sent");
        }
    }

    #[test]
    fn a_rename_whose_slot_is_not_as_expected_is_not_sent() {
        let at = Location { bank: 0, slot: 3 };
        let held = || Puppet::stocked(&[("Bank 1", 50)], &[(at, "Squabble B")]);
        let empty = || Puppet::stocked(&[("Bank 1", 50)], &[]);
        let cases = [
            ("as expected", held(), holds("Squabble B", 121), None),
            (
                "emptied",
                empty(),
                holds("Squabble B", 121),
                Some(Expect::Vacant),
            ),
            (
                "another name",
                held(),
                holds("Squabble A", 121),
                Some(holds("Squabble B", 121)),
            ),
            (
                "another length",
                held(),
                holds("Squabble B", 120),
                Some(holds("Squabble B", 121)),
            ),
        ];
        for (case, mut device, expect, refused) in cases {
            let class = ObjectClass::Program;
            let name = "Warm Pad".to_string();
            let cmd = DeviceCmd::Rename {
                class,
                at,
                name,
                expect,
            };
            let (flow, events) = drive(&mut device, cmd);
            assert!(flow == Flow::Continue, "{case}");
            let renames = usize::from(refused.is_none());
            assert_eq!(counted(&device, cmd::RENAME), renames, "{case}");
            assert_eq!(counted(&device, cmd::INFO), 1, "{case}: one check");

            let said: Vec<DeviceEvent> = events.try_iter().collect();
            let found = said.iter().find_map(|event| match event {
                DeviceEvent::NotRenamed { found, .. } => Some(found.clone()),
                _ => None,
            });
            assert_eq!(found, refused, "{case}");
            let done = said.iter().any(|it| matches!(it, DeviceEvent::OpOk(_)));
            assert_eq!(done, refused.is_none(), "{case}: reported as renamed");
        }
    }

    #[test]
    fn a_rename_queued_behind_a_delete_of_its_slot_is_not_sent_and_says_why() {
        use crate::browser::Act;

        let class = ObjectClass::Program;
        let at = Location { bank: 0, slot: 0 };
        let mut bench = crate::testing::Bench::new();
        bench.device.pretend_scanned(class, 1, &["Pad"]);
        let name = "Warm Pad".to_string();
        bench.act(vec![
            Act::DeleteSlot { class, at },
            Act::RenameSlot { class, at, name },
        ]);

        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Pad")]);
        for _ in 0..2 {
            let cmd = bench.device.queued()[0].clone();
            bench.device.pump();
            let (_, events) = drive(&mut device, cmd);
            for event in events.try_iter() {
                bench.device.pretend(event);
            }
            bench.device.poll(
                &mut bench.log,
                &mut bench.workspace,
                &mut bench.tabs,
                &mut bench.queue,
            );
        }
        assert_eq!(counted(&device, cmd::DELETE), 1);
        assert_eq!(counted(&device, cmd::RENAME), 0);
        let refused = "“Pad” was not renamed: Programs 1:1 is empty now.";
        assert_eq!(bench.log.status().1, refused);
    }

    const SPLIT: Location = Location { bank: 0, slot: 0 };
    const PAD: Location = Location { bank: 0, slot: 1 };
    const SUNDAY: Location = Location { bank: 0, slot: 2 };
    /// A program in the slot number of [`SPLIT`], a bank further on.
    const CHOIR: Location = Location { bank: 1, slot: 0 };
    /// A set list at the address [`SPLIT`] has among the programs.
    const SATURDAY: Location = SPLIT;

    fn needed(class: ObjectClass, id: u32, name: &str, location: Option<Location>) -> Dependency {
        Dependency {
            flag: 1,
            class,
            id,
            name: name.into(),
            location,
        }
    }

    /// The app over an instrument holding three programs and two set lists, with the
    /// instrument that answers it: Africa Split and Choir each play a piano, Pad refuses
    /// to say, Sunday lists Africa Split, and Saturday lists Pad.
    fn app_over_a_puppet() -> (egui::Context, crate::app::DrawbarApp, Puppet) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = crate::app::DrawbarApp::with_library(&cc, None);
        let (program, list) = (ObjectClass::Program, ObjectClass::SetList);
        app.device
            .pretend_scanned(program, 1, &["Africa Split", "Pad"]);
        app.device.pretend_scanned(program, 2, &["Choir"]);
        app.device
            .pretend_scanned(list, 1, &["Saturday", "", "Sunday"]);

        let piano = |id, name| Ok(vec![needed(ObjectClass::Piano, id, name, None)]);
        let listing = |name, at| Ok(vec![needed(program, 0, name, Some(at))]);
        let filled = [(SPLIT, "Africa Split"), (PAD, "Pad"), (SUNDAY, "Sunday")];
        let mut puppet = Puppet::stocked(&[("Bank 1", 50)], &filled);
        puppet.needs = vec![
            (program, SPLIT, piano(7, "Royal Grand 3D")),
            (program, CHOIR, piano(8, "Upright U1")),
            (program, PAD, Err(0x12)),
            (list, SUNDAY, listing("Africa Split", SPLIT)),
            (list, SATURDAY, listing("Pad", PAD)),
        ];
        (ctx, app, puppet)
    }

    /// Draw the inspector over one slot, run what that asked the instrument for, and draw
    /// it again: what it says then, and how many dependency lists the instrument was asked
    /// for.
    fn inspect(
        ctx: &egui::Context,
        app: &mut crate::app::DrawbarApp,
        puppet: &mut Puppet,
        class: ObjectClass,
        at: Location,
    ) -> (Vec<String>, usize) {
        let before = counted(puppet, cmd::DEPENDENCIES);
        let mut said = Vec::new();
        for _ in 0..3 {
            said = draw(ctx, app, class, at);
            answered(app, puppet);
        }
        (said, counted(puppet, cmd::DEPENDENCIES) - before)
    }

    /// Draw the inspector over one slot, and return what it says.
    fn draw(
        ctx: &egui::Context,
        app: &mut crate::app::DrawbarApp,
        class: ObjectClass,
        at: Location,
    ) -> Vec<String> {
        app.browser.unpick();
        app.browser.check(crate::browser::Item::Slot { class, at });
        let screen = crate::testing::screen(egui::vec2(1400.0, 1000.0), Vec::new());
        let output = crate::testing::run(ctx, screen, |ctx| {
            app.inspector_cards(ctx, &mut Vec::new());
        });
        crate::testing::words(&output)
    }

    /// Run everything the app has queued through `puppet`, and hand the app its answers.
    fn answered(app: &mut crate::app::DrawbarApp, puppet: &mut Puppet) {
        while let Some(cmd) = app.device.queued().front().copied().cloned() {
            app.device.pump();
            finish(app, puppet, cmd);
        }
    }

    /// Run the command the app has in flight through `puppet`, and hand the app its answer.
    fn finish(app: &mut crate::app::DrawbarApp, puppet: &mut Puppet, cmd: DeviceCmd) {
        let (_, events) = drive(puppet, cmd);
        for event in events.try_iter() {
            app.device.pretend(event);
        }
        app.device.poll(
            &mut app.log,
            &mut app.workspace,
            &mut app.tabs,
            &mut app.queue,
        );
    }

    /// What the library's "plays" cell says of a program's slot.
    fn plays(app: &crate::app::DrawbarApp, at: Location) -> String {
        let class = ObjectClass::Program;
        let item = crate::browser::Item::Slot { class, at };
        let state = &app.device.state;
        let sync = crate::bring::Rows::of(state, &app.workspace, &app.queue);
        let tags = app.browser.tags();
        crate::library::row_of(item, &app.workspace, state, tags, &sync)
            .expect("the slot has a row")
            .needs
            .text()
    }

    #[test]
    fn selecting_a_slot_reads_what_it_needs_once_per_connection() {
        let program = ObjectClass::Program;
        let (ctx, mut app, mut puppet) = app_over_a_puppet();
        let status = app.log.status().1.to_string();

        let (said, asked) = inspect(&ctx, &mut app, &mut puppet, program, SPLIT);
        for word in ["Dependencies", "Royal Grand 3D"] {
            assert!(said.iter().any(|it| it == word), "{word}: {said:?}");
        }
        assert_eq!(asked, 1);
        assert_eq!(plays(&app, SPLIT), "Royal Grand 3D");

        let (said, asked) = inspect(&ctx, &mut app, &mut puppet, program, PAD);
        assert!(!said.iter().any(|it| it == "Dependencies"), "{said:?}");
        assert_eq!(asked, 1, "a refusal is an answer too");
        assert_eq!(app.log.status().1, status, "neither read is announced");
        assert_eq!(plays(&app, SPLIT), "Royal Grand 3D", "kept for its slot");

        for at in [SPLIT, PAD] {
            let (_, asked) = inspect(&ctx, &mut app, &mut puppet, program, at);
            assert_eq!(asked, 0, "{at:?} was asked about already");
        }

        app.device
            .pretend(DeviceEvent::Disconnected { lost: false });
        answered(&mut app, &mut puppet);
        app.device.poll(
            &mut app.log,
            &mut app.workspace,
            &mut app.tabs,
            &mut app.queue,
        );
        app.device.pretend_scanned(program, 1, &["Africa Split"]);
        let (_, asked) = inspect(&ctx, &mut app, &mut puppet, program, SPLIT);
        assert_eq!(asked, 1, "another connection");
    }

    #[test]
    fn slots_alike_in_bank_or_number_keep_their_own_dependencies() {
        let (program, list) = (ObjectClass::Program, ObjectClass::SetList);
        let (ctx, mut app, mut puppet) = app_over_a_puppet();
        let slots = [
            (program, SPLIT, "Royal Grand 3D"),
            (list, SATURDAY, "Pad"),
            (program, CHOIR, "Upright U1"),
        ];
        for reads in [1, 0] {
            for (class, at, own) in slots {
                let (said, asked) = inspect(&ctx, &mut app, &mut puppet, class, at);
                assert_eq!(asked, reads, "{class:?} {at:?}");
                for (_, _, name) in slots {
                    let listed = said.iter().any(|it| it == name);
                    assert_eq!(listed, name == own, "{class:?} {at:?}, {name}: {said:?}");
                }
            }
        }
    }

    #[test]
    fn an_answer_arriving_after_the_selection_moved_stays_with_its_slot() {
        let program = ObjectClass::Program;
        let (ctx, mut app, mut puppet) = app_over_a_puppet();
        draw(&ctx, &mut app, program, SPLIT);
        app.device.pump();
        draw(&ctx, &mut app, program, CHOIR);
        let (class, at) = (program, SPLIT);
        finish(&mut app, &mut puppet, DeviceCmd::Deps { class, at });

        let said = draw(&ctx, &mut app, program, CHOIR);
        assert!(!said.iter().any(|it| it == "Dependencies"), "{said:?}");
        assert_eq!(plays(&app, SPLIT), "Royal Grand 3D");
        let (said, asked) = inspect(&ctx, &mut app, &mut puppet, program, CHOIR);
        assert!(said.iter().any(|it| it == "Upright U1"), "{said:?}");
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_read_still_waiting_is_dropped_once_its_slot_is_not_shown() {
        let program = ObjectClass::Program;
        let (ctx, mut app, _) = app_over_a_puppet();
        let waiting = |app: &crate::app::DrawbarApp| -> Vec<Location> {
            let queued = app.device.queued().into_iter();
            queued
                .map(|cmd| match cmd {
                    DeviceCmd::Deps { at, .. } => *at,
                    other => panic!("{}", other.label()),
                })
                .collect()
        };
        draw(&ctx, &mut app, program, SPLIT);
        app.device.pump();
        for at in [CHOIR, PAD, CHOIR, CHOIR] {
            draw(&ctx, &mut app, program, at);
            assert_eq!(waiting(&app), [at]);
        }
        draw(&ctx, &mut app, program, SPLIT);
        assert_eq!(waiting(&app), [], "the read in flight is for this slot");

        draw(&ctx, &mut app, program, CHOIR);
        app.shell.inspector_open = false;
        draw(&ctx, &mut app, program, CHOIR);
        assert_eq!(waiting(&app), [], "nothing is shown");
    }

    #[test]
    fn a_set_list_is_asked_again_once_a_program_it_lists_changes() {
        let (program, list) = (ObjectClass::Program, ObjectClass::SetList);
        let (ctx, mut app, mut puppet) = app_over_a_puppet();
        let scan = DeviceCmd::ScanBank {
            class: program,
            bank: 1,
        };
        let rename = DeviceCmd::Rename {
            class: program,
            at: SPLIT,
            name: "Renamed".into(),
            expect: Expect::Holds {
                crc: None,
                len: 121,
                name: "Rescanned".into(),
            },
        };
        app.device.send(scan.clone(), &mut app.log);
        answered(&mut app, &mut puppet);

        // Each step: what the program's slot holds as the command runs, the name the set
        // list gives it afterward, and how many reads showing the set list then takes.
        for (held, name, cmd, reads) in [
            ("Africa Split", "Africa Split", scan.clone(), 1),
            ("Africa Split", "Africa Split", scan.clone(), 0),
            ("Rescanned", "Rescanned", scan, 1),
            ("Rescanned", "Renamed", rename, 1),
        ] {
            puppet.filled.as_mut().expect("a stocked instrument")[0].1 = held;
            puppet.needs.retain(|(_, at, _)| *at != SUNDAY);
            let listing = vec![needed(program, 0, name, Some(SPLIT))];
            puppet.needs.push((list, SUNDAY, Ok(listing)));
            app.device.send(cmd, &mut app.log);
            answered(&mut app, &mut puppet);

            let (said, asked) = inspect(&ctx, &mut app, &mut puppet, list, SUNDAY);
            assert!(said.iter().any(|it| it == name), "{name}: {said:?}");
            assert_eq!(asked, reads, "{name}");
        }
        assert_eq!(counted(&puppet, cmd::RENAME), 1);
    }

    #[test]
    fn a_gathered_set_list_keeps_its_own_dependencies_beside_its_programs() {
        let (program, list) = (ObjectClass::Program, ObjectClass::SetList);
        let (ctx, mut app, mut puppet) = app_over_a_puppet();
        let gather = DeviceCmd::Gather {
            roots: vec![(list, SUNDAY)],
            also: Vec::new(),
            request: 1,
        };
        app.device.send(gather, &mut app.log);
        answered(&mut app, &mut puppet);

        for (class, at, needed) in [
            (list, SUNDAY, "Africa Split"),
            (program, SPLIT, "Royal Grand 3D"),
        ] {
            let (said, asked) = inspect(&ctx, &mut app, &mut puppet, class, at);
            for word in ["Dependencies", needed] {
                assert!(said.iter().any(|it| it == word), "{word}: {said:?}");
            }
            assert_eq!(asked, 0, "the gather read it");
        }
    }

    #[test]
    fn a_slot_whose_checksum_is_as_expected_is_written_whatever_its_name() {
        let at = Location { bank: 0, slot: 3 };
        let crc = occupant_crc(121);
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(at, "Renamed")]).checksummed(crc);
        let expect = Expect::Holds {
            crc: Some(crc),
            len: 121,
            name: "Squabble B".into(),
        };
        let (_, events) = drive(&mut device, put_expecting(at, expect));

        assert_eq!(written_name(&device), "Africa-Split");
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert!(changed(&said).is_empty());
        assert!(said
            .iter()
            .any(|event| matches!(event, DeviceEvent::Sent { .. })));
    }

    #[test]
    fn a_batch_skips_an_item_whose_slot_is_not_as_expected_and_writes_the_rest() {
        let bytes = a_program();
        let item = |slot, name: &str| Outgoing {
            id: slot as u64,
            at: Location { bank: 0, slot },
            name: name.into(),
            payload: Payload::Bytes(bytes.clone()),
            expect: Expect::Vacant,
        };
        let filled = Location { bank: 0, slot: 4 };
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[(filled, "Squabble B")]);
        let (flow, events) = drive(
            &mut device,
            DeviceCmd::SendAll {
                class: ObjectClass::Program,
                items: vec![
                    item(3, "One.ne5p"),
                    item(4, "Two.ne5p"),
                    item(5, "Three.ne5p"),
                ],
            },
        );
        assert!(flow == Flow::Continue);

        assert_eq!(written_names(&device), ["One", "Three"]);
        assert_eq!(counted(&device, cmd::DELETE), 0, "the occupant stayed");
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert_eq!(changed(&said), [(4, Some("Squabble B".to_string()))]);
        let sent: Vec<u64> = said
            .iter()
            .filter_map(|event| match event {
                DeviceEvent::Sent { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [3, 5]);
        assert!(failures(&said).is_empty(), "{:?}", failures(&said));
    }

    #[test]
    fn a_command_reports_its_first_failure_s_kind_and_any_hang_up() {
        let mut fault = Fault::default();
        fault.saw(&Error::DeviceStatus(op::OCCUPIED));
        fault.saw(&Error::Transport("cable".into()));
        assert_eq!(fault.kind, Some(ErrKind::DeviceStatus(op::OCCUPIED)));
        assert!(fault.gone);
    }

    #[test]
    fn a_failure_the_instrument_answered_after_is_not_a_hang_up() {
        let mut fault = Fault::default();
        fault.named(&Error::Transport("the write timed out".into()));
        assert_eq!(fault.kind, Some(ErrKind::Transport));
        assert!(!fault.gone);
    }

    #[test]
    fn a_transport_that_fails_is_the_instrument_going_away() {
        let (flow, _) = drive(
            &mut Puppet::deaf(),
            DeviceCmd::Get {
                class: ObjectClass::Program,
                at: Location { bank: 6, slot: 3 },
                why: Purpose::View,
            },
        );
        assert!(flow == Flow::Lost);
    }

    fn a_small_library() -> Puppet {
        Puppet::stocked(
            &[("Grand", 50), ("Upright", 30)],
            &[
                (Location { bank: 0, slot: 0 }, "Royal Grand 3D"),
                (Location { bank: 1, slot: 2 }, "Queen Upright"),
            ],
        )
    }

    fn holdings(bank: &(u32, Vec<Option<String>>)) -> (u32, usize, Vec<(usize, &str)>) {
        let held = bank
            .1
            .iter()
            .enumerate()
            .filter_map(|(slot, name)| Some((slot, name.as_deref()?)))
            .collect();
        (bank.0, bank.1.len(), held)
    }

    fn scan(class: ObjectClass) -> DeviceCmd {
        DeviceCmd::ScanClass { class }
    }

    fn scanned(events: Receiver<DeviceEvent>) -> Vec<(u32, Vec<Option<String>>)> {
        events
            .try_iter()
            .filter_map(|event| match event {
                DeviceEvent::BankScanned { bank, slots, .. } => Some((
                    bank,
                    slots
                        .into_iter()
                        .map(|slot| slot.map(|info| info.name))
                        .collect(),
                )),
                _ => None,
            })
            .collect()
    }

    /// The failures reported for one command. `run` emits one; a second means a step
    /// inside the command reported its own, which the send queue would record against
    /// the next waiting entry.
    fn failures(said: &[DeviceEvent]) -> Vec<&str> {
        said.iter()
            .filter_map(|event| match event {
                DeviceEvent::OpFailed(why) => Some(why.as_str()),
                _ => None,
            })
            .collect()
    }

    fn refused(events: Receiver<DeviceEvent>) -> String {
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        failures(&said).join(" | ")
    }

    fn counted(device: &Puppet, command: u32) -> usize {
        device
            .commands()
            .into_iter()
            .filter(|held| *held == command)
            .count()
    }

    #[test]
    fn a_scan_publishes_a_bank_before_reading_the_next_one() {
        struct ObserveProgress {
            puppet: Puppet,
            events: Receiver<DeviceEvent>,
            first_bank_arrived: bool,
        }

        impl Transport for ObserveProgress {
            async fn write(&mut self, buf: &[u8]) -> drawbar_usb::Result<()> {
                let msg = Message::decode(buf)?;
                if msg.service == Service::Program
                    && msg.command == cmd::INFO
                    && msg.args[..4] == 1u32.to_be_bytes()
                {
                    self.first_bank_arrived = self.events.try_iter().any(|event| {
                        matches!(event, DeviceEvent::BankScanned { class: ObjectClass::Program, bank: 1, slots }
                            if slots.first().and_then(Option::as_ref).is_some_and(|info| info.name == "First"))
                    });
                }
                self.puppet.write(buf).await
            }

            async fn read(&mut self, max: usize) -> drawbar_usb::Result<Vec<u8>> {
                self.puppet.read(max).await
            }
        }

        let (tx, events) = std::sync::mpsc::channel();
        let emit = Emit::new(tx, egui::Context::default());
        let puppet = Puppet::stocked(
            &[("Bank 1", 1), ("Bank 2", 1)],
            &[
                (Location { bank: 0, slot: 0 }, "First"),
                (Location { bank: 1, slot: 0 }, "Second"),
            ],
        );
        let mut device = Device::new(ObserveProgress {
            puppet,
            events,
            first_bank_arrived: false,
        });
        let flow = drawbar_usb::block_on(run(
            &mut device,
            scan(ObjectClass::Program),
            &Scratch::default(),
            &emit,
        ));
        assert!(flow == Flow::Continue);
        assert!(
            device.transport().first_bank_arrived,
            "the first bank's names and progress were withheld until the second bank finished"
        );
    }

    #[test]
    fn a_scan_asks_only_about_the_slots_that_hold_something() {
        let mut device = a_small_library();
        let (flow, events) = drive(&mut device, scan(ObjectClass::Piano));
        assert!(flow == Flow::Continue);

        let banks = scanned(events);
        assert_eq!(
            banks.iter().map(holdings).collect::<Vec<_>>(),
            vec![
                (1, 50, vec![(0, "Royal Grand 3D")]),
                (2, 30, vec![(2, "Queen Upright")]),
            ]
        );
        assert!(counted(&device, cmd::NEXT_SLOT) > 0, "the cursor was used");
        assert_eq!(counted(&device, cmd::INFO), 2, "not the 80 addresses");
    }

    #[test]
    fn a_device_that_refuses_to_enumerate_is_walked_slot_by_slot() {
        let mut device = a_small_library().no_enumeration();
        let (flow, events) = drive(&mut device, scan(ObjectClass::Piano));
        assert!(flow == Flow::Continue, "a refusal is not a disconnection");

        let banks = scanned(events);
        assert_eq!(
            banks.iter().map(holdings).collect::<Vec<_>>(),
            vec![
                (1, 50, vec![(0, "Royal Grand 3D")]),
                (2, 30, vec![(2, "Queen Upright")]),
            ],
            "the same folder, found the long way"
        );
        assert!(counted(&device, cmd::NEXT_SLOT) > 0, "it was tried");
        assert_eq!(counted(&device, cmd::INFO), 80);
    }

    /// The partition table says which classes exist. Every row is announced, including
    /// classes this app has no name for, so an unnamed folder is still listed.
    #[test]
    fn a_connection_announces_the_classes_the_instrument_declares() {
        let mut puppet = Puppet::stocked(&[("Bank 1", 50)], &[]);
        let (tx, events) = std::sync::mpsc::channel();
        let emit = Emit::new(tx, egui::Context::default());
        let lent = std::mem::replace(&mut puppet, Puppet::new(1));
        let mut device = Device::new(lent);

        let flow = drawbar_usb::block_on(announce(&mut device, &emit));
        assert!(flow == Flow::Continue);

        let announced: Vec<Vec<Partition>> = events
            .try_iter()
            .filter_map(|event| match event {
                DeviceEvent::Partitions(rows) => Some(rows),
                _ => None,
            })
            .collect();
        let [rows] = announced.as_slice() else {
            panic!("one announcement per connection, not {}", announced.len());
        };
        assert_eq!(
            rows.iter().map(|row| row.class).collect::<Vec<_>>(),
            [
                ObjectClass::Unknown(0),
                ObjectClass::Piano,
                ObjectClass::Unknown(2),
                ObjectClass::Sample,
                ObjectClass::Program,
                ObjectClass::SetList,
                ObjectClass::Live,
                ObjectClass::Settings,
            ],
            "each partition holds the class its name gives"
        );
        assert_eq!(rows[4].name, "Program", "the device's name");
        // The libraries count blocks of net bytes; every other partition counts bytes.
        assert_eq!(
            rows.iter()
                .map(|row| row.unit.map(|unit| unit.get()))
                .collect::<Vec<_>>(),
            [1, 131_064, 1, 131_064, 1, 1, 1, 1].map(Some),
            "each partition's own unit"
        );
    }

    #[test]
    fn a_class_is_announced_where_the_instruments_table_puts_it() {
        let mut device = Device::new(Puppet::new(1).laid_out_otherwise());
        let (tx, events) = std::sync::mpsc::channel();
        let emit = Emit::new(tx, egui::Context::default());
        assert!(drawbar_usb::block_on(announce(&mut device, &emit)) == Flow::Continue);

        let rows = events
            .try_iter()
            .find_map(|event| match event {
                DeviceEvent::Partitions(rows) => Some(rows),
                _ => None,
            })
            .expect("the table is announced");
        assert_eq!(rows[4].class, ObjectClass::SetList, "{:?}", rows[4].name);
        assert_eq!(rows[5].class, ObjectClass::Program, "{:?}", rows[5].name);
    }

    #[test]
    fn a_delete_opens_the_partition_the_instruments_table_names() {
        let mut device = Puppet::new(1).laid_out_otherwise();
        drive(
            &mut device,
            DeviceCmd::Delete {
                class: ObjectClass::Program,
                at: Location { bank: 6, slot: 3 },
            },
        );

        let opened: Vec<u32> = device
            .heard
            .iter()
            .filter(|msg| msg.command == cmd::SESSION_OPEN)
            .map(|msg| u32::from_be_bytes(msg.args[..4].try_into().unwrap()))
            .collect();
        assert_eq!(opened.last(), Some(&5), "sessions opened at {opened:?}");
        assert_eq!(counted(&device, cmd::DELETE), 1);
    }

    #[test]
    fn the_devices_own_geometry_shapes_the_scan() {
        let mut device = a_small_library();
        let (_, events) = drive(&mut device, scan(ObjectClass::Piano));

        let mut named = Vec::new();
        let mut widths = Vec::new();
        for event in events.try_iter() {
            match event {
                DeviceEvent::Geometry { banks, .. } => {
                    named = banks
                        .into_iter()
                        .map(|bank| (bank.name, bank.slots))
                        .collect()
                }
                DeviceEvent::BankScanned { slots, .. } => widths.push(slots.len()),
                _ => {}
            }
        }
        assert_eq!(
            named,
            vec![("Grand".to_string(), 50), ("Upright".to_string(), 30)],
            "the categories reach the browser by name"
        );
        assert_eq!(widths, vec![50, 30], "and its capacities");
    }

    #[test]
    fn an_oversized_geometry_is_refused_before_slot_reads() {
        let mut device = Puppet::stocked(&[("Bank 1", MOST_OCCUPIED + 1)], &[]);
        let (flow, events) = drive(&mut device, scan(ObjectClass::Program));

        assert!(flow == Flow::Continue);
        assert!(refused(events).contains("cannot be scanned completely"));
        assert_eq!(counted(&device, cmd::INFO), 0);
    }

    #[test]
    fn an_oversized_bank_scan_is_refused_before_slot_reads() {
        let mut device = Puppet::stocked(&[("Bank 1", MOST_OCCUPIED + 1)], &[]);
        let (flow, events) = drive(
            &mut device,
            DeviceCmd::ScanBank {
                class: ObjectClass::Program,
                bank: 1,
            },
        );

        assert!(flow == Flow::Continue);
        assert!(refused(events).contains("cannot be scanned completely"));
        assert_eq!(counted(&device, cmd::INFO), 0);
    }

    #[test]
    fn a_rescan_takes_the_banks_capacity_from_the_instrument() {
        let at = Location { bank: 0, slot: 1 };
        let mut device = Puppet::stocked(&[("Bank 1", 4)], &[(at, "Africa Split")]);
        let (flow, events) = drive(
            &mut device,
            DeviceCmd::ScanBank {
                class: ObjectClass::Program,
                bank: 1,
            },
        );

        assert!(flow == Flow::Continue);
        assert_eq!(
            scanned(events),
            vec![(1, vec![None, Some("Africa Split".to_string()), None, None])],
            "the declared four slots, not a walk to the host limit"
        );
        assert_eq!(counted(&device, cmd::INFO), 4);
    }

    #[test]
    fn a_rescan_counts_the_slots_that_hold_something_as_protocol_detail() {
        let at = Location { bank: 0, slot: 1 };
        let mut device = Puppet::stocked(&[("Bank 1", 4)], &[(at, "Africa Split")]);
        let class = ObjectClass::Program;
        let (_, events) = drive(&mut device, DeviceCmd::ScanBank { class, bank: 1 });
        let mut details = events.try_iter().filter_map(|event| match event {
            DeviceEvent::Detail(text) => Some(text),
            _ => None,
        });
        let counted = "bank 1: 1 of 4 slots hold something";
        assert_eq!(details.next().as_deref(), Some(counted));
    }

    #[test]
    fn a_rescan_recounts_its_class_before_the_bank_lands() {
        let held = [
            (Location { bank: 0, slot: 1 }, "Africa Split"),
            (Location { bank: 1, slot: 0 }, "Bright Grand"),
        ];
        let mut device = Puppet::stocked(&[("Bank 1", 4), ("Bank 2", 4)], &held);
        let (flow, events) = drive(
            &mut device,
            DeviceCmd::ScanBank {
                class: ObjectClass::Program,
                bank: 1,
            },
        );

        assert!(flow == Flow::Continue);
        let said: Vec<String> = events
            .try_iter()
            .filter_map(|event| match event {
                DeviceEvent::ClassStatus { status, banks, .. } => {
                    Some(format!("count {} banks {banks:?}", status.count))
                }
                DeviceEvent::BankScanned { bank, .. } => Some(format!("bank {bank}")),
                _ => None,
            })
            .collect();
        assert_eq!(said, ["count 2 banks None", "bank 1"]);
    }

    #[test]
    fn a_bank_ending_before_its_declared_capacity_is_not_reported() {
        let mut device = Puppet::new(3);
        let (flow, events) = drive(
            &mut device,
            DeviceCmd::ScanBank {
                class: ObjectClass::Program,
                bank: 1,
            },
        );

        assert!(flow == Flow::Continue);
        let events: Vec<DeviceEvent> = events.try_iter().collect();
        assert!(events.iter().any(
            |event| matches!(event, DeviceEvent::OpFailed(why) if why.contains("became inconsistent"))
        ));
        assert!(!events
            .iter()
            .any(|event| matches!(event, DeviceEvent::BankScanned { .. })));
    }

    #[test]
    fn a_class_whose_banks_are_refused_is_not_scanned() {
        let mut device = Puppet::stocked(
            &[("Bank 1", 50)],
            &[(Location { bank: 0, slot: 1 }, "Africa Split")],
        )
        .mute_about_geometry();
        let (flow, events) = drive(&mut device, scan(ObjectClass::Program));
        assert!(flow == Flow::Continue, "a refusal is not a disconnection");

        let why = refused(events);
        assert!(
            why.contains("status 0x2"),
            "the device's own refusal: {why}"
        );
        assert_eq!(counted(&device, cmd::INFO), 0, "and nothing was walked");
    }

    #[test]
    fn a_bank_list_that_will_not_decode_stops_the_scan() {
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[]).garbling_geometry();
        let (flow, events) = drive(&mut device, scan(ObjectClass::Program));
        assert!(flow == Flow::Continue, "a bad reply is not a dead pipe");

        let why = refused(events);
        assert!(why.contains("truncated"), "{why}");
        assert_eq!(counted(&device, cmd::INFO), 0, "and nothing was walked");
    }

    #[test]
    fn an_unbounded_bank_is_read_to_its_last_item() {
        let filled: Vec<(Location, &'static str)> = (0..60)
            .map(|slot| (Location { bank: 0, slot }, "Marimba"))
            .collect();
        let mut device = Puppet::stocked(&[("Samp Lib", Bank::UNBOUNDED)], &filled);
        let (flow, events) = drive(&mut device, scan(ObjectClass::Sample));
        assert!(flow == Flow::Continue);

        let banks = scanned(events);
        assert_eq!(banks.len(), 1);
        assert_eq!(banks[0].1.len(), 60, "all of them");
        assert!(banks[0].1.iter().all(Option::is_some));
    }

    #[test]
    fn an_unbounded_bank_without_an_end_does_not_report_a_partial_scan() {
        let at = Location { bank: 0, slot: 40 };
        let mut library =
            Puppet::stocked(&[("Samp Lib", Bank::UNBOUNDED)], &[(at, "Marimba")]).no_enumeration();
        let (flow, events) = drive(&mut library, scan(ObjectClass::Sample));

        assert!(flow == Flow::Continue);
        assert!(refused(events).contains("cannot be scanned completely"));
        assert_eq!(counted(&library, cmd::INFO), MOST_OCCUPIED as usize);
    }

    #[test]
    fn a_full_class_is_read_slot_by_slot_and_a_sparse_one_by_cursor() {
        let full: Vec<(Location, &'static str)> = (0..2)
            .flat_map(|bank| (0..50).map(move |slot| (Location { bank, slot }, "Africa Split")))
            .collect();
        let banks = [("Bank 1", 50), ("Bank 2", 50)];

        let mut dense = Puppet::stocked(&banks, &full);
        drive(&mut dense, scan(ObjectClass::Program));
        assert_eq!(counted(&dense, cmd::NEXT_SLOT), 0, "the cursor was skipped");
        assert_eq!(
            counted(&dense, cmd::INFO),
            100,
            "one per address, and no more"
        );

        let mut sparse = Puppet::stocked(&banks, &full[..2]);
        drive(&mut sparse, scan(ObjectClass::Program));
        assert!(counted(&sparse, cmd::NEXT_SLOT) > 0, "the cursor was used");
        assert!(counted(&sparse, cmd::INFO) < 100);
    }

    #[test]
    fn a_geometry_that_cannot_be_read_stops_the_write_before_any_frame_of_it() {
        let mut device = Puppet::stocked(&[("Bank 1", 50)], &[]).garbling_geometry();
        let (flow, _) = drive(
            &mut device,
            put_a_program(Location { bank: 0, slot: 3 }, Expect::Vacant),
        );
        assert!(flow == Flow::Continue, "not a disconnection");
        assert_eq!(counted(&device, cmd::BEGIN_WRITE), 0);
        assert_eq!(counted(&device, cmd::WRITE_DATA), 0);
    }

    #[test]
    fn a_scan_reports_the_slot_the_panel_has_loaded() {
        let panel = Location { bank: 1, slot: 2 };
        let mut device = a_small_library().focused_on(panel);
        let (_, events) = drive(&mut device, scan(ObjectClass::Piano));

        let focused: Vec<Location> = events
            .try_iter()
            .filter_map(|event| match event {
                DeviceEvent::Focus { at, .. } => at,
                _ => None,
            })
            .collect();
        assert_eq!(focused, vec![panel]);
    }

    #[test]
    fn a_write_past_the_end_is_refused_before_anything_is_deleted() {
        let mut device = a_small_library();
        let (flow, events) = drive(
            &mut device,
            put_a_program(Location { bank: 6, slot: 0 }, Expect::Vacant),
        );
        assert!(flow == Flow::Continue, "a refusal is not a disconnection");

        let why = refused(events);
        assert!(why.contains("bank 7 does not exist"), "{why}");
        assert!(
            why.contains("Grand, Upright"),
            "in the panel's own words: {why}"
        );

        assert_eq!(counted(&device, cmd::DELETE), 0, "nothing was emptied");
        assert_eq!(
            counted(&device, cmd::BEGIN_WRITE),
            0,
            "and nothing was sent"
        );
    }

    /// A piano library resting in a file of its own under a fresh folder, with its bytes.
    fn resting_piano(blocks: u16) -> (crate::testing::Temp, Arc<OnDisk>, Vec<u8>) {
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::piano(blocks);
        let file = crate::testing::on_disk(&dir, "Upright.npno", &bytes);
        (dir, file, bytes)
    }

    /// A write of `payload` to bank 1 slot 1 of the piano library, which it expects to
    /// find as `expect` says.
    fn put_piano(payload: Payload, expect: Expect) -> DeviceCmd {
        DeviceCmd::Put {
            id: 1,
            class: ObjectClass::Piano,
            at: Location { bank: 0, slot: 0 },
            name: "Upright.npno".into(),
            payload,
            expect,
        }
    }

    /// What a write expects of a slot the puppet fills under `name`, with an occupant of
    /// `len` bytes. The puppet reports no checksum.
    fn holds(name: &str, len: u32) -> Expect {
        Expect::Holds {
            crc: None,
            len,
            name: name.into(),
        }
    }

    /// The wire body of `file`, and its CRC-32: what the frames of a write carry, and the
    /// checksum a slot holding it reports.
    fn wire_body(file: &[u8]) -> (std::ops::Range<usize>, u32) {
        let info = drawbar_format::cbin::inspect(&mut std::io::Cursor::new(file)).unwrap();
        let start = info.header.generation.body_start() as usize;
        let body = start..start + info.body_len as usize;
        let crc = drawbar_format::crc::crc32(&file[body.clone()]);
        (body, crc)
    }

    /// Every frame sent, encoded, with the timestamp `BEGIN_WRITE` carries cleared, since
    /// two writes a second apart differ there and nowhere else.
    fn frames(device: &Puppet) -> Vec<Vec<u8>> {
        device
            .heard
            .iter()
            .map(|msg| {
                let mut msg = msg.clone();
                if msg.command == cmd::BEGIN_WRITE && matches!(msg.service, Service::Program) {
                    msg.args[16..20].fill(0);
                }
                msg.encode()
            })
            .collect()
    }

    /// A piano library of a vendor's size is sent from its file a transfer chunk at a
    /// time. No read of it and no allocation comes near its size, and the frames carry its
    /// body.
    #[test]
    fn a_resting_piano_is_sent_without_ever_being_held_whole() {
        let (_dir, file, bytes) = resting_piano(u16::MAX);
        let len = bytes.len();
        assert!(len > 200_000_000, "{len} bytes is a vendor's size");
        let (body, crc32) = wire_body(&bytes);
        drop(bytes);

        let mut device = Puppet::stocked(&[("Bank 1", 4000)], &[]).forgetful();
        let payload = Payload::File {
            file: file.clone(),
            print: Print {
                crc: crc32,
                len: body.len() as u32,
            },
        };
        let ((flow, events), largest) = crate::testing::largest_allocation(|| {
            drive(&mut device, put_piano(payload, Expect::Vacant))
        });

        assert!(flow == Flow::Continue);
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert_eq!(failures(&said), Vec::<&str>::new());
        assert!(
            said.iter()
                .any(|event| matches!(event, DeviceEvent::Sent { .. })),
            "it landed"
        );
        assert!(
            largest < len / 100,
            "the largest allocation was {largest} bytes, of a {len}-byte file"
        );
        let reads = file.take_reads();
        let widest = reads.iter().map(|read| read.end - read.start).max();
        assert!(
            widest.is_some_and(|widest| widest <= 64 << 10),
            "the widest read was {widest:?} bytes"
        );
        assert_eq!(
            device.data_len,
            body.len() as u64,
            "the frames carry the body"
        );
        assert_eq!(device.data.value(), crc32, "and the body is the file's");
    }

    /// Sent from its file or from memory, one file makes the same exchange, frame for
    /// frame.
    #[test]
    fn a_file_sent_from_disk_makes_the_exchange_its_bytes_make() {
        let (_dir, file, bytes) = resting_piano(40);
        assert!(bytes.len() > 3 * 32720, "a body of several chunks");
        let at = Location { bank: 0, slot: 0 };
        let mut sent = Vec::new();
        for payload in [
            Payload::File {
                file,
                print: Print { crc: 0, len: 0 },
            },
            Payload::Bytes(bytes.clone()),
        ] {
            let mut device = Puppet::stocked(&[("Bank 1", 400)], &[(at, "Grand")]);
            let (flow, events) = drive(&mut device, put_piano(payload, holds("Grand", 121)));
            assert!(flow == Flow::Continue);
            let said: Vec<DeviceEvent> = events.try_iter().collect();
            assert_eq!(failures(&said), Vec::<&str>::new());
            sent.push(frames(&device));
        }
        let (from_disk, from_memory) = (&sent[0], &sent[1]);
        assert_eq!(from_disk.len(), from_memory.len(), "frames sent");
        let differs = from_disk.iter().zip(from_memory).position(|(a, b)| a != b);
        assert_eq!(differs, None, "the first frame that differs");
    }

    /// An occupant goes back into its slot from a session of its own once a write stops
    /// partway, alone or in a batch: an instrument keeps an unfinished write as an object
    /// of its own when another write follows it in the same session.
    #[test]
    fn a_write_that_stops_partway_closes_its_session_before_the_occupant_goes_back() {
        let (_dir, file, _) = resting_piano(40);
        let payload = || Payload::File {
            file: file.clone(),
            print: Print { crc: 0, len: 0 },
        };
        drive(
            &mut Puppet::stocked(&[("Bank 1", 400)], &[]),
            put_piano(payload(), Expect::Vacant),
        );
        let reads = file.take_reads().len();
        let at = Location { bank: 0, slot: 0 };
        let batch = DeviceCmd::SendAll {
            class: ObjectClass::Piano,
            items: vec![Outgoing {
                id: 1,
                at,
                name: "Upright.npno".into(),
                payload: payload(),
                expect: holds("Grand", 121),
            }],
        };
        for send in [put_piano(payload(), holds("Grand", 121)), batch] {
            let label = send.label();
            file.vanish_after(reads - 2);
            let mut device = Puppet::stocked(&[("Bank 1", 400)], &[(at, "Grand")]);
            drive(&mut device, send);

            let commands = device.commands();
            let begun: Vec<usize> = (0..commands.len())
                .filter(|&i| commands[i] == cmd::BEGIN_WRITE)
                .collect();
            let [write, restore] = begun[..] else {
                panic!(
                    "{label}: {} writes begun, not the write and its restore",
                    begun.len()
                )
            };
            let between = &commands[write..restore];
            assert!(
                between.contains(&cmd::SESSION_CLOSE) && between.contains(&cmd::SESSION_OPEN),
                "{label}: the restore began in the session of the write that stopped: \
                 {between:#04x?}"
            );
        }
    }

    /// A file that stops reading partway through its transfer fails the send as a refused
    /// write does: the occupant is put back, the instrument stays attached, nothing is
    /// reported sent, and the failure names the file.
    #[test]
    fn a_file_that_vanishes_mid_send_puts_the_occupant_back_and_says_so() {
        let (_dir, file, _) = resting_piano(40);
        let payload = || Payload::File {
            file: file.clone(),
            print: Print { crc: 0, len: 0 },
        };
        drive(
            &mut Puppet::stocked(&[("Bank 1", 400)], &[]),
            put_piano(payload(), Expect::Vacant),
        );
        let reads = file.take_reads().len();
        // The last two reads are the transfer's last two chunks.
        file.vanish_after(reads - 2);

        let at = Location { bank: 0, slot: 0 };
        let mut device = Puppet::stocked(&[("Bank 1", 400)], &[(at, "Grand")]);
        let (flow, events) = drive(&mut device, put_piano(payload(), holds("Grand", 121)));

        assert!(flow == Flow::Continue, "a file is not the instrument");
        assert_eq!(
            written_names(&device),
            ["Upright", "Grand"],
            "sent, then restored"
        );
        assert!(
            device.data_len > 0,
            "it failed partway through the transfer"
        );
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        assert!(!said
            .iter()
            .any(|event| matches!(event, DeviceEvent::Sent { .. })));
        let failed = failures(&said);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].contains("“Upright.npno” could not be read from its file")
                && failed[0].contains("1:1 was restored"),
            "{}",
            failed[0]
        );
    }

    /// An occupant's body of `len` bytes, held whole, for a test that compares against it.
    fn occupant_body(len: u32) -> Vec<u8> {
        (0..len).map(occupant_byte).collect()
    }

    /// The file an occupant of `len` bytes at `at` is kept as: the one its read rebuilds.
    fn occupant_file(at: Location, len: u32) -> Vec<u8> {
        envelope::wrap("npno", at, OCCUPANT_VERSION, u32::MAX, &occupant_body(len)).unwrap()
    }

    /// Where a test keeps occupants: a folder of its own.
    fn scratch_in(dir: &crate::testing::Temp) -> Scratch {
        let scratch = Scratch::default();
        scratch.keep_in(Some(dir.0.clone()));
        scratch
    }

    /// A piano slot holding an occupant of a vendor's size is read into a file, not into
    /// memory, and a refused write puts it back from that file, after which the file is
    /// gone. No allocation comes near the occupant's size.
    #[test]
    fn a_large_occupant_waits_in_a_file_and_is_put_back_from_it_in_bounded_memory() {
        let len: u32 = 48 << 20;
        let crc = occupant_crc(len);
        let at = Location { bank: 0, slot: 0 };
        let dir = crate::testing::Temp::new();
        let scratch = scratch_in(&dir);
        let mut device = Puppet::stocked(&[("Bank 1", 400)], &[(at, "Grand")])
            .holding(len, "npno")
            .refusing_the_first_write()
            .forgetful();
        let payload = Payload::Bytes(crate::testing::piano(2));

        let ((flow, events), largest) = crate::testing::largest_allocation(|| {
            drive_keeping(
                &mut device,
                put_piano(payload, holds("Grand", len)),
                &scratch,
            )
        });

        assert!(flow == Flow::Continue);
        assert!(
            largest < len as usize / 100,
            "the largest allocation was {largest} bytes, of a {len}-byte occupant"
        );
        assert_eq!(
            written_names(&device),
            ["Upright", "Grand"],
            "refused, then restored"
        );
        assert_eq!(
            device.data_len,
            u64::from(len),
            "the restore carried a body"
        );
        assert_eq!(device.data.value(), crc, "and the body is the occupant's");
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        let failed = failures(&said);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("1:1 was restored"), "{}", failed[0]);
        assert_eq!(dir.names(""), Vec::<String>::new(), "the file is let go");
    }

    /// Put back from its file, an occupant makes the exchange its bytes make when they are
    /// written from memory, frame for frame.
    #[test]
    fn a_large_occupant_put_back_from_its_file_makes_the_exchange_its_bytes_make() {
        let len: u32 = 3 << 20;
        let at = Location { bank: 0, slot: 0 };
        let dir = crate::testing::Temp::new();
        let mut restored = Puppet::stocked(&[("Bank 1", 400)], &[(at, "Grand")])
            .holding(len, "npno")
            .refusing_the_first_write();
        drive_keeping(
            &mut restored,
            put_piano(
                Payload::Bytes(crate::testing::piano(2)),
                holds("Grand", len),
            ),
            &scratch_in(&dir),
        );
        let mut written = Puppet::stocked(&[("Bank 1", 400)], &[]);
        drive(
            &mut written,
            DeviceCmd::Put {
                id: 1,
                class: ObjectClass::Piano,
                at,
                name: "Grand.npno".into(),
                payload: Payload::Bytes(occupant_file(at, len)),
                expect: Expect::Vacant,
            },
        );

        // From the reservation the write makes, through the session's close.
        let from_status = |device: &Puppet| {
            let frames = frames(device);
            let status = device
                .heard
                .iter()
                .rposition(|msg| {
                    msg.command == cmd::STATUS && matches!(msg.service, Service::Program)
                })
                .expect("a library write reserves space");
            frames[status..].to_vec()
        };
        let (from_file, from_memory) = (from_status(&restored), from_status(&written));
        assert!(from_file.len() > 100, "a body of many chunks");
        assert_eq!(from_file.len(), from_memory.len(), "frames sent");
        let differs = from_file.iter().zip(&from_memory).position(|(a, b)| a != b);
        assert_eq!(differs, None, "the first frame that differs");
    }

    /// A large occupant that cannot be put back stays in the file it was read into, which
    /// is whole, and the failure says where it is.
    #[test]
    fn a_large_occupant_that_cannot_be_put_back_stays_in_its_file() {
        let len: u32 = 2 << 20;
        let at = Location { bank: 0, slot: 0 };
        let dir = crate::testing::Temp::new();
        let mut device = Puppet::stocked(&[("Bank 1", 400)], &[(at, "Grand")])
            .holding(len, "npno")
            .refusing_every_write();
        let (flow, events) = drive_keeping(
            &mut device,
            put_piano(
                Payload::Bytes(crate::testing::piano(2)),
                holds("Grand", len),
            ),
            &scratch_in(&dir),
        );
        assert!(flow == Flow::Continue, "a refusal is not a disconnection");

        let kept = dir.at("drawbar-rescued-1-1 (Grand).npno");
        assert_eq!(dir.names(""), ["drawbar-rescued-1-1 (Grand).npno"]);
        assert!(
            dir.read("drawbar-rescued-1-1 (Grand).npno") == occupant_file(at, len),
            "the kept file is the occupant's"
        );
        let said: Vec<DeviceEvent> = events.try_iter().collect();
        let places: Vec<&str> = said
            .iter()
            .filter_map(|event| match event {
                DeviceEvent::Kept { place, .. } => Some(place.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(places, [kept.display().to_string()]);
        let failed = failures(&said);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].contains(&format!("kept at {}", kept.display())),
            "{}",
            failed[0]
        );
    }

    #[test]
    fn a_refusal_is_not_a_disconnection() {
        let (flow, _) = drive(
            &mut Puppet::new(3),
            DeviceCmd::Get {
                class: ObjectClass::Program,
                at: Location { bank: 30, slot: 3 },
                why: Purpose::View,
            },
        );
        assert!(flow == Flow::Continue);
    }
}
