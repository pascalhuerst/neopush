//! Push test: the Push 1 on the Axoloti's USB host port,
//! driven by the unchanged `neopush-core` Push driver. No sequencer yet.
//!
//! Expected with a Push plugged into the big USB socket:
//! - the green LED goes on once the Push is enumerated as a MIDI device,
//! - the Push display shows a title and what you last touched,
//! - a pressed pad lights up green and plays its note on DIN MIDI out,
//! - a pressed button lights up, a turned encoder counts on the display,
//! - the laptop's serial console shows the enumeration and any error.
//!
//! The red LED shows a failed enumeration or an over-current on the port.
#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_stm32::gpio::{Input, Level, Output, Pull, Speed};
use embassy_stm32::usart::{self, BufferedUart};
use embassy_stm32::usb::HostDriver;
use embassy_stm32::{bind_interrupts, peripherals, usb, Peri};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Ticker, Timer};
use embassy_usb::class::midi::host::MidiHost;
use embassy_usb::driver::host::DeviceEvent;
use embassy_usb::host::{BusRoute, BusState};
use neopush_axoloti::bridge::{drain, MidiPipe, PipeIn, PipeOut};
use neopush_axoloti::{board, din, pushusb, update};
use neopush_core::fmt_buf;
use neopush_core::hal::{MidiIn, MidiOut};
use neopush_core::midi::MidiParser;
use neopush_core::push::{MonoLed, Push, PushEvent, Rgb};
use static_cell::StaticCell;

bind_interrupts!(struct Irqs {
    OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
    OTG_HS => usb::HostInterruptHandler<peripherals::USB_OTG_HS>;
    USART6 => usart::BufferedInterruptHandler<peripherals::USART6>;
});

static DIN_TX: MidiPipe<256> = MidiPipe::new();
static DIN_RX: MidiPipe<256> = MidiPipe::new();
/// Sized for a full redraw: every LED plus four display lines is ~900 bytes.
static TO_PUSH: MidiPipe<2048> = MidiPipe::new();
static FROM_PUSH: MidiPipe<512> = MidiPipe::new();
/// Raised each time a Push has been enumerated: the UI redraws from scratch.
static ATTACHED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static USB_STATS: pushusb::Stats = pushusb::Stats::new();
/// Messages the UI could not queue for the Push because the pipe was full.
static TX_REFUSED: AtomicU32 = AtomicU32::new(0);

/// Display redraws are coalesced to this period. The Push takes a full line
/// (77 bytes) per changed line, so redrawing per event would swamp it.
const DISPLAY_PERIOD_MS: u32 = 40;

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

