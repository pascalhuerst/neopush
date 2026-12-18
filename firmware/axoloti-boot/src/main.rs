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
//! LEDs (there is no other way for a bootloader to talk here):
//! - green on: the bootloader is working. Normally too short to see; a swap
//!   takes several seconds (flash sectors are 128 K and slow to erase).
//! - red blinking N times, pause, repeat: the bootloader failed at stage N
//!   (1 start-up, 2 flash driver, 3 partition table, 4 swap / state, 5 about
//!   to start the firmware). It stays there instead of resetting in a loop.
//! - red and green alternating: the bootloader itself crashed (hard fault).
//!
//! No USB here on purpose: updates are received by the running firmware, and
//! the chip's ROM bootloader (hold S1 at power-up) remains as the way out if
//! everything else is broken.
#![no_std]
#![no_main]

use core::cell::RefCell;
use core::sync::atomic::{AtomicU8, Ordering};

use cortex_m_rt::{entry, exception};
use embassy_boot_stm32::{BootLoader, BootLoaderConfig};
use embassy_embedded_hal::flash::partition::BlockingPartition;
use embassy_stm32::flash::Flash;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::blocking_mutex::Mutex;

// Flash layout; keep in sync with memory.x and ../axoloti/src/update.rs.
const ACTIVE_START: u32 = 0x0802_0000; // also the start of flash region 3
const ACTIVE_SIZE: u32 = 384 * 1024;
const DFU_SIZE: u32 = 512 * 1024;
const STATE_SIZE: u32 = 64 * 1024; // all of flash region 2

/// How far `main` got, for the blink code.
static STAGE: AtomicU8 = AtomicU8::new(1);

const GREEN: (embassy_stm32::pac::gpio::Gpio, usize) = (embassy_stm32::pac::GPIOG, 6);
const RED: (embassy_stm32::pac::gpio::Gpio, usize) = (embassy_stm32::pac::GPIOC, 6);

fn led(led: (embassy_stm32::pac::gpio::Gpio, usize), on: bool) {
    led.0.bsrr().write(|w| if on { w.set_bs(led.1, true) } else { w.set_br(led.1, true) });
}

/// Roughly `ms` milliseconds on the 16 MHz clock the bootloader runs on.
fn pause(ms: u32) {
    cortex_m::asm::delay(ms * 16_000);
}

#[entry]
fn main() -> ! {
    // The ROM bootloader can start us ("leave" after flashing) with its own
    // interrupts still enabled and its vector table still selected. Take the
    // machine into a known state before anything else.
    cortex_m::interrupt::disable();
    {
        let mut core = unsafe { cortex_m::Peripherals::steal() };
        core.SYST.disable_counter();
        core.SYST.disable_interrupt();
        unsafe {
            for i in 0..8 {
                core.NVIC.icer[i].write(0xFFFF_FFFF);
                core.NVIC.icpr[i].write(0xFFFF_FFFF);
            }
            core.SCB.vtor.write(embassy_stm32::flash::FLASH_BASE as u32);
            cortex_m::interrupt::enable();
        }
    }

    let p = embassy_stm32::init(Default::default());

    // Left configured on purpose; the firmware takes the pins over.
    core::mem::forget(Output::new(p.PG6, Level::High, Speed::Low));
    core::mem::forget(Output::new(p.PC6, Level::Low, Speed::Low));

    STAGE.store(2, Ordering::Relaxed);
    // The chip's flash comes as three regions with different sector sizes.
    // A partition must be aligned to the sector size of its region, so the
    // state partition (the one 64 K sector) is addressed through region 2 and
    // the two firmware partitions (128 K sectors) through region 3.
    let regions = Flash::new_blocking(p.FLASH, Default::default()).into_blocking_regions();
    let state_flash = Mutex::<NoopRawMutex, _>::new(RefCell::new(regions.bank1_region2));
    let firmware_flash = Mutex::<NoopRawMutex, _>::new(RefCell::new(regions.bank1_region3));
    STAGE.store(3, Ordering::Relaxed);
    let config = BootLoaderConfig {
        active: BlockingPartition::new(&firmware_flash, 0, ACTIVE_SIZE),
        dfu: BlockingPartition::new(&firmware_flash, ACTIVE_SIZE, DFU_SIZE),
        state: BlockingPartition::new(&state_flash, 0, STATE_SIZE),
    };
    STAGE.store(4, Ordering::Relaxed);
    let bl = BootLoader::prepare::<_, _, _, 4096>(config);
    STAGE.store(5, Ordering::Relaxed);

    led(GREEN, false);
    unsafe { bl.load(ACTIVE_START) }
}

#[no_mangle]
#[cfg_attr(target_os = "none", link_section = ".HardFault.user")]
unsafe extern "C" fn HardFault() {
    loop {
        led(GREEN, true);
        led(RED, false);
        pause(150);
        led(GREEN, false);
        led(RED, true);
        pause(150);
    }
}

#[exception]
unsafe fn DefaultHandler(_: i16) -> ! {
    // An interrupt nobody asked for: start over from a clean reset.
    cortex_m::peripheral::SCB::sys_reset();
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // Stay here and say where it happened. Resetting instead would retry
    // forever at full speed, which looks like two dim LEDs and tells nothing.
    cortex_m::interrupt::disable();
    let stage = STAGE.load(Ordering::Relaxed);
    led(GREEN, false);
    loop {
        for _ in 0..stage {
            led(RED, true);
            pause(200);
            led(RED, false);
            pause(300);
        }
        pause(1500);
    }
}
