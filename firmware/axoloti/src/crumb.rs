//! A note to the next boot. There is no debug probe, and a firmware that
//! crashes takes its console down with it, so the last thing it does is
//! leave a record in RAM that start-up code does not clear. A reset (crash,
//! watchdog, even a bootloader swap in between) keeps it; power-off does not.
//!
//! The next firmware to start, whichever it is, prints the record. After a
//! failed update that is the rolled back, previous firmware.

use core::ptr::{addr_of_mut, read_volatile, write_volatile};

const MAGIC: u32 = 0x6E70_C0DE;

/// Identifies a firmware: a hash of its name and the build string.
fn build_id(name: &str) -> u32 {
    let mut hash = 0x811C_9DC5u32; // FNV-1a
    for &byte in name.as_bytes().iter().chain(env!("NEOPUSH_BUILD").as_bytes()) {
        hash = (hash ^ byte as u32).wrapping_mul(0x0100_0193);
    }
    hash
}

/// Where the firmware is in its life. Kept up to date with [`stage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Stage {
    Starting = 1,
    SdramInit = 2,
    SdramTest = 3,
    CreatingApp = 4,
    Running = 5,
    /// A clean, intended reset (after receiving an update).
    Resetting = 6,
    /// Running, and in the middle of an SD card operation.
    Card = 7,
}

/// How a run ended, as far as it could tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum End {
    /// Nothing recorded: reset from outside, watchdog after a hang, power.
    Unknown = 0,
    Panic = 1,
    /// A CPU fault; `Record::pc` is the address of the failing instruction.
    HardFault = 2,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Raw {
    magic: u32,
    stage: u32,
    end: u32,
    pc: u32,
    build: u32,
    // Added later; firmware from before simply does not read these.
    fault_magic: u32,
    cfsr: u32,
    hfsr: u32,
    bfar: u32,
}

/// The CPU's own account of a fault (SCB registers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultStatus {
    pub cfsr: u32,
    pub hfsr: u32,
    pub bfar: u32,
}

impl FaultStatus {
    /// Reads the fault status registers. Callable from fault handlers.
    pub fn read() -> Self {
        // SAFETY: read-only access to always-present core registers.
        let scb = unsafe { &*cortex_m::peripheral::SCB::PTR };
        Self { cfsr: scb.cfsr.read(), hfsr: scb.hfsr.read(), bfar: scb.bfar.read() }
    }

    /// The most telling cause in words.
    pub fn cause(&self) -> &'static str {
        let bit = |n: u32| self.cfsr & (1 << n) != 0;
        if bit(10) {
            "bus error on a write, reported late (imprecise): a peripheral or memory refused the access"
        } else if bit(9) {
            "bus error (precise): the access to the address below was refused"
        } else if bit(12) || bit(11) || bit(4) || bit(3) {
            "bus/memory error while saving or restoring registers: the stack pointer is bad (stack overflow?)"
        } else if bit(8) || bit(0) {
            "tried to execute from a bad address"
        } else if bit(1) {
            "memory protection: data access"
        } else if bit(16) || bit(17) || bit(18) {
            "tried to execute something that is not valid code"
        } else if bit(19) {
            "FPU used while it is off"
        } else if bit(24) {
            "unaligned access"
        } else if bit(25) {
            "division by zero"
        } else {
            "cause not recorded"
        }
    }

    /// The address of the refused access, if the CPU recorded it.
    pub fn address(&self) -> Option<u32> {
        (self.cfsr & (1 << 15) != 0).then_some(self.bfar)
    }
}

/// What the previous run left behind.
#[derive(Debug, Clone, Copy)]
pub struct Record {
    pub stage: u32,
    pub end: u32,
    pub pc: u32,
    /// Whether the record was left by this very firmware build (and not by
    /// one that has since been replaced or rolled back).
    pub same_build: bool,
    /// For faults: what the CPU reported (records of older firmware have none).
    pub fault: Option<FaultStatus>,
}

