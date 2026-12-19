//! neopush on the Axoloti Core board (STM32F427IG), pure Rust on Embassy.
//!
//! This crate is the *platform*: board bring-up and adapters that plug the
//! board's peripherals into the HAL traits of `neopush-core`. No sequencer
//! behaviour lives here. See `docs/AXOLOTI.md`.
#![no_std]

pub mod board;
pub mod bridge;
pub mod card;
pub mod crumb;
pub mod din;
pub mod fault;
pub mod memory;
pub mod sdram;
pub mod pushusb;
pub mod update;

use core::panic::PanicInfo;

/// Without a debug probe the only way to see a panic is the red LED, which
/// is switched on here by register write so it works no matter who owns the
/// pin. Nothing runs any more after this, so the watchdog started by
/// [`update::run`] resets the board a few seconds later; if this firmware
/// was a fresh update that had not confirmed itself yet, the bootloader then
/// brings the previous one back.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    log::error!("PANIC: {}", info);
    crumb::end(crumb::End::Panic, 0);
    embassy_stm32::pac::GPIOC.bsrr().write(|w| w.set_bs(6, true));
    loop {
        cortex_m::asm::wfi();
    }
}

/// A crash below the level of a panic (bad memory access and the like):
/// both LEDs on, solid, until the watchdog resets the board. The address of
/// the failing instruction is left for the next boot to print.
#[cortex_m_rt::exception]
unsafe fn HardFault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
    crumb::end(crumb::End::HardFault, frame.pc());
    crumb::fault(crumb::FaultStatus::read());
    embassy_stm32::pac::GPIOC.bsrr().write(|w| w.set_bs(6, true));
    embassy_stm32::pac::GPIOG.bsrr().write(|w| w.set_bs(6, true));
    loop {
        cortex_m::asm::nop();
    }
}
