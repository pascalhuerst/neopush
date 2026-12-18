//! Hardware abstraction traits. Each platform (Linux, STM32, ...) provides
//! implementations; the core only ever talks to these.

/// A MIDI output. `send` takes one or more complete MIDI messages.
pub trait MidiOut {
    type Error: core::fmt::Debug;
    fn send(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// A non-blocking MIDI input delivering a raw byte stream.
pub trait MidiIn {
    type Error: core::fmt::Debug;
    /// Copies pending bytes into `buf` and returns how many were written.
    /// Returns `Ok(0)` when nothing is pending. Never blocks.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error>;
}

impl<T: MidiOut + ?Sized> MidiOut for &mut T {
    type Error = T::Error;
    fn send(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        (**self).send(bytes)
    }
}

/// Non-volatile storage for projects, addressed by slot number. Data is
/// written and read as a stream so no platform needs a project sized buffer.
pub trait Storage {
    type Error: core::fmt::Debug;
    /// Starts (over)writing a slot.
    fn begin_write(&mut self, slot: u8) -> Result<(), Self::Error>;
    fn write(&mut self, data: &[u8]) -> Result<(), Self::Error>;
    /// Completes the write; only now may the old content be replaced.
    fn end_write(&mut self) -> Result<(), Self::Error>;
    /// Starts reading a slot. Returns `false` if the slot is empty.
    fn begin_read(&mut self, slot: u8) -> Result<bool, Self::Error>;
    /// Reads up to `buf.len()` bytes; 0 means end of data.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error>;
}
