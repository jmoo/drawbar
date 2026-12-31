//! Real USB transport, via `nusb` (pure Rust: macOS/IOKit, Linux/usbfs, Windows/WinUSB).
//!
//! Enumeration lives here and not in the portable core because WebUSB has no
//! programmatic device listing: its `requestDevice()` needs a user gesture.

use std::time::Duration;

use nusb::transfer::{Control, ControlType, Queue, RequestBuffer};
use nusb::{DeviceInfo, Interface};

use super::record::Recorder;
use super::{needs_terminator, Transport, CLASS_VENDOR_SPECIFIC, EP_IN, EP_OUT};
use crate::deadline::with_timeout;
use crate::error::{Error, OpenStep, Result};

pub use super::{PRODUCT_ID_ELECTRO5, VENDOR_ID};
// Re-exported so callers can name a control recipient without depending on `nusb`.
pub use nusb::transfer::Recipient;

/// How long a canceled transfer is given to come back before the transport is declared
/// out of step. Cancellation is local to the host controller, so this covers a stall,
/// not a device round trip.
const REAP_LIMIT: Duration = Duration::from_secs(2);

fn map_err<E: std::fmt::Display>(what: &str) -> impl FnOnce(E) -> Error + '_ {
    move |e| Error::Transport(format!("{what}: {e}"))
}

/// Why the device would not open.
///
/// A missing udev rule fails here, before the interface claim: the usbfs node is not
/// writable, so the device never opens. The hint naming the rule has to be attached to
/// this error to be seen.
fn open_error(e: std::io::Error) -> Error {
    let hint = if cfg!(target_os = "linux") && e.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "; no write access to the device node, usually because no udev rule grants it \
             for vendor {VENDOR_ID:04x}"
        )
    } else {
        String::new()
    };
    OpenStep::Device.failed(format!("opening device: {e}{hint}"))
}

/// Every attached Clavia device.
pub fn list() -> Result<Vec<DeviceInfo>> {
    Ok(nusb::list_devices()
        .map_err(map_err("listing usb devices"))?
        .filter(|d| d.vendor_id() == VENDOR_ID)
        .collect())
}

pub struct UsbTransport {
    interface: Interface,
    /// `wMaxPacketSize` for [`EP_OUT`], read from the interface descriptor. It decides
    /// which frames need a terminating zero-length packet, and it is 64 only because
    /// this link is full speed.
    out_packet: usize,
    /// The product string from the device descriptor, if it has one.
    product: Option<String>,
    /// Set to mirror every frame into a replay script. `None` is the normal case.
    record: Option<Recorder>,
    /// A persistent IN queue with one buffer submitted per read. The protocol takes
    /// turns, so at most one transfer is outstanding.
    read_queue: Queue<RequestBuffer>,
}

impl UsbTransport {
    /// Open the first attached Clavia device.
    pub fn open_first() -> Result<Self> {
        let info = list()?
            .into_iter()
            .next()
            .ok_or_else(|| Error::Transport("no Clavia device found".into()))?;
        Self::open(&info)
    }

    pub fn open(info: &DeviceInfo) -> Result<Self> {
        // Find the vendor-specific interface by class; the audio/MIDI interface must be
        // left to the OS driver.
        let iface_num = info
            .interfaces()
            .find(|i| i.class() == CLASS_VENDOR_SPECIFIC)
            .map(|i| i.interface_number())
            .ok_or_else(|| {
                OpenStep::Interface
                    .failed("device exposes no vendor-specific interface; is this a Nord?")
            })?;

        let device = info.open().map_err(open_error)?;
        let interface = device.claim_interface(iface_num).map_err(|e| {
            OpenStep::Claim.failed(format!(
                "claiming the vendor interface (another application holding it, such as \
                 Nord Sound Manager or a WebUSB page, blocks this): {e}"
            ))
        })?;

        let out_packet = interface
            .descriptors()
            .find_map(|alt| {
                alt.endpoints()
                    .find(|ep| ep.address() == EP_OUT)
                    .map(|ep| ep.max_packet_size())
            })
            .filter(|size| *size > 0)
            .ok_or_else(|| {
                OpenStep::Endpoint.failed(format!(
                    "the vendor interface reports no bulk OUT endpoint at {EP_OUT:#04x}"
                ))
            })?;

        let read_queue = interface.bulk_in_queue(EP_IN);
        Ok(Self {
            interface,
            out_packet,
            product: info.product_string().map(str::to_owned),
            record: None,
            read_queue,
        })
    }

    /// End a frame the device would otherwise still be reading; see
    /// [`needs_terminator`].
    async fn terminate(&mut self, written: usize) -> Result<()> {
        if !needs_terminator(written, self.out_packet) {
            return Ok(());
        }
        let completion = self.interface.bulk_out(EP_OUT, Vec::new()).await;
        completion.status.map_err(map_err("bulk write terminator"))
    }

