//! neopush on the Axoloti Core board (STM32F427ZG), pure Rust on Embassy.
//!
//! This crate is the *platform*: board bring-up and adapters that plug the
//! board's peripherals into the HAL traits of `neopush-core`. No sequencer
//! behaviour lives here. See `docs/AXOLOTI.md`.
#![no_std]

pub mod board;
pub mod bridge;
pub mod din;
pub mod pushusb;
pub mod usblog;

use core::panic::PanicInfo;

/// Without a debug probe the only way to see a panic is the log on the USB
/// device port and the red LED, which is switched on here by register write
/// so it works no matter who owns the pin.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    log::error!("PANIC: {}", info);
    embassy_stm32::pac::GPIOC.bsrr().write(|w| w.set_bs(6, true));
    loop {
        cortex_m::asm::wfi();
    }
}
