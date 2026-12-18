//! The neopush application: maps Push events onto the sequencer and renders
//! the sequencer state back onto pads, button LEDs and the display.
//!
//! Platform independent: the platform's main loop feeds events and time in
//! and provides the MIDI outputs. See `docs/DESIGN.md` for the UI concept.

use crate::clock::{Clock, ClockSource, Transport, MIDI_CLOCK, MIDI_START, MIDI_STOP, TICKS_PER_MIDI_CLOCK};
use crate::fmt_buf;
use crate::hal::MidiOut;
use crate::push::{BiColor, BiLed, Button, Encoder, MonoLed, Pad, Push, PushEvent, Rgb};
use crate::seq::{NoteEvent, Output, Sequencer, LANES, MAX_STEPS, MAX_SWING, TRACKS};

/// Steps shown at once on the upper four pad rows.
pub const STEPS_PER_PAGE: usize = 32;
pub const PAGES: usize = MAX_STEPS / STEPS_PER_PAGE;

/// What a pad does in the drum sequencer layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PadRole {
    /// Step `0..32` within the visible page (top-left pad is step 0).
    Step(usize),
    /// Drum sound `0..16` (bottom-left 4x4, bottom-left pad is lane 0).
    Lane(usize),
    /// Page selector (top row of the bottom-right 4x4).
    Page(usize),
    Unused,
}

fn pad_role(pad: Pad) -> PadRole {
    let (x, y) = (pad.x as usize, pad.y as usize);
    if y >= 4 {
        PadRole::Step((7 - y) * 8 + x)
    } else if x < 4 {
        PadRole::Lane(y * 4 + x)
    } else if y == 3 && x - 4 < PAGES {
        PadRole::Page(x - 4)
    } else {
        PadRole::Unused
    }
}

fn send_note<S: MidiOut>(out: &mut S, output: Output, note: u8, velocity: u8) -> Result<(), S::Error> {
    match output {
        Output::Midi { channel } => {
            let status = if velocity > 0 { 0x90 } else { 0x80 };
            out.send(&[status | (channel & 0x0F), note & 0x7F, velocity & 0x7F])
        }
    }
}

pub struct App {
    pub seq: Sequencer,
    pub clock: Clock,
    track: usize,
    lane: [u8; TRACKS],
    page: [u8; TRACKS],
    shift: bool,
    mute_held: bool,
    delete_held: bool,
    accent: bool,
    dirty: bool,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub const fn new() -> Self {
        Self {
            seq: Sequencer::new(),
            clock: Clock::new(),
            track: 0,
            lane: [0; TRACKS],
            page: [0; TRACKS],
            shift: false,
            mute_held: false,
            delete_held: false,
            accent: false,
            dirty: true,
        }
    }

    pub fn selected_track(&self) -> usize {
        self.track
    }

    /// True once if the UI needs to be rendered again.
    pub fn take_dirty(&mut self) -> bool {
        core::mem::replace(&mut self.dirty, false)
    }

    /// Handles a control event from the Push. `out` is the instrument output.
    pub fn on_push_event<S: MidiOut>(&mut self, event: PushEvent, out: &mut S) -> Result<(), S::Error> {
        self.dirty = true;
        match event {
            PushEvent::ButtonPressed(button) => match button {
                Button::Play => self.toggle_play(out)?,
                Button::Shift => self.shift = true,
                Button::Mute => self.mute_held = true,
                Button::Delete => self.delete_held = true,
                Button::Accent => self.accent = !self.accent,
                Button::Left => self.track = self.track.saturating_sub(1),
                Button::Right => self.track = (self.track + 1).min(TRACKS - 1),
                Button::Lower(i) => self.track = i as usize,
                Button::Upper(i) => {
                    let track = &mut self.seq.tracks[i as usize];
                    track.muted = !track.muted;
                }
                _ => self.dirty = false,
            },
            PushEvent::ButtonReleased(button) => match button {
                Button::Shift => self.shift = false,
                Button::Mute => self.mute_held = false,
                Button::Delete => self.delete_held = false,
                _ => self.dirty = false,
            },
            PushEvent::PadPressed { pad, velocity } => self.pad_pressed(pad, velocity, out)?,
            PushEvent::PadReleased { pad } => {
                if let PadRole::Lane(lane) = pad_role(pad) {
                    let track = &self.seq.tracks[self.track];
                    send_note(out, track.output, track.notes[lane], 0)?;
                }
            }
            PushEvent::EncoderTurned { encoder, delta } => self.encoder_turned(encoder, delta),
            _ => self.dirty = false,
        }
        Ok(())
    }

