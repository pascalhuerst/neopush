//! The board's 8 MB SDRAM on the FMC.
//!
//! Geometry and timing are the values the original Axoloti firmware runs
//! this chip with (4 banks x 4096 rows x 256 columns x 16 bit, CAS latency
//! 2, memory clock = core clock / 2 = 84 MHz).

use stm32_fmc::{SdramChip, SdramConfiguration, SdramTiming};

/// First address of the SDRAM (FMC SDRAM bank 1).
pub const BASE: usize = 0xC000_0000;
/// Size in bytes.
pub const SIZE: usize = 8 * 1024 * 1024;

/// Description of the memory chip. Embassy's pin constructor wants one; the
/// timing actually programmed is in the `SDCR` / `SDTR` constants below,
/// which say the same in register form.
#[derive(Clone, Copy)]
pub struct Chip;

impl SdramChip for Chip {
    // Burst length 2, sequential, CAS latency 2, standard mode, single write.
    const MODE_REGISTER: u16 = 0x0001 | 0x0020 | 0x0200;

    // Delays are in memory clock cycles (11.9 ns at 84 MHz).
    const TIMING: SdramTiming = SdramTiming {
        startup_delay_ns: 200_000,
        // The FMC can divide the 168 MHz core clock by 2 or 3; anything from
        // 84 to 167 MHz here selects 84 MHz.
        max_sd_clock_hz: 100_000_000,
        refresh_period_ns: 15_625, // 64 ms / 4096 rows
        mode_register_to_active: 2,
        exit_self_refresh: 7,
        active_to_precharge: 4,
        row_cycle: 7,
        row_precharge: 2,
        row_to_column: 2,
    };

    const CONFIG: SdramConfiguration = SdramConfiguration {
        column_bits: 8,
        row_bits: 12,
        memory_data_width: 16,
        internal_banks: 4,
        cas_latency: 2,
        write_protection: false,
        read_burst: true,
        read_pipe_delay_cycles: 1,
    };
}

/// Configures the FMC pins and starts the SDRAM; evaluates to the base
/// address as `*mut u32`. Takes the `Peripherals` struct by field, so the
/// pin assignment of the board lives in exactly one place.
#[macro_export]
macro_rules! sdram_init {
    ($p:ident) => {{
        // Used for its pin setup only; see `sdram::start` for why.
        let _pins = embassy_stm32::fmc::Fmc::sdram_a12bits_d16bits_4banks_bank1(
            $p.FMC,
            // A0..A11
            $p.PF0, $p.PF1, $p.PF2, $p.PF3, $p.PF4, $p.PF5, $p.PF12, $p.PF13, $p.PF14, $p.PF15, $p.PG0, $p.PG1,
            // BA0, BA1
            $p.PG4, $p.PG5,
            // D0..D15
            $p.PD14, $p.PD15, $p.PD0, $p.PD1, $p.PE7, $p.PE8, $p.PE9, $p.PE10,
            $p.PE11, $p.PE12, $p.PE13, $p.PE14, $p.PE15, $p.PD8, $p.PD9, $p.PD10,
            // NBL0, NBL1
            $p.PE0, $p.PE1,
            // SDCKE0, SDCLK, SDNCAS, SDNE0, SDNRAS, SDNWE
            $p.PC3, $p.PG8, $p.PG15, $p.PC2, $p.PF11, $p.PC0,
            $crate::sdram::Chip,
        );
        $crate::sdram::start()
    }};
}

// Register values, the same the original firmware uses:
// 8 column / 12 row bits, 16 bit, 4 banks, CAS 2, clock = HCLK / 2,
// read burst, read pipe delay 1.
const SDCR: u32 = 0x0000_3954;
// TMRD 2, TXSR 8, TRAS 5, TRC 8, TWR 3, TRP 3, TRCD 3 memory clock cycles.
const SDTR: u32 = 0x0222_7471;
// Refresh timer count, as in the original firmware.
const SDRTR: u32 = 683 << 1;

