//! Board test: proves clock, LEDs, button, log console and DIN MIDI.
//!
//! Expected on the board:
//! - green LED blinks once per second (so the 168 MHz clock tree is right),
//! - red LED is on while button S2 is held,
//! - a serial port appears on the laptop and prints a line per second,
//! - DIN MIDI out plays middle C on channel 1 for half of every second,
//! - anything received on DIN MIDI in is logged.
#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::gpio::{Input, Level, Output, Pull, Speed};
use embassy_stm32::usart::{self, BufferedUart};
use embassy_stm32::{bind_interrupts, peripherals, usb, Peri};
use embassy_time::{Duration, Ticker};
use neopush_axoloti::bridge::{MidiPipe, PipeIn, PipeOut};
use neopush_axoloti::{board, din, update};
use neopush_core::hal::{MidiIn, MidiOut};
use neopush_core::midi::MidiParser;
use static_cell::StaticCell;

bind_interrupts!(struct Irqs {
    OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
    USART6 => usart::BufferedInterruptHandler<peripherals::USART6>;
});

static DIN_TX: MidiPipe<256> = MidiPipe::new();
static DIN_RX: MidiPipe<256> = MidiPipe::new();

#[embassy_executor::task]
async fn device_port_task(
    driver: update::UsbDriver,
    flash: Peri<'static, peripherals::FLASH>,
    watchdog: update::Watchdog,
    boot: update::Boot,
) -> ! {
    update::run(driver, flash, watchdog, boot).await
}

#[embassy_executor::task]
async fn din_task(uart: BufferedUart<'static>) -> ! {
    din::run(uart, &DIN_TX, &DIN_RX).await
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_stm32::init(board::config());
    let (boot, watchdog) = update::start("board-test", p.IWDG);
    neopush_axoloti::crumb::stage(neopush_axoloti::crumb::Stage::Running);

    static EP_OUT: StaticCell<[u8; 256]> = StaticCell::new();
    let mut usb_config = usb::Config::default();
    usb_config.vbus_detection = false;
    let driver = usb::Driver::new_fs(p.USB_OTG_FS, p.PA12, p.PA11, Irqs, EP_OUT.init([0; 256]), usb_config);
    spawner.spawn(device_port_task(driver, p.FLASH, watchdog, boot).unwrap());

    static TX_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    static RX_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    let uart = BufferedUart::new(
        p.USART6,
        p.PG14,
        p.PG9,
        Irqs,
        TX_BUF.init([0; 64]),
        RX_BUF.init([0; 64]),
        din::config(),
    )
    .unwrap();
    spawner.spawn(din_task(uart).unwrap());

    let mut green = Output::new(p.PG6, Level::Low, Speed::Low);
    let mut red = Output::new(p.PC6, Level::Low, Speed::Low);
    let button = Input::new(p.PA10, Pull::Down);

    let mut midi_out = PipeOut(&DIN_TX);
    let mut midi_in = PipeIn(&DIN_RX);
    let mut parser = MidiParser::<64>::new();

    let mut ticker = Ticker::every(Duration::from_millis(10));
    let mut n = 0u32;
    loop {
        ticker.next().await;
        red.set_level(button.is_high().into());

        let mut buf = [0u8; 32];
        let len = midi_in.read(&mut buf).unwrap_or(0);
        parser.parse(&buf[..len], |msg| log::info!("DIN in: {:?}", msg));

        match n % 100 {
            0 => {
                green.set_high();
                let _ = midi_out.send(&[0x90, 60, 100]);
                log::info!("neopush board-test, second {}", n / 100);
            }
            50 => {
                green.set_low();
                let _ = midi_out.send(&[0x80, 60, 0]);
            }
            _ => {}
        }
        n += 1;
    }
}
