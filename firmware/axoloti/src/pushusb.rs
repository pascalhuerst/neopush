//! The Push 1 on the USB host port: pumps MIDI between the device's bulk
//! endpoints and two byte pipes, converting to and from USB MIDI packets
//! with the codec in `neopush-core`.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Instant;
use embassy_usb::class::midi::host::{MidiError, MidiHost, MidiSender};
use embassy_usb::driver::host::{DeviceEvent, UsbHostAllocator, UsbHostController};
use embassy_usb::host::{BusController, BusHandle, BusRoute};
use neopush_core::usbmidi::{self, Encoder, PACKET_LEN};

use crate::bridge::{drain, MidiPipe};

/// USB identity of the Push 1 (for the log only; any MIDI device is accepted).
pub const PUSH1_VID_PID: (u16, u16) = (0x09E8, 0x0015);

/// USB MIDI cable of the Push "User port". Cable 0 is the "Live port".
pub const USER_CABLE: u8 = 1;

/// Largest bulk packet on a full speed bus.
const MAX_PACKET: usize = 64;

/// Bytes per OUT transfer: one event packet short of a full bulk packet.
///
/// A transfer that exactly fills its last packet makes Embassy's MIDI class
/// append a zero length packet. USB MIDI is a stream and needs no such
/// terminator (Linux never sends one), and the Push 1 does not cope: with 64
/// byte transfers it refused all further data after the second one. Since
/// transfers stay below the packet size, output runs without a hiccup
/// (verified on hardware).
const MAX_OUT: usize = MAX_PACKET - PACKET_LEN;

/// Traffic counters for the console, since there is no other way to look
/// inside. Read and reset them with [`Stats::take`].
pub struct Stats {
    bytes_out: AtomicU32,
    transfers_out: AtomicU32,
    worst_out_us: AtomicU32,
    bytes_in: AtomicU32,
}

/// One reading of [`Stats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// MIDI bytes sent to the device.
    pub bytes_out: u32,
    /// Bulk OUT transfers that carried them.
    pub transfers_out: u32,
    /// Longest single OUT transfer in microseconds (the device stalling us).
    pub worst_out_us: u32,
    /// MIDI bytes received on the selected cable.
    pub bytes_in: u32,
}

impl Stats {
    pub const fn new() -> Self {
        Self {
            bytes_out: AtomicU32::new(0),
            transfers_out: AtomicU32::new(0),
            worst_out_us: AtomicU32::new(0),
            bytes_in: AtomicU32::new(0),
        }
    }

    /// Returns the counters since the last call and clears them.
    pub fn take(&self) -> Reading {
        Reading {
            bytes_out: self.bytes_out.swap(0, Ordering::Relaxed),
            transfers_out: self.transfers_out.swap(0, Ordering::Relaxed),
            worst_out_us: self.worst_out_us.swap(0, Ordering::Relaxed),
            bytes_in: self.bytes_in.swap(0, Ordering::Relaxed),
        }
    }
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

/// Everything shared between the USB host side and whoever talks to the
/// Push: the two byte queues, the traffic counters and the attach state.
/// Meant to be a `static`.
pub struct Link<const T: usize, const R: usize> {
    /// MIDI for the Push. Sized by the user: a full redraw is about 1.5 kB.
    pub to_push: MidiPipe<T>,
    /// MIDI from the Push (User port only).
    pub from_push: MidiPipe<R>,
    pub stats: Stats,
    /// Raised each time a Push has been enumerated and is ready. Its LEDs and
    /// display are in an unknown state then: start from a fresh `Push` driver.
    pub attached: Signal<CriticalSectionRawMutex, ()>,
    online: AtomicBool,
}

impl<const T: usize, const R: usize> Link<T, R> {
    pub const fn new() -> Self {
        Self {
            to_push: MidiPipe::new(),
            from_push: MidiPipe::new(),
            stats: Stats::new(),
            attached: Signal::new(),
            online: AtomicBool::new(false),
        }
    }

    /// Whether a Push is currently connected and usable.
    pub fn is_online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }
}

impl<const T: usize, const R: usize> Default for Link<T, R> {
    fn default() -> Self {
        Self::new()
    }
}

/// Runs the USB host port forever: waits for a device, enumerates it, and if
/// it is a MIDI device pumps data through `link` until it goes away.
pub async fn serve<'d, C, const T: usize, const R: usize>(
    mut ctrl: BusController<'d, C>,
    bus: BusHandle<'d, C::Allocator>,
    link: &Link<T, R>,
) -> !
where
    C: UsbHostController<'d>,
{
    loop {
        link.online.store(false, Ordering::Relaxed);
        log::info!("usb host: waiting for a device");
        let speed = ctrl.wait_for_connection().await;

        let mut config_buf = [0u8; 512];
        let (info, len) = match bus.enumerate(BusRoute::Direct(speed), &mut config_buf).await {
            Ok(r) => r,
            Err(e) => {
                log::error!("usb host: enumeration failed: {:?}", e);
                continue;
            }
        };
        let id = (info.device_desc.vendor_id, info.device_desc.product_id);
        log::info!(
            "usb host: {:04x}:{:04x} at address {}{}",
            id.0,
            id.1,
            info.device_address,
            if id == PUSH1_VID_PID { " (Push 1)" } else { " (not a Push 1)" }
        );
        let midi = match MidiHost::new(&bus, &config_buf[..len], &info) {
            Ok(m) => m,
            Err(e) => {
                log::error!("usb host: not usable as a MIDI device: {}", e);
                continue;
            }
        };

        drain(&link.to_push);
        drain(&link.from_push);
        link.online.store(true, Ordering::Relaxed);
        link.attached.signal(());

        let pump = run(midi, USER_CABLE, &link.to_push, &link.from_push, &link.stats);
        let gone = async {
            loop {
                match ctrl.wait_for_device_event().await {
                    DeviceEvent::Disconnected => break "disconnected",
                    DeviceEvent::Overcurrent => break "over-current",
                    _ => {}
                }
            }
        };
        match select(pump, gone).await {
            Either::First(e) => log::error!("usb host: MIDI pump stopped: {:?}", e),
            Either::Second(why) => log::warn!("usb host: device gone: {}", why),
        }
    }
}