    async fn write_frame(&mut self, buf: &[u8]) -> Result<()> {
        let completion = self.interface.bulk_out(EP_OUT, buf.to_vec()).await;
        completion.status.map_err(map_err("bulk write"))?;
        // A short write truncates a frame and desynchronizes the next response.
        let written = completion.data.actual_length();
        if written != buf.len() {
            return Err(Error::Transport(format!(
                "bulk write sent {written} of {} bytes",
                buf.len()
            )));
        }
        self.terminate(buf.len()).await
    }

    /// The number of the vendor-specific interface this transport claimed.
    pub fn interface_number(&self) -> u8 {
        self.interface.interface_number()
    }

    /// The product string from the device descriptor, or `None` if it has none. It
    /// identifies the instrument (`drawbar_format::accept::Family::from_product` reads it)
    /// and goes into a recording's header.
    pub fn product(&self) -> Option<&str> {
        self.product.as_deref()
    }

    /// Mirror every frame this transport carries into a replay script at `path`.
    ///
    /// The script is written as frames pass, so it stays useful even if the run fails.
    /// Recording an operation that moves a body writes that body out in full.
    pub fn recording_to(mut self, path: &std::path::Path) -> Result<Self> {
        self.record = Some(Recorder::create(path, self.describe().as_deref())?);
        Ok(self)
    }

    /// Model and firmware for the script header, best effort. The model comes from the
    /// descriptor and the rest from endpoint 0; an instrument that does not answer there
    /// is still recorded.
    fn describe(&self) -> Option<String> {
        let product = self.product.as_deref()?;
        Some(match self.identity() {
            Ok(id) => format!(
                "{product}, firmware v{}.{:02} build {}",
                id.firmware / 100,
                id.firmware % 100,
                id.build
            ),
            Err(_) => product.to_string(),
        })
    }

    /// Declare what the frames that follow belong to. No-op when not recording.
    pub fn mark_intent(&mut self, intent: &str) {
        if let Some(r) = self.record.as_mut() {
            r.intent(intent);
        }
    }

    /// Record that the transaction just performed failed. No-op when not recording.
    pub fn mark_expect(&mut self, e: &Error) {
        if let Some(r) = self.record.as_mut() {
            r.expect(e);
        }
    }

    /// Report the first error the recorder hit, if it is recording, and resume
    /// recording.
    ///
    /// ⚠️ Call once the transaction has closed, never inside one. A failed script write
    /// does not abort a live session, because a short script is better than an
    /// instrument left mid-transaction. Never calling this loses frames silently.
    pub fn finish_recording(&mut self) -> Result<()> {
        match self.record.as_mut() {
            Some(r) => r.check(),
            None => Ok(()),
        }
    }
}

/// What the device says about itself on endpoint 0, outside the bulk protocol.
///
/// Read with no session open, so it answers even when the instrument is wedged and
/// nothing else does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// Firmware version in hundredths: `204` is 2.04. The USB descriptor carries the
    /// same value as `bcdDevice`, which confirms the scaling.
    pub firmware: u16,
    /// Largest transfer the device will accept or produce, in bytes, framing included.
    ///
    /// [`crate::op`]'s read chunk is this minus the frame header and CRC.
    pub max_transfer: u32,
    /// See [`UsbTransport::kind`].
    pub kind: u16,
    /// Reported at request `0x05`. Possibly a build number; unconfirmed.
    pub build: u16,
}

/// How long one identity request may take.
const IDENTITY_LIMIT: Duration = Duration::from_millis(500);

impl UsbTransport {
    /// What the device answers at request `0x00`: a small number that can differ between
    /// two that share a product name. Read-only, and safe wherever
    /// [`UsbTransport::identity`] is, which fails where any one of its requests does.
    ///
    /// ⚠️ Whether it follows the model or the firmware is not known.
    pub fn kind(&self) -> Result<u16> {
        self.identity_word(0x00)
    }

