//! The neopush application: maps Push events onto the sequencer and renders
//! the sequencer state back onto pads, button LEDs and the display.
//!
//! Platform independent: the platform's main loop feeds events and time in
//! and provides the MIDI outputs. See `docs/DESIGN.md` for the UI concept.

use crate::clock::{Clock, ClockSource, Transport, MIDI_CLOCK, MIDI_START, MIDI_STOP, TICKS_PER_MIDI_CLOCK};
use crate::fmt_buf;
use crate::hal::{MidiOut, Storage};
use crate::push::{BiColor, BiLed, Button, Display, Encoder, MonoLed, Pad, Push, PushEvent, Rgb};
use crate::scale::{Pitch, Scale, ScaleKind, NOTE_NAMES};
use crate::midi::MidiMessage;
use crate::seq::project;
use crate::seq::generate::{GenPattern, Role, MAX_MOTIF, MAX_RANGE, MAX_SEQUENCE};
use crate::seq::Quantize;
use crate::seq::{
    DrumPattern, MelodicPattern, NoteEvent, Output, Pattern, PatternData, Resolution, Sequencer, Step, Track,
    TrackKind, LANES, MAX_STEPS, MAX_SWING, PATTERNS, TRACKS,
};

/// First of the eight CCs (one per track) that mute tracks from outside.
pub const CC_TRACK_MUTE: u8 = 20;
/// Swing from outside: 0-127 covers no swing to the maximum.
pub const CC_SWING: u8 = 28;
/// Transpose of all melodic tracks in scale notes: 64 = none, 65 = one up,
/// 63 = one down, up to two octaves of a seven note scale either way.
pub const CC_TRANSPOSE: u8 = 29;
/// First of the eight CCs (one per track) for density: 127 = every step
/// plays as programmed, 0 = none, in between steps are thinned out at random.
pub const CC_TRACK_DENSITY: u8 = 30;
/// Largest transpose in scale notes.
const MAX_TRANSPOSE: i32 = 14;
/// Bank Select MSB: selects the project slot (0-63), loaded at the next bar line.
pub const CC_BANK_SELECT: u8 = 0;

/// Steps shown at once on a drum track (upper four pad rows).
pub const DRUM_STEPS_PER_PAGE: usize = 32;
/// Steps shown at once on a melodic track (one per pad column).
pub const MELODIC_STEPS_PER_PAGE: usize = 8;
/// Page pads on a drum track.
const DRUM_PAGE_PADS: usize = MAX_STEPS / DRUM_STEPS_PER_PAGE;
/// Steps that can be held for editing at the same time.
const MAX_HELD: usize = 8;

/// The resolution printed next to a scene button. `Button::Scene(0)` (CC 43)
/// is labelled 1/32t and `Scene(7)` (CC 36) 1/4 - verified on hardware.
fn scene_resolution(scene: usize) -> Resolution {
    Resolution::ALL[7 - scene.min(7)]
}

/// Raw encoder ticks per value step for the eleven encoders. The big
/// encoders are very fine and get a reduction; tempo and swing are detented.
const fn encoder_reduction(encoder: Encoder) -> i16 {
    match encoder {
        Encoder::Tempo | Encoder::Swing => 1,
        _ => 4,
    }
}

// Coarse value tables: without Shift an encoder steps through these commonly
// used values, with Shift through every single value.
const COARSE_PATTERN_LENGTH: &[i32] = &[1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64];
const COARSE_VELOCITY: &[i32] = &[1, 16, 32, 48, 64, 80, 96, 112, 127];
const COARSE_NOTE_LENGTH: &[i32] = &[1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 255];
const COARSE_NUDGE: &[i32] = &[-11, -9, -6, -3, 0, 3, 6, 9, 11];
const COARSE_PROBABILITY: &[i32] = &[0, 10, 25, 33, 50, 66, 75, 90, 100];
const COARSE_RANGE: &[i32] = &[1, 2, 3, 5, 8, 12, 15, 24];

/// Colour of generated notes and generative patterns.
pub const GENERATOR_COLOR: Rgb = Rgb::MAGENTA;

/// Moves `value` by `steps`: one at a time when `fine`, otherwise from one
/// entry of the (ascending) `table` to the next.
fn adjust(fine: bool, value: i32, steps: i32, table: &[i32]) -> i32 {
    if fine || table.is_empty() {
        return value + steps;
    }
    let mut value = value;
    for _ in 0..steps.abs() {
        let next = if steps > 0 {
            table.iter().copied().find(|&v| v > value)
        } else {
            table.iter().rev().copied().find(|&v| v < value)
        };
        match next {
            Some(v) => value = v,
            None => break,
        }
    }
    value
}

/// Names of [`Rgb::HUES`], for the setup screen.
const HUE_NAMES: [&str; 14] = [
    "Red", "Amber", "Yellow", "Lime", "Green", "Spring", "Teal", "Cyan", "Sky", "Ocean", "Blue", "Orchid",
    "Magenta", "Pink",
];
/// Default colour of notes: index of yellow in [`Rgb::HUES`]. The blue of the
/// original Push workflow is by far the weakest LED colour of a Push 1.
const DEFAULT_NOTE_HUE: u8 = 2;

/// How strongly the empty steps of the grid are lit (device setting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grid {
    /// Empty steps dark, beat markers faint: notes stand out most.
    Dark,
    /// Every empty step faint, no beat markers.
    Even,
    /// Empty steps faint, beat markers half bright.
    Bright,
}

impl Grid {
    const ALL: [Grid; 3] = [Grid::Dark, Grid::Even, Grid::Bright];

    const fn name(self) -> &'static str {
        match self {
            Grid::Dark => "Dark",
            Grid::Even => "Even",
            Grid::Bright => "Bright",
        }
    }

    /// Colour of an empty step; `beat` marks every fourth one.
    const fn color(self, beat: bool) -> Rgb {
        match (self, beat) {
            (Grid::Dark, false) => Rgb::OFF,
            (Grid::Bright, true) => Rgb::GREY,
            _ => Rgb::DARK_GREY,
        }
    }
}

/// Colour identifying a track type.
pub const fn kind_color(kind: TrackKind) -> Rgb {
    match kind {
        TrackKind::Drum => Rgb::AMBER,
        TrackKind::Melodic => Rgb::CYAN,
    }
}

/// What the pad grid shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// Step editing of the selected track.
    Note,
    /// Patterns and scenes.
    Session,
    /// Project slots.
    Project,
    /// Device and project setup.
    Setup,
}

/// The display layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    /// Normal: encoder parameters of the selected track, status, track names.
    Track,
    StepEdit,
    /// The generator parameters of a generative pattern.
    Generator,
    Scale,
    Session,
    Project,
    Setup,
}

/// Pages of the setup screen (Left / Right, or In / Out).
const SETUP_PAGES: u8 = 2;
/// Pages of the generator screen (In / Out: Left / Right page the steps there).
const GEN_PAGES: u8 = 3;
const COARSE_PHRASE: &[i32] = &[2, 4, 8, 16, 32];
const COARSE_GEN_LENGTH: &[i32] = &[1, 2, 3, 4, 6, 8, 12, 16, 24, 32];

/// Storage slot holding the device settings (not a project).
pub const SETTINGS_SLOT: u8 = 255;
const SETTINGS_MAGIC: &[u8; 4] = b"NPS1";

/// Storage work the app asks the platform to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    SaveProject(u8),
    LoadProject(u8),
    /// Call [`App::save_settings`].
    SaveSettings,
}

/// What a pad does, depending on the type of the selected track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PadRole {
    /// Drum: step `0..32` within the visible page (top-left pad is step 0).
    DrumStep(usize),
    /// Drum: sound `0..16` (bottom-left 4x4, bottom-left pad is sound 0).
    Lane(usize),
    /// Drum: page selector (top row of the bottom-right 4x4).
    Page(usize),
    /// Melodic: column = step within the page, row = pitch above the view base.
    Cell { column: usize, row: usize },
    Unused,
}

fn pad_role(kind: TrackKind, pad: Pad) -> PadRole {
    let (x, y) = (pad.x as usize, pad.y as usize);
    match kind {
        TrackKind::Melodic => PadRole::Cell { column: x, row: y },
        TrackKind::Drum if y >= 4 => PadRole::DrumStep((7 - y) * 8 + x),
        TrackKind::Drum if x < 4 => PadRole::Lane(y * 4 + x),
        TrackKind::Drum if y == 3 && x - 4 < DRUM_PAGE_PADS => PadRole::Page(x - 4),
        TrackKind::Drum => PadRole::Unused,
    }
}

