//! neopush, standalone: the sequencer from `neopush-core` on the Axoloti
//! Core, with the Push 1 on the USB host port and the synths on DIN MIDI.
//!
//! This file is only the platform's main loop, the same shape as the Linux
//! one in `apps/neopush`: feed input into the core, let it run, send what it
//! produces. All behaviour is in `neopush_core::app`.
//!
//! - DIN MIDI out: notes and MIDI clock. DIN MIDI in: clock, start/stop and
//!   remote control, exactly as the "neopush in" port on Linux.
//! - The sequencer does not depend on the Push: it keeps playing when the
//!   Push is unplugged and redraws everything when it comes back.
//! - Green LED: a Push is connected. Red LED: trouble, see the console.
//! - Usable without a laptop: what the console reports about this start
//!   (failed update, crash, no card, memory failure) is also put on the
//!   Push display.
//! - Projects and settings are on the SD card (`card.rs`). Without a card
//!   everything works except saving and loading.
#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::gpio::{Input, Level, Output, Pull, Speed};
use embassy_stm32::usart::{self, BufferedUart};
use embassy_stm32::usb::HostDriver;
use embassy_stm32::sdmmc::{self, Sdmmc};
use embassy_stm32::{bind_interrupts, dma, peripherals, usb, Peri};
use embassy_time::{Duration, Instant, Ticker};
use embassy_usb::host::BusState;
use neopush_axoloti::bridge::{MidiPipe, PipeIn, PipeOut};
use neopush_axoloti::crumb::{self, Stage};
use neopush_axoloti::{board, card, din, fault, memory, pushusb, sdram, sdram_init, update};
use neopush_core::hal::MidiIn;
use neopush_core::midi::MidiParser;
use neopush_core::push::{Push, PushEvent};
use static_cell::StaticCell;

bind_interrupts!(struct Irqs {
    OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
    OTG_HS => usb::HostInterruptHandler<peripherals::USB_OTG_HS>;
    USART6 => usart::BufferedInterruptHandler<peripherals::USART6>;
    SDIO => sdmmc::InterruptHandler<peripherals::SDIO>;
    DMA2_STREAM3 => dma::InterruptHandler<peripherals::DMA2_CH3>;
});

/// Core period. The Linux app uses the same; the sequencer's own timing
/// comes from the timestamps, this only bounds the jitter.
const TICK: Duration = Duration::from_micros(500);

/// A Push that is powered up together with the board answers on USB before
/// it is ready to show things: LEDs set in its first moments stayed dark
/// (seen on buttons that never change, like Shift and Session, until they
/// were pressed). So everything is sent again a little later, twice.
const REFRESH_AFTER: [Duration; 2] = [Duration::from_millis(1500), Duration::from_secs(4)];

static DIN_TX: MidiPipe<1024> = MidiPipe::new();
static DIN_RX: MidiPipe<256> = MidiPipe::new();
static PUSH: pushusb::Link<4096, 512> = pushusb::Link::new();

type Host = HostDriver<'static, peripherals::USB_OTG_HS>;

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

#[embassy_executor::task]
async fn host_task(driver: Host) -> ! {
    static BUS_STATE: BusState = BusState::new();
    let (ctrl, bus) = embassy_usb::host::bus(driver, &BUS_STATE);
    pushusb::serve(ctrl, bus, &PUSH).await
}

#[embassy_executor::task]
async fn card_task(sdmmc: Sdmmc<'static>, card: &'static card::Card) -> ! {
    card::run(sdmmc, card).await
}

/// What the Push needs to be served on the host port.
struct HostPort {
    vbus: Peri<'static, peripherals::PD7>,
    usb: Peri<'static, peripherals::USB_OTG_HS>,
    dp: Peri<'static, peripherals::PB15>,
    dm: Peri<'static, peripherals::PB14>,
}

impl HostPort {
    /// Powers the port (the switch is active low) and starts the host.
    fn start(self, spawner: Spawner) -> Output<'static> {
        let vbus = Output::new(self.vbus, Level::Low, Speed::Low);
        let host = HostDriver::new_fs_host(self.usb, self.dp, self.dm, Irqs);
        spawner.spawn(host_task(host).unwrap());
        vbus
    }
}