    fn pad_pressed<S: MidiOut>(&mut self, pad: Pad, velocity: u8, out: &mut S) -> Result<(), S::Error> {
        let t = self.track;
        let track = &mut self.seq.tracks[t];
        match pad_role(pad) {
            PadRole::Step(i) => {
                let step = self.page[t] as usize * STEPS_PER_PAGE + i;
                let lane = self.lane[t] as usize;
                if step < track.length as usize {
                    let new = match track.step(lane, step) {
                        0 if self.accent => 127,
                        0 => velocity,
                        _ => 0,
                    };
                    track.set_step(lane, step, new);
                }
            }
            PadRole::Lane(lane) => {
                if self.delete_held {
                    track.clear_lane(lane);
                } else if self.mute_held {
                    track.toggle_lane_mute(lane);
                } else {
                    self.lane[t] = lane as u8;
                    // Audition the sound; the note off follows on release.
                    send_note(out, track.output, track.notes[lane], velocity)?;
                }
            }
            PadRole::Page(page) => {
                if self.shift {
                    track.set_length(((page + 1) * STEPS_PER_PAGE) as u16);
                }
                self.page[t] = page as u8;
            }
            PadRole::Unused => {}
        }
        Ok(())
    }

    fn encoder_turned(&mut self, encoder: Encoder, delta: i8) {
        let track = &mut self.seq.tracks[self.track];
        let delta = delta as i32;
        match encoder {
            Encoder::Track(0) => track.set_length((track.length as i32 + delta).clamp(1, MAX_STEPS as i32) as u16),
            Encoder::Track(1) => {
                let Output::Midi { channel } = track.output;
                track.output = Output::Midi { channel: (channel as i32 + delta).clamp(0, 15) as u8 };
            }
            Encoder::Track(2) => {
                let playing = self.seq.is_playing();
                self.clock.set_source(if delta > 0 { ClockSource::External } else { ClockSource::Internal });
                if playing && !self.clock.is_running() {
                    // Source changed while playing: sounding notes end via their gates.
                    self.seq.stop(|_| {});
                }
            }
            Encoder::Tempo => {
                if self.clock.source() == ClockSource::Internal {
                    let step = if self.shift { 1 } else { 10 };
                    let bpm = self.clock.bpm_tenths() as i32 + delta * step;
                    self.clock.set_bpm_tenths(bpm.clamp(0, u16::MAX as i32) as u16);
                }
            }
            Encoder::Swing => {
                self.seq.swing = (self.seq.swing as i32 + delta).clamp(0, MAX_SWING as i32) as u8;
            }
            _ => self.dirty = false,
        }
    }

    fn toggle_play<S: MidiOut>(&mut self, out: &mut S) -> Result<(), S::Error> {
        if self.clock.source() != ClockSource::Internal {
            return Ok(()); // transport belongs to the external master
        }
        if self.seq.is_playing() {
            self.clock.stop();
            self.stop_notes(out)?;
            out.send(&[MIDI_STOP])
        } else {
            self.seq.start();
            self.clock.start();
            out.send(&[MIDI_START])
        }
    }

