//! What lives where in the external SDRAM, and how the sequencer gets there.
//!
//! | Range (offset)       | Use                                            |
//! |----------------------|------------------------------------------------|
//! | 0 .. 1 MB            | the `App` (about 260 kB today)                 |
//! | 1 MB .. 1.5 MB       | transfer buffer for the SD card (`card.rs`)    |
//! | 7 MB .. 8 MB         | stack used once, while the `App` is created    |
//!
//! Why the detour with a second stack: `App::new()` builds the value on the
//! stack before it is moved into place (about 530 kB of stack in total),
//! far more than the whole internal RAM. So for that one call the stack pointer is moved into the
//! SDRAM. Afterwards everything runs on the normal stack again.

use core::mem::size_of;

use neopush_core::app::App;

use crate::sdram;

const APP_AT: usize = sdram::BASE;
const APP_AREA: usize = 1024 * 1024;
const INIT_STACK_TOP: usize = sdram::BASE + sdram::SIZE;
const INIT_STACK_SIZE: usize = 1024 * 1024;

const _: () = assert!(size_of::<App>() <= APP_AREA);
// Measured in the disassembly: creating the App takes twice its size in
// stack (it is built, then moved), plus about 45 kB for the parts.
const _: () = assert!(2 * size_of::<App>() + 128 * 1024 <= INIT_STACK_SIZE);

const CARD_BUFFER_AT: usize = APP_AT + APP_AREA;
/// Upper limit for a project file; the largest possible project is smaller.
pub const CARD_BUFFER_SIZE: usize = 512 * 1024;
const _: () = assert!(CARD_BUFFER_AT + CARD_BUFFER_SIZE <= INIT_STACK_TOP - INIT_STACK_SIZE);

/// The transfer buffer for the SD card.
///
/// # Safety
/// The SDRAM must be initialised and working, and this must be called at
/// most once: the returned reference is the only one to that memory.
pub unsafe fn card_buffer() -> &'static mut [u8] {
    core::ptr::write_bytes(CARD_BUFFER_AT as *mut u8, 0, CARD_BUFFER_SIZE);
    core::slice::from_raw_parts_mut(CARD_BUFFER_AT as *mut u8, CARD_BUFFER_SIZE)
}

/// Size of the sequencer state, for the log.
pub const APP_SIZE: usize = size_of::<App>();

extern "C" fn create_app() {
    // SAFETY: only called through `place_app`, which upholds the contract.
    unsafe { (APP_AT as *mut App).write(App::new()) }
}

/// Runs `f` with the stack pointer moved to `top`.
///
/// # Safety
/// `top` must be the (8 byte aligned) end of writable memory large enough
/// for everything `f` puts on the stack, unused by anything else.
#[inline(never)]
unsafe fn call_on_stack(top: usize, f: extern "C" fn()) {
    core::arch::asm!(
        "mov r4, sp",
        "mov sp, {top}",
        "blx {f}",
        "mov sp, r4",
        top = in(reg) top,
        f = in(reg) f,
        out("r4") _, // callee saved, so it survives the call and holds the old sp
        // What a C function may overwrite (clobber_abi would also name FPU
        // registers this core does not have).
        out("r0") _, out("r1") _, out("r2") _, out("r3") _, out("r12") _, out("lr") _,
        out("d0") _, out("d1") _, out("d2") _, out("d3") _,
        out("d4") _, out("d5") _, out("d6") _, out("d7") _,
    );
}

/// Creates the application state in the SDRAM and hands it out.
///
/// # Safety
/// The SDRAM must be initialised and working, and this must be called at
/// most once: the returned reference is the only one to that memory.
pub unsafe fn place_app() -> &'static mut App {
    call_on_stack(INIT_STACK_TOP, create_app);
    &mut *(APP_AT as *mut App)
}
