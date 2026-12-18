//! pushtest: explore and verify every hardware feature of a Push 1.
//!
//! Run `pushtest --help` for the list of tests; `docs/PLAN.md` has the
//! checklist of what to verify with each of them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use neopush_core::midi::{MidiMessage, MidiParser};
use neopush_core::push::command::{self, Aftertouch, Mode};
use neopush_core::push::{
    BiColor, BiLed, Button, Encoder, LedKind, MonoLed, Pad, Push, PushEvent, Rgb,
};
use neopush_hal_linux::{LinuxMidiIn, LinuxMidiOut, PUSH_PORT_PATTERN};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(about = "Hardware exploration and test tool for the Ableton Push 1")]
struct Cli {
    /// Which of the two Push MIDI ports to use.
    #[arg(long, value_enum, default_value_t = PortSel::Live, global = true)]
    port: PortSel,
    /// Substring to find the device among the MIDI port names.
    #[arg(long, default_value = PUSH_PORT_PATTERN, global = true)]
    device: String,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum PortSel {
    /// Port 1, the one Ableton Live uses.
    Live,
    /// Port 2, active while the Push is in User mode.
    User,
}

#[derive(Subcommand)]
enum Cmd {
    /// List all MIDI ports of this machine.
    List,
    /// Print everything the Push sends, decoded (Ctrl-C to quit).
    Monitor {
        /// Also print the raw bytes.
        #[arg(long)]
        raw: bool,
    },
    /// Interactive test of all controls: every pad, button, encoder and the
    /// touch strip gives feedback on the LEDs and the display.
    Explore,
    /// Show the RGB palette on the pads. Left/Right switch between index
    /// 0-63 and 64-127; pressing a pad shows its palette index.
    Palette,
    /// Set ALL button LEDs to one raw value. Without a value: interactive,
    /// encoder 1 selects the value and the display shows it.
    Leds { value: Option<u8> },
    /// Write text to a display line (0-3).
    Text { line: usize, text: String },
    /// Show the display character set (codes 0-127) on lines 0 and 1.
    Charset,
    /// Send raw MIDI bytes given in hex, e.g. `raw F0 7E 00 06 01 F7`, then
    /// print replies for a moment.
    Raw {
        bytes: Vec<String>,
        /// How long to listen for replies, in milliseconds.
        #[arg(long, default_value_t = 500)]
        listen: u64,
    },
    /// Ask the Push for its identity / firmware version.
    Identify,
    /// Change a device setting (experimental SysEx, see docs/push1-protocol.md).
    Set {
        #[command(subcommand)]
        setting: Setting,
    },
    /// Turn all LEDs off and blank the display.
    Clear,
}

#[derive(Subcommand)]
enum Setting {
    /// Display contrast 0-127.
    Contrast { value: u8 },
    /// Display backlight brightness 0-127.
    Brightness { value: u8 },
    /// Touch strip mode (raw mode number, try 0-9).
    StripMode { value: u8 },
    /// Pad pressure reporting.
    Aftertouch { mode: AftertouchArg },
    /// Switch between Live (port 1) and User (port 2) mode.
    Mode { mode: PortSel },
}

#[derive(Clone, Copy, ValueEnum)]
enum AftertouchArg {
    Poly,
    Channel,
}

struct Session {
    input: LinuxMidiIn,
    push: Push<LinuxMidiOut>,
    parser: MidiParser<512>,
    running: Arc<AtomicBool>,
}

impl Session {
    fn open(cli: &Cli) -> Result<Session> {
        let index = match cli.port {
            PortSel::Live => 0,
            PortSel::User => 1,
        };
        let (input, output) = neopush_hal_linux::open(&cli.device, index)?;
        eprintln!("in:  {}\nout: {}", input.port_name, output.port_name);
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        ctrlc::set_handler(move || flag.store(false, Ordering::SeqCst))?;
        Ok(Session { input, push: Push::new(output), parser: MidiParser::new(), running })
    }