    fn stop_notes<S: MidiOut>(&mut self, out: &mut S) -> Result<(), S::Error> {
        let mut result = Ok(());
        self.seq.stop(|e: NoteEvent| {
            if result.is_ok() {
                result = send_note(out, e.output, e.note, 0);
            }
        });
        result
    }

    /// Feeds a MIDI realtime byte received from the outside (clock sync).
    pub fn on_realtime<S: MidiOut>(&mut self, byte: u8, now_us: u64, out: &mut S) -> Result<(), S::Error> {
        match self.clock.on_realtime(byte, now_us) {
            Some(Transport::Start) => self.seq.start(),
            Some(Transport::Continue) => self.seq.resume(),
            Some(Transport::Stop) => self.stop_notes(out)?,
            None => return Ok(()),
        }
        self.dirty = true;
        Ok(())
    }

    /// Advances time: runs the clock and the sequencer, sending notes (and
    /// MIDI clock when master) to `out`. Call as often as possible.
    pub fn poll<S: MidiOut>(&mut self, now_us: u64, out: &mut S) -> Result<(), S::Error> {
        while self.clock.poll(now_us) {
            if self.clock.source() == ClockSource::Internal && self.seq.ticks().is_multiple_of(TICKS_PER_MIDI_CLOCK) {
                out.send(&[MIDI_CLOCK])?;
            }
            let before = self.seq.position(self.track);
            let mut result = Ok(());
            let mut events = false;
            self.seq.tick(|e: NoteEvent| {
                events = true;
                if result.is_ok() {
                    result = send_note(out, e.output, e.note, e.velocity);
                }
            });
            result?;
            if events || before != self.seq.position(self.track) {
                self.dirty = true;
            }
        }
        Ok(())
    }