/// Why the pump stopped.
#[derive(Debug)]
pub enum Stopped {
    /// The device has no bulk MIDI endpoint in one of the directions.
    MissingEndpoint,
    /// A transfer failed, which is also what unplugging looks like.
    Transfer(MidiError),
}

/// Runs until the device fails or is unplugged and returns the reason.
///
/// `to_dev` carries the MIDI byte stream for the device, `from_dev` receives
/// what it sends on `cable`; traffic on other cables is ignored.
pub async fn run<'d, A, const T: usize, const R: usize>(
    midi: MidiHost<'d, A>,
    cable: u8,
    to_dev: &MidiPipe<T>,
    from_dev: &MidiPipe<R>,
    stats: &Stats,
) -> Stopped
where
    A: UsbHostAllocator<'d>,
{
    let (Some(mut tx), Some(mut rx), _info) = midi.split() else {
        return Stopped::MissingEndpoint;
    };

    let out = async {
        let mut encoder = Encoder::new(cable);
        let mut bytes = [0u8; 48];
        let mut packets = [0u8; MAX_OUT];
        loop {
            let n = to_dev.read(&mut bytes).await;
            // The number of packets per byte varies (a realtime byte or the
            // end of a SysEx is a packet of its own), so fill the transfer
            // packet by packet and send whenever it is full.
            let mut len = 0;
            for &byte in &bytes[..n] {
                if let Some(p) = encoder.feed(byte) {
                    packets[len..len + PACKET_LEN].copy_from_slice(&p);
                    len += PACKET_LEN;
                    if len == MAX_OUT {
                        if let Err(e) = send(&mut tx, &packets[..len], stats).await {
                            return e;
                        }
                        len = 0;
                    }
                }
            }
            if len > 0 {
                if let Err(e) = send(&mut tx, &packets[..len], stats).await {
                    return e;
                }
            }
            stats.bytes_out.fetch_add(n as u32, Ordering::Relaxed);
        }
    };

    let inp = async {
        let mut buf = [0u8; MAX_PACKET];
        loop {
            let n = match rx.read_transfer(&mut buf).await {
                Ok(n) => n,
                Err(e) => return e,
            };
            for packet in buf[..n].as_chunks::<PACKET_LEN>().0 {
                let (c, data) = usbmidi::decode(packet);
                if c == cable && !data.is_empty() {
                    stats.bytes_in.fetch_add(data.len() as u32, Ordering::Relaxed);
                    if from_dev.try_write(data).is_err() {
                        log::warn!("push rx overflow");
                    }
                }
            }
        }
    };

    match select(out, inp).await {
        Either::First(e) | Either::Second(e) => Stopped::Transfer(e),
    }
}

/// One OUT transfer, timed for the statistics.
async fn send<'d, A: UsbHostAllocator<'d>>(
    tx: &mut MidiSender<'d, A>,
    packets: &[u8],
    stats: &Stats,
) -> Result<(), MidiError> {
    let start = Instant::now();
    tx.write_packet(packets).await?;
    let us = start.elapsed().as_micros().min(u32::MAX as u64) as u32;
    stats.worst_out_us.fetch_max(us, Ordering::Relaxed);
    stats.transfers_out.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Dumps the host controller's registers to the log: the raw material for
/// debugging a stuck transfer without a probe. Read-only, safe at any time.
pub fn log_host_registers() {
    let r = embassy_stm32::pac::USB_OTG_HS;
    log::info!(
        "otg: gintsts {:08x} gintmsk {:08x} hprt {:08x} hfnum {:08x} hnptxsts {:08x} haint {:08x} haintmsk {:08x} grxfsiz {:08x} hnptxfsiz {:08x}",
        r.gintsts().read().0,
        r.gintmsk().read().0,
        r.hprt().read().0,
        r.hfnum().read().0,
        r.hnptxsts().read().0,
        r.haint().read().0,
        r.haintmsk().read().0,
        r.grxfsiz().read().0,
        r.hnptxfsiz().read().0,
    );
    for ch in 0..4 {
        log::info!(
            "otg ch{}: hcchar {:08x} hcint {:08x} hcintmsk {:08x} hctsiz {:08x}",
            ch,
            r.hcchar(ch).read().0,
            r.hcint(ch).read().0,
            r.hcintmsk(ch).read().0,
            r.hctsiz(ch).read().0,
        );
    }
}
