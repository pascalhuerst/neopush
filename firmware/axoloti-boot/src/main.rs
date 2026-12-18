//! neopush bootloader for the Axoloti Core.
//!
//! Runs on every reset, before the firmware:
//! - nothing pending: start the firmware in the ACTIVE partition;
//! - an update is staged in the DFU partition: swap it with ACTIVE, start it;
//! - the last update was started but never confirmed (it crashed, hung until
//!   the watchdog fired, or lost the ability to stay up for a few seconds):
//!   swap the previous firmware back.
//!
//! Swapping is resumable: progress is recorded in the state partition, so
//! losing power in the middle continues where it stopped.
//!
//! Both LEDs are lit while the bootloader runs. Normally that is a blink too
//! short to see; during a swap it lasts several seconds (flash sectors are
//! 128 K and slow to erase).
//!
//! No USB here on purpose: updates are received by the running firmware, and
//! the chip's ROM bootloader (hold S1 at power-up) remains as the way out if
//! everything else is broken.
#![no_std]
#![no_main]

use core::cell::RefCell;

use cortex_m_rt::{entry, exception};
use embassy_boot_stm32::{BootLoader, BootLoaderConfig};
use embassy_stm32::flash::{Flash, FLASH_BASE};
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_sync::blocking_mutex::Mutex;

#[entry]
fn main() -> ! {
    let p = embassy_stm32::init(Default::default());

    // Left lit on purpose; the firmware takes the pins over when it starts.
    core::mem::forget(Output::new(p.PG6, Level::High, Speed::Low));
    core::mem::forget(Output::new(p.PC6, Level::High, Speed::Low));

    let flash = Mutex::new(RefCell::new(Flash::new_blocking(p.FLASH, Default::default())));
    let config = BootLoaderConfig::from_linkerfile_blocking(&flash, &flash, &flash);
    let active_offset = config.active.offset();
    let bl = BootLoader::prepare::<_, _, _, 4096>(config);

    unsafe { bl.load(FLASH_BASE as u32 + active_offset) }
}

#[no_mangle]
#[cfg_attr(target_os = "none", link_section = ".HardFault.user")]
unsafe extern "C" fn HardFault() {
    cortex_m::peripheral::SCB::sys_reset();
}

#[exception]
unsafe fn DefaultHandler(_: i16) -> ! {
    cortex_m::peripheral::SCB::sys_reset();
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // A failed flash operation ends up here. Resetting retries the swap,
    // which resumes from the recorded progress.
    cortex_m::peripheral::SCB::sys_reset();
}