    fn identity_word(&self, request: u8) -> Result<u16> {
        let b = self.vendor_control_in(Recipient::Device, request, 0, 0, 2, IDENTITY_LIMIT)?;
        if b.len() < 2 {
            return Err(Error::Transport(format!(
                "vendor request {request:#04x} returned {} bytes, expected 2",
                b.len()
            )));
        }
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    /// Ask the device to identify itself over endpoint 0. Read-only.
    ///
    /// Opens no transaction, so unlike everything in [`crate::op`] this is safe on an
    /// instrument in an unknown state.
    pub fn identity(&self) -> Result<Identity> {
        let max = self.vendor_control_in(Recipient::Device, 0x08, 0, 0, 4, IDENTITY_LIMIT)?;
        if max.len() < 4 {
            return Err(Error::Transport(format!(
                "vendor request 0x08 returned {} bytes, expected 4",
                max.len()
            )));
        }

        Ok(Identity {
            kind: self.kind()?,
            firmware: self.identity_word(0x04)?,
            build: self.identity_word(0x05)?,
            max_transfer: u32::from_le_bytes([max[0], max[1], max[2], max[3]]),
        })
    }

    /// One vendor control read on endpoint 0, outside the bulk protocol.
    ///
    /// Not part of [`Transport`]: WebUSB can issue control transfers, but nothing
    /// portable uses this, and the replay backend would have to fake a channel no
    /// capture covers.
    ///
    /// Returns the bytes the device sent, which may be fewer than `len`. An
    /// unrecognized request stalls the endpoint and surfaces as an error.
    ///
    /// The driver enforces `timeout`, so this cannot hang the way a bulk read can.
    pub fn vendor_control_in(
        &self,
        recipient: Recipient,
        request: u8,
        value: u16,
        index: u16,
        len: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let control = Control {
            control_type: ControlType::Vendor,
            recipient,
            request,
            value,
            index,
        };
        let n = self
            .interface
            .control_in_blocking(control, &mut buf, timeout)
            .map_err(map_err("vendor control read"))?;
        buf.truncate(n);
        Ok(buf)
    }
}

impl UsbTransport {
    fn record(&mut self, step: impl FnOnce(&mut Recorder)) {
        if let Some(r) = self.record.as_mut() {
            step(r);
        }
    }

    /// Record a completed write as the step it was.
    fn wrote(&mut self, buf: &[u8], result: Result<()>) -> Result<()> {
        match &result {
            Ok(()) => self.record(|r| r.out(buf)),
            Err(e) => self.record(|r| r.out_error(buf, e)),
        }
        result
    }

    /// Record a completed read as the step it was.
    fn received(&mut self, completion: nusb::transfer::Completion<Vec<u8>>) -> Result<Vec<u8>> {
        match completion.status.map_err(map_err("bulk read")) {
            Ok(()) => {
                self.record(|r| r.r#in(&completion.data));
                Ok(completion.data)
            }
            Err(e) => {
                self.record(|r| r.in_error(&e));
                Err(e)
            }
        }
    }
}

impl Transport for UsbTransport {
    // The terminator is a packet, not a frame, so it is not recorded.
    async fn write(&mut self, buf: &[u8]) -> Result<()> {
        let result = self.write_frame(buf).await;
        self.wrote(buf, result)
    }

    async fn read(&mut self, max: usize) -> Result<Vec<u8>> {
        self.read_queue.submit(RequestBuffer::new(max));
        let completion = self.read_queue.next_complete().await;
        self.received(completion)
    }

    async fn write_timeout(&mut self, buf: &[u8], limit: Duration) -> Result<bool> {
        // Each `bulk_out` owns its transfer, so dropping the future cancels it.
        match with_timeout(self.write_frame(buf), limit).await {
            Some(result) => self.wrote(buf, result).map(|()| true),
            None => {
                self.record(|r| r.out_timeout(buf));
                Ok(false)
            }
        }
    }

    async fn read_timeout(&mut self, max: usize, limit: Duration) -> Result<Option<Vec<u8>>> {
        self.read_queue.submit(RequestBuffer::new(max));

        if let Some(completion) = with_timeout(self.read_queue.next_complete(), limit).await {
            return self.received(completion).map(Some);
        }

        // Cancel and reap the OS-owned transfer before any later read can consume it.
        self.read_queue.cancel_all();
        if with_timeout(self.read_queue.next_complete(), REAP_LIMIT)
            .await
            .is_some()
        {
            self.record(Recorder::in_timeout);
            return Ok(None);
        }
        // An unreaped cancellation leaves the response queue out of step.
        let e = Error::Transport(
            "read timed out and the transfer could not be canceled; \
             the connection is out of step and the instrument needs a power cycle"
                .into(),
        );
        self.record(|r| r.in_error(&e));
        Err(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error as IoError, ErrorKind};

    #[test]
    #[cfg_attr(not(target_os = "linux"), ignore = "the hint is Linux-only")]
    fn permission_denied_names_the_udev_rule() {
        let msg = open_error(IoError::from(ErrorKind::PermissionDenied)).to_string();
        assert!(msg.contains("udev"), "{msg}");
        assert!(msg.contains("0ffc"), "{msg}");
    }

    /// A udev rule would not fix an unplugged or busy device.
    #[test]
    fn other_failures_do_not_mention_udev() {
        for kind in [ErrorKind::NotFound, ErrorKind::ResourceBusy] {
            let msg = open_error(IoError::from(kind)).to_string();
            assert!(!msg.contains("udev"), "{kind:?}: {msg}");
        }
    }
}
