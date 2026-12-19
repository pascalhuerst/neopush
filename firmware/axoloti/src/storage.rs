//! Project storage. Not there yet on this board (the SD card is stage 5), so
//! for now saving fails and nothing can be loaded. The sequencer core copes:
//! it starts with an empty project and reports failed saves on the display.

use neopush_core::hal::Storage;

/// There is no storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unavailable;

/// A `Storage` that holds nothing and accepts nothing.
pub struct NoStorage;

impl Storage for NoStorage {
    type Error = Unavailable;

    fn begin_write(&mut self, _slot: u8) -> Result<(), Unavailable> {
        Err(Unavailable)
    }
    fn write(&mut self, _data: &[u8]) -> Result<(), Unavailable> {
        Err(Unavailable)
    }
    fn end_write(&mut self) -> Result<(), Unavailable> {
        Err(Unavailable)
    }
    fn begin_read(&mut self, _slot: u8) -> Result<bool, Unavailable> {
        Ok(false)
    }
    fn read(&mut self, _buf: &mut [u8]) -> Result<usize, Unavailable> {
        Err(Unavailable)
    }
}
