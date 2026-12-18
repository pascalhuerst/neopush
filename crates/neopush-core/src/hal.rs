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