/// The stand-in for the application: same shape as the Linux main loop,
/// a periodic non-blocking poll of the core over the HAL traits.
#[embassy_executor::task]
async fn ui_task() -> ! {
    let mut din_out = PipeOut(&DIN_TX);
    let mut push_in = PipeIn(&FROM_PUSH);
    let mut parser = MidiParser::<64>::new();
    loop {
        ATTACHED.wait().await;
        // A fresh driver: its shadow of the LEDs must not outlive the device.
        let mut push = Push::new(PipeOut(&TO_PUSH));
        let _ = push.clear_all();
        push.display.set_title(0, "neopush on Axoloti");
        push.display.set_line(1, "USB host in pure Rust: touch anything");
        let _ = push.flush_display();

        let mut turns = 0i32;
        let mut ms = 0u32;
        let mut ticker = Ticker::every(Duration::from_millis(1));
        while !ATTACHED.signaled() {
            ticker.next().await;
            ms = ms.wrapping_add(1);
            let mut refused = 0;
            let mut buf = [0u8; 64];
            let n = push_in.read(&mut buf).unwrap_or(0);
            parser.parse(&buf[..n], |msg| {
                let Some(event) = PushEvent::from_midi(&msg) else { return };
                match event {
                    PushEvent::PadPressed { pad, velocity } => {
                        refused += push.set_pad(pad, Rgb::GREEN).is_err() as u32;
                        let _ = din_out.send(&[0x90, pad.note(), velocity]);
                    }
                    PushEvent::PadReleased { pad } => {
                        refused += push.set_pad(pad, Rgb::OFF).is_err() as u32;
                        let _ = din_out.send(&[0x80, pad.note(), 0]);
                    }
                    PushEvent::ButtonPressed(b) => {
                        refused += push.set_button(b, MonoLed::ON).is_err() as u32;
                    }
                    PushEvent::ButtonReleased(b) => {
                        refused += push.set_button_raw(b, 0).is_err() as u32;
                    }
                    PushEvent::EncoderTurned { delta, .. } => turns += delta as i32,
                    _ => {}
                }
                // Pressure and strip data arrive in floods; do not print those.
                if !matches!(
                    event,
                    PushEvent::PadPressure { .. } | PushEvent::ChannelPressure { .. } | PushEvent::TouchStrip { .. }
                ) {
                    push.display.set_line(2, fmt_buf!(68, "{:?}", event).as_str());
                    push.display.set_line(3, fmt_buf!(68, "encoder turns: {}", turns).as_str());
                }
            });
            if ms.is_multiple_of(DISPLAY_PERIOD_MS) {
                refused += push.flush_display().is_err() as u32;
            }
            if refused > 0 {
                TX_REFUSED.fetch_add(refused, Ordering::Relaxed);
            }
            if ms.is_multiple_of(1000) {
                let r = USB_STATS.take();
                if r.bytes_out == 0 && !TO_PUSH.is_empty() {
                    // Output is stuck: show the controller state, twice per
                    // second apart so changing fields stand out.
                    pushusb::log_host_registers();
                }
                log::info!(
                    "push usb/s: out {} B in {} transfers, worst {} us; in {} B; queued {} B; refused {}",
                    r.bytes_out,
                    r.transfers_out,
                    r.worst_out_us,
                    r.bytes_in,
                    TO_PUSH.len(),
                    TX_REFUSED.swap(0, Ordering::Relaxed)
                );
            }
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_stm32::init(board::config());
    let (boot, watchdog) = update::start("push-test", p.IWDG);
    neopush_axoloti::crumb::stage(neopush_axoloti::crumb::Stage::Running);

    static EP_OUT: StaticCell<[u8; 256]> = StaticCell::new();
    let mut usb_config = usb::Config::default();
    usb_config.vbus_detection = false;
    let log_driver = usb::Driver::new_fs(p.USB_OTG_FS, p.PA12, p.PA11, Irqs, EP_OUT.init([0; 256]), usb_config);
    spawner.spawn(device_port_task(log_driver, p.FLASH, watchdog, boot).unwrap());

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
    spawner.spawn(ui_task().unwrap());

    let mut green = Output::new(p.PG6, Level::Low, Speed::Low);
    let mut red = Output::new(p.PC6, Level::Low, Speed::Low);
    let overcurrent = Input::new(p.PD5, Pull::Up);

    // Give the laptop a moment to open the console before the interesting part.
    Timer::after(Duration::from_secs(3)).await;
    log::info!("neopush push-test: powering the host port");

    // The host port's power switch is active low.
    let _vbus = Output::new(p.PD7, Level::Low, Speed::Low);

    let driver = HostDriver::new_fs_host(p.USB_OTG_HS, p.PB15, p.PB14, Irqs);
    static BUS_STATE: BusState = BusState::new();
    let (mut bus_ctrl, bus) = embassy_usb::host::bus(driver, &BUS_STATE);

    loop {
        log::info!("waiting for a device (over-current flag: {})", overcurrent.is_low());
        let speed = bus_ctrl.wait_for_connection().await;
        log::info!("device connected, speed {:?}", speed);

        let mut config_buf = [0u8; 512];
        let (info, len) = match bus.enumerate(BusRoute::Direct(speed), &mut config_buf).await {
            Ok(r) => r,
            Err(e) => {
                log::error!("enumeration failed: {:?}", e);
                red.set_high();
                continue;
            }
        };
        let id = (info.device_desc.vendor_id, info.device_desc.product_id);
        log::info!(
            "enumerated {:04x}:{:04x} at address {}, {} descriptor bytes{}",
            id.0,
            id.1,
            info.device_address,
            len,
            if id == pushusb::PUSH1_VID_PID { " (Push 1)" } else { "" }
        );
        log::info!("config descriptor: {:02x?}", &config_buf[..len]);

        let midi = match MidiHost::new(&bus, &config_buf[..len], &info) {
            Ok(m) => m,
            Err(e) => {
                log::error!("not usable as a MIDI device: {}", e);
                red.set_high();
                continue;
            }
        };
        log::info!("MIDI ports: {} in, {} out", midi.input_ports().len(), midi.output_ports().len());

        drain(&TO_PUSH);
        drain(&FROM_PUSH);
        red.set_low();
        green.set_high();
        ATTACHED.signal(());

        let pump = pushusb::run(midi, pushusb::USER_CABLE, &TO_PUSH, &FROM_PUSH, &USB_STATS);
        let gone = async {
            loop {
                match bus_ctrl.wait_for_device_event().await {
                    DeviceEvent::Disconnected => break "disconnected",
                    DeviceEvent::Overcurrent => break "over-current",
                    _ => {}
                }
            }
        };
        match select(pump, gone).await {
            Either::First(e) => log::error!("MIDI pump stopped: {:?}", e),
            Either::Second(why) => log::warn!("device gone: {}", why),
        }
        green.set_low();
    }
}
