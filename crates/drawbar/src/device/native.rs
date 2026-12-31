//! Desktop link: `nusb` enumeration, and a thread that owns the transport.
//!
//! The worker is a plain thread blocking on its command channel. The protocol runs one
//! transaction at a time, so a thread that runs each command to completion is the whole
//! scheduler.

use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use drawbar_usb::device::Device;
use drawbar_usb::transport::{usb, UsbTransport};
use eframe::egui;

use super::scratch::Scratch;
use super::worker::{self, Emit, Flow};
use super::{ConnectFault, DeviceCard, DeviceCmd, DeviceEvent};

/// How often [`Link::join`] looks at a worker it is waiting for.
const SETTLE: Duration = Duration::from_millis(10);

pub struct Link {
    ctx: egui::Context,
    events: Sender<DeviceEvent>,
    /// `None` while disconnected. Dropping it is what ends the worker thread.
    commands: Option<Sender<DeviceCmd>>,
    /// The running worker, kept so quitting can wait for its session to close.
    worker: Option<JoinHandle<()>>,
    /// Shared with every worker, so where it keeps files can change while one runs.
    scratch: Scratch,
}

impl Link {
    pub fn new(ctx: egui::Context, events: Sender<DeviceEvent>, scratch: Scratch) -> Link {
        Link {
            ctx,
            events,
            commands: None,
            worker: None,
            scratch,
        }
    }

    pub fn available() -> bool {
        true
    }

    pub fn scratch(&self) -> &Scratch {
        &self.scratch
    }

    pub fn connect(&mut self) {
        let (tx, rx) = mpsc::channel::<DeviceCmd>();
        self.commands = Some(tx);
        let emit = Emit::new(self.events.clone(), self.ctx.clone());
        let scratch = self.scratch.clone();

        let worker = std::thread::Builder::new()
            .name("device".to_string())
            .spawn(move || {
                let mut device = match open() {
                    Ok((card, device)) => {
                        emit.send(DeviceEvent::Connected(card));
                        device
                    }
                    Err(fault) => {
                        emit.send(DeviceEvent::ConnectFailed(fault));
                        return;
                    }
                };
                let mut flow = drawbar_usb::block_on(worker::announce(&mut device, &emit));
                // `recv` ends when the UI drops its sender, so a disconnect that races the
                // thread still stops it.
                if flow == Flow::Continue {
                    flow = Flow::Released;
                    while let Ok(cmd) = rx.recv() {
                        flow =
                            drawbar_usb::block_on(worker::run(&mut device, cmd, &scratch, &emit));
                        if flow != Flow::Continue {
                            break;
                        }
                    }
                }
                // Dropping the device drops its transport and releases the claimed interface,
                // so Nord Sound Manager and drawbar-cli can claim it.
                drop(device);
                emit.send(DeviceEvent::Disconnected {
                    lost: flow == Flow::Lost,
                });
            });
        self.worker = Some(worker.expect("failed to spawn thread"));
    }

    pub fn disconnect(&mut self) {
        // Sent, then the sender is dropped: the queued command still arrives, and the
        // closed channel ends the loop even if it does not.
        if let Some(tx) = self.commands.take() {
            let _ = tx.send(DeviceCmd::Disconnect);
        }
    }

    /// Wait for the worker to finish what it is doing, up to `wait`.
    ///
    /// ⚠️ Bounded, and the handle is dropped either way, so an instrument that has stopped
    /// answering cannot hold the window open. The worker closes the session itself; this
    /// only waits.
    pub fn join(&mut self, wait: Duration) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let since = Instant::now();
        while !worker.is_finished() && since.elapsed() < wait {
            std::thread::sleep(SETTLE);
        }
        if worker.is_finished() {
            let _ = worker.join();
        }
    }

    pub fn send(&mut self, cmd: DeviceCmd) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(cmd);
        }
    }
}

/// The first attached Clavia, with the descriptor facts the card shows.
fn open() -> Result<(DeviceCard, Device<UsbTransport>), ConnectFault> {
    let devices = usb::list().map_err(|e| ConnectFault::find(e.to_string()))?;
    let info = devices.into_iter().next().ok_or_else(|| {
        ConnectFault::find("no Clavia device found. Is the instrument awake and on a data cable?")
    })?;

    let transport = UsbTransport::open(&info).map_err(|e| ConnectFault::open(&e))?;
    // Endpoint 0 is outside sessions. A failure here loses the identity details but
    // leaves the bulk transport usable.
    let identity = transport.identity().ok();
    // Links go by the kind, so it is asked for alone where another request failed.
    let kind = identity.map(|id| id.kind);
    let kind = kind.or_else(|| transport.kind().ok());

    let card = DeviceCard {
        build: identity.map(|id| id.build),
        firmware: identity.map(|id| id.firmware),
        interface: Some(transport.interface_number()),
        kind,
        manufacturer: info.manufacturer_string().map(str::to_string),
        max_transfer: identity.map(|id| id.max_transfer),
        product: info
            .product_string()
            .unwrap_or("unnamed device")
            .to_string(),
        product_id: info.product_id(),
        serial: info.serial_number().map(str::to_string),
        vendor_id: info.vendor_id(),
    };
    let device = Device::new(transport);
    Ok((card, device))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_for_the_worker_is_bounded() {
        let mut link = Link::new(
            egui::Context::default(),
            mpsc::channel().0,
            Scratch::default(),
        );
        let (stop, held) = mpsc::channel::<()>();
        link.worker = Some(std::thread::spawn(move || {
            let _ = held.recv();
        }));

        let wait = Duration::from_millis(50);
        let started = Instant::now();
        link.join(wait);
        assert!(started.elapsed() < wait * 10, "{:?}", started.elapsed());
        assert!(link.worker.is_none(), "the handle is dropped either way");
        drop(stop);
    }
}