    /// Draws the complete UI. The driver only transmits what changed.
    pub fn render<T: MidiOut>(&self, push: &mut Push<T>) -> Result<(), T::Error> {
        let t = self.track;
        let track = &self.seq.tracks[t];
        let lane = self.lane[t] as usize;
        let page = self.page[t] as usize;
        let position = self.seq.position(t);

        for pad in Pad::all() {
            let color = match pad_role(pad) {
                PadRole::Step(i) => {
                    let step = page * STEPS_PER_PAGE + i;
                    let velocity = track.step(lane, step);
                    if step >= track.length as usize {
                        Rgb::OFF
                    } else if position == Some(step) {
                        if velocity > 0 { Rgb::WHITE } else { Rgb::GREEN }
                    } else if velocity >= 100 {
                        Rgb::BLUE
                    } else if velocity >= 50 {
                        Rgb::BLUE.dim()
                    } else if velocity > 0 {
                        Rgb::BLUE.dimmer()
                    } else if step.is_multiple_of(4) {
                        Rgb::GREY // beat marker
                    } else {
                        Rgb::DARK_GREY
                    }
                }
                PadRole::Lane(l) => {
                    if track.lane_is_sounding(l) {
                        Rgb::GREEN
                    } else if l == lane {
                        Rgb::SKY
                    } else if track.is_lane_muted(l) {
                        Rgb::AMBER
                    } else if track.lane_has_steps(l) {
                        Rgb::YELLOW
                    } else {
                        Rgb::YELLOW.dimmer()
                    }
                }
                PadRole::Page(p) => {
                    if position.is_some_and(|s| s / STEPS_PER_PAGE == p) {
                        Rgb::GREEN
                    } else if p == page {
                        Rgb::WHITE
                    } else if p * STEPS_PER_PAGE < track.length as usize {
                        Rgb::GREY
                    } else {
                        Rgb::DARK_GREY
                    }
                }
                PadRole::Unused => Rgb::OFF,
            };
            push.set_pad(pad, color)?;
        }

        let on_if = |on: bool| if on { MonoLed::ON } else { MonoLed::DIM };
        push.set_button(Button::Play, on_if(self.seq.is_playing()))?;
        push.set_button(Button::Shift, on_if(self.shift))?;
        push.set_button(Button::Mute, on_if(self.mute_held))?;
        push.set_button(Button::Delete, on_if(self.delete_held))?;
        push.set_button(Button::Accent, on_if(self.accent))?;
        push.set_button(Button::Left, if t > 0 { MonoLed::DIM } else { MonoLed::Off })?;
        push.set_button(Button::Right, if t < TRACKS - 1 { MonoLed::DIM } else { MonoLed::Off })?;
        for i in 0..TRACKS {
            let hue = Rgb::HUES[(i * 2) % Rgb::HUES.len()];
            push.set_button_rgb(Button::Lower(i as u8), if i == t { hue } else { hue.dimmer() })?;
            let muted = self.seq.tracks[i].muted;
            let led = if muted { BiLed::dim(BiColor::Red) } else { BiLed::on(BiColor::Green) };
            push.set_button_bi(Button::Upper(i as u8), led)?;
        }

        let d = &mut push.display;
        let Output::Midi { channel } = track.output;
        let external = self.clock.source() == ClockSource::External;
        d.set_cell(0, 0, "Length");
        d.set_cell(0, 1, "Channel");
        d.set_cell(0, 2, "Clock");
        d.set_cell(1, 0, fmt_buf!(8, "{} st", track.length).as_str());
        d.set_cell(1, 1, fmt_buf!(8, "{}", channel + 1).as_str());
        d.set_cell(1, 2, if external { "External" } else { "Internal" });
        let bpm = self.clock.bpm_tenths();
        d.set_line(
            2,
            fmt_buf!(
                68,
                "Track {}  Pad {} note {}  {}.{} BPM  swing {}  page {}/{}  {}",
                t + 1,
                lane + 1,
                track.notes[lane],
                bpm / 10,
                bpm % 10,
                self.seq.swing,
                page + 1,
                (track.length as usize).div_ceil(STEPS_PER_PAGE),
                if self.seq.is_playing() { "PLAY" } else { "STOP" }
            )
            .as_str(),
        );
        for i in 0..TRACKS {
            let muted = self.seq.tracks[i].muted;
            let text = match (i == t, muted) {
                (true, false) => fmt_buf!(8, ">Trk {}<", i + 1),
                (true, true) => fmt_buf!(8, ">mute {}<", i + 1),
                (false, false) => fmt_buf!(8, " Trk {}", i + 1),
                (false, true) => fmt_buf!(8, " mute {}", i + 1),
            };
            d.set_cell(3, i, text.as_str());
        }
        push.flush_display()
    }
}

