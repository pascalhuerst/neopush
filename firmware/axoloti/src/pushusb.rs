//! The Push 1 on the USB host port: pumps MIDI between the device's bulk
//! endpoints and two byte pipes, converting to and from USB MIDI packets
//! with the codec in `neopush-core`.

use embassy_futures::select::{select, Either};
use embassy_usb::class::midi::host::{MidiError, MidiHost};
use embassy_usb::driver::host::UsbHostAllocator;
use neopush_core::usbmidi::{self, Encoder, PACKET_LEN};

use crate::bridge::MidiPipe;

/// USB identity of the Push 1 (for the log only; any MIDI device is accepted).
pub const PUSH1_VID_PID: (u16, u16) = (0x09E8, 0x0015);

/// USB MIDI cable of the Push "User port". Cable 0 is the "Live port".
pub const USER_CABLE: u8 = 1;

/// Largest bulk packet on a full speed bus.
const MAX_PACKET: usize = 64;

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
) -> Stopped
where
    A: UsbHostAllocator<'d>,
{
    let (Some(mut tx), Some(mut rx), _info) = midi.split() else {
        return Stopped::MissingEndpoint;
    };

    let out = async {
        let mut encoder = Encoder::new(cable);
        // 3 MIDI bytes make at most one packet: 48 bytes fill one bulk packet.
        let mut bytes = [0u8; MAX_PACKET / PACKET_LEN * 3];
        let mut packets = [0u8; MAX_PACKET];
        loop {
            let n = to_dev.read(&mut bytes).await;
            let mut len = 0;
            encoder.encode(&bytes[..n], |p| {
                packets[len..len + PACKET_LEN].copy_from_slice(&p);
                len += PACKET_LEN;
            });
            if len > 0 {
                if let Err(e) = tx.write_packet(&packets[..len]).await {
                    return e;
                }
            }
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
                if c == cable && !data.is_empty() && from_dev.try_write(data).is_err() {
                    log::warn!("push rx overflow");
                }
            }
        }
    };

    match select(out, inp).await {
        Either::First(e) | Either::Second(e) => Stopped::Transfer(e),
    }
}