    /// Runs until Ctrl-C, calling `f` for each incoming MIDI message.
    fn run(
        &mut self,
        mut f: impl FnMut(&mut Push<LinuxMidiOut>, &MidiMessage<'_>) -> Result,
    ) -> Result {
        eprintln!("running, press Ctrl-C to quit");
        while self.running.load(Ordering::SeqCst) {
            self.poll(Duration::from_millis(50), &mut f)?;
        }
        Ok(())
    }

    fn poll(
        &mut self,
        timeout: Duration,
        f: &mut impl FnMut(&mut Push<LinuxMidiOut>, &MidiMessage<'_>) -> Result,
    ) -> Result {
        if let Some(bytes) = self.input.recv_timeout(timeout)? {
            let mut result = Ok(());
            let push = &mut self.push;
            self.parser.parse(&bytes, |msg| {
                if result.is_ok() {
                    result = f(push, &msg);
                }
            });
            result?;
        }
        Ok(())
    }
}

fn main() -> Result {
    let cli = Cli::parse();
    match &cli.cmd {
        Cmd::List => list(),
        Cmd::Monitor { raw } => monitor(&cli, *raw),
        Cmd::Explore => explore(&cli),
        Cmd::Palette => palette(&cli),
        Cmd::Leds { value } => leds(&cli, *value),
        Cmd::Text { line, text } => {
            let mut s = Session::open(&cli)?;
            s.push.display.set_line(*line, text);
            // Only touch the requested line.
            for l in (0..4).filter(|l| l != line) {
                s.push.display.mark_clean(l);
            }
            Ok(s.push.flush_display()?)
        }
        Cmd::Charset => charset(&cli),
        Cmd::Raw { bytes, listen } => {
            let bytes = parse_hex(bytes)?;
            raw(&cli, &bytes, *listen)
        }
        Cmd::Identify => raw(&cli, &command::IDENTITY_REQUEST, 500),
        Cmd::Set { setting } => {
            let msg = match setting {
                Setting::Contrast { value } => command::set_contrast(*value),
                Setting::Brightness { value } => command::set_brightness(*value),
                Setting::StripMode { value } => command::set_touch_strip_mode(*value),
                Setting::Aftertouch { mode } => command::set_aftertouch(match mode {
                    AftertouchArg::Poly => Aftertouch::Poly,
                    AftertouchArg::Channel => Aftertouch::Channel,
                }),
                Setting::Mode { mode } => command::set_mode(match mode {
                    PortSel::Live => Mode::Live,
                    PortSel::User => Mode::User,
                }),
            };
            raw(&cli, &msg, 300)
        }
        Cmd::Clear => {
            let mut s = Session::open(&cli)?;
            Ok(s.push.clear_all()?)
        }
    }
}

fn list() -> Result {
    let ports = neopush_hal_linux::list_ports()?;
    println!("inputs:");
    ports.inputs.iter().for_each(|p| println!("  {p}"));
    println!("outputs:");
    ports.outputs.iter().for_each(|p| println!("  {p}"));
    if !ports.outputs.iter().any(|p| p.contains(PUSH_PORT_PATTERN)) {
        println!("no \"{PUSH_PORT_PATTERN}\" port found - is the Push connected and powered?");
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

fn parse_hex(args: &[String]) -> Result<Vec<u8>> {
    args.iter()
        .flat_map(|a| a.split([' ', ',']))
        .filter(|t| !t.is_empty())
        .map(|t| {
            u8::from_str_radix(t.trim_start_matches("0x"), 16)
                .map_err(|_| format!("not a hex byte: {t}").into())
        })
        .collect()
}

/// Human readable description of an incoming message.
fn describe(msg: &MidiMessage<'_>) -> String {
    match PushEvent::from_midi(msg) {
        Some(event) => describe_event(&event),
        None => match msg {
            MidiMessage::SysEx(data) => format!("SysEx F0 {} F7{}", hex(data), identity(data)),
            other => format!("unmapped {other:?}"),
        },
    }
}

fn identity(data: &[u8]) -> String {
    // Universal identity reply: 7E <dev> 06 02 <manufacturer> <family..> <version..>
    if data.len() >= 5 && data[0] == 0x7E && data[2] == 0x06 && data[3] == 0x02 {
        format!("  (identity reply, manufacturer {:02X}, payload {})", data[4], hex(&data[5..]))
    } else {
        String::new()
    }
}

fn button_label(button: Button) -> String {
    match button {
        Button::Upper(i) => format!("Upper {}", i + 1),
        Button::Lower(i) => format!("Lower {}", i + 1),
        Button::Scene(i) => format!("Scene {}", i + 1),
        b => b.name().to_string(),
    }
}

fn encoder_label(encoder: Encoder) -> String {
    match encoder {
        Encoder::Tempo => "Tempo".into(),
        Encoder::Swing => "Swing".into(),
        Encoder::Track(i) => format!("Enc {}", i + 1),
        Encoder::Master => "Master".into(),
    }
}

fn describe_event(event: &PushEvent) -> String {
    match *event {
        PushEvent::PadPressed { pad, velocity } => {
            format!("Pad x{} y{} pressed vel {velocity}", pad.x, pad.y)
        }
        PushEvent::PadReleased { pad } => format!("Pad x{} y{} released", pad.x, pad.y),
        PushEvent::PadPressure { pad, pressure } => {
            format!("Pad x{} y{} pressure {pressure}", pad.x, pad.y)
        }
        PushEvent::ChannelPressure { pressure } => format!("Channel pressure {pressure}"),
        PushEvent::ButtonPressed(b) => format!("{} pressed (CC {})", button_label(b), b.cc()),
        PushEvent::ButtonReleased(b) => format!("{} released (CC {})", button_label(b), b.cc()),
        PushEvent::EncoderTurned { encoder, delta } => {
            format!("{} turned {delta:+}", encoder_label(encoder))
        }
        PushEvent::EncoderTouched { encoder, touched } => {
            format!("{} {}", encoder_label(encoder), if touched { "touched" } else { "untouched" })
        }
        PushEvent::TouchStripTouched { touched } => {
            format!("Touch strip {}", if touched { "touched" } else { "released" })
        }
        PushEvent::TouchStrip { value } => format!("Touch strip value {value}"),
        PushEvent::Footswitch { index, pressed } => {
            format!("Footswitch {} {}", index + 1, if pressed { "down" } else { "up" })
        }
    }
}

fn monitor(cli: &Cli, raw: bool) -> Result {
    let mut s = Session::open(cli)?;
    s.run(|_, msg| {
        if raw {
            println!("{:<44} {msg:?}", describe(msg));
        } else {
            println!("{}", describe(msg));
        }
        Ok(())
    })
}

fn raw(cli: &Cli, bytes: &[u8], listen_ms: u64) -> Result {
    let mut s = Session::open(cli)?;
    println!("send: {}", hex(bytes));
    s.push.send_raw(bytes)?;
    let deadline = std::time::Instant::now() + Duration::from_millis(listen_ms);
    while std::time::Instant::now() < deadline && s.running.load(Ordering::SeqCst) {
        s.poll(Duration::from_millis(20), &mut |_, msg| {
            println!("recv: {}", describe(msg));
            Ok(())
        })?;
    }
    Ok(())
}

fn charset(cli: &Cli) -> Result {
    let mut s = Session::open(cli)?;
    let codes: Vec<u8> = (0..128).collect();
    s.push.display.clear();
    s.push.display.write_bytes(0, 0, &codes[..68]);
    s.push.display.write_bytes(1, 0, &codes[68..]);
    s.push.display.set_line(2, "line 0: codes 0-67, line 1: codes 68-127");
    s.push.display.set_line(3, "0....:....1....:....2....:....3....:....4....:....5....:....6....:..");
    s.push.flush_display()?;
    println!("line 0 shows character codes 0-67, line 1 codes 68-127; line 3 is a column ruler.");
    Ok(())
}

/// Idle LED value for a button, depending on its LED kind.
fn idle_led(button: Button) -> u8 {
    match button.led_kind() {
        LedKind::Mono => MonoLed::DIM.value(),
        LedKind::BiColor => BiLed::dim(BiColor::Orange).value(),
        LedKind::Rgb => Rgb::BLUE.dimmer().value(),
    }
}

fn active_led(button: Button) -> u8 {
    match button.led_kind() {
        LedKind::Mono => MonoLed::ON.value(),
        LedKind::BiColor => BiLed::on(BiColor::Green).value(),
        LedKind::Rgb => Rgb::WHITE.value(),
    }
}

fn explore(cli: &Cli) -> Result {
    let mut s = Session::open(cli)?;
    let push = &mut s.push;
    push.clear_all()?;
    for button in Button::all() {
        push.set_button_raw(button, idle_led(button))?;
    }
    for pad in Pad::all() {
        push.set_pad(pad, Rgb::DARK_GREY)?;
    }
    let mut values = [0i32; 11];
    push.display.set_line(2, "neopush explore: use every control");
    for i in 0..8 {
        push.display.set_cell(0, i, "0");
    }
    push.flush_display()?;
    println!("Every control should react: pads light up (colour = velocity), buttons");
    println!("go bright while held, encoders count on display line 1, touches show on line 2.");

    let result = s.run(|push, msg| {
        let text = describe(msg);
        println!("{text}");
        if let Some(event) = PushEvent::from_midi(msg) {
            match event {
                PushEvent::PadPressed { pad, velocity } => {
                    // 14 hues spread over the velocity range.
                    let hue = Rgb::HUES[(velocity as usize * 14 / 128).min(13)];
                    push.set_pad(pad, hue)?;
                }
                PushEvent::PadReleased { pad } => push.set_pad(pad, Rgb::WHITE)?,
                PushEvent::ButtonPressed(b) => push.set_button_raw(b, active_led(b))?,
                PushEvent::ButtonReleased(b) => push.set_button_raw(b, idle_led(b))?,
                PushEvent::EncoderTurned { encoder, delta } => {
                    let v = &mut values[encoder.index()];
                    *v += delta as i32;
                    let (v, label) = (*v, encoder_label(encoder));
                    match encoder {
                        Encoder::Track(i) => push.display.set_cell(0, i as usize, &v.to_string()),
                        Encoder::Tempo => push.display.set_cell(2, 5, &format!("{label}{v}")),
                        Encoder::Swing => push.display.set_cell(2, 6, &format!("{label}{v}")),
                        Encoder::Master => push.display.set_cell(2, 7, &format!("{label}{v}")),
                    }
                }
                PushEvent::EncoderTouched { encoder: Encoder::Track(i), touched } => {
                    push.display.set_cell(1, i as usize, if touched { "touch" } else { "" });
                }
                _ => {}
            }
        }
        push.display.set_line(3, &text);
        push.flush_display()?;
        Ok(())
    });
    s.push.clear_all()?;
    result
}

fn show_palette(push: &mut Push<LinuxMidiOut>, page: u8) -> Result {
    for pad in Pad::all() {
        push.set_pad(pad, Rgb(page * 64 + pad.index()))?;
    }
    for i in 0..8 {
        push.set_button_rgb(Button::Lower(i), Rgb(page * 64 + i))?;
    }
    push.display.set_line(0, &format!("Palette {}-{}", page * 64, page * 64 + 63));
    push.display.set_line(1, "bottom left pad = lowest index, counting right then up");
    push.display.set_line(2, "Left/Right: switch page   press a pad: show its index");
    push.flush_display()?;
    Ok(())
}

fn palette(cli: &Cli) -> Result {
    let mut s = Session::open(cli)?;
    s.push.clear_all()?;
    s.push.set_button(Button::Left, MonoLed::ON)?;
    s.push.set_button(Button::Right, MonoLed::ON)?;
    let mut page = 0u8;
    show_palette(&mut s.push, page)?;
    let result = s.run(|push, msg| {
        match PushEvent::from_midi(msg) {
            Some(PushEvent::ButtonPressed(Button::Left | Button::Right)) => {
                page ^= 1;
                show_palette(push, page)?;
            }
            Some(PushEvent::PadPressed { pad, .. }) => {
                let index = page * 64 + pad.index();
                println!("pad x{} y{} = palette index {index}", pad.x, pad.y);
                push.display.set_line(3, &format!("palette index {index}"));
                push.flush_display()?;
            }
            _ => {}
        }
        Ok(())
    });
    s.push.clear_all()?;
    result
}

fn set_all_buttons(push: &mut Push<LinuxMidiOut>, value: u8) -> Result {
    for button in Button::all() {
        push.set_button_raw(button, value)?;
    }
    push.display.set_line(0, &format!("All button LEDs = {value}"));
    push.display.set_line(1, "Encoder 1: change value");
    push.flush_display()?;
    println!("all button LEDs = {value}");
    Ok(())
}

fn leds(cli: &Cli, value: Option<u8>) -> Result {
    let mut s = Session::open(cli)?;
    if let Some(value) = value {
        return set_all_buttons(&mut s.push, value.min(127));
    }
    let mut value = 0i32;
    set_all_buttons(&mut s.push, 0)?;
    let result = s.run(|push, msg| {
        if let Some(PushEvent::EncoderTurned { encoder: Encoder::Track(0), delta }) =
            PushEvent::from_midi(msg)
        {
            value = (value + delta as i32).clamp(0, 127);
            set_all_buttons(push, value as u8)?;
        }
        Ok(())
    });
    s.push.clear_all()?;
    result
}