const CMD_CLOCK_ENABLE: u32 = 1;
const CMD_PRECHARGE_ALL: u32 = 2;
const CMD_AUTO_REFRESH: u32 = 3;
const CMD_LOAD_MODE: u32 = 4;

fn wait_idle() {
    // A command takes well under a microsecond; the bound only keeps a
    // broken controller from hanging the boot.
    for _ in 0..1_000_000 {
        if !embassy_stm32::pac::FMC.sdsr().read().busy() {
            return;
        }
    }
}

fn command(mode: u32, refresh_cycles: u32, mode_register: u32) {
    use embassy_stm32::pac::fmc::regs::Sdcmr;
    wait_idle();
    // MODE | CTB1 (bank 1) | NRFS | MRD
    let value = mode | 1 << 4 | (refresh_cycles.saturating_sub(1)) << 5 | mode_register << 9;
    embassy_stm32::pac::FMC.sdcmr().write_value(Sdcmr(value));
    wait_idle();
}

/// Runs the SDRAM power-up sequence. The FMC pins must be configured
/// (`sdram_init!` does both).
///
/// This replaces `stm32_fmc::Sdram::init`, which writes the commands one
/// after the other without waiting for the controller to finish each; on
/// this board the memory then never worked (every read was wrong).
pub fn start() -> *mut u32 {
    use embassy_stm32::pac::fmc::regs::{Sdcr, Sdrtr, Sdtr};
    use embassy_stm32::pac::{FMC, RCC};
    use embassy_time::{block_for, Duration};

    RCC.ahb3enr().modify(|w| w.set_fmcen(true));
    FMC.sdcr(0).write_value(Sdcr(SDCR));
    FMC.sdtr(0).write_value(Sdtr(SDTR));

    command(CMD_CLOCK_ENABLE, 1, 0);
    block_for(Duration::from_millis(1)); // the chip wants 100..200 us of clock first
    command(CMD_PRECHARGE_ALL, 1, 0);
    command(CMD_AUTO_REFRESH, 8, 0);
    command(CMD_LOAD_MODE, 1, <Chip as SdramChip>::MODE_REGISTER as u32);
    FMC.sdrtr().write_value(Sdrtr(SDRTR));
    wait_idle();
    BASE as *mut u32
}

/// Logs the controller's registers, for diagnosing a failed memory test.
pub fn log_registers() {
    use embassy_stm32::pac::FMC;
    log::info!(
        "fmc: sdcr1 {:08x} sdtr1 {:08x} sdcmr {:08x} sdrtr {:08x} sdsr {:08x}",
        FMC.sdcr(0).read().0,
        FMC.sdtr(0).read().0,
        FMC.sdcmr().read().0,
        FMC.sdrtr().read().0,
        FMC.sdsr().read().0,
    );
}

/// A word that did not read back as written.
#[derive(Debug, Clone, Copy)]
pub struct Mismatch {
    pub word: usize,
    pub expected: u32,
    pub found: u32,
}

/// Writes a pattern derived from each address to `words` 32 bit words at
/// `base` and reads it back. Catches dead data lines, address lines that
/// alias, and a memory that is not there. Returns the index of the first
/// mismatch. The first eight words are also checked right after writing
/// them, which tells a memory that does not respond from one that forgets.
///
/// # Safety
/// `base..base + 4 * words` must be writable memory that nothing else uses.
pub unsafe fn test(base: *mut u32, words: usize, seed: u32) -> Result<(), Mismatch> {
    // A multiplicative hash: neighbouring addresses get unrelated values.
    let value = |i: usize| (i as u32 ^ seed).wrapping_mul(0x9E37_79B1).rotate_left(13) ^ seed;
    for pass in 0..2 {
        // Pass 0: only the first words, read back at once. Pass 1: all.
        let n = if pass == 0 { words.min(8) } else { words };
        for i in 0..n {
            base.add(i).write_volatile(value(i));
        }
        for i in 0..n {
            let found = base.add(i).read_volatile();
            if found != value(i) {
                return Err(Mismatch { word: i, expected: value(i), found });
            }
        }
    }
    Ok(())
}