impl Record {
    pub fn stage_name(&self) -> &'static str {
        match self.stage {
            1 => "starting",
            2 => "SDRAM init",
            3 => "SDRAM test",
            4 => "creating the sequencer state",
            5 => "running",
            6 => "intended reset",
            7 => "using the SD card",
            _ => "?",
        }
    }

    pub fn end_name(&self) -> &'static str {
        match self.end {
            1 => "panic",
            2 => "hard fault",
            _ => "no record (hang, watchdog or external reset)",
        }
    }

    /// True if this same firmware died while bringing up the external
    /// memory: doing it again would most likely just crash again.
    pub fn died_in_memory_setup(&self) -> bool {
        self.same_build && (2..=4).contains(&self.stage)
    }
}

impl Record {
    /// True if this same firmware went down in the middle of an SD card
    /// operation (crash, or a hang ended by the watchdog). A card that does
    /// that once will do it again on the next start.
    pub fn died_using_card(&self) -> bool {
        self.same_build && self.stage == Stage::Card as u32
    }
}

/// The record's address: inside the first 256 bytes of RAM, which the linker
/// scripts of the firmware and the bootloader both leave out (`memory.x`).
/// A fixed address, because the firmware that reads the record is not always
/// the one that wrote it. Not at the very start: bootloaders installed
/// before this reservation existed keep a few bytes of their own there.
const ADDRESS: usize = 0x2000_0080;

fn slot() -> *mut Raw {
    // All access goes through volatile reads and writes of plain integers,
    // for which any bit pattern is valid.
    ADDRESS as *mut Raw
}

/// Reads the previous run's record and starts a new one for the firmware
/// called `name`. Call once, first thing in `main`.
pub fn take(name: &str) -> Option<Record> {
    let build = build_id(name);
    // SAFETY: see `slot`; single core, and this runs before anything else.
    unsafe {
        let old = read_volatile(slot());
        write_volatile(
            slot(),
            Raw { magic: MAGIC, stage: Stage::Starting as u32, end: 0, pc: 0, build, fault_magic: 0, cfsr: 0, hfsr: 0, bfar: 0 },
        );
        let fault = (old.fault_magic == MAGIC).then_some(FaultStatus { cfsr: old.cfsr, hfsr: old.hfsr, bfar: old.bfar });
        (old.magic == MAGIC).then_some(Record {
            stage: old.stage,
            end: old.end,
            pc: old.pc,
            same_build: old.build == build,
            fault,
        })
    }
}

/// Records how far the firmware got.
pub fn stage(stage: Stage) {
    // SAFETY: see `slot`.
    unsafe { write_volatile(addr_of_mut!((*slot()).stage), stage as u32) }
}

/// True while the external memory is being brought up and tested.
pub fn in_memory_setup() -> bool {
    // SAFETY: see `slot`.
    let stage = unsafe { read_volatile(addr_of_mut!((*slot()).stage)) };
    stage == Stage::SdramInit as u32 || stage == Stage::SdramTest as u32
}

/// Adds the CPU's fault report to the record. Callable from fault handlers.
pub fn fault(status: FaultStatus) {
    // SAFETY: see `slot`.
    unsafe {
        write_volatile(addr_of_mut!((*slot()).cfsr), status.cfsr);
        write_volatile(addr_of_mut!((*slot()).hfsr), status.hfsr);
        write_volatile(addr_of_mut!((*slot()).bfar), status.bfar);
        write_volatile(addr_of_mut!((*slot()).fault_magic), MAGIC);
    }
}

/// Changes the stage from `from` to `to`; does nothing in any other stage
/// (so a card operation that ends cannot undo "resetting").
pub fn stage_from(from: Stage, to: Stage) {
    // SAFETY: see `slot`.
    unsafe {
        if read_volatile(addr_of_mut!((*slot()).stage)) == from as u32 {
            write_volatile(addr_of_mut!((*slot()).stage), to as u32);
        }
    }
}

/// Records why the run is ending. Callable from fault and panic handlers.
pub fn end(end: End, pc: u32) {
    // SAFETY: see `slot`.
    unsafe {
        write_volatile(addr_of_mut!((*slot()).end), end as u32);
        write_volatile(addr_of_mut!((*slot()).pc), pc);
    }
}