/// The sequencer cannot run. Stay up for the console and for updates, and
/// tell the person in front of the Push, who may have no console.
async fn cannot_start(spawner: Spawner, port: HostPort, what: &'static str, report: impl Fn()) -> ! {
    let _vbus = port.start(spawner);
    let mut push = Push::new(PipeOut(&PUSH.to_push));
    loop {
        report();
        if PUSH.attached.try_take().is_some() {
            push = Push::new(PipeOut(&PUSH.to_push));
            let _ = push.clear_all();
        }
        push.display.set_title(0, "NEOPUSH CANNOT START");
        push.display.set_line(1, what);
        push.display.set_line(2, "Details on the USB console (micro USB socket of the board).");
        push.display.set_line(3, "Power off and on to try again, or load another firmware.");
        // Only what changed is sent, and what did not fit is sent next time.
        let _ = push.flush_display();
        embassy_time::Timer::after_secs(2).await;
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_stm32::init(board::config());
    let (boot, watchdog) = update::start("neopush", p.IWDG);
    let previous = boot.previous;

    static EP_OUT: StaticCell<[u8; 256]> = StaticCell::new();
    let mut usb_config = usb::Config::default();
    usb_config.vbus_detection = false;
    let device = usb::Driver::new_fs(p.USB_OTG_FS, p.PA12, p.PA11, Irqs, EP_OUT.init([0; 256]), usb_config);
    spawner.spawn(device_port_task(device, p.FLASH, watchdog, boot).unwrap());

    let mut green = Output::new(p.PG6, Level::Low, Speed::Low);
    let mut red = Output::new(p.PC6, Level::Low, Speed::Low);
    let port = HostPort { vbus: p.PD7, usb: p.USB_OTG_HS, dp: p.PB15, dm: p.PB14 };

    if let Some(previous) = previous.filter(|r| r.died_in_memory_setup()) {
        // This firmware crashed last time while setting up its memory. Doing
        // the same again would crash again, forever. Stay up without the
        // sequencer instead, so the console and updates keep working. The
        // next reset or power cycle tries normally again.
        red.set_high();
        cannot_start(spawner, port, "The last start crashed while setting up the memory.", || {
            log::error!(
                "SAFE MODE: the last start crashed while {}. Sequencer not started; update or power-cycle.",
                previous.stage_name()
            )
        })
        .await;
    }

    // External memory first: the sequencer state lives there.
    crumb::stage(Stage::SdramInit);
    // If the memory refuses accesses, count that instead of crashing.
    fault::catch_bus_errors();
    let ram = sdram_init!(p);
    crumb::stage(Stage::SdramTest);
    // SAFETY: the SDRAM was just initialised and nothing uses it yet.
    let tested = unsafe { sdram::test(ram, sdram::SIZE / 4, 0x5EED_0001) };
    if let Some(errors) = fault::stop_catching() {
        red.set_high();
        cannot_start(spawner, port, "The external memory refused to be written (bus errors).", || {
            log::error!(
                "SDRAM: {} bus errors during the memory test. First: {} (cfsr {:#010x}, address {:#010x}); test result {:?}",
                errors.count,
                errors.first.cause(),
                errors.first.cfsr,
                errors.first.address().unwrap_or(0),
                tested.is_ok()
            );
            sdram::log_registers();
        })
        .await;
    }
    if let Err(bad) = tested {
        // Without memory there is no sequencer. Stay up for the console and
        // for firmware updates, and say so.
        red.set_high();
        cannot_start(spawner, port, "The external memory failed its test.", || {
            log::error!(
                "SDRAM test failed at word {} of {}: wrote {:08x}, read {:08x}",
                bad.word,
                sdram::SIZE / 4,
                bad.expected,
                bad.found
            );
            sdram::log_registers();
        })
        .await;
    }
    log::info!("neopush: SDRAM ok, sequencer state is {} bytes", memory::APP_SIZE);
    crumb::stage(Stage::CreatingApp);
    // SAFETY: SDRAM works (tested above); called exactly once.
    let app = unsafe { memory::place_app() };
    crumb::stage(Stage::Running);

    static TX_BUF: StaticCell<[u8; 256]> = StaticCell::new();
    static RX_BUF: StaticCell<[u8; 256]> = StaticCell::new();
    let uart = BufferedUart::new(
        p.USART6,
        p.PG14,
        p.PG9,
        Irqs,
        TX_BUF.init([0; 256]),
        RX_BUF.init([0; 256]),
        din::config(),
    )
    .unwrap();
    spawner.spawn(din_task(uart).unwrap());

    let _vbus = port.start(spawner);
    // The port's power switch reports a short or an overload (active low).
    let overcurrent = Input::new(p.PD5, Pull::Up);

    // The SD card, served in the background.
    static CARD: StaticCell<card::Card> = StaticCell::new();
    // SAFETY: SDRAM works (tested above); called exactly once.
    let card = &*CARD.init(card::Card::new(unsafe { memory::card_buffer() }));
    app.set_platform_info(concat!("Axoloti ", env!("NEOPUSH_BUILD")));
    app.set_storage_problem(Some(card::NO_CARD));
    if previous.is_some_and(|r| r.died_using_card()) {
        // Same idea as the safe mode above, for the card only.
        log::error!("neopush: the last start went down while using the SD card. Card NOT used this time; reset to try again.");
        app.set_storage_problem(Some(card::CARD_IGNORED));
    } else {
        let sdmmc = Sdmmc::new_4bit(
            p.SDIO,
            p.DMA2_CH3,
            p.PC12,
            p.PD2,
            p.PC8,
            p.PC9,
            p.PC10,
            p.PC11,
            Irqs,
            Default::default(),
        );
        spawner.spawn(card_task(sdmmc, card).unwrap());
    }
    let mut storage = card::Client::new(card);
    let mut synth_out = PipeOut(&DIN_TX);
    let mut synth_in = PipeIn(&DIN_RX);
    let mut push_in = PipeIn(&PUSH.from_push);
    let mut push = Push::new(PipeOut(&PUSH.to_push));
    let mut push_parser = MidiParser::<256>::new();
    let mut synth_parser = MidiParser::<64>::new();
    // Project list and settings arrive when the card has been read.
    app.set_project_slots(0);

    // Set when the Push has to be redrawn: after it was attached, and when
    // a redraw did not fit into the output queue and must be continued.
    // What a user without the console should know about this start; shown
    // once, when the Push is there to show it.
    let crashed = previous.is_some_and(|r| r.same_build && r.end != 0);
    let mut notice_due = true;
    let mut redraw = false;
    let mut refresh_at: [Option<u64>; 2] = [None; 2];
    let mut dropped = 0u32;
    let mut ticks = 0u32;
    let mut buf = [0u8; 128];
    let mut ticker = Ticker::every(TICK);
    log::info!("neopush: running");

    loop {
        ticker.next().await;
        let now_us = Instant::now().as_micros();

        if PUSH.attached.try_take().is_some() {
            // A Push that was just plugged in shows anything; forget what we
            // believe its LEDs and display look like and draw from scratch.
            push = Push::new(PipeOut(&PUSH.to_push));
            let _ = push.clear_all();
            redraw = true;
            refresh_at = REFRESH_AFTER.map(|after| Some(now_us + after.as_micros()));
            if core::mem::take(&mut notice_due) {
                if let Some(text) = update::boot_notice() {
                    app.notify(text);
                } else if crashed {
                    app.notify("Restarted after a crash - details on the USB console");
                }
            }
        }
        if let Some(due) = refresh_at.iter_mut().find(|at| at.is_some_and(|at| now_us >= at)) {
            // Send everything once more (see REFRESH_AFTER): forget what was
            // sent, the next render then repeats all of it.
            *due = None;
            push = Push::new(PipeOut(&PUSH.to_push));
            redraw = true;
        }
        green.set_level(PUSH.is_online().into());

        // Output to the synths is never allowed to block the sequencer. If
        // the DIN queue is full the message is dropped and counted.
        let n = push_in.read(&mut buf).unwrap_or(0);
        push_parser.parse(&buf[..n], |msg| {
            if let Some(event) = PushEvent::from_midi(&msg) {
                dropped += app.on_push_event(event, &mut synth_out).is_err() as u32;
            }
        });

        let n = synth_in.read(&mut buf).unwrap_or(0);
        synth_parser.parse(&buf[..n], |msg| {
            dropped += app.on_midi_in(&msg, now_us, &mut synth_out).is_err() as u32;
        });

        dropped += app.poll(now_us, &mut synth_out).is_err() as u32;
        dropped += storage.service(app, now_us, &mut synth_out);

        if (app.take_dirty() || redraw) && PUSH.is_online() {
            // The driver only sends what changed and only marks as sent what
            // was accepted, so a redraw cut short by a full queue simply
            // continues on the next tick.
            redraw = app.render(&mut push).is_err();
        }

        ticks += 1;
        if ticks.is_multiple_of(20_000) {
            // Every 10 s: enough to see trouble, not enough to be noise.
            let usb = PUSH.stats.take();
            log::info!(
                "neopush: push out {} B / in {} B, worst transfer {} us, din dropped {}",
                usb.bytes_out,
                usb.bytes_in,
                usb.worst_out_us,
                dropped
            );
            let overloaded = overcurrent.is_low();
            if overloaded {
                log::error!("neopush: the USB host port reports an overload: the Push draws more than the port can give");
            }
            red.set_level((dropped > 0 || overloaded).into());
            dropped = 0;
        }
    }
}