fn steps_per_page(kind: TrackKind) -> usize {
    match kind {
        TrackKind::Drum => DRUM_STEPS_PER_PAGE,
        TrackKind::Melodic => MELODIC_STEPS_PER_PAGE,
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

/// A step pad that is currently held down.
#[derive(Debug, Clone, Copy)]
struct Held {
    pad: Pad,
    step: u16,
    /// Drum: the sound. Melodic: unused.
    lane: u8,
    /// Melodic: the pitch of the pad.
    pitch: Pitch,
    /// The note was already there when the pad went down (a tap removes it).
    existed: bool,
    /// An encoder was turned while held (so releasing must not remove it).
    edited: bool,
    /// A note was auditioned on press and needs its note off on release.
    audition: Option<u8>,
}

pub struct App {
    pub seq: Sequencer,
    pub clock: Clock,
    track: usize,
    lane: [u8; TRACKS],
    page: [u8; TRACKS],
    /// Melodic: scale position of the bottom pad row.
    base: [i16; TRACKS],
    held: [Option<Held>; MAX_HELD],
    shift: bool,
    mute_held: bool,
    delete_held: bool,
    accent: bool,
    scale_view: bool,
    view: View,
    /// The project slot the current project was loaded from / saved to.
    project: u8,
    /// Project to load at the next bar line.
    pending_load: Option<u8>,
    /// Scene to switch to right after a pending project load.
    pending_scene: Option<u8>,
    save_request: Option<u8>,
    /// The project has edits that are not saved.
    modified: bool,
    /// Slot whose load waits for a confirming second tap.
    confirm_load: Option<u8>,
    /// Device settings changed and need saving.
    settings_changed: bool,
    /// Undo: the pattern (`undo_key` = track, pattern number) as it was
    /// before the last gesture that changed it.
    undo_pattern: Pattern,
    undo_key: Option<(u8, u8)>,
    /// A pattern as it was when the current gesture began; becomes the undo
    /// state once the gesture has changed that pattern.
    before_pattern: Pattern,
    before_key: Option<(u8, u8)>,
    /// Page of the generator screen: 0 = notes, 1 = shape.
    gen_page: u8,
    /// Page of the setup screen: 0 = settings, 1 = track types.
    setup_page: u8,
    /// Colour of notes on the step pads: index into [`Rgb::HUES`].
    note_hue: u8,
    /// Brightness of the empty steps.
    grid: Grid,
    /// Notes on the step pads are dimmer the softer they are. Off: every
    /// note at full brightness.
    show_velocity: bool,
    /// Bit per project slot that contains a saved project.
    project_slots: u64,
    /// One-off text for the status line (errors, confirmations).
    message: Option<&'static str>,
    /// From the platform: what it runs on, for the setup screen's title.
    platform: &'static str,
    /// From the platform: a standing problem with the storage, shown on
    /// the project screen for as long as it lasts.
    storage_problem: Option<&'static str>,
    duplicate_held: bool,
    /// Per encoder: is a finger on it, and raw ticks not yet turned into a step.
    encoder_touched: [bool; 11],
    encoder_acc: [i16; 11],
    /// MIDI channel (`0..16`) on which Program Change and control CCs are accepted.
    pub control_channel: u8,
    /// Last received Bank Select value (selects the project).
    pub bank: u8,
    dirty: bool,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub const fn new() -> Self {
        let seq = Sequencer::new();
        // Bottom row starts at the root in octave 4 (C3 = MIDI 48 for a C root).
        let base = 4 * seq.scale.len() as i16;
        Self {
            seq,
            clock: Clock::new(),
            track: 0,
            lane: [0; TRACKS],
            page: [0; TRACKS],
            base: [base; TRACKS],
            held: [None; MAX_HELD],
            shift: false,
            mute_held: false,
            delete_held: false,
            accent: false,
            scale_view: false,
            view: View::Note,
            project: 0,
            pending_load: None,
            pending_scene: None,
            save_request: None,
            modified: false,
            confirm_load: None,
            settings_changed: false,
            platform: "",
            storage_problem: None,
            undo_pattern: Pattern::new(TrackKind::Drum),
            undo_key: None,
            before_pattern: Pattern::new(TrackKind::Drum),
            before_key: None,
            gen_page: 0,
            setup_page: 0,
            note_hue: DEFAULT_NOTE_HUE,
            grid: Grid::Dark,
            show_velocity: true,
            project_slots: 0,
            message: None,
            duplicate_held: false,
            encoder_touched: [false; 11],
            encoder_acc: [0; 11],
            control_channel: 15,
            bank: 0,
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

    fn kind(&self) -> TrackKind {
        self.seq.tracks[self.track].kind()
    }

    fn any_held(&self) -> bool {
        self.held.iter().any(|h| h.is_some())
    }

    fn select_track<S: MidiOut>(&mut self, track: usize, out: &mut S) -> Result<(), S::Error> {
        if track != self.track {
            self.release_all_held(out)?;
            self.track = track;
        }
        Ok(())
    }

    /// Drops all held steps without applying tap-to-remove.
    fn release_all_held<S: MidiOut>(&mut self, out: &mut S) -> Result<(), S::Error> {
        let output = self.seq.tracks[self.track].output;
        for held in self.held.iter_mut().filter_map(|h| h.take()) {
            if let Some(note) = held.audition {
                send_note(out, output, note, 0)?;
            }
        }
        Ok(())
    }

    fn max_page(&self) -> usize {
        let track = &self.seq.tracks[self.track];
        (track.pat().length as usize - 1) / steps_per_page(track.kind())
    }

    /// Handles a control event from the Push. `out` is the instrument output.
    pub fn on_push_event<S: MidiOut>(&mut self, event: PushEvent, out: &mut S) -> Result<(), S::Error> {
        // Undo works per gesture: a press, or one touch of an encoder with
        // all its turning. Remember the pattern the gesture is about ...
        let begins_gesture = match event {
            PushEvent::ButtonPressed(button) => button != Button::Undo,
            PushEvent::PadPressed { .. } | PushEvent::EncoderTouched { touched: true, .. } => true,
            _ => false,
        };
        if begins_gesture {
            let (track, pattern) = match event {
                // Session view: a pad is a pattern (Delete, Duplicate act on it).
                PushEvent::PadPressed { pad, .. } if self.view == View::Session => (pad.x as usize, 7 - pad.y as usize),
                _ => (self.track, self.seq.tracks[self.track].active()),
            };
            self.before_pattern.clone_from(&self.seq.tracks[track].patterns[pattern]);
            self.before_key = Some((track as u8, pattern as u8));
        }
        let result = self.handle_push_event(event, out);
        // ... and keep it as the undo state once the gesture has changed it.
        // (Pressure and strip data come in floods and never edit anything.)
        let edits = !matches!(
            event,
            PushEvent::PadPressure { .. } | PushEvent::ChannelPressure { .. } | PushEvent::TouchStrip { .. }
        );
        if let Some((track, pattern)) = self.before_key.filter(|_| edits) {
            if self.seq.tracks[track as usize].patterns[pattern as usize] != self.before_pattern {
                core::mem::swap(&mut self.undo_pattern, &mut self.before_pattern);
                self.undo_key = self.before_key.take();
            }
        }
        result
    }

    /// Undo button: puts the pattern back as it was before the last gesture
    /// that changed it. Pressing again brings the change back (redo).
    fn undo<S: MidiOut>(&mut self, out: &mut S) -> Result<(), S::Error> {
        let Some((track, pattern)) = self.undo_key else {
            self.message = Some("Nothing to undo");
            return Ok(());
        };
        self.release_all_held(out)?;
        core::mem::swap(&mut self.seq.tracks[track as usize].patterns[pattern as usize], &mut self.undo_pattern);
        self.seq.refresh_generated();
        self.before_key = None;
        self.modified = true;
        self.clamp_pages();
        self.message = Some("Undone - press Undo again to redo");
        Ok(())
    }

    /// The undo state no longer fits the project (other project, other
    /// track type).
    fn forget_undo(&mut self) {
        self.undo_key = None;
        self.before_key = None;
    }

    fn handle_push_event<S: MidiOut>(&mut self, event: PushEvent, out: &mut S) -> Result<(), S::Error> {
        self.dirty = true;
        // A pending load confirmation only survives until the next press.
        let mut confirm = None;
        if matches!(event, PushEvent::ButtonPressed(_) | PushEvent::PadPressed { .. }) {
            self.message = None;
            confirm = self.confirm_load.take();
        }
        match event {
            PushEvent::ButtonPressed(button) => match button {
                Button::Play => self.toggle_play(out)?,
                Button::Shift => self.shift = true,
                Button::Mute => self.mute_held = true,
                Button::Delete => self.delete_held = true,
                Button::Accent => self.accent = !self.accent,
                Button::Undo => self.undo(out)?,
                Button::Automation if self.view == View::Note => self.start_generator(),
                Button::FixedLength if self.view == View::Note => self.freeze_generator(),
                Button::New if self.view == View::Note => {
                    if let PatternData::Generative(g) = &mut self.seq.tracks[self.track].pat_mut().data {
                        g.reseed();
                        self.modified = true;
                    }
                }
                Button::Scales => self.scale_view = !self.scale_view,
                Button::Duplicate => self.duplicate_held = true,
                Button::Session => {
                    self.release_all_held(out)?;
                    self.view = if self.view == View::Session { View::Note } else { View::Session };
                }
                Button::Browse => {
                    self.release_all_held(out)?;
                    self.view = if self.view == View::Project { View::Note } else { View::Project };
                }
                Button::Device => {
                    self.release_all_held(out)?;
                    self.view = if self.view == View::Setup { View::Note } else { View::Setup };
                    self.setup_page = 0;
                }
                Button::Scene(i) if self.view == View::Session => self.seq.cue_scene(i as usize),
                Button::Scene(_) if self.view != View::Note => {}
                Button::Scene(i) => {
                    self.release_all_held(out)?;
                    self.seq.tracks[self.track].pat_mut().resolution = scene_resolution(i as usize);
                    self.modified = true;
                }
                // Menus with more than one page: In / Out turn the pages, and
                // so do the arrows where they have no other job.
                Button::Left | Button::In if self.view == View::Setup => self.setup_page = self.setup_page.saturating_sub(1),
                Button::Right | Button::Out if self.view == View::Setup => {
                    self.setup_page = (self.setup_page + 1).min(SETUP_PAGES - 1)
                }
                Button::In if self.screen() == Screen::Generator => self.gen_page = self.gen_page.saturating_sub(1),
                Button::Out if self.screen() == Screen::Generator => self.gen_page = (self.gen_page + 1).min(GEN_PAGES - 1),
                Button::Left => {
                    self.release_all_held(out)?;
                    self.page[self.track] = self.page[self.track].saturating_sub(1);
                }
                Button::Right => {
                    self.release_all_held(out)?;
                    self.page[self.track] = (self.page[self.track] as usize + 1).min(self.max_page()) as u8;
                }
                Button::Up => self.scroll_pitch(1, out)?,
                Button::Down => self.scroll_pitch(-1, out)?,
                Button::OctaveUp => self.scroll_octave(1, out)?,
                Button::OctaveDown => self.scroll_octave(-1, out)?,
                Button::Lower(_) | Button::Upper(_) if self.view == View::Project => {}
                Button::Lower(i) if self.view == View::Setup && self.setup_page == 1 => self.toggle_track_kind(i as usize),
                Button::Lower(_) if self.view == View::Setup => {}
                Button::Upper(_) if self.view == View::Setup => {}
                Button::Lower(i) => self.select_track(i as usize, out)?,
                Button::Upper(i) => {
                    let track = &mut self.seq.tracks[i as usize];
                    track.muted = !track.muted;
                    self.modified = true;
                }
                _ => self.dirty = false,
            },
            PushEvent::ButtonReleased(button) => match button {
                Button::Shift => self.shift = false,
                Button::Mute => self.mute_held = false,
                Button::Delete => self.delete_held = false,
                Button::Duplicate => self.duplicate_held = false,
                _ => self.dirty = false,
            },
            PushEvent::PadPressed { pad, .. } if self.view == View::Session => self.session_pad(pad),
            PushEvent::PadPressed { pad, .. } if self.view == View::Project => self.project_pad(pad, confirm),
            PushEvent::PadPressed { .. } if self.view == View::Setup => self.dirty = false,
            PushEvent::PadReleased { .. } if self.view != View::Note => self.dirty = false,
            PushEvent::PadPressed { pad, velocity } => self.pad_pressed(pad, velocity, out)?,
            PushEvent::PadReleased { pad } => self.pad_released(pad, out)?,
            PushEvent::EncoderTouched { encoder, touched } => {
                self.encoder_touched[encoder.index()] = touched;
                self.encoder_acc[encoder.index()] = 0;
                self.dirty = false;
            }
            PushEvent::EncoderTurned { encoder, delta } => {
                // Encoders only count while touched: this rejects the spurious
                // ticks an untouched encoder can produce. The remainder of the
                // reduction is kept for the next event.
                let i = encoder.index();
                let reduction = encoder_reduction(encoder);
                let acc = if self.encoder_touched[i] { self.encoder_acc[i] + delta as i16 } else { 0 };
                self.encoder_acc[i] = acc % reduction;
                match acc / reduction {
                    0 => self.dirty = false,
                    steps => self.encoder_turned(encoder, steps as i32),
                }
            }
            _ => self.dirty = false,
        }
        if self.dirty {
            self.seq.refresh_generated();
        }
        self.clamp_pages();
        Ok(())
    }

    /// Keeps every track's page inside its (possibly changed) active pattern.
    fn clamp_pages(&mut self) {
        for (t, track) in self.seq.tracks.iter().enumerate() {
            let max = (track.pat().length as usize - 1) / steps_per_page(track.kind());
            self.page[t] = (self.page[t] as usize).min(max) as u8;
        }
    }

    /// Session view: column = track, row = pattern (pattern 1 at the top).
    fn session_pad(&mut self, pad: Pad) {
        let (t, pattern) = (pad.x as usize, 7 - pad.y as usize);
        let track = &mut self.seq.tracks[t];
        if self.delete_held {
            track.patterns[pattern] = Pattern::new(track.kind());
            self.modified = true;
        } else if self.duplicate_held {
            track.patterns[pattern] = track.pat().clone();
            self.modified = true;
        } else {
            self.seq.cue(t, pattern);
        }
    }

    /// Project view: 64 slots, slot 1 top left. Tap loads, Shift + tap saves.
    fn project_pad(&mut self, pad: Pad, confirmed: Option<u8>) {
        let slot = (7 - pad.y) * 8 + pad.x;
        if self.shift {
            self.save_request = Some(slot);
        } else if self.modified && confirmed != Some(slot) {
            // Loading would throw the unsaved edits away: ask for a second tap.
            self.confirm_load = Some(slot);
            self.message = Some("UNSAVED EDITS!  Tap the same pad again to load anyway");
        } else {
            self.pending_load = Some(slot);
            self.pending_scene = None;
        }
    }

    /// Setup screen: the lower buttons switch a track between drum and melodic.
    fn toggle_track_kind(&mut self, track: usize) {
        let track = &mut self.seq.tracks[track];
        let kind = match track.kind() {
            TrackKind::Drum => TrackKind::Melodic,
            TrackKind::Melodic => TrackKind::Drum,
        };
        if track.set_kind(kind) {
            self.forget_undo();
            self.modified = true;
            self.lane = [0; TRACKS];
        } else {
            self.message = Some("Track has notes - clear its patterns first (Session, Delete+pad)");
        }
    }

    fn edit_setup(&mut self, encoder: u8, delta: i32) {
        if self.setup_page != 0 {
            return; // the track type page has no encoders
        }
        match encoder {
            0 => self.control_channel = (self.control_channel as i32 + delta).clamp(0, 15) as u8,
            1 => {
                let index = (self.seq.quantize.index() as i32 + delta).clamp(0, Quantize::ALL.len() as i32 - 1);
                self.seq.quantize = Quantize::ALL[index as usize];
            }
            3 => self.note_hue = (self.note_hue as i32 + delta).clamp(0, Rgb::HUES.len() as i32 - 1) as u8,
            4 => {
                let index = Grid::ALL.iter().position(|&g| g == self.grid).unwrap_or(0) as i32 + delta;
                self.grid = Grid::ALL[index.clamp(0, Grid::ALL.len() as i32 - 1) as usize];
            }
            5 => self.show_velocity = delta < 0,
            2 => {
                let playing = self.seq.is_playing();
                self.clock.set_source(if delta > 0 { ClockSource::External } else { ClockSource::Internal });
                if playing && !self.clock.is_running() {
                    // Source changed while playing: the transport stops.
                    self.seq.stop(|_| {});
                }
                return; // the clock source is not stored
            }
            _ => return,
        }
        self.settings_changed = true;
    }

    /// The generator of the selected track's active pattern, if it has one.
    fn generator(&self) -> Option<&GenPattern> {
        match &self.seq.tracks[self.track].pat().data {
            PatternData::Generative(g) => Some(g),
            _ => None,
        }
    }

    /// Automation button: hand an empty melodic pattern over to the generator.
    fn start_generator(&mut self) {
        let t = self.track;
        let base = self.base[t].clamp(0, 255) as u8;
        // A different melody for every track, pattern and project state.
        let seed = 0x6E65_6F70 ^ ((t as u32) << 8) ^ self.seq.tracks[t].active() as u32 ^ self.seq.ticks().rotate_left(12);
        let pattern = self.seq.tracks[t].pat_mut();
        match &pattern.data {
            PatternData::Drum(_) => self.message = Some("The generator works on melodic tracks"),
            PatternData::Generative(_) => self.message = Some("Generator is on.  Fixed Length = freeze into notes"),
            PatternData::Melodic(p) if !p.is_empty() => {
                self.message = Some("Pattern has notes - pick an empty pattern for the generator");
            }
            PatternData::Melodic(_) => {
                pattern.data = PatternData::Generative(GenPattern::new(base, seed));
                self.modified = true;
            }
        }
    }

    /// Fixed Length button: turn the generated melody into editable notes.
    fn freeze_generator(&mut self) {
        let pattern = self.seq.tracks[self.track].pat_mut();
        if let PatternData::Generative(g) = &pattern.data {
            pattern.data = PatternData::Melodic(g.freeze());
            self.message = Some("Frozen: the melody is now ordinary notes");
            self.modified = true;
        }
    }

    fn edit_generator(&mut self, encoder: u8, delta: i32) {
        let fine = self.shift;
        let pattern = self.seq.tracks[self.track].pat_mut();
        let length = pattern.length as i32;
        let PatternData::Generative(g) = &mut pattern.data else { return };
        let percent = |value: u8| adjust(fine, value as i32, delta, COARSE_PROBABILITY).clamp(0, 100) as u8;
        if self.gen_page == 2 {
            match encoder {
                // Off, then 2..=MAX_MOTIF notes.
                0 => {
                    g.motif = match (g.motif.max(1) as i32 + delta).clamp(1, MAX_MOTIF as i32) as u8 {
                        1 => 0,
                        n => n,
                    }
                }
                1 => g.variation = percent(g.variation),
                2 => g.sequence = (g.sequence as i32 + delta).clamp(-(MAX_SEQUENCE as i32), MAX_SEQUENCE as i32) as i8,
                3 => g.chords = percent(g.chords),
                4 => g.chord_size = (g.chord_size as i32 + delta).clamp(2, 4) as u8,
                5 => {
                    let index = Role::ALL.iter().position(|&r| r == g.role).unwrap_or(0) as i32 + delta;
                    g.role = Role::ALL[index.clamp(0, Role::ALL.len() as i32 - 1) as usize];
                }
                6 => g.phrase = adjust(fine, g.phrase as i32, delta, COARSE_PHRASE).clamp(1, MAX_STEPS as i32) as u8,
                _ => {}
            }
            return;
        }
        if self.gen_page == 1 {
            match encoder {
                0 => g.velocity = adjust(fine, g.velocity as i32, delta, COARSE_VELOCITY).clamp(1, 127) as u8,
                1 => g.accent = percent(g.accent),
                2 => g.vel_var = percent(g.vel_var),
                3 => g.length = adjust(fine, g.length as i32, delta, COARSE_GEN_LENGTH).clamp(1, 64) as u8,
                4 => g.len_var = percent(g.len_var),
                5 => g.rests = percent(g.rests),
                6 => g.repeat = percent(g.repeat),
                _ => g.ratchet = percent(g.ratchet),
            }
            return;
        }
        match encoder {
            0 => {
                let new = adjust(fine, length, delta, COARSE_PATTERN_LENGTH);
                pattern.set_length(new);
            }
            1 => g.pulses = (g.pulses as i32 + delta).clamp(0, length) as u8,
            2 => g.rotate = (g.rotate as i32 + delta).rem_euclid(length) as u8,
            3 => g.range = adjust(fine, g.range as i32, delta, COARSE_RANGE).clamp(1, MAX_RANGE as i32) as u8,
            4 => g.contour = percent(g.contour),
            5 => g.harmony = percent(g.harmony),
            6 => g.evolve = percent(g.evolve),
            _ => g.chance = percent(g.chance),
        }
    }

    /// Stores the device settings (control channel, switch quantisation,
    /// pad colours).
    pub fn save_settings<St: Storage>(&mut self, storage: &mut St) {
        let grid = Grid::ALL.iter().position(|&g| g == self.grid).unwrap_or(0) as u8;
        let data = [self.control_channel, self.seq.quantize.index() as u8, self.note_hue, grid, self.show_velocity as u8];
        let result = storage
            .begin_write(SETTINGS_SLOT)
            .and_then(|()| storage.write(SETTINGS_MAGIC))
            .and_then(|()| storage.write(&data))
            .and_then(|()| storage.end_write());
        if result.is_err() {
            self.message = Some("SETTINGS NOT SAVED - storage error");
            self.dirty = true;
        }
    }

    /// Restores the device settings at start-up. Missing or damaged settings
    /// leave the defaults in place.
    pub fn load_settings<St: Storage>(&mut self, storage: &mut St) {
        // Older files end after the first two or four settings.
        let mut buf = [0u8; 9];
        let mut len = 0;
        if !matches!(storage.begin_read(SETTINGS_SLOT), Ok(true)) {
            return;
        }
        while len < buf.len() {
            match storage.read(&mut buf[len..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => len += n,
            }
        }
        if len >= 6 && &buf[..4] == SETTINGS_MAGIC && buf[4] < 16 && (buf[5] as usize) < Quantize::ALL.len() {
            self.control_channel = buf[4];
            self.seq.quantize = Quantize::ALL[buf[5] as usize];
            if len >= 8 && (buf[6] as usize) < Rgb::HUES.len() && (buf[7] as usize) < Grid::ALL.len() {
                self.note_hue = buf[6];
                self.grid = Grid::ALL[buf[7] as usize];
            }
            if len == 9 {
                self.show_velocity = buf[8] != 0;
            }
        }
        self.dirty = true;
    }

    /// True if the project has edits that were not saved.
    pub fn is_modified(&self) -> bool {
        self.modified
    }

    /// Tells the app which project slots hold a saved project (for display).
    pub fn set_project_slots(&mut self, slots: u64) {
        self.project_slots = slots;
        self.dirty = true;
    }

    /// The current project slot.
    pub fn project(&self) -> u8 {
        self.project
    }

    /// The project that will be loaded at the next bar line, if any. A
    /// platform with slow storage can fetch it ahead of the
    /// [`Request::LoadProject`] so the switch itself takes no time.
    pub fn pending_load(&self) -> Option<u8> {
        self.pending_load
    }

    /// Shows a one-off text on the status line, like the app's own
    /// confirmations and errors. For things only the platform knows
    /// ("update failed", "card removed"); it stays until the next press.
    pub fn notify(&mut self, text: &'static str) {
        self.message = Some(text);
        self.dirty = true;
    }

    /// Names what the app runs on (board, firmware version). Shown in the
    /// title of the setup screen, where one looks for such things.
    pub fn set_platform_info(&mut self, text: &'static str) {
        self.platform = text;
        self.dirty = true;
    }

    /// Reports a standing storage problem ("no card"), or `None` when it is
    /// over. The project screen shows it instead of its usage hint.
    pub fn set_storage_problem(&mut self, problem: Option<&'static str>) {
        self.storage_problem = problem;
        self.dirty = true;
    }

    /// For platforms that write in the background: a save that
    /// [`App::save_project`] reported as done did not reach the storage
    /// after all. Shows `text` and marks the project as unsaved again.
    pub fn storage_failed(&mut self, text: &'static str) {
        self.message = Some(text);
        self.modified = true;
        self.dirty = true;
    }

    /// A project load waits for the bar line while playing.
    fn load_due(&self) -> bool {
        self.pending_load.is_some() && (!self.seq.is_playing() || self.seq.ticks().is_multiple_of(self.seq.quantize.ticks()))
    }

    /// Storage work the platform must do now. Call after `poll` until it
    /// returns `None`, answering with [`App::save_project`] / [`App::load_project`]
    /// and polling again after a load.
    pub fn take_request(&mut self) -> Option<Request> {
        if let Some(slot) = self.save_request.take() {
            Some(Request::SaveProject(slot))
        } else if self.settings_changed && self.view != View::Setup {
            // Settings are written once, when the setup screen is left.
            self.settings_changed = false;
            Some(Request::SaveSettings)
        } else if self.load_due() {
            self.pending_load.take().map(Request::LoadProject)
        } else {
            None
        }
    }

    /// Saves the current project into `slot`, which becomes the current slot.
    pub fn save_project<St: Storage>(&mut self, slot: u8, storage: &mut St) {
        match project::save(&self.seq, self.clock.bpm_tenths(), slot, storage) {
            Ok(()) => {
                self.project = slot;
                self.modified = false;
                self.project_slots |= 1 << (slot & 63);
                self.message = Some("Project saved");
            }
            Err(_) => self.message = Some("SAVE FAILED - project not stored"),
        }
        self.dirty = true;
    }

    /// Replaces the current project with the one in `slot` (an empty slot
    /// gives an empty project). Playback continues; sounding notes are released.
    pub fn load_project<S: MidiOut, St: Storage>(&mut self, slot: u8, storage: &mut St, out: &mut S) -> Result<(), S::Error> {
        self.release_all_held(out)?;
        self.forget_undo();
        let mut result = Ok(());
        self.seq.release_notes(|e: NoteEvent| {
            if result.is_ok() {
                result = send_note(out, e.output, e.note, 0);
            }
        });
        result?;
        match project::load(&mut self.seq, slot, storage) {
            Ok(Some(bpm)) => {
                if self.clock.source() == ClockSource::Internal {
                    self.clock.set_bpm_tenths(bpm);
                }
                self.project = slot;
            }
            Ok(None) => {
                self.seq.clear();
                self.project = slot;
                self.message = Some("Empty slot - new project");
            }
            Err(_) => self.message = Some("LOAD FAILED - project is empty"),
        }
        self.modified = false;
        if let Some(scene) = self.pending_scene.take() {
            self.seq.cue_scene(scene as usize);
        }
        self.seq.refresh_generated();
        // The new project may have other track types and lengths.
        self.lane = [0; TRACKS];
        self.page = [0; TRACKS];
        let max = (self.seq.scale.max_position() - 7).max(0) as i16;
        self.base = [(4 * self.seq.scale.len() as i16).min(max); TRACKS];
        self.dirty = true;
        Ok(())
    }

    /// Handles MIDI from the outside world: clock, transport, Song Position
    /// and, on the control channel, Program Change (scene) and control CCs.
    pub fn on_midi_in<S: MidiOut>(&mut self, msg: &MidiMessage<'_>, now_us: u64, out: &mut S) -> Result<(), S::Error> {
        let control = self.control_channel;
        match *msg {
            MidiMessage::Realtime(byte) => return self.on_realtime(byte, now_us, out),
            MidiMessage::SongPosition(position) if self.clock.source() == ClockSource::External => {
                self.seq.locate(position as u32);
            }
            MidiMessage::ProgramChange { channel, program } if channel == control && (program as usize) < PATTERNS => {
                if self.pending_load.is_some() {
                    // Bank Select + Program Change: the scene applies to the new project.
                    self.pending_scene = Some(program);
                } else {
                    self.seq.cue_scene(program as usize);
                }
            }
            MidiMessage::ControlChange { channel, controller, value } if channel == control => match controller {
                CC_BANK_SELECT => {
                    self.bank = value;
                    if value < 64 && value != self.project {
                        self.pending_load = Some(value);
                        self.pending_scene = None;
                    }
                }
                c if (CC_TRACK_MUTE..CC_TRACK_MUTE + TRACKS as u8).contains(&c) => {
                    self.seq.tracks[(c - CC_TRACK_MUTE) as usize].muted = value >= 64;
                }
                // Performance controls for snapshots and fades. A fade sends a
                // stream of values: nothing here redraws or marks the project
                // as edited unless something visible changed.
                CC_SWING => {
                    let swing = ((value as u32 * MAX_SWING as u32 + 63) / 127) as u8;
                    if swing == self.seq.swing {
                        return Ok(());
                    }
                    self.seq.swing = swing;
                }
                CC_TRANSPOSE => {
                    let transpose = (value as i32 - 64).clamp(-MAX_TRANSPOSE, MAX_TRANSPOSE) as i8;
                    if transpose == self.seq.transpose {
                        return Ok(());
                    }
                    self.seq.transpose = transpose;
                }
                c if (CC_TRACK_DENSITY..CC_TRACK_DENSITY + TRACKS as u8).contains(&c) => {
                    self.seq.tracks[(c - CC_TRACK_DENSITY) as usize].density = ((value as u32 * 100 + 63) / 127) as u8;
                    return Ok(()); // not shown anywhere
                }
                _ => return Ok(()),
            },
            _ => return Ok(()),
        }
        self.clamp_pages();
        self.dirty = true;
        Ok(())
    }

    fn scroll_octave<S: MidiOut>(&mut self, direction: i16, out: &mut S) -> Result<(), S::Error> {
        let amount = if self.shift { 1 } else { self.seq.scale.len() as i16 };
        self.scroll_pitch(direction * amount, out)
    }

    fn scroll_pitch<S: MidiOut>(&mut self, amount: i16, out: &mut S) -> Result<(), S::Error> {
        if self.kind() == TrackKind::Melodic {
            self.release_all_held(out)?;
            let max = (self.seq.scale.max_position() - 7).max(0) as i16;
            let base = &mut self.base[self.track];
            *base = (*base + amount).clamp(0, max);
            let base = *base;
            // On a generative pattern the buttons move the melody itself.
            if let PatternData::Generative(g) = &mut self.seq.tracks[self.track].pat_mut().data {
                g.base = base as u8;
                self.modified = true;
            }
        }
        Ok(())
    }

    /// Remembers a held step pad. Returns false if too many are held already.
    fn hold(&mut self, held: Held) -> bool {
        match self.held.iter_mut().find(|h| h.is_none()) {
            Some(slot) => {
                *slot = Some(held);
                true
            }
            None => false,
        }
    }

    fn pad_pressed<S: MidiOut>(&mut self, pad: Pad, velocity: u8, out: &mut S) -> Result<(), S::Error> {
        let t = self.track;
        let velocity = if self.accent { 127 } else { velocity.max(1) };
        let page = self.page[t] as usize;
        let scale = self.seq.scale;
        let track = &mut self.seq.tracks[t];
        let length = track.pat().length as usize;
        let output = track.output;
        let mut held = Held { pad, step: 0, lane: 0, pitch: Pitch::NONE, existed: false, edited: false, audition: None };

        match (pad_role(track.kind(), pad), &mut track.pat_mut().data) {
            (PadRole::DrumStep(i), PatternData::Drum(pattern)) => {
                let step = page * DRUM_STEPS_PER_PAGE + i;
                if step >= length {
                    return Ok(());
                }
                let lane = self.lane[t] as usize;
                let slot = pattern.step_mut(lane, step);
                held.existed = !slot.is_empty();
                if !held.existed {
                    *slot = Step::new(velocity, DrumPattern::DEFAULT_LENGTH);
                }
                held.step = step as u16;
                held.lane = lane as u8;
                self.modified = true;
                if !self.hold(held) && held.existed {
                    // Too many pads held to track this one: act as a plain tap.
                    if let Some(params) = self.seq.tracks[t].pat_mut().step_params_mut(lane, step) {
                        *params = Step::EMPTY;
                    }
                }
            }
            (PadRole::Lane(lane), PatternData::Drum(pattern)) => {
                if self.delete_held {
                    pattern.clear_lane(lane);
                    self.modified = true;
                } else if self.mute_held {
                    pattern.toggle_lane_mute(lane);
                    self.modified = true;
                } else {
                    self.lane[t] = lane as u8;
                    // Audition the sound; the note off follows on release.
                    send_note(out, output, pattern.notes[lane], velocity)?;
                }
            }
            (PadRole::Page(p), _) => {
                if self.shift {
                    track.pat_mut().set_length(((p + 1) * DRUM_STEPS_PER_PAGE) as i32);
                    self.modified = true;
                }
                if p * DRUM_STEPS_PER_PAGE < track.pat().length as usize {
                    self.page[t] = p as u8;
                }
            }
            (PadRole::Cell { column, .. }, PatternData::Generative(g)) => {
                // Any pad in a column drops (or brings back) that step's note.
                let step = page * MELODIC_STEPS_PER_PAGE + column;
                if step < length && !g.step(step).step.is_empty() {
                    g.toggle_mute(step);
                    self.modified = true;
                }
            }
            (PadRole::Cell { column, row }, PatternData::Melodic(pattern)) => {
                let step = page * MELODIC_STEPS_PER_PAGE + column;
                let Some(pitch) = scale.pitch_at(self.base[t] as i32 + row as i32) else { return Ok(()) };
                if step >= length {
                    return Ok(());
                }
                let slot = pattern.step_mut(step);
                held.existed = slot.has(pitch);
                if !held.existed {
                    if !slot.add(pitch, velocity) {
                        return Ok(()); // step already holds four notes
                    }
                    held.audition = scale.midi(pitch);
                }
                held.step = step as u16;
                held.pitch = pitch;
                self.modified = true;
                if let Some(note) = held.audition {
                    send_note(out, output, note, velocity)?;
                }
                if !self.hold(held) {
                    if let Some(note) = held.audition {
                        send_note(out, output, note, 0)?;
                    }
                    if held.existed {
                        if let PatternData::Melodic(p) = &mut self.seq.tracks[t].pat_mut().data {
                            p.step_mut(step).remove(pitch);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn pad_released<S: MidiOut>(&mut self, pad: Pad, out: &mut S) -> Result<(), S::Error> {
        let track = &mut self.seq.tracks[self.track];
        let output = track.output;
        if let Some(slot) = self.held.iter_mut().find(|h| h.is_some_and(|h| h.pad == pad)) {
            let Some(held) = slot.take() else { return Ok(()) };
            if let Some(note) = held.audition {
                send_note(out, output, note, 0)?;
            }
            // A tap on an existing note removes it; a hold-and-edit keeps it.
            if held.existed && !held.edited {
                match &mut track.pat_mut().data {
                    PatternData::Drum(p) => *p.step_mut(held.lane as usize, held.step as usize) = Step::EMPTY,
                    PatternData::Melodic(p) => p.step_mut(held.step as usize).remove(held.pitch),
                    PatternData::Generative(_) => {}
                }
            }
        } else if let (PadRole::Lane(lane), PatternData::Drum(p)) = (pad_role(track.kind(), pad), &track.pat().data) {
            send_note(out, output, p.notes[lane], 0)?;
        }
        Ok(())
    }

    /// Applies `delta` value steps (already reduced) of an encoder.
    fn encoder_turned(&mut self, encoder: Encoder, delta: i32) {
        match encoder {
            Encoder::Tempo => {
                if self.clock.source() == ClockSource::Internal {
                    let step = if self.shift { 1 } else { 10 };
                    let bpm = self.clock.bpm_tenths() as i32 + delta * step;
                    self.clock.set_bpm_tenths(bpm.clamp(0, u16::MAX as i32) as u16);
                    self.modified = true;
                }
            }
            Encoder::Swing => {
                self.seq.swing = (self.seq.swing as i32 + delta).clamp(0, MAX_SWING as i32) as u8;
                self.modified = true;
            }
            // The eight encoders edit exactly what the display shows above them.
            Encoder::Track(i) => match self.screen() {
                Screen::Scale => {
                    self.edit_scale(i, delta);
                    self.modified = true;
                }
                Screen::StepEdit => {
                    self.edit_held_steps(i, delta);
                    self.modified = true;
                }
                Screen::Track => {
                    self.edit_track(i, delta);
                    self.modified = true;
                }
                Screen::Generator => {
                    self.edit_generator(i, delta);
                    self.modified = true;
                }
                Screen::Setup => self.edit_setup(i, delta),
                Screen::Session | Screen::Project => self.dirty = false,
            },
            Encoder::Master => self.dirty = false,
        }
    }

    fn edit_scale(&mut self, encoder: u8, delta: i32) {
        let old = self.seq.scale;
        let new = match encoder {
            0 => Scale::new((old.root as i32 + delta).rem_euclid(12) as u8, old.kind),
            1 => {
                let index = (old.kind.index() as i32 + delta).clamp(0, ScaleKind::ALL.len() as i32 - 1);
                Scale::new(old.root, ScaleKind::ALL[index as usize])
            }
            _ => return,
        };
        if new.len() != old.len() {
            // Keep every track's view in the same octave.
            let max = (new.max_position() - 7).max(0) as i16;
            for base in self.base.iter_mut() {
                *base = ((*base / old.len() as i16) * new.len() as i16).clamp(0, max);
            }
        }
        self.seq.scale = new;
    }

    fn edit_held_steps(&mut self, encoder: u8, delta: i32) {
        let fine = self.shift;
        let track = &mut self.seq.tracks[self.track];
        for held in self.held.iter_mut().flatten() {
            let Some(step) = track.pat_mut().step_params_mut(held.lane as usize, held.step as usize) else { continue };
            match encoder {
                0 => step.set_velocity(adjust(fine, step.velocity as i32, delta, COARSE_VELOCITY)),
                1 => step.set_length(adjust(fine, step.length as i32, delta, COARSE_NOTE_LENGTH)),
                2 => step.set_nudge(adjust(fine, step.nudge as i32, delta, COARSE_NUDGE)),
                3 => step.set_probability(adjust(fine, step.probability as i32, delta, COARSE_PROBABILITY)),
                _ => return,
            }
            held.edited = true;
        }
    }

    fn edit_track(&mut self, encoder: u8, delta: i32) {
        let track = &mut self.seq.tracks[self.track];
        match encoder {
            0 => {
                let length = adjust(self.shift, track.pat().length as i32, delta, COARSE_PATTERN_LENGTH);
                track.pat_mut().set_length(length);
            }
            1 => {
                let Output::Midi { channel } = track.output;
                track.output = Output::Midi { channel: (channel as i32 + delta).clamp(0, 15) as u8 };
            }
            3 => {
                if let PatternData::Drum(p) = &mut track.pat_mut().data {
                    let note = &mut p.notes[self.lane[self.track] as usize];
                    *note = (*note as i32 + delta).clamp(0, 127) as u8;
                }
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

    /// Stops playback (if master) and releases every note. For shutdown.
    pub fn panic_stop<S: MidiOut>(&mut self, out: &mut S) -> Result<(), S::Error> {
        self.release_all_held(out)?;
        let was_master_playing = self.seq.is_playing() && self.clock.source() == ClockSource::Internal;
        self.clock.stop();
        self.stop_notes(out)?;
        if was_master_playing {
            out.send(&[MIDI_STOP])?;
        }
        self.dirty = true;
        Ok(())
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
        // A due project load must happen before the bar line tick is played.
        while !self.load_due() && self.clock.poll(now_us) {
            if self.clock.source() == ClockSource::Internal && self.seq.ticks().is_multiple_of(TICKS_PER_MIDI_CLOCK) {
                out.send(&[MIDI_CLOCK])?;
            }
            let before = self.seq.position(self.track);
            let switching = self.seq.tracks.iter().any(|t| t.cued().is_some());
            let mut result = Ok(());
            let mut events = false;
            self.seq.tick(|e: NoteEvent| {
                events = true;
                if result.is_ok() {
                    result = send_note(out, e.output, e.note, e.velocity);
                }
            });
            result?;
            if events || switching || before != self.seq.position(self.track) {
                self.clamp_pages();
                self.dirty = true;
            }
        }
        Ok(())
    }

    fn is_held(&self, pad: Pad) -> bool {
        self.held.iter().flatten().any(|h| h.pad == pad)
    }

    /// Colour of a note on the step pads: the chosen hue, brighter = louder.
    fn note_color(&self, velocity: u8) -> Rgb {
        let hue = Rgb::HUES[self.note_hue as usize % Rgb::HUES.len()];
        if velocity >= 100 || !self.show_velocity {
            hue
        } else if velocity >= 50 {
            hue.dim()
        } else {
            hue.dimmer()
        }
    }

    /// Setup screen: the top pad row shows eight steps in the chosen colours
    /// (loud, medium and soft note, then the playhead on a note).
    fn setup_color(&self, pad: Pad) -> Rgb {
        if pad.y != 7 || self.setup_page != 0 {
            return Rgb::OFF;
        }
        match pad.x {
            1 => self.note_color(127),
            2 => self.note_color(64),
            3 => self.note_color(1),
            6 => Rgb::WHITE,
            x => self.grid.color(x.is_multiple_of(4)),
        }
    }

    fn pad_color(&self, pad: Pad, track: &Track, position: Option<usize>) -> Rgb {
        let t = self.track;
        let page = self.page[t] as usize;
        let length = track.pat().length as usize;
        let note_color = |velocity: u8| self.note_color(velocity);
        match (pad_role(track.kind(), pad), &track.pat().data) {
            (PadRole::DrumStep(i), PatternData::Drum(p)) => {
                let step = page * DRUM_STEPS_PER_PAGE + i;
                if step >= length {
                    return Rgb::OFF;
                }
                let s = p.step(self.lane[t] as usize, step);
                if self.is_held(pad) {
                    Rgb::WHITE
                } else if position == Some(step) {
                    if s.is_empty() { Rgb::GREEN } else { Rgb::WHITE }
                } else if !s.is_empty() {
                    note_color(s.velocity)
                } else {
                    self.grid.color(step.is_multiple_of(4))
                }
            }
            (PadRole::Lane(l), PatternData::Drum(p)) => {
                if track.is_sounding(p.notes[l]) {
                    Rgb::GREEN
                } else if l == self.lane[t] as usize {
                    Rgb::SKY
                } else if p.is_lane_muted(l) {
                    Rgb::RED.dim()
                } else if p.lane_has_steps(l, length) {
                    Rgb::AMBER
                } else {
                    Rgb::AMBER.dimmer()
                }
            }
            (PadRole::Page(pg), _) => {
                if position.is_some_and(|s| s / DRUM_STEPS_PER_PAGE == pg) {
                    Rgb::GREEN
                } else if pg == page {
                    Rgb::WHITE
                } else if pg * DRUM_STEPS_PER_PAGE < length {
                    Rgb::GREY
                } else {
                    Rgb::DARK_GREY
                }
            }
            (PadRole::Cell { column, row }, PatternData::Generative(g)) => {
                let step = page * MELODIC_STEPS_PER_PAGE + column;
                let Some(pitch) = self.seq.scale.pitch_at(self.base[t] as i32 + row as i32) else {
                    return Rgb::OFF;
                };
                if step >= length {
                    return Rgb::OFF;
                }
                let has = g.step(step).has(pitch);
                if has && g.is_muted(step) {
                    Rgb::RED.dimmer() // dropped by the player
                } else if position == Some(step) {
                    if has { Rgb::WHITE } else { Rgb::GREEN.dimmer() }
                } else if has {
                    if g.step(step).step.velocity >= 100 || !self.show_velocity { GENERATOR_COLOR } else { GENERATOR_COLOR.dim() }
                } else if pitch.degree() == 0 {
                    Rgb::CYAN.dimmer()
                } else {
                    self.grid.color(column.is_multiple_of(4))
                }
            }
            (PadRole::Cell { column, row }, PatternData::Melodic(p)) => {
                let step = page * MELODIC_STEPS_PER_PAGE + column;
                let Some(pitch) = self.seq.scale.pitch_at(self.base[t] as i32 + row as i32) else {
                    return Rgb::OFF;
                };
                if step >= length {
                    return Rgb::OFF;
                }
                let s = p.step(step);
                let has = s.has(pitch);
                if self.is_held(pad) {
                    Rgb::WHITE
                } else if position == Some(step) {
                    if has { Rgb::WHITE } else { Rgb::GREEN.dimmer() }
                } else if has {
                    note_color(s.step.velocity)
                } else if pitch.degree() == 0 {
                    Rgb::CYAN.dimmer() // root rows
                } else {
                    self.grid.color(column.is_multiple_of(4))
                }
            }
            _ => Rgb::OFF,
        }
    }

    /// Which of the display layouts is shown.
    fn screen(&self) -> Screen {
        match self.view {
            View::Project => Screen::Project,
            View::Setup => Screen::Setup,
            View::Session => Screen::Session,
            View::Note if self.scale_view => Screen::Scale,
            View::Note if self.any_held() => Screen::StepEdit,
            View::Note if self.generator().is_some() => Screen::Generator,
            View::Note => Screen::Track,
        }
    }

    /// Fills the display. The normal track screen uses the plain layout;
    /// every other screen takes over the whole display and announces itself
    /// with a title bar on the top line, so the mode is unmistakable.
    fn render_display(&self, d: &mut Display) {
        let t = self.track;
        let track = &self.seq.tracks[t];
        let scale = self.seq.scale;
        let bpm = self.clock.bpm_tenths();
        let play = if self.seq.is_playing() { "PLAY" } else { "STOP" };
        let sync = if self.clock.source() == ClockSource::External { "EXT" } else { "INT" };
        let message = self.message.unwrap_or("");
        let track_cells = |d: &mut Display, line: usize| {
            for i in 0..TRACKS {
                let other = &self.seq.tracks[i];
                let name = match other.kind() {
                    TrackKind::Drum => "Drum",
                    TrackKind::Melodic => "Mel",
                };
                let text = match (i == t, other.muted) {
                    (true, false) => fmt_buf!(8, ">{}{}<", name, i + 1),
                    (true, true) => fmt_buf!(8, ">{}{}<M", name, i + 1),
                    (false, false) => fmt_buf!(8, " {}{}", name, i + 1),
                    (false, true) => fmt_buf!(8, " {}{} M", name, i + 1),
                };
                d.set_cell(line, i, text.as_str());
            }
        };
        let cells = |d: &mut Display, line: usize, cells: &[(&str, crate::fmt::FmtBuf<8>)]| {
            for i in 0..8 {
                let (name, value) = cells.get(i).map_or(("", ""), |(n, v)| (*n, v.as_str()));
                d.set_cell(line, i, name);
                d.set_cell(line + 1, i, value);
            }
        };

        // Start from a blank display so nothing of another screen is left over.
        d.clear();
        match self.screen() {
            Screen::Track => {
                let lane = self.lane[t] as usize;
                let Output::Midi { channel } = track.output;
                let mut list = [
                    ("Length", fmt_buf!(8, "{} st", track.pat().length)),
                    ("Channel", fmt_buf!(8, "{}", channel + 1)),
                    ("", fmt_buf!(8, "")),
                    ("", fmt_buf!(8, "")),
                ];
                if let PatternData::Drum(p) = &track.pat().data {
                    list[3] = ("Note", fmt_buf!(8, "{}", p.notes[lane]));
                }
                cells(d, 0, &list);
                let page = self.page[t] as usize;
                let pages = self.max_page() + 1;
                let status = if !message.is_empty() {
                    fmt_buf!(68, "{}", message)
                } else {
                    match &track.pat().data {
                        PatternData::Drum(_) => fmt_buf!(
                            68, "Sound {}  P{} {}  {}.{} BPM  swing {}  page {}/{}  {}",
                            lane + 1, track.active() + 1, track.pat().resolution.name(),
                            bpm / 10, bpm % 10, self.seq.swing, page + 1, pages, play
                        ),
                        PatternData::Melodic(_) | PatternData::Generative(_) => {
                            let low = scale.pitch_at(self.base[t] as i32).and_then(|p| scale.midi(p)).unwrap_or(0);
                            fmt_buf!(
                                68, "{} {} from {}{}  P{} {}  {}.{} BPM  sw {}  pg {}/{}  {}",
                                NOTE_NAMES[scale.root as usize], scale.kind.name(),
                                NOTE_NAMES[(low % 12) as usize], low as i32 / 12 - 1,
                                track.active() + 1, track.pat().resolution.name(),
                                bpm / 10, bpm % 10, self.seq.swing, page + 1, pages, play
                            )
                        }
                    }
                };
                d.set_line(2, status.as_str());
                track_cells(d, 3);
            }
            Screen::Generator => {
                let Some(g) = self.generator() else { return };
                let page = ["NOTES", "SHAPE", "MOTIF"][self.gen_page as usize % 3];
                let title =
                    fmt_buf!(60, "GENERATOR {}/{} {}  track {}  pattern {}", self.gen_page + 1, GEN_PAGES, page, t + 1, track.active() + 1);
                d.set_title(0, title.as_str());
                if self.gen_page == 2 {
                    cells(d, 1, &[
                        ("Motif", if g.motif < 2 { fmt_buf!(8, "Off") } else { fmt_buf!(8, "{} notes", g.motif) }),
                        ("Variatn", fmt_buf!(8, "{}%", g.variation)),
                        ("Sequence", fmt_buf!(8, "{:+}", g.sequence)),
                        ("Chords", fmt_buf!(8, "{}%", g.chords)),
                        ("Size", fmt_buf!(8, "{} notes", g.chord_size)),
                        ("Role", fmt_buf!(8, "{}", g.role.name())),
                        ("Phrase", fmt_buf!(8, "{} steps", g.phrase)),
                    ]);
                    d.set_line(3, if message.is_empty() { "In = shape page.  Call and Answer on two tracks take turns" } else { message });
                    return;
                }
                if self.gen_page == 1 {
                    cells(d, 1, &[
                        ("Velocity", fmt_buf!(8, "{}", g.velocity)),
                        ("Accent", fmt_buf!(8, "{}%", g.accent)),
                        ("Vel Var", fmt_buf!(8, "{}%", g.vel_var)),
                        ("Length", fmt_buf!(8, "{}.{:02} st", g.length / 4, (g.length % 4) * 25)),
                        ("Len Var", fmt_buf!(8, "{}%", g.len_var)),
                        ("Rests", fmt_buf!(8, "{}%", g.rests)),
                        ("Repeat", fmt_buf!(8, "{}%", g.repeat)),
                        ("Ratchet", fmt_buf!(8, "{}%", g.ratchet)),
                    ]);
                    d.set_line(3, if message.is_empty() { "In = notes, Out = motif page.  Percent = share of the notes" } else { message });
                    return;
                }
                cells(d, 1, &[
                    ("Steps", fmt_buf!(8, "{}", track.pat().length)),
                    ("Pulses", fmt_buf!(8, "{}", g.pulses.min(track.pat().length as u8))),
                    ("Rotate", fmt_buf!(8, "{}", g.rotate)),
                    ("Range", fmt_buf!(8, "{} notes", g.range)),
                    ("Contour", fmt_buf!(8, "{}%", g.contour)),
                    ("Harmony", fmt_buf!(8, "{}%", g.harmony)),
                    ("Evolve", fmt_buf!(8, "{}%", g.evolve)),
                    ("Chance", fmt_buf!(8, "{}%", g.chance)),
                ]);
                if message.is_empty() {
                    d.set_line(3, "New = new melody  Fixed Length = freeze  pad = drop note  Out = shape");
                } else {
                    d.set_line(3, message);
                }
            }
            Screen::StepEdit => {
                let held = self.held.iter().flatten();
                let count = held.clone().count();
                let Some(first) = held.clone().next() else { return };
                let title = if count > 1 {
                    fmt_buf!(40, "STEP EDIT  {} steps", count)
                } else {
                    fmt_buf!(40, "STEP EDIT  step {}", first.step + 1)
                };
                d.set_title(0, title.as_str());
                let s = track.pat().step_params(first.lane as usize, first.step as usize);
                // A value that was moved away from what a fresh step has is
                // marked by its name in capitals (the display has no bold or
                // inverse). Velocity has no fixed starting value.
                let default_length = match track.kind() {
                    TrackKind::Drum => DrumPattern::DEFAULT_LENGTH,
                    TrackKind::Melodic => MelodicPattern::DEFAULT_LENGTH,
                };
                let name = |changed: bool, plain: &'static str, marked: &'static str| if changed { marked } else { plain };
                cells(d, 1, &[
                    ("Velocity", fmt_buf!(8, "{}", s.velocity)),
                    (name(s.length != default_length, "Length", "LENGTH"), fmt_buf!(8, "{}.{:02} st", s.length / 4, (s.length % 4) * 25)),
                    (name(s.nudge != 0, "Nudge", "NUDGE"), fmt_buf!(8, "{:+} tk", s.nudge)),
                    (name(s.probability != 100, "Chance", "CHANCE"), fmt_buf!(8, "{}%", s.probability)),
                ]);
                d.set_line(3, "Keep holding the step and turn.  Shift = fine    CAPITALS = changed");
            }
            Screen::Scale => {
                d.set_title(0, "GLOBAL SCALE");
                cells(d, 1, &[
                    ("Root", fmt_buf!(8, "{}", NOTE_NAMES[scale.root as usize])),
                    ("Scale", fmt_buf!(8, "{}", scale.kind.name())),
                ]);
                d.set_line(3, "All melodic tracks follow.  Press Scales to close");
            }
            Screen::Session => {
                d.set_title(0, fmt_buf!(40, "SESSION  project {}", self.project + 1).as_str());
                let info = if !message.is_empty() {
                    fmt_buf!(68, "{}", message)
                } else {
                    fmt_buf!(68, "Pad = pattern   right buttons = scene   {}.{} BPM {}  {}", bpm / 10, bpm % 10, sync, play)
                };
                d.set_line(1, info.as_str());
                // The playing (and waiting) pattern of each track, above its name.
                for (i, tr) in self.seq.tracks.iter().enumerate() {
                    let text = match tr.cued() {
                        Some(next) => fmt_buf!(8, " P{} > P{}", tr.active() + 1, next + 1),
                        None => fmt_buf!(8, " P{}", tr.active() + 1),
                    };
                    d.set_cell(2, i, text.as_str());
                }
                track_cells(d, 3);
            }
            Screen::Setup if self.setup_page == 0 => {
                d.set_title(0, fmt_buf!(64, "SETUP 1/{}   {}", SETUP_PAGES, self.platform).as_str());
                cells(d, 1, &[
                    ("Ctrl Ch", fmt_buf!(8, "{}", self.control_channel + 1)),
                    ("Switch", fmt_buf!(8, "{}", self.seq.quantize.name())),
                    ("Clock", fmt_buf!(8, "{}", if sync == "EXT" { "External" } else { "Internal" })),
                    ("Notes", fmt_buf!(8, "{}", HUE_NAMES[self.note_hue as usize % HUE_NAMES.len()])),
                    ("Grid", fmt_buf!(8, "{}", self.grid.name())),
                    ("Velocity", fmt_buf!(8, "{}", if self.show_velocity { "Dimmed" } else { "Full" })),
                ]);
                d.set_line(3, if message.is_empty() { "Top pad row = preview of the colours       Right arrow = track types" } else { message });
            }
            Screen::Setup => {
                d.set_title(0, fmt_buf!(64, "SETUP 2/{}   TRACK TYPES", SETUP_PAGES).as_str());
                d.set_line(1, if message.is_empty() { "The buttons below switch a track between Drum and Melodic." } else { message });
                d.set_line(2, "Only for a track without notes.            Left arrow = settings");
                for (i, tr) in self.seq.tracks.iter().enumerate() {
                    let name = match tr.kind() {
                        TrackKind::Drum => "Drum",
                        TrackKind::Melodic => "Melodic",
                    };
                    d.set_cell(3, i, fmt_buf!(8, "{}", name).as_str());
                }
            }
            Screen::Project => {
                d.set_title(0, if self.modified { "PROJECT  * unsaved edits *" } else { "PROJECT" });
                let state = match self.pending_load {
                    Some(slot) => fmt_buf!(68, "Current project: {}    loading {} at the bar line ...", self.project + 1, slot + 1),
                    None => fmt_buf!(68, "Current project: {}    {}.{} BPM {}  {}", self.project + 1, bpm / 10, bpm % 10, sync, play),
                };
                d.set_line(1, state.as_str());
                let hint = self.storage_problem.unwrap_or("Tap pad = load project     Shift + tap = save here");
                d.set_line(2, if message.is_empty() { hint } else { message });
                d.set_line(3, "Loading discards unsaved edits.  Press Browse to close");
            }
        }
    }

    fn project_color(&self, pad: Pad) -> Rgb {
        let slot = (7 - pad.y) * 8 + pad.x;
        if self.pending_load == Some(slot) {
            Rgb::WHITE
        } else if slot == self.project {
            Rgb::GREEN
        } else if self.project_slots & (1 << slot) != 0 {
            Rgb::BLUE
        } else {
            Rgb::DARK_GREY
        }
    }

    /// How far the selected track is through its pattern, in eighths of
    /// the whole pattern length (`0..8`), if playing.
    fn cycle_progress(&self) -> Option<usize> {
        let step = self.seq.position(self.track)?;
        let length = (self.seq.tracks[self.track].pat().length as usize).max(1);
        Some(step * 8 / length)
    }

    fn session_color(&self, pad: Pad) -> Rgb {
        let (track, pattern) = (&self.seq.tracks[pad.x as usize], 7 - pad.y as usize);
        if track.cued() == Some(pattern) {
            Rgb::WHITE
        } else if track.active() == pattern {
            Rgb::GREEN
        } else if matches!(track.patterns[pattern].data, PatternData::Generative(_)) {
            GENERATOR_COLOR
        } else if !track.patterns[pattern].is_empty() {
            kind_color(track.kind())
        } else {
            Rgb::DARK_GREY
        }
    }

    /// Draws the complete UI. The driver only transmits what changed.
    pub fn render<T: MidiOut>(&self, push: &mut Push<T>) -> Result<(), T::Error> {
        let t = self.track;
        let track = &self.seq.tracks[t];
        let kind = track.kind();
        let page = self.page[t] as usize;
        let position = self.seq.position(t);

        for pad in Pad::all() {
            let color = match self.view {
                View::Note => self.pad_color(pad, track, position),
                View::Session => self.session_color(pad),
                View::Project => self.project_color(pad),
                View::Setup => self.setup_color(pad),
            };
            push.set_pad(pad, color)?;
        }

        let on_if = |on: bool| if on { MonoLed::ON } else { MonoLed::DIM };
        let dim_if = |on: bool| if on { MonoLed::DIM } else { MonoLed::Off };
        let melodic = kind == TrackKind::Melodic;
        push.set_button(Button::Play, on_if(self.seq.is_playing()))?;
        push.set_button(Button::Shift, on_if(self.shift))?;
        push.set_button(Button::Mute, on_if(self.mute_held))?;
        push.set_button(Button::Delete, on_if(self.delete_held))?;
        push.set_button(Button::Accent, on_if(self.accent))?;
        push.set_button(Button::Scales, on_if(self.scale_view))?;
        let session = self.view == View::Session;
        push.set_button(Button::Session, on_if(session))?;
        push.set_button(Button::Browse, on_if(self.view == View::Project))?;
        push.set_button(Button::Device, on_if(self.view == View::Setup))?;
        let generating = self.generator().is_some();
        let note_view = self.view == View::Note;
        push.set_button(Button::Automation, if melodic && note_view { on_if(generating) } else { MonoLed::Off })?;
        push.set_button(Button::FixedLength, dim_if(generating && note_view))?;
        push.set_button(Button::New, dim_if(generating && note_view))?;
        push.set_button(Button::Undo, dim_if(self.undo_key.is_some()))?;
        push.set_button(Button::Duplicate, if session { on_if(self.duplicate_held) } else { MonoLed::Off })?;
        for i in 0..8usize {
            let led = if matches!(self.view, View::Project | View::Setup) {
                BiLed::Off
            } else if session {
                // Scene i = pattern i on every track.
                if self.seq.tracks.iter().any(|tr| tr.cued() == Some(i)) {
                    BiLed::on(BiColor::Yellow)
                } else if self.seq.tracks.iter().all(|tr| tr.active() == i) {
                    BiLed::on(BiColor::Green)
                } else {
                    BiLed::dim(BiColor::Orange)
                }
            } else if scene_resolution(i) == track.pat().resolution {
                BiLed::on(BiColor::Green)
            } else {
                BiLed::dim(BiColor::Orange)
            };
            push.set_button_bi(Button::Scene(i as u8), led)?;
        }
        let (menu_page, menu_pages) = match self.screen() {
            Screen::Setup => (self.setup_page, SETUP_PAGES),
            Screen::Generator => (self.gen_page, GEN_PAGES),
            _ => (0, 1),
        };
        push.set_button(Button::In, dim_if(menu_page > 0))?;
        push.set_button(Button::Out, dim_if(menu_page + 1 < menu_pages))?;
        if self.view == View::Setup {
            push.set_button(Button::Left, dim_if(self.setup_page > 0))?;
            push.set_button(Button::Right, dim_if(self.setup_page + 1 < SETUP_PAGES))?;
        } else {
            push.set_button(Button::Left, dim_if(page > 0))?;
            push.set_button(Button::Right, dim_if(page < self.max_page()))?;
        }
        for button in [Button::Up, Button::Down, Button::OctaveUp, Button::OctaveDown] {
            push.set_button(button, dim_if(melodic))?;
        }
        let bar = self.cycle_progress();
        for i in 0..TRACKS {
            let other = &self.seq.tracks[i];
            let color = kind_color(other.kind());
            // The track buttons belong to the track names on the bottom display
            // line; the project screen has none, so they are dark and inactive.
            let (select, mute) = if self.view == View::Project {
                (Rgb::OFF, BiLed::Off)
            } else if self.view == View::Setup {
                // Lit only on the page where they do something.
                (if self.setup_page == 1 { color } else { Rgb::OFF }, BiLed::Off)
            } else {
                let mute_color = if other.muted { BiColor::Red } else { BiColor::Green };
                let mute = match bar {
                    // While playing the row fills up once per cycle of the
                    // selected track's pattern; the colour still tells
                    // which tracks are muted.
                    Some(now) if i <= now => BiLed::on(mute_color),
                    Some(_) => BiLed::dim(mute_color),
                    None if other.muted => BiLed::dim(BiColor::Red),
                    None => BiLed::on(BiColor::Green),
                };
                (if i == t { color } else { color.dimmer() }, mute)
            };
            push.set_button_rgb(Button::Lower(i as u8), select)?;
            push.set_button_bi(Button::Upper(i as u8), mute)?;
        }

        self.render_display(&mut push.display);
        push.flush_display()
    }
}

const _: () = assert!(LANES == 16 && DRUM_PAGE_PADS <= 4);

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

    fn down(app: &mut App, out: &mut Capture, x: u8, y: u8, velocity: u8) {
        app.on_push_event(PushEvent::PadPressed { pad: Pad::new(x, y), velocity }, out).unwrap();
    }
    fn up(app: &mut App, out: &mut Capture, x: u8, y: u8) {
        app.on_push_event(PushEvent::PadReleased { pad: Pad::new(x, y) }, out).unwrap();
    }
    fn tap(app: &mut App, out: &mut Capture, x: u8, y: u8, velocity: u8) {
        down(app, out, x, y, velocity);
        up(app, out, x, y);
    }
    fn button(app: &mut App, out: &mut Capture, b: Button) {
        app.on_push_event(PushEvent::ButtonPressed(b), out).unwrap();
        app.on_push_event(PushEvent::ButtonReleased(b), out).unwrap();
    }
    /// Touches an encoder, turns it by `steps` value steps and lets go.
    fn turn_raw(app: &mut App, out: &mut Capture, encoder: Encoder, raw: i16) {
        app.on_push_event(PushEvent::EncoderTouched { encoder, touched: true }, out).unwrap();
        let mut left = raw;
        while left != 0 {
            let delta = left.clamp(-60, 60) as i8;
            app.on_push_event(PushEvent::EncoderTurned { encoder, delta }, out).unwrap();
            left -= delta as i16;
        }
        app.on_push_event(PushEvent::EncoderTouched { encoder, touched: false }, out).unwrap();
    }
    fn turn_coarse(app: &mut App, out: &mut Capture, encoder: u8, steps: i16) {
        turn_raw(app, out, Encoder::Track(encoder), steps * 4);
    }
    /// Fine adjustment: Shift held, every single value.
    fn turn(app: &mut App, out: &mut Capture, encoder: u8, steps: i8) {
        app.on_push_event(PushEvent::ButtonPressed(Button::Shift), out).unwrap();
        turn_coarse(app, out, encoder, steps as i16);
        app.on_push_event(PushEvent::ButtonReleased(Button::Shift), out).unwrap();
    }
    /// Sets the clock source on the setup screen.
    fn set_external_clock(app: &mut App, out: &mut Capture) {
        button(app, out, Button::Device);
        turn(app, out, 2, 1);
        button(app, out, Button::Device);
    }
    fn run(app: &mut App, out: &mut Capture, from_us: u64, to_us: u64) {
        let mut t = from_us;
        while t <= to_us {
            app.poll(t, out).unwrap();
            t += 500;
        }
    }
    fn drum_step(app: &App, track: usize, lane: usize, step: usize) -> Step {
        *app.seq.tracks[track].pat().step_params(lane, step)
    }
    fn note_ons(out: &Capture) -> Vec<Vec<u8>> {
        out.0.iter().filter(|m| m[0] & 0xF0 == 0x90).cloned().collect()
    }

    #[test]
    fn program_steps_and_play_as_clock_master() {
        let mut app = App::new();
        let mut out = Capture::default();
        // Select the second drum sound (auditions it), then set steps 0 and 4.
        tap(&mut app, &mut out, 1, 0, 90);
        assert_eq!(out.0, vec![vec![0x90, 37, 90], vec![0x80, 37, 0]]);
        out.0.clear();
        tap(&mut app, &mut out, 0, 7, 100);
        tap(&mut app, &mut out, 4, 7, 60);
        assert_eq!(drum_step(&app, 0, 1, 0).velocity, 100);
        assert_eq!(drum_step(&app, 0, 1, 4).velocity, 60);

        button(&mut app, &mut out, Button::Play);
        run(&mut app, &mut out, 0, 1_000_000); // 1 s at 120 BPM = 8 steps
        assert_eq!(note_ons(&out), vec![vec![0x90, 37, 100], vec![0x90, 37, 60]]);
        assert_eq!(out.0[0], vec![MIDI_START]);
        let clocks = out.0.iter().filter(|m| m[0] == MIDI_CLOCK).count();
        assert!((48..=49).contains(&clocks), "24 clocks per quarter, got {clocks}");

        button(&mut app, &mut out, Button::Play);
        assert_eq!(out.0.last().unwrap(), &vec![MIDI_STOP]);
        assert!(!app.seq.is_playing());
    }

    #[test]
    fn tap_removes_but_hold_and_turn_edits() {
        let mut app = App::new();
        let mut out = Capture::default();
        tap(&mut app, &mut out, 2, 7, 100);
        assert_eq!(drum_step(&app, 0, 0, 2).velocity, 100);
        // Hold the existing step and turn encoders: it is edited, not removed.
        down(&mut app, &mut out, 2, 7, 30);
        turn(&mut app, &mut out, 0, -20);
        turn(&mut app, &mut out, 1, 6);
        turn(&mut app, &mut out, 2, -4);
        turn(&mut app, &mut out, 3, -40);
        up(&mut app, &mut out, 2, 7);
        assert_eq!(drum_step(&app, 0, 0, 2), Step { velocity: 80, length: 8, nudge: -4, probability: 60 });
        // The track length did not change while a step was held.
        assert_eq!(app.seq.tracks[0].pat().length, 32);
        // A plain tap removes it.
        tap(&mut app, &mut out, 2, 7, 100);
        assert!(drum_step(&app, 0, 0, 2).is_empty());
        // Holding an empty step creates it and can be edited right away.
        down(&mut app, &mut out, 5, 7, 70);
        turn(&mut app, &mut out, 0, 10);
        up(&mut app, &mut out, 5, 7);
        assert_eq!(drum_step(&app, 0, 0, 5).velocity, 80);
    }

    #[test]
    fn melodic_track_plays_in_the_global_scale() {
        let mut app = App::new();
        let mut out = Capture::default();
        button(&mut app, &mut out, Button::Lower(4));
        assert_eq!(app.kind(), TrackKind::Melodic);
        // C minor, bottom row = C3. Column 0: root + third (auditioned on press).
        tap(&mut app, &mut out, 0, 0, 100);
        tap(&mut app, &mut out, 0, 2, 100);
        assert_eq!(out.0, vec![vec![0x94, 48, 100], vec![0x84, 48, 0], vec![0x94, 51, 100], vec![0x84, 51, 0]]);
        out.0.clear();
        button(&mut app, &mut out, Button::Play);
        run(&mut app, &mut out, 0, 100_000);
        assert_eq!(note_ons(&out), vec![vec![0x94, 48, 100], vec![0x94, 51, 100]]);
        button(&mut app, &mut out, Button::Play);

        // Change the global scale to D major: the same pattern moves with it.
        button(&mut app, &mut out, Button::Scales);
        turn(&mut app, &mut out, 0, 2);
        turn(&mut app, &mut out, 1, -1);
        button(&mut app, &mut out, Button::Scales);
        assert_eq!(app.seq.scale, Scale::new(2, ScaleKind::Major));
        out.0.clear();
        button(&mut app, &mut out, Button::Play);
        run(&mut app, &mut out, 0, 100_000);
        assert_eq!(note_ons(&out), vec![vec![0x94, 50, 100], vec![0x94, 54, 100]]);

        // Tapping an existing note removes it; octave up moves the view.
        tap(&mut app, &mut out, 0, 2, 100);
        button(&mut app, &mut out, Button::OctaveUp);
        out.0.clear();
        tap(&mut app, &mut out, 1, 0, 100);
        assert_eq!(out.0[0], vec![0x94, 62, 100], "bottom row is now D4");
    }

    #[test]
    fn follows_external_clock_and_track_channel() {
        let mut app = App::new();
        let mut out = Capture::default();
        button(&mut app, &mut out, Button::Lower(2));
        assert_eq!(app.selected_track(), 2);
        tap(&mut app, &mut out, 0, 7, 100);
        out.0.clear();
        set_external_clock(&mut app, &mut out);
        // Play does nothing as a slave.
        button(&mut app, &mut out, Button::Play);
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
    fn modifiers_pages_and_sound_note() {
        let mut app = App::new();
        let mut out = Capture::default();
        tap(&mut app, &mut out, 0, 7, 100);
        app.on_push_event(PushEvent::ButtonPressed(Button::Mute), &mut out).unwrap();
        tap(&mut app, &mut out, 0, 0, 100);
        app.on_push_event(PushEvent::ButtonReleased(Button::Mute), &mut out).unwrap();
        let PatternData::Drum(p) = &app.seq.tracks[0].pat().data else { panic!() };
        assert!(p.is_lane_muted(0));
        app.on_push_event(PushEvent::ButtonPressed(Button::Delete), &mut out).unwrap();
        tap(&mut app, &mut out, 0, 0, 100);
        app.on_push_event(PushEvent::ButtonReleased(Button::Delete), &mut out).unwrap();
        assert!(drum_step(&app, 0, 0, 0).is_empty());

        // Encoder 4 retunes the selected sound.
        turn(&mut app, &mut out, 3, 5);
        let PatternData::Drum(p) = &app.seq.tracks[0].pat().data else { panic!() };
        assert_eq!(p.notes[0], 41);

        // Right only pages within the loop; Shift + page pad extends it.
        button(&mut app, &mut out, Button::Right);
        assert_eq!(app.page[0], 0);
        app.on_push_event(PushEvent::ButtonPressed(Button::Shift), &mut out).unwrap();
        tap(&mut app, &mut out, 5, 3, 100);
        app.on_push_event(PushEvent::ButtonReleased(Button::Shift), &mut out).unwrap();
        assert_eq!((app.seq.tracks[0].pat().length, app.page[0]), (64, 1));
        tap(&mut app, &mut out, 0, 7, 100);
        assert_eq!(drum_step(&app, 0, 0, 32).velocity, 100);
        // Shortening the loop pulls the view back onto an existing page.
        turn(&mut app, &mut out, 0, -40);
        assert_eq!(app.page[0], 0);
    }

    #[test]
    fn scene_column_sets_resolution_and_session_view_switches_patterns() {
        let mut app = App::new();
        let mut out = Capture::default();
        button(&mut app, &mut out, Button::Scene(5));
        assert_eq!(app.seq.tracks[0].pat().resolution, Resolution::Eighth);

        tap(&mut app, &mut out, 0, 7, 100); // a step in pattern 1 of track 1
        button(&mut app, &mut out, Button::Session);
        // Duplicate + pad copies the active pattern into slot 3 of track 1.
        app.on_push_event(PushEvent::ButtonPressed(Button::Duplicate), &mut out).unwrap();
        tap(&mut app, &mut out, 0, 5, 100);
        app.on_push_event(PushEvent::ButtonReleased(Button::Duplicate), &mut out).unwrap();
        assert!(!app.seq.tracks[0].patterns[2].is_empty());
        assert!(out.0.is_empty(), "session pads do not audition or program steps");
        // Pad = cue that pattern (immediate while stopped); scene button = all tracks.
        tap(&mut app, &mut out, 0, 5, 100);
        assert_eq!(app.seq.tracks[0].active(), 2);
        button(&mut app, &mut out, Button::Scene(1));
        assert!(app.seq.tracks.iter().all(|t| t.active() == 1));
        // Delete + pad clears a pattern.
        app.on_push_event(PushEvent::ButtonPressed(Button::Delete), &mut out).unwrap();
        tap(&mut app, &mut out, 0, 5, 100);
        assert!(app.seq.tracks[0].patterns[2].is_empty());
        let mut push = Push::new(Capture::default());
        app.render(&mut push).unwrap();
    }

    #[test]
    fn external_control_program_change_mutes_and_song_position() {
        let mut app = App::new();
        let mut out = Capture::default();
        let pc = |channel, program| MidiMessage::ProgramChange { channel, program };
        app.on_midi_in(&pc(0, 3), 0, &mut out).unwrap();
        assert_eq!(app.seq.tracks[0].active(), 0, "only the control channel is obeyed");
        app.on_midi_in(&pc(15, 3), 0, &mut out).unwrap();
        assert!(app.seq.tracks.iter().all(|t| t.active() == 3));
        app.on_midi_in(&pc(15, 100), 0, &mut out).unwrap();
        assert!(app.seq.tracks.iter().all(|t| t.active() == 3), "unknown scenes are ignored");

        let cc = |controller, value| MidiMessage::ControlChange { channel: 15, controller, value };
        app.on_midi_in(&cc(CC_TRACK_MUTE + 2, 127), 0, &mut out).unwrap();
        assert!(app.seq.tracks[2].muted);
        app.on_midi_in(&cc(CC_TRACK_MUTE + 2, 0), 0, &mut out).unwrap();
        assert!(!app.seq.tracks[2].muted);

        // Performance controls.
        app.on_midi_in(&cc(CC_SWING, 127), 0, &mut out).unwrap();
        assert_eq!(app.seq.swing, MAX_SWING);
        app.on_midi_in(&cc(CC_SWING, 0), 0, &mut out).unwrap();
        assert_eq!(app.seq.swing, 0);
        app.on_midi_in(&cc(CC_TRANSPOSE, 67), 0, &mut out).unwrap();
        assert_eq!(app.seq.transpose, 3);
        app.on_midi_in(&cc(CC_TRANSPOSE, 0), 0, &mut out).unwrap();
        assert_eq!(app.seq.transpose, -14, "limited to two octaves");
        app.on_midi_in(&cc(CC_TRANSPOSE, 64), 0, &mut out).unwrap();
        assert_eq!(app.seq.transpose, 0);
        app.on_midi_in(&cc(CC_TRACK_DENSITY + 7, 64), 0, &mut out).unwrap();
        assert_eq!((app.seq.tracks[7].density, app.seq.tracks[0].density), (50, 100));
        app.on_midi_in(&cc(CC_TRACK_DENSITY + 7, 127), 0, &mut out).unwrap();
        assert_eq!(app.seq.tracks[7].density, 100);

        // Song Position is followed as a clock slave only.
        app.on_midi_in(&MidiMessage::SongPosition(8), 0, &mut out).unwrap();
        assert_eq!(app.seq.ticks(), 0);
        set_external_clock(&mut app, &mut out);
        app.on_midi_in(&MidiMessage::SongPosition(8), 0, &mut out).unwrap();
        assert_eq!(app.seq.ticks(), 8 * 24);
        app.on_midi_in(&MidiMessage::Realtime(crate::clock::MIDI_CONTINUE), 0, &mut out).unwrap();
        assert!(app.seq.is_playing() && app.seq.ticks() == 8 * 24);
    }

    #[test]
    fn encoders_need_touch_are_geared_down_and_step_coarsely() {
        let mut app = App::new();
        let mut out = Capture::default();
        let length = |app: &App| app.seq.tracks[0].pat().length;
        // Untouched encoders are ignored, however far they "turn".
        let encoder = Encoder::Track(0);
        app.on_push_event(PushEvent::EncoderTurned { encoder, delta: 40 }, &mut out).unwrap();
        assert_eq!(length(&app), 32);
        // Touched: four raw ticks make one step; fewer do nothing.
        turn_raw(&mut app, &mut out, encoder, 3);
        assert_eq!(length(&app), 32);
        // Coarse steps walk through the commonly used lengths.
        turn_coarse(&mut app, &mut out, 0, 1);
        assert_eq!(length(&app), 48);
        turn_coarse(&mut app, &mut out, 0, -3);
        assert_eq!(length(&app), 16);
        turn_coarse(&mut app, &mut out, 0, -20);
        assert_eq!(length(&app), 1);
        // With Shift every single value is reachable; coarse snaps from in between.
        turn(&mut app, &mut out, 0, 4);
        assert_eq!(length(&app), 5);
        turn_coarse(&mut app, &mut out, 0, 1);
        assert_eq!(length(&app), 6);
        // Small back-and-forth jitter within the reduction cancels out.
        app.on_push_event(PushEvent::EncoderTouched { encoder, touched: true }, &mut out).unwrap();
        for delta in [1i8, -1, 2, -2, 1, -1] {
            app.on_push_event(PushEvent::EncoderTurned { encoder, delta }, &mut out).unwrap();
        }
        assert_eq!(length(&app), 6);
        assert_eq!(adjust(false, 50, 1, COARSE_PROBABILITY), 66);
        assert_eq!(adjust(false, 100, 1, COARSE_PROBABILITY), 100);
    }

    #[test]
    fn scene_buttons_match_their_labels() {
        // Verified on hardware: CC 43 is the 1/32t button, CC 36 the 1/4 button.
        let label = |cc| scene_resolution(match Button::from_cc(cc) { Some(Button::Scene(i)) => i as usize, _ => 9 });
        assert_eq!(label(43), Resolution::ThirtySecondTriplet);
        assert_eq!(label(36), Resolution::Quarter);
    }

    #[test]
    fn projects_save_load_and_switch_on_the_bar_line() {
        use crate::seq::project::tests::MemStorage;
        let mut app = Box::new(App::new());
        let mut out = Capture::default();
        let mut storage = MemStorage::default();
        let mut push = Push::new(Capture::default());
        let serve = |app: &mut App, storage: &mut MemStorage, out: &mut Capture| {
            while let Some(request) = app.take_request() {
                match request {
                    Request::SaveProject(slot) => app.save_project(slot, storage),
                    Request::LoadProject(slot) => app.load_project(slot, storage, out).unwrap(),
                    Request::SaveSettings => app.save_settings(storage),
                }
            }
        };

        // Project A: one step on track 1; save it into slot 3 (Shift + pad).
        tap(&mut app, &mut out, 0, 7, 100);
        button(&mut app, &mut out, Button::Browse);
        app.on_push_event(PushEvent::ButtonPressed(Button::Shift), &mut out).unwrap();
        tap(&mut app, &mut out, 2, 7, 100);
        app.on_push_event(PushEvent::ButtonReleased(Button::Shift), &mut out).unwrap();
        serve(&mut app, &mut storage, &mut out);
        assert_eq!(app.project(), 2);
        assert!(storage.slots.contains_key(&2));
        app.render(&mut push).unwrap();

        assert!(!app.is_modified(), "saving clears the unsaved marker");

        // With unsaved edits a load needs a confirming second tap on the same pad.
        button(&mut app, &mut out, Button::Browse);
        tap(&mut app, &mut out, 5, 7, 100);
        button(&mut app, &mut out, Button::Browse);
        assert!(app.is_modified());
        tap(&mut app, &mut out, 0, 7, 100);
        serve(&mut app, &mut storage, &mut out);
        assert_eq!(app.project(), 2, "first tap only warns");
        tap(&mut app, &mut out, 1, 7, 100);
        serve(&mut app, &mut storage, &mut out);
        assert_eq!(app.project(), 2, "a different pad is not a confirmation");
        tap(&mut app, &mut out, 1, 7, 100);
        serve(&mut app, &mut storage, &mut out);
        assert_eq!(app.project(), 1);
        assert!(!app.is_modified());

        // Without edits a tap on an empty slot gives an empty project, immediately.
        tap(&mut app, &mut out, 0, 7, 100);
        serve(&mut app, &mut storage, &mut out);
        assert_eq!(app.project(), 0);
        assert!(drum_step(&app, 0, 0, 0).is_empty());
        button(&mut app, &mut out, Button::Browse);

        // While playing, Bank Select + Program Change (as the Drop sends them)
        // load project 3 and its scene 2 exactly on the next bar line.
        button(&mut app, &mut out, Button::Play);
        run(&mut app, &mut out, 0, 700_000);
        serve(&mut app, &mut storage, &mut out);
        app.on_midi_in(&MidiMessage::ControlChange { channel: 15, controller: 0, value: 2 }, 0, &mut out).unwrap();
        app.on_midi_in(&MidiMessage::ProgramChange { channel: 15, program: 1 }, 0, &mut out).unwrap();
        assert_eq!(app.take_request(), None, "not before the bar line");
        assert_eq!(app.project(), 0);
        run(&mut app, &mut out, 700_500, 2_500_000);
        assert!(app.seq.ticks() <= crate::seq::TICKS_PER_BAR, "playback waits at the bar line for the load");
        serve(&mut app, &mut storage, &mut out);
        assert_eq!(app.project(), 2);
        assert!(app.seq.is_playing());
        assert!(app.seq.tracks.iter().all(|t| t.active() == 1), "scene 2 of the new project");
        app.seq.cue_scene(0);
        assert_eq!(drum_step(&app, 0, 0, 0).velocity, 100, "project A is back");
        app.render(&mut push).unwrap();

        // Storage failures are reported, not fatal.
        storage.fail = true;
        app.save_project(5, &mut storage);
        assert_eq!(app.project(), 2);
        assert_eq!(app.message, Some("SAVE FAILED - project not stored"));
    }

    #[test]
    fn each_mode_has_its_own_screen_with_a_title_bar() {
        use crate::push::display::glyph::FULL_BLOCK;
        let mut app = Box::new(App::new());
        let mut out = Capture::default();
        let text = |app: &App, line: usize| {
            let mut d = Display::new();
            app.render_display(&mut d);
            String::from_utf8_lossy(d.line(line)).replace(FULL_BLOCK as char, "#")
        };
        // Normal screen: encoder parameters, no title bar.
        assert!(text(&app, 0).starts_with("Length   Channel"));
        assert!(text(&app, 3).starts_with(">Drum1<"));

        button(&mut app, &mut out, Button::Browse);
        assert!(text(&app, 0).starts_with("####") && text(&app, 0).contains(" PROJECT "));
        for line in 1..4 {
            assert!(!text(&app, line).contains("Length") && !text(&app, line).contains("Drum1"));
        }
        // Encoders and track buttons do nothing here.
        turn(&mut app, &mut out, 0, 5);
        button(&mut app, &mut out, Button::Lower(3));
        assert_eq!((app.seq.tracks[0].pat().length, app.selected_track()), (32, 0));
        button(&mut app, &mut out, Button::Browse);

        button(&mut app, &mut out, Button::Session);
        assert!(text(&app, 0).contains(" SESSION  project 1 "));
        assert!(text(&app, 2).starts_with(" P1"));
        turn(&mut app, &mut out, 0, 5);
        assert_eq!(app.seq.tracks[0].pat().length, 32);
        button(&mut app, &mut out, Button::Session);

        button(&mut app, &mut out, Button::Scales);
        assert!(text(&app, 0).contains(" GLOBAL SCALE "));
        assert!(text(&app, 1).starts_with("Root     Scale"));
        assert!(text(&app, 2).starts_with("C        Minor"));
        button(&mut app, &mut out, Button::Scales);

        down(&mut app, &mut out, 0, 7, 100);
        assert!(text(&app, 0).contains(" STEP EDIT  step 1 "));
        assert!(text(&app, 1).starts_with("Velocity Length  Nudge    Chance"));
        // A parameter moved away from its starting value is named in capitals.
        turn(&mut app, &mut out, 3, -10);
        assert!(text(&app, 1).starts_with("Velocity Length  Nudge    CHANCE"));
        assert!(text(&app, 2).contains("90%"));
        turn(&mut app, &mut out, 3, 10);
        assert!(text(&app, 1).starts_with("Velocity Length  Nudge    Chance"));
        up(&mut app, &mut out, 0, 7);
        // Back on the normal screen nothing of a title bar is left.
        assert!(!text(&app, 0).contains('#'));
    }

    #[test]
    fn setup_screen_settings_and_track_types() {
        use crate::seq::project::tests::MemStorage;
        let mut app = Box::new(App::new());
        let mut out = Capture::default();
        let mut storage = MemStorage::default();
        let mut d = Display::new();
        button(&mut app, &mut out, Button::Device);
        turn(&mut app, &mut out, 0, -6); // control channel 16 -> 10
        turn(&mut app, &mut out, 1, 1); // Bar -> Beat
        assert_eq!((app.control_channel, app.seq.quantize), (9, Quantize::Beat));
        app.render_display(&mut d);
        assert!(String::from_utf8_lossy(d.line(2)).starts_with("10       Beat"));
        assert_eq!(app.take_request(), None, "settings are saved when the screen is left");

        // Pad colours: note hue and grid brightness, previewed on the top row.
        assert_eq!((app.setup_color(Pad { x: 1, y: 7 }), app.setup_color(Pad { x: 0, y: 7 })), (Rgb::YELLOW, Rgb::DARK_GREY));
        assert_eq!(app.setup_color(Pad { x: 5, y: 7 }), Rgb::OFF);
        turn(&mut app, &mut out, 3, 3); // Yellow -> Spring
        turn(&mut app, &mut out, 4, 2); // Dark -> Bright
        assert_eq!(app.setup_color(Pad { x: 1, y: 7 }), Rgb::SPRING);
        assert_eq!(app.setup_color(Pad { x: 3, y: 7 }), Rgb::SPRING.dimmer());
        assert_eq!((app.setup_color(Pad { x: 4, y: 7 }), app.setup_color(Pad { x: 5, y: 7 })), (Rgb::GREY, Rgb::DARK_GREY));
        app.render_display(&mut d);
        assert!(String::from_utf8_lossy(d.line(2)).contains("Spring  Bright   Dimmed"));
        turn(&mut app, &mut out, 5, 1); // soft notes as bright as loud ones
        assert_eq!(app.setup_color(Pad { x: 3, y: 7 }), Rgb::SPRING);
        app.render_display(&mut d);
        assert!(String::from_utf8_lossy(d.line(2)).contains("Bright   Full"));

        // Track types are on the second page; on the first the buttons do nothing.
        button(&mut app, &mut out, Button::Lower(7));
        assert_eq!(app.seq.tracks[7].kind(), TrackKind::Melodic);
        app.render_display(&mut d);
        assert!(!String::from_utf8_lossy(d.line(3)).contains("Melodic"), "no track types on the settings page");
        button(&mut app, &mut out, Button::Right);
        app.render_display(&mut d);
        assert!(String::from_utf8_lossy(d.line(0)).contains(" SETUP 2/2   TRACK TYPES "));
        assert!(String::from_utf8_lossy(d.line(3)).contains("Melodic"));
        assert_eq!(app.setup_color(Pad { x: 1, y: 7 }), Rgb::OFF, "no colour preview on this page");
        // Lower buttons switch the type of empty tracks only.
        button(&mut app, &mut out, Button::Lower(7));
        assert_eq!(app.seq.tracks[7].kind(), TrackKind::Drum);
        assert_eq!(app.selected_track(), 0, "no track selection on this screen");
        button(&mut app, &mut out, Button::Device);
        tap(&mut app, &mut out, 0, 7, 100);
        button(&mut app, &mut out, Button::Device);
        app.render_display(&mut d);
        assert!(String::from_utf8_lossy(d.line(0)).contains(" SETUP 1/2 "), "always opens on the first page");
        button(&mut app, &mut out, Button::Right);
        button(&mut app, &mut out, Button::Lower(0));
        assert_eq!(app.seq.tracks[0].kind(), TrackKind::Drum, "track with notes keeps its type");
        assert!(app.message.is_some());
        button(&mut app, &mut out, Button::Device);

        assert_eq!(app.take_request(), Some(Request::SaveSettings));
        app.save_settings(&mut storage);
        assert_eq!(app.take_request(), None);
        // A fresh start picks the settings up again; they are not part of a project.
        let mut fresh = Box::new(App::new());
        fresh.load_settings(&mut storage);
        assert_eq!((fresh.control_channel, fresh.seq.quantize), (9, Quantize::Beat));
        assert_eq!((fresh.note_hue, fresh.grid, fresh.show_velocity), (5, Grid::Bright, false));
        // Program Change is now obeyed on channel 10 only.
        fresh.on_midi_in(&MidiMessage::ProgramChange { channel: 15, program: 2 }, 0, &mut out).unwrap();
        assert_eq!(fresh.seq.tracks[0].active(), 0);
        fresh.on_midi_in(&MidiMessage::ProgramChange { channel: 9, program: 2 }, 0, &mut out).unwrap();
        assert_eq!(fresh.seq.tracks[0].active(), 2);
    }

    #[test]
    fn generator_workflow() {
        let mut app = Box::new(App::new());
        let mut out = Capture::default();
        let mut d = Display::new();
        let title = |app: &App, d: &mut Display| {
            app.render_display(d);
            String::from_utf8_lossy(d.line(0)).into_owned()
        };
        let count = |app: &App| match &app.seq.tracks[4].pat().data {
            PatternData::Generative(g) => (0..32).filter(|&s| !g.playable(s).step.is_empty()).count(),
            PatternData::Melodic(p) => (0..32).filter(|&s| !p.step(s).step.is_empty()).count(),
            PatternData::Drum(_) => 0,
        };

        // Not on drum tracks, not on patterns that already have notes.
        button(&mut app, &mut out, Button::Automation);
        assert!(app.generator().is_none() && app.message.is_some());
        button(&mut app, &mut out, Button::Lower(4));
        tap(&mut app, &mut out, 0, 0, 100);
        button(&mut app, &mut out, Button::Automation);
        assert!(app.generator().is_none());
        tap(&mut app, &mut out, 0, 0, 100); // remove the note again
        out.0.clear();

        // On an empty melodic pattern the generator takes over the screen.
        button(&mut app, &mut out, Button::Automation);
        assert!(title(&app, &mut d).contains(" GENERATOR 1/3 NOTES  track 5  pattern 1 "));
        assert_eq!(count(&app), 5, "default: five pulses");
        // Out turns to the shape page: other parameters on the same encoders.
        button(&mut app, &mut out, Button::Out);
        assert!(title(&app, &mut d).contains(" GENERATOR 2/3 SHAPE "));
        turn_coarse(&mut app, &mut out, 0, -1); // velocity 90 -> 80
        turn_coarse(&mut app, &mut out, 1, 1); // accent 50 -> 66
        let g = app.generator().unwrap();
        assert_eq!((g.velocity, g.accent, g.pulses), (80, 66, 5));
        assert_eq!(app.seq.tracks[4].pat().length, 32, "the notes page is not touched");
        let first = (0..32).find(|&s| !g.step(s).step.is_empty()).unwrap();
        assert_eq!((first, g.step(first).step.velocity), (0, 106), "the melody follows at once: 80 plus 66 % of the accent");
        turn_coarse(&mut app, &mut out, 0, 1);
        turn_coarse(&mut app, &mut out, 1, -1);
        // And once more to the motif page.
        button(&mut app, &mut out, Button::Out);
        assert!(title(&app, &mut d).contains(" GENERATOR 3/3 MOTIF "));
        turn(&mut app, &mut out, 0, 3); // Off -> 4 notes
        turn(&mut app, &mut out, 5, 1); // Solo -> Call
        turn(&mut app, &mut out, 2, -2);
        let g = app.generator().unwrap();
        assert_eq!((g.motif, g.role, g.sequence), (4, Role::Call, -2));
        turn(&mut app, &mut out, 0, -3);
        turn(&mut app, &mut out, 5, -1);
        turn(&mut app, &mut out, 2, 2);
        assert_eq!(app.generator().unwrap().motif, 0, "below two notes the motif is off");
        button(&mut app, &mut out, Button::Out);
        assert!(title(&app, &mut d).contains(" 3/3 "), "no page after the last");
        button(&mut app, &mut out, Button::In);
        button(&mut app, &mut out, Button::In);
        assert!(title(&app, &mut d).contains(" GENERATOR 1/3 NOTES "));
        // Encoders 1-8 are the generator parameters.
        turn(&mut app, &mut out, 1, 3);
        assert_eq!(count(&app), 8);
        turn_coarse(&mut app, &mut out, 0, -1); // steps 32 -> 24
        assert_eq!(app.seq.tracks[4].pat().length, 24);
        turn_coarse(&mut app, &mut out, 6, 2); // evolve 0 -> 25
        assert_eq!(app.generator().unwrap().evolve, 25);
        turn_coarse(&mut app, &mut out, 6, -2);

        // New gives another melody with the same rhythm.
        let melody = |app: &App| {
            let g = app.generator().unwrap();
            (0..24).map(|s| g.step(s).pitches[0].0).collect::<Vec<_>>()
        };
        let before = melody(&app);
        button(&mut app, &mut out, Button::New);
        assert_ne!(melody(&app), before);
        assert_eq!(count(&app), 8);

        // A pad in a note's column drops that note; pads elsewhere do nothing.
        tap(&mut app, &mut out, 0, 5, 100);
        assert_eq!(count(&app), 7);
        tap(&mut app, &mut out, 1, 5, 100);
        assert_eq!(count(&app), 7, "step 2 has no note");
        assert!(out.0.is_empty(), "generator pads do not audition");

        // Octave up moves the melody, and it plays.
        let low = app.generator().unwrap().base;
        button(&mut app, &mut out, Button::OctaveUp);
        assert_eq!(app.generator().unwrap().base, low + 7);
        button(&mut app, &mut out, Button::Play);
        run(&mut app, &mut out, 0, 3_100_000); // 24 steps = 3 s at 120 BPM
        button(&mut app, &mut out, Button::Play);
        assert_eq!(note_ons(&out).len(), 7, "one loop; the dropped first step stays silent in the next");
        assert!(note_ons(&out).iter().all(|m| m[0] == 0x94 && m[1] >= 60));

        // Fixed Length freezes it into ordinary notes with the same content.
        button(&mut app, &mut out, Button::FixedLength);
        assert!(app.generator().is_none());
        assert!(matches!(app.seq.tracks[4].pat().data, PatternData::Melodic(_)));
        assert_eq!(count(&app), 7);
        assert!(!title(&app, &mut d).contains("GENERATOR"));
        let mut push = Push::new(Capture::default());
        app.render(&mut push).unwrap();
    }

    #[test]
    fn undo_restores_the_pattern_before_the_last_gesture() {
        let mut app = Box::new(App::new());
        let mut out = Capture::default();
        button(&mut app, &mut out, Button::Undo);
        assert_eq!(app.message, Some("Nothing to undo"));

        // A tap is a gesture; undo takes the note away, undo again brings it back.
        tap(&mut app, &mut out, 2, 7, 100);
        tap(&mut app, &mut out, 5, 7, 100);
        assert!(!drum_step(&app, 0, 0, 5).is_empty());
        button(&mut app, &mut out, Button::Undo);
        assert!(drum_step(&app, 0, 0, 5).is_empty(), "the last tap is undone");
        assert!(!drum_step(&app, 0, 0, 2).is_empty(), "the one before stays");
        button(&mut app, &mut out, Button::Undo);
        assert!(!drum_step(&app, 0, 0, 5).is_empty(), "redo");

        // One touch of an encoder with all its turning is one gesture.
        let length = app.seq.tracks[0].pat().length;
        turn_coarse(&mut app, &mut out, 0, -2);
        assert_ne!(app.seq.tracks[0].pat().length, length);
        button(&mut app, &mut out, Button::Undo);
        assert_eq!(app.seq.tracks[0].pat().length, length);
        assert!(!drum_step(&app, 0, 0, 5).is_empty(), "only the encoder gesture is undone");

        // Things that do not edit the pattern leave the undo state alone.
        button(&mut app, &mut out, Button::Undo); // redo: short again
        button(&mut app, &mut out, Button::Shift);
        button(&mut app, &mut out, Button::Play);
        button(&mut app, &mut out, Button::Undo);
        assert_eq!(app.seq.tracks[0].pat().length, length);

        // Session view: clearing a pattern with Delete + pad can be undone.
        button(&mut app, &mut out, Button::Session);
        app.on_push_event(PushEvent::ButtonPressed(Button::Delete), &mut out).unwrap();
        tap(&mut app, &mut out, 0, 7, 100);
        app.on_push_event(PushEvent::ButtonReleased(Button::Delete), &mut out).unwrap();
        assert!(app.seq.tracks[0].patterns[0].is_empty());
        button(&mut app, &mut out, Button::Undo);
        assert!(!app.seq.tracks[0].patterns[0].is_empty());

        // A loaded project starts without undo history.
        let mut storage = crate::seq::project::tests::MemStorage::default();
        app.load_project(3, &mut storage, &mut out).unwrap();
        button(&mut app, &mut out, Button::Undo);
        assert_eq!(app.message, Some("Nothing to undo"));
    }

    #[test]
    fn platform_status_on_the_display() {
        let mut app = App::new();
        let mut out = Capture::default();
        let mut d = Display::new();
        let line = |d: &Display, n| String::from_utf8_lossy(d.line(n)).into_owned();
        app.set_platform_info("Axoloti abc1234");
        app.set_storage_problem(Some("NO SD CARD"));
        app.notify("UPDATE FAILED");
        assert!(app.take_dirty());
        app.render_display(&mut d);
        assert!(line(&d, 2).starts_with("UPDATE FAILED"), "a notice shows on the normal screen");
        button(&mut app, &mut out, Button::Browse);
        app.render_display(&mut d);
        assert!(line(&d, 2).starts_with("NO SD CARD"), "the storage problem replaces the hint");
        app.set_storage_problem(None);
        app.render_display(&mut d);
        assert!(line(&d, 2).starts_with("Tap pad"));
        button(&mut app, &mut out, Button::Browse);
        button(&mut app, &mut out, Button::Device);
        app.render_display(&mut d);
        assert!(line(&d, 0).contains(" SETUP 1/2   Axoloti abc1234 "));
    }

    #[test]
    fn background_storage_hooks() {
        use crate::seq::project::tests::MemStorage;
        let mut app = Box::new(App::new());
        let mut out = Capture::default();
        let mut storage = MemStorage::default();
        // A load that waits for the bar line can be seen ahead of its request.
        button(&mut app, &mut out, Button::Play);
        run(&mut app, &mut out, 0, 100_000);
        button(&mut app, &mut out, Button::Browse);
        tap(&mut app, &mut out, 2, 7, 100);
        assert_eq!(app.pending_load(), Some(2));
        assert_eq!(app.take_request(), None, "not due before the bar line");
        run(&mut app, &mut out, 100_500, 2_100_000);
        assert_eq!(app.take_request(), Some(Request::LoadProject(2)));
        assert_eq!(app.pending_load(), None);
        // A save reported as done that later fails makes the project unsaved again.
        app.save_project(4, &mut storage);
        assert!(!app.is_modified());
        app.storage_failed("SAVE FAILED");
        assert!(app.is_modified());
        assert_eq!(app.message, Some("SAVE FAILED"));
    }

    #[test]
    fn mute_row_shows_pattern_progress_while_playing() {
        let mut app = App::new();
        let mut out = Capture::default();
        let led = |app: &App, i: u8| {
            let mut push = Push::new(Capture::default());
            app.render(&mut push).unwrap();
            let cc = Button::Upper(i).cc();
            push.out().0.iter().rev().find(|m| m.len() == 3 && m[0] == 0xB0 && m[1] == cc).map(|m| m[2])
        };
        let length = app.seq.tracks[0].pat().length as usize;
        button(&mut app, &mut out, Button::Upper(7)); // mute track 8
        assert_eq!(app.cycle_progress(), None);
        assert_eq!(led(&app, 5), Some(BiLed::on(BiColor::Green).value()), "stopped: plain mute state");
        button(&mut app, &mut out, Button::Play);
        // Run until the selected track is half way through its pattern.
        let mut t = 0;
        while app.seq.position(0) != Some(length / 2) {
            run(&mut app, &mut out, t, t + 500);
            t += 1000;
            assert!(t < 60_000_000);
        }
        assert_eq!(app.cycle_progress(), Some(4), "the row covers the whole pattern, whatever its length");
        for view in 0..2 {
            assert_eq!(led(&app, 0), Some(BiLed::on(BiColor::Green).value()), "view {view}");
            assert_eq!(led(&app, 4), Some(BiLed::on(BiColor::Green).value()));
            assert_eq!(led(&app, 5), Some(BiLed::dim(BiColor::Green).value()));
            assert_eq!(led(&app, 7), Some(BiLed::dim(BiColor::Red).value()), "muted stays red");
            button(&mut app, &mut out, Button::Session); // same in the session view
        }
        // Stopped: plain mute state again.
        button(&mut app, &mut out, Button::Play);
        assert_eq!(led(&app, 5), Some(BiLed::on(BiColor::Green).value()));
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
        tap(&mut app, &mut out, 3, 7, 127);
        app.render(&mut push).unwrap();
        assert_eq!(
            &push.out().0[first..],
            &[
                vec![0x90, Pad::new(3, 7).note(), Rgb::YELLOW.value()],
                // There is something to undo now.
                vec![0xB0, Button::Undo.cc(), MonoLed::DIM.value()],
            ]
        );
        // Every track type renders, also in the scale view and while holding a step.
        button(&mut app, &mut out, Button::Lower(5));
        down(&mut app, &mut out, 1, 1, 100);
        app.render(&mut push).unwrap();
        up(&mut app, &mut out, 1, 1);
        button(&mut app, &mut out, Button::Scales);
        app.render(&mut push).unwrap();
    }
}
