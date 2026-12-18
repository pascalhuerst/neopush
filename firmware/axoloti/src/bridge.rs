//! Glue between the async drivers and the synchronous, non-blocking HAL
//! traits of the core: a byte pipe per direction. Driver tasks sit on one
//! end, the core's `MidiOut` / `MidiIn` on the other.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::pipe::Pipe;
use neopush_core::hal::{MidiIn, MidiOut};

/// A MIDI byte queue of `N` bytes.
pub type MidiPipe<const N: usize> = Pipe<CriticalSectionRawMutex, N>;

/// The queue was full; the message was dropped as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overflow;

/// `MidiOut` that queues whole messages for a driver task.
pub struct PipeOut<'a, const N: usize>(pub &'a MidiPipe<N>);

impl<const N: usize> MidiOut for PipeOut<'_, N> {
    type Error = Overflow;

    fn send(&mut self, bytes: &[u8]) -> Result<(), Overflow> {
        // All or nothing: half a message would corrupt the stream. Only the
        // reader runs concurrently, so the space can only grow after the check.
        if self.0.free_capacity() < bytes.len() {
            return Err(Overflow);
        }
        self.0.try_write_all(bytes).map_err(|_| Overflow)
    }
}

/// `MidiIn` that hands out whatever a driver task has received.
pub struct PipeIn<'a, const N: usize>(pub &'a MidiPipe<N>);

impl<const N: usize> MidiIn for PipeIn<'_, N> {
    type Error = core::convert::Infallible;

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        Ok(self.0.try_read(buf).unwrap_or(0))
    }
}

/// Throws away everything that is queued (after a device went away).
pub fn drain<const N: usize>(pipe: &MidiPipe<N>) {
    let mut buf = [0u8; 32];
    while pipe.try_read(&mut buf).is_ok() {}
}
