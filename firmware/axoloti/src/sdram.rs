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

/// Description of the memory chip for the FMC driver.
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
        let mut sdram = embassy_stm32::fmc::Fmc::sdram_a12bits_d16bits_4banks_bank1(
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
        sdram.init(&mut embassy_time::Delay)
    }};
}

/// Writes a pattern derived from each address to `words` 32 bit words at
/// `base` and reads it back. Catches dead data lines, address lines that
/// alias, and a memory that is not there. Returns the index of the first
/// mismatch.
///
/// # Safety
/// `base..base + 4 * words` must be writable memory that nothing else uses.
pub unsafe fn test(base: *mut u32, words: usize, seed: u32) -> Result<(), usize> {
    // A multiplicative hash: neighbouring addresses get unrelated values.
    let value = |i: usize| (i as u32 ^ seed).wrapping_mul(0x9E37_79B1).rotate_left(13) ^ seed;
    for i in 0..words {
        base.add(i).write_volatile(value(i));
    }
    for i in 0..words {
        if base.add(i).read_volatile() != value(i) {
            return Err(i);
        }
    }
    Ok(())
}
