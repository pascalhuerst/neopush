//! Bus errors during the memory test.
//!
//! When the external memory (or the controller in front of it) refuses an
//! access, the CPU raises a bus fault. Untreated that is a crash: both LEDs
//! on, no console, and during an update a rollback, so the firmware that
//! could say what happened is gone. While the memory is being brought up
//! the errors are therefore counted instead, the memory test fails in the
//! normal way, and the firmware stays up to report it.
//!
//! Everywhere else a bus error stays what it should be: a crash with a
//! record (`crumb`), handled by `HardFault`.

use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::peripheral::SCB;

use crate::crumb::{self, FaultStatus};

/// A precise error returns to the instruction that caused it, which fails
/// again: after this many in total there is no point in going on.
const PRECISE_LIMIT: u32 = 1000;
const IMPRECISERR: u32 = 1 << 10;
const BUSFAULTENA: u32 = 1 << 17;

static COUNT: AtomicU32 = AtomicU32::new(0);
static CFSR: AtomicU32 = AtomicU32::new(0);
static BFAR: AtomicU32 = AtomicU32::new(0);

/// What was caught.
#[derive(Debug, Clone, Copy)]
pub struct BusErrors {
    pub count: u32,
    /// Status of the first one.
    pub first: FaultStatus,
}

/// Starts counting bus errors instead of crashing on them. Only has that
/// effect while `crumb` says the memory is being set up.
pub fn catch_bus_errors() {
    // SAFETY: sets one enable bit in a core register; single core.
    unsafe { (*SCB::PTR).shcsr.modify(|v| v | BUSFAULTENA) }
}

/// Back to normal: bus errors crash (with a record). Returns what was caught.
pub fn stop_catching() -> Option<BusErrors> {
    // SAFETY: as above.
    unsafe { (*SCB::PTR).shcsr.modify(|v| v & !BUSFAULTENA) }
    let count = COUNT.load(Ordering::Relaxed);
    (count > 0).then(|| BusErrors {
        count,
        first: FaultStatus { cfsr: CFSR.load(Ordering::Relaxed), hfsr: 0, bfar: BFAR.load(Ordering::Relaxed) },
    })
}

#[cortex_m_rt::exception]
unsafe fn BusFault() {
    let status = FaultStatus::read();
    let scb = &*SCB::PTR;
    // Writing the set bits back clears them.
    scb.cfsr.write(status.cfsr);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    if count == 0 {
        CFSR.store(status.cfsr, Ordering::Relaxed);
        BFAR.store(status.bfar, Ordering::Relaxed);
    }
    if crumb::in_memory_setup() && (status.cfsr & IMPRECISERR != 0 || count < PRECISE_LIMIT) {
        // Late (imprecise) errors: the program simply continues, the write
        // is lost and the memory test notices. Precise ones run into the
        // same instruction again until the limit ends it.
        return;
    }
    crumb::end(crumb::End::HardFault, 0);
    crumb::fault(status);
    embassy_stm32::pac::GPIOC.bsrr().write(|w| w.set_bs(6, true));
    embassy_stm32::pac::GPIOG.bsrr().write(|w| w.set_bs(6, true));
    loop {
        cortex_m::asm::nop();
    }
}