const _: () = assert!(LANES == 16 && PAGES <= 4);

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Capture(Vec<Vec<u8>>);
    impl MidiOut for Capture {
        type Error = ();
        fn send(&mut self, bytes: &[u8]) -> Result<(), ()> {
            self.0.push(bytes.to_vec());
            Ok(())
        }
    }

    fn press(app: &mut App, out: &mut Capture, x: u8, y: u8, velocity: u8) {
        let pad = Pad::new(x, y);
        app.on_push_event(PushEvent::PadPressed { pad, velocity }, out).unwrap();
        app.on_push_event(PushEvent::PadReleased { pad }, out).unwrap();
    }

    fn run(app: &mut App, out: &mut Capture, from_us: u64, to_us: u64) {
        let mut t = from_us;
        while t <= to_us {
            app.poll(t, out).unwrap();
            t += 500;
        }
    }

    #[test]
    fn program_steps_and_play_as_clock_master() {
        let mut app = App::new();
        let mut out = Capture::default();
        // Select the second drum sound (auditions it), then set steps 0 and 4.
        press(&mut app, &mut out, 1, 0, 90);
        assert_eq!(out.0, vec![vec![0x90, 37, 90], vec![0x80, 37, 0]]);
        out.0.clear();
        press(&mut app, &mut out, 0, 7, 100);
        press(&mut app, &mut out, 4, 7, 60);
        assert_eq!(app.seq.tracks[0].step(1, 0), 100);
        assert_eq!(app.seq.tracks[0].step(1, 4), 60);

        app.on_push_event(PushEvent::ButtonPressed(Button::Play), &mut out).unwrap();
        run(&mut app, &mut out, 0, 1_000_000); // 1 s at 120 BPM = 8 steps
        let notes: Vec<&Vec<u8>> = out.0.iter().filter(|m| m[0] & 0xF0 == 0x90).collect();
        assert_eq!(notes, vec![&vec![0x90, 37, 100], &vec![0x90, 37, 60]]);
        assert_eq!(out.0[0], vec![MIDI_START]);
        let clocks = out.0.iter().filter(|m| m[0] == MIDI_CLOCK).count();
        assert!((48..=49).contains(&clocks), "24 clocks per quarter, got {clocks}");

        app.on_push_event(PushEvent::ButtonPressed(Button::Play), &mut out).unwrap();
        assert_eq!(out.0.last().unwrap(), &vec![MIDI_STOP]);
        assert!(!app.seq.is_playing());
    }

    #[test]
    fn follows_external_clock_and_track_channel() {
        let mut app = App::new();
        let mut out = Capture::default();
        app.on_push_event(PushEvent::ButtonPressed(Button::Lower(2)), &mut out).unwrap();
        assert_eq!(app.selected_track(), 2);
        press(&mut app, &mut out, 0, 7, 100);
        out.0.clear();
        app.on_push_event(PushEvent::EncoderTurned { encoder: Encoder::Track(2), delta: 1 }, &mut out).unwrap();
        // Play does nothing as a slave.
        app.on_push_event(PushEvent::ButtonPressed(Button::Play), &mut out).unwrap();
        assert!(!app.seq.is_playing() && out.0.is_empty());

        app.on_realtime(MIDI_START, 0, &mut out).unwrap();
        for i in 0..24u64 {
            app.on_realtime(MIDI_CLOCK, i * 20_000, &mut out).unwrap();
            run(&mut app, &mut out, i * 20_000, i * 20_000 + 19_500);
        }
        assert_eq!(out.0[0], vec![0x92, 36, 100], "track 3 plays on channel 3");
        assert!(out.0.iter().all(|m| m[0] != MIDI_CLOCK), "a slave does not send clock");
        app.on_realtime(MIDI_STOP, 500_000, &mut out).unwrap();
        assert!(!app.seq.is_playing());
    }

    #[test]
    fn modifiers_mute_and_delete_lanes() {
        let mut app = App::new();
        let mut out = Capture::default();
        press(&mut app, &mut out, 0, 7, 100);
        app.on_push_event(PushEvent::ButtonPressed(Button::Mute), &mut out).unwrap();
        press(&mut app, &mut out, 0, 0, 100);
        app.on_push_event(PushEvent::ButtonReleased(Button::Mute), &mut out).unwrap();
        assert!(app.seq.tracks[0].is_lane_muted(0));
        app.on_push_event(PushEvent::ButtonPressed(Button::Delete), &mut out).unwrap();
        press(&mut app, &mut out, 0, 0, 100);
        assert_eq!(app.seq.tracks[0].step(0, 0), 0);
    }

    #[test]
    fn render_draws_and_then_only_sends_changes() {
        let mut app = App::new();
        let mut push = Push::new(Capture::default());
        assert!(app.take_dirty());
        app.render(&mut push).unwrap();
        let first = push.out().0.len();
        assert!(first > 64);
        app.render(&mut push).unwrap();
        assert_eq!(push.out().0.len(), first, "nothing changed, nothing sent");
        let mut out = Capture::default();
        press(&mut app, &mut out, 3, 7, 127);
        app.render(&mut push).unwrap();
        // One pad (the step), plus the lane pad now having steps... lane 0 is selected, so just the step.
        assert_eq!(&push.out().0[first..], &[vec![0x90, Pad::new(3, 7).note(), Rgb::BLUE.value()]]);
    }
}
