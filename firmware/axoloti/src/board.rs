//! Axoloti Core facts, taken from the original firmware (reference only) and
//! marked where they still need confirmation on the bench.
//!
//! | Function            | Pins / peripheral                                  |
//! |---------------------|----------------------------------------------------|
//! | Crystal             | 8 MHz HSE                                          |
//! | LED1 (green)        | PG6                                                |
//! | LED2 (red)          | PC6                                                |
//! | Button S2           | PA10 (pull-down; shared with OTG_FS ID)            |
//! | DIN MIDI            | USART6: PG14 TX (open drain), PG9 RX (pull-up)     |
//! | USB host (type A)   | OTG_HS with internal FS PHY: PB15 D+, PB14 D-      |
//! | Host VBUS switch    | PD7, low = on; PD5 = over-current flag             |
//! | USB device (micro)  | OTG_FS: PA12 D+, PA11 D-, no VBUS sensing          |
//! | SDRAM 8 MB, 16 bit  | FMC bank 1 at 0xC000_0000, 12 row / 8 column bits  |
//! | SD card             | SDIO: PC8..PC11 D0..D3, PC12 CK, PD2 CMD           |
//! | Audio codec         | ADAU1961 on SAI1 + I2C (unused by neopush so far)  |
//! | Debug               | SWD on PA13 / PA14                                 |

use embassy_stm32::time::Hertz;
use embassy_stm32::Config;

/// Address of the external SDRAM once the FMC is configured.
pub const SDRAM_BASE: usize = 0xC000_0000;
/// Size of the external SDRAM in bytes.
pub const SDRAM_SIZE: usize = 8 * 1024 * 1024;

/// Clock tree: 8 MHz crystal, 168 MHz core, 48 MHz for both USB cores.
/// Same PLL settings as the original firmware (M=8, N=336, P=2, Q=7).
pub fn config() -> Config {
    use embassy_stm32::rcc::{mux, AHBPrescaler, APBPrescaler, Hse, HseMode, Pll, PllMul, PllPDiv, PllPreDiv, PllQDiv, PllSource, Sysclk};
    let mut config = Config::default();
    config.rcc.hse = Some(Hse { freq: Hertz(8_000_000), mode: HseMode::Oscillator });
    config.rcc.pll_src = PllSource::Hse;
    config.rcc.pll = Some(Pll {
        prediv: PllPreDiv::Div8,
        mul: PllMul::Mul336,
        divp: Some(PllPDiv::Div2),
        divq: Some(PllQDiv::Div7),
        divr: None,
    });
    config.rcc.ahb_pre = AHBPrescaler::Div1;
    config.rcc.apb1_pre = APBPrescaler::Div4;
    config.rcc.apb2_pre = APBPrescaler::Div2;
    config.rcc.sys = Sysclk::Pll1P;
    config.rcc.mux.clk48sel = mux::Clk48sel::Pll1Q;
    config
}
