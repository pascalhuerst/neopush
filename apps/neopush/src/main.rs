//! neopush on Linux: connects the platform independent `App` to the Push
//! (ALSA) and to a virtual MIDI port pair carrying notes and clock.
//!
//! All behaviour lives in `neopush-core`; this file is only the main loop a
//! microcontroller build would replace.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use neopush_core::app::{App, Request};
use neopush_core::hal::{MidiIn, MidiOut};
use neopush_core::midi::MidiParser;
use neopush_core::push::{Push, PushEvent};
use neopush_hal_linux::storage::FileStorage;
use neopush_hal_linux::PUSH_PORT_PATTERN;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(about = "Standalone step sequencer on an Ableton Push 1")]
struct Cli {
    /// Substring to find the Push among the MIDI port names.
    #[arg(long, default_value = PUSH_PORT_PATTERN)]
    device: String,
    /// Index of the Push port to use: 0 = Live port, 1 = User port.
    #[arg(long, default_value_t = 1)]
    port: usize,
    /// Name of the virtual MIDI ports for the instruments ("<name> out" / "<name> in").
    #[arg(long, default_value = "neopush")]
    name: String,
    /// Directory for saved projects [default: ~/.local/share/neopush/projects].
    #[arg(long)]
    projects: Option<std::path::PathBuf>,
}

fn main() -> Result {
    let cli = Cli::parse();
    let (mut push_in, push_out) = neopush_hal_linux::open(&cli.device, cli.port)?;
    let (mut synth_in, mut synth_out) = neopush_hal_linux::open_virtual(&cli.name)?;
    eprintln!("Push:        {}", push_out.port_name);
    eprintln!("notes/clock: \"{}\" (connect your synths here)", synth_out.port_name);
    eprintln!("control in:  \"{}\" (clock, start/stop, song position; on channel 16: program change = scene, CC 20-27 = track mutes)", synth_in.port_name);
    let mut storage = FileStorage::new(cli.projects.clone().unwrap_or_else(FileStorage::default_dir))?;
    eprintln!("projects:    {}", storage.dir().display());
    eprintln!("Ctrl-C to quit");

    let running = Arc::new(AtomicBool::new(true));
    let flag = running.clone();
    ctrlc::set_handler(move || flag.store(false, Ordering::SeqCst))?;

    let mut push = Push::new(push_out);
    push.clear_all()?;
    // The app holds all pattern memory (a few hundred kB); keep it off the stack.
    let mut app = Box::new(App::new());
    let mut parser = MidiParser::<256>::new();
    let mut synth_parser = MidiParser::<64>::new();
    app.set_project_slots(storage.slots());
    app.load_settings(&mut storage);
    let mut buf = [0u8; 256];
    let start = Instant::now();
    let mut turns = 0u32;

    while running.load(Ordering::SeqCst) {
        let now_us = start.elapsed().as_micros() as u64;

        let n = push_in.read(&mut buf)?;
        let mut result = Ok(());
        parser.parse(&buf[..n], |msg| {
            if let (Some(event), true) = (PushEvent::from_midi(&msg), result.is_ok()) {
                result = app.on_push_event(event, &mut synth_out);
            }
        });
        result?;

        let n = synth_in.read(&mut buf)?;
        let mut result = Ok(());
        synth_parser.parse(&buf[..n], |msg| {
            if result.is_ok() {
                result = app.on_midi_in(&msg, now_us, &mut synth_out);
            }
        });
        result?;

        app.poll(now_us, &mut synth_out)?;
        while let Some(request) = app.take_request() {
            match request {
                Request::SaveProject(slot) => app.save_project(slot, &mut storage),
                Request::LoadProject(slot) => app.load_project(slot, &mut storage, &mut synth_out)?,
                Request::SaveSettings => app.save_settings(&mut storage),
            }
            // A load happens on the bar line; play on from there right away.
            app.poll(now_us, &mut synth_out)?;
        }
        if app.take_dirty() {
            app.render(&mut push)?;
        }
        // Repeat the whole state slowly in the background (a full round
        // about once per second): repairs anything the Push missed.
        turns = turns.wrapping_add(1);
        if turns.is_multiple_of(100) {
            push.refresh(8);
        }
        std::thread::sleep(Duration::from_micros(500));
    }

    // Leave nothing hanging: stop the transport, silence all channels, blank the Push.
    app.panic_stop(&mut synth_out)?;
    for channel in 0..16u8 {
        synth_out.send(&[0xB0 | channel, 123, 0])?;
    }
    push.clear_all()?;
    Ok(())
}
