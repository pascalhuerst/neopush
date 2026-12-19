//! The sequencer engine: pattern data and tick driven playback.
//!
//! Eight tracks, each either a drum track (16 sounds x steps) or a melodic
//! track (up to four scale-relative notes per step). The engine knows
//! nothing about MIDI ports or the Push; it turns ticks into [`NoteEvent`]s
//! which the caller routes to the track's output.

pub mod generate;
pub mod project;

use crate::clock::PPQN;
use crate::scale::{Pitch, Scale, ScaleKind};
use generate::GenPattern;

pub const TRACKS: usize = 8;
/// Sounds per drum track.
pub const LANES: usize = 16;
pub const MAX_STEPS: usize = 64;
/// Patterns per track. A scene is the same pattern number on every track.
pub const PATTERNS: usize = 8;
/// Notes a melodic step can hold.
pub const CHORD: usize = 4;
/// Ticks of a sixteenth note, the default step.
pub const TICKS_PER_STEP: u32 = PPQN / 4;
/// Pattern changes are quantised to bars of four quarter notes.
pub const TICKS_PER_BAR: u32 = PPQN * 4;
/// Largest swing, in ticks at sixteenth resolution: half a step.
pub const MAX_SWING: u8 = (TICKS_PER_STEP / 2) as u8;
/// Largest nudge in ticks, either direction. Clamped to less than a step
/// at finer resolutions.
pub const MAX_NUDGE: i8 = (TICKS_PER_STEP / 2) as i8 - 1;

/// When a pattern, scene or project change takes effect while playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantize {
    /// At the next bar line (4/4).
    Bar,
    /// At the next quarter note.
    Beat,
    /// At once; the new pattern starts from its first step.
    Instant,
}

impl Quantize {
    pub const ALL: [Quantize; 3] = [Quantize::Bar, Quantize::Beat, Quantize::Instant];

    pub const fn ticks(self) -> u32 {
        match self {
            Quantize::Bar => TICKS_PER_BAR,
            Quantize::Beat => PPQN,
            Quantize::Instant => 1,
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Quantize::Bar => "Bar",
            Quantize::Beat => "Beat",
            Quantize::Instant => "Instant",
        }
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&q| q == self).unwrap_or(0)
    }
}

/// How long one step of a pattern is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Quarter,
    QuarterTriplet,
    Eighth,
    EighthTriplet,
    Sixteenth,
    SixteenthTriplet,
    ThirtySecond,
    ThirtySecondTriplet,
}

impl Resolution {
    /// In the order of the Push's scene buttons, top to bottom.
    pub const ALL: [Resolution; 8] = [
        Resolution::Quarter, Resolution::QuarterTriplet, Resolution::Eighth,
        Resolution::EighthTriplet, Resolution::Sixteenth, Resolution::SixteenthTriplet,
        Resolution::ThirtySecond, Resolution::ThirtySecondTriplet,
    ];

    pub const fn ticks(self) -> u32 {
        match self {
            Resolution::Quarter => PPQN,
            Resolution::QuarterTriplet => PPQN * 2 / 3,
            Resolution::Eighth => PPQN / 2,
            Resolution::EighthTriplet => PPQN / 3,
            Resolution::Sixteenth => PPQN / 4,
            Resolution::SixteenthTriplet => PPQN / 6,
            Resolution::ThirtySecond => PPQN / 8,
            Resolution::ThirtySecondTriplet => PPQN / 12,
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Resolution::Quarter => "1/4",
            Resolution::QuarterTriplet => "1/4t",
            Resolution::Eighth => "1/8",
            Resolution::EighthTriplet => "1/8t",
            Resolution::Sixteenth => "1/16",
            Resolution::SixteenthTriplet => "1/16t",
            Resolution::ThirtySecond => "1/32",
            Resolution::ThirtySecondTriplet => "1/32t",
        }
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&r| r == self).unwrap_or(4)
    }
}
/// Simultaneously sounding notes per track.
const VOICES: usize = 16;

/// Where a track sends its notes. CV/gate and trigger outputs come later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// MIDI channel `0..16`.
    Midi { channel: u8 },
}

/// A note the engine wants played. `velocity == 0` means note off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteEvent {
    pub track: u8,
    pub note: u8,
    pub velocity: u8,
    /// Where the track wants this note sent.
    pub output: Output,
}

/// The per-step parameters shared by all track types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// `1..=127`, 0 = the step is empty.
    pub velocity: u8,
    /// Note length in quarters of a step, `1..=255`.
    pub length: u8,
    /// Offset from the grid in ticks, `-MAX_NUDGE..=MAX_NUDGE`.
    pub nudge: i8,
    /// Chance to play in percent, `0..=100`.
    pub probability: u8,
}

impl Step {
    pub const EMPTY: Step = Step { velocity: 0, length: 2, nudge: 0, probability: 100 };

    pub const fn new(velocity: u8, length: u8) -> Self {
        Step { velocity, length, nudge: 0, probability: 100 }
    }
    pub const fn is_empty(&self) -> bool {
        self.velocity == 0
    }
    pub fn set_velocity(&mut self, v: i32) {
        self.velocity = v.clamp(1, 127) as u8;
    }
    pub fn set_length(&mut self, v: i32) {
        self.length = v.clamp(1, 255) as u8;
    }
    pub fn set_nudge(&mut self, v: i32) {
        self.nudge = v.clamp(-(MAX_NUDGE as i32), MAX_NUDGE as i32) as i8;
    }
    pub fn set_probability(&mut self, v: i32) {
        self.probability = v.clamp(0, 100) as u8;
    }
}

#[derive(Clone, PartialEq)]
pub struct DrumPattern {
    /// MIDI note of each sound.
    pub notes: [u8; LANES],
    /// Bit per sound.
    pub lane_muted: u16,
    steps: [[Step; MAX_STEPS]; LANES],
}

impl DrumPattern {
    /// Default note length: half a step.
    pub const DEFAULT_LENGTH: u8 = 2;

    pub const fn new() -> Self {
        let mut notes = [0u8; LANES];
        let mut i = 0;
        while i < LANES {
            notes[i] = 36 + i as u8; // General MIDI drum map starts at C1
            i += 1;
        }
        Self { notes, lane_muted: 0, steps: [[Step::EMPTY; MAX_STEPS]; LANES] }
    }
    pub fn step(&self, lane: usize, step: usize) -> &Step {
        &self.steps[lane][step]
    }
    pub fn step_mut(&mut self, lane: usize, step: usize) -> &mut Step {
        &mut self.steps[lane][step]
    }
    pub fn clear_lane(&mut self, lane: usize) {
        self.steps[lane] = [Step::EMPTY; MAX_STEPS];
    }
    pub fn lane_has_steps(&self, lane: usize, length: usize) -> bool {
        self.steps[lane][..length].iter().any(|s| !s.is_empty())
    }
    pub fn is_empty(&self) -> bool {
        self.steps.iter().flatten().all(|s| s.is_empty())
    }
    pub fn is_lane_muted(&self, lane: usize) -> bool {
        self.lane_muted & (1 << lane) != 0
    }
    pub fn toggle_lane_mute(&mut self, lane: usize) {
        self.lane_muted ^= 1 << lane;
    }
}

impl Default for DrumPattern {
    fn default() -> Self {
        Self::new()
    }
}

/// One step of a melodic track: shared parameters plus up to [`CHORD`] pitches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MelodicStep {
    pub step: Step,
    pub pitches: [Pitch; CHORD],
}

impl MelodicStep {
    pub const EMPTY: MelodicStep = MelodicStep { step: Step::EMPTY, pitches: [Pitch::NONE; CHORD] };

    pub fn has(&self, pitch: Pitch) -> bool {
        !self.step.is_empty() && self.pitches.contains(&pitch)
    }
    /// Adds a pitch; returns false if the step is full.
    pub fn add(&mut self, pitch: Pitch, velocity: u8) -> bool {
        if self.step.is_empty() {
            *self = MelodicStep::EMPTY;
            self.step = Step::new(velocity.clamp(1, 127), MelodicPattern::DEFAULT_LENGTH);
        }
        match self.pitches.iter_mut().find(|p| p.is_none()) {
            Some(slot) => {
                *slot = pitch;
                true
            }
            None => false,
        }
    }
    /// Removes a pitch; the step becomes empty when the last one goes.
    pub fn remove(&mut self, pitch: Pitch) {
        for p in self.pitches.iter_mut().filter(|p| **p == pitch) {
            *p = Pitch::NONE;
        }
        if self.pitches.iter().all(|p| p.is_none()) {
            *self = MelodicStep::EMPTY;
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct MelodicPattern {
    steps: [MelodicStep; MAX_STEPS],
}

impl MelodicPattern {
    /// Default note length: one full step.
    pub const DEFAULT_LENGTH: u8 = 4;

    pub const fn new() -> Self {
        Self { steps: [MelodicStep::EMPTY; MAX_STEPS] }
    }
    pub fn step(&self, step: usize) -> &MelodicStep {
        &self.steps[step]
    }
    pub fn step_mut(&mut self, step: usize) -> &mut MelodicStep {
        &mut self.steps[step]
    }
    pub fn is_empty(&self) -> bool {
        self.steps.iter().all(|s| s.step.is_empty())
    }
}

impl Default for MelodicPattern {
    fn default() -> Self {
        Self::new()
    }
}

/// The notes of a pattern; the variant is the track type.
// No allocator, so the large variant cannot be boxed; every pattern reserves
// the space of a drum pattern.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq)]
pub enum PatternData {
    Drum(DrumPattern),
    Melodic(MelodicPattern),
    /// A melodic pattern computed by the generator. Lives on melodic tracks.
    Generative(GenPattern),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Drum,
    Melodic,
}

/// One pattern of a track: its notes plus loop length and step resolution.
#[derive(Clone, PartialEq)]
pub struct Pattern {
    /// Loop length in steps, `1..=MAX_STEPS`.
    pub length: u16,
    pub resolution: Resolution,
    pub data: PatternData,
}

impl Pattern {
    pub const fn new(kind: TrackKind) -> Self {
        Self {
            length: 32,
            resolution: Resolution::Sixteenth,
            data: match kind {
                TrackKind::Drum => PatternData::Drum(DrumPattern::new()),
                TrackKind::Melodic => PatternData::Melodic(MelodicPattern::new()),
            },
        }
    }
    pub fn set_length(&mut self, length: i32) {
        self.length = length.clamp(1, MAX_STEPS as i32) as u16;
    }
    pub fn is_empty(&self) -> bool {
        match &self.data {
            PatternData::Drum(p) => p.is_empty(),
            PatternData::Melodic(p) => p.is_empty(),
            PatternData::Generative(_) => false,
        }
    }
    /// The shared parameters of a manually entered step, if the pattern has
    /// such steps. `lane` is ignored for melodic patterns.
    pub fn step_params_mut(&mut self, lane: usize, step: usize) -> Option<&mut Step> {
        match &mut self.data {
            PatternData::Drum(p) => Some(p.step_mut(lane, step)),
            PatternData::Melodic(p) => Some(&mut p.step_mut(step).step),
            PatternData::Generative(_) => None,
        }
    }
    pub fn step_params(&self, lane: usize, step: usize) -> &Step {
        match &self.data {
            PatternData::Drum(p) => p.step(lane, step),
            PatternData::Melodic(p) => &p.step(step).step,
            PatternData::Generative(p) => &p.step(step).step,
        }
    }
}

#[derive(Clone, Copy)]
struct Voice {
    note: u8,
    /// Remaining ticks, 0 = free.
    left: u16,
}

/// A track: a fixed type, an output and [`PATTERNS`] patterns of which one
/// is active (playing and being edited).
#[derive(Clone)]
pub struct Track {
    pub output: Output,
    pub muted: bool,
    /// Performance control: thins the track out. Every step's probability
    /// is scaled by this, `0..=100` percent. Not part of a project.
    pub density: u8,
    pub patterns: [Pattern; PATTERNS],
    active: u8,
    /// Pattern to switch to at the next bar line.
    cued: Option<u8>,
    /// Tick at which the active pattern started.
    origin: u32,
    voices: [Voice; VOICES],
}

impl Track {
    pub const fn new(kind: TrackKind, channel: u8) -> Self {
        Self {
            output: Output::Midi { channel },
            muted: false,
            density: 100,
            patterns: [
                Pattern::new(kind), Pattern::new(kind), Pattern::new(kind), Pattern::new(kind),
                Pattern::new(kind), Pattern::new(kind), Pattern::new(kind), Pattern::new(kind),
            ],
            active: 0,
            cued: None,
            origin: 0,
            voices: [Voice { note: 0, left: 0 }; VOICES],
        }
    }

    pub fn kind(&self) -> TrackKind {
        match self.patterns[0].data {
            PatternData::Drum(_) => TrackKind::Drum,
            PatternData::Melodic(_) | PatternData::Generative(_) => TrackKind::Melodic,
        }
    }
    /// Changes the track type. Only possible while every pattern of the
    /// track is empty, because the pattern data is type specific.
    pub fn set_kind(&mut self, kind: TrackKind) -> bool {
        if self.patterns.iter().any(|p| !p.is_empty()) {
            return false;
        }
        if kind == self.kind() {
            return true;
        }
        for pattern in self.patterns.iter_mut() {
            let (length, resolution) = (pattern.length, pattern.resolution);
            *pattern = Pattern::new(kind);
            pattern.length = length;
            pattern.resolution = resolution;
        }
        true
    }
    /// Index of the active pattern.
    pub fn active(&self) -> usize {
        self.active as usize
    }
    /// Index of the pattern waiting for the next bar line, if any.
    pub fn cued(&self) -> Option<usize> {
        self.cued.map(|c| c as usize)
    }
    /// The active pattern.
    pub fn pat(&self) -> &Pattern {
        &self.patterns[self.active as usize]
    }
    pub fn pat_mut(&mut self) -> &mut Pattern {
        &mut self.patterns[self.active as usize]
    }
    /// True while the sequencer is sounding this MIDI note on the track.
    pub fn is_sounding(&self, note: u8) -> bool {
        self.voices.iter().any(|v| v.left > 0 && v.note == note)
    }
}

/// Starts a note on a track, handling retriggers and voice stealing.
fn fire(
    track: u8,
    output: Output,
    voices: &mut [Voice; VOICES],
    note: u8,
    velocity: u8,
    ticks: u16,
    out: &mut impl FnMut(NoteEvent),
) {
    let slot = match voices.iter().position(|v| v.left > 0 && v.note == note) {
        Some(i) => Some(i), // retrigger
        None => voices.iter().position(|v| v.left == 0),
    };
    // All voices busy: steal the one that would end first.
    let slot = slot.unwrap_or_else(|| {
        (0..VOICES).min_by_key(|&i| voices[i].left).unwrap_or(0)
    });
    if voices[slot].left > 0 {
        out(NoteEvent { track, note: voices[slot].note, velocity: 0, output });
    }
    voices[slot] = Voice { note, left: ticks };
    out(NoteEvent { track, note, velocity, output });
}

const DEFAULT_SCALE: Scale = Scale::new(0, ScaleKind::Minor);

/// Track type of an empty project.
const fn default_kind(track: usize) -> TrackKind {
    if track < 4 { TrackKind::Drum } else { TrackKind::Melodic }
}

pub struct Sequencer {
    pub tracks: [Track; TRACKS],
    /// The global scale all melodic tracks play in.
    pub scale: Scale,
    /// Delay of every second step in ticks, `0..=MAX_SWING`.
    pub swing: u8,
    /// Performance control: moves every melodic note by this many scale
    /// notes (it stays in the scale). Not part of a project.
    pub transpose: i8,
    /// When pattern changes apply. A device setting, not part of the project.
    pub quantize: Quantize,
    playing: bool,
    tick: u32,
    rng: u32,
}

impl Default for Sequencer {
    fn default() -> Self {
        Self::new()
    }
}

impl Sequencer {
    /// An empty project: tracks 1-4 are drum tracks, 5-8 melodic, on MIDI
    /// channels 1-8.
    pub const fn new() -> Self {
        Self {
            tracks: [
                Track::new(default_kind(0), 0), Track::new(default_kind(1), 1),
                Track::new(default_kind(2), 2), Track::new(default_kind(3), 3),
                Track::new(default_kind(4), 4), Track::new(default_kind(5), 5),
                Track::new(default_kind(6), 6), Track::new(default_kind(7), 7),
            ],
            scale: DEFAULT_SCALE,
            swing: 0,
            transpose: 0,
            quantize: Quantize::Bar,
            playing: false,
            tick: 0,
            rng: 0x2545_F491,
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }
    /// Ticks processed since the last start.
    pub fn ticks(&self) -> u32 {
        self.tick
    }
    /// Seeds the random generator used for step probability.
    pub fn seed(&mut self, seed: u32) {
        self.rng = seed | 1;
    }

    /// Starts playback from the beginning.
    pub fn start(&mut self) {
        self.locate(0);
        self.playing = true;
    }
    /// Moves the playhead to a position in sixteenth notes (MIDI Song
    /// Position). All patterns are aligned to the start of the song.
    pub fn locate(&mut self, sixteenths: u32) {
        self.tick = sixteenths * TICKS_PER_STEP;
        for track in self.tracks.iter_mut() {
            track.origin = 0;
            if let Some(next) = track.cued.take() {
                track.active = next;
            }
        }
    }

    /// Recomputes every generative pattern. Call after changing generator
    /// parameters, a pattern length or the scale.
    pub fn refresh_generated(&mut self) {
        let scale = self.scale;
        for pattern in self.tracks.iter_mut().flat_map(|t| t.patterns.iter_mut()) {
            let length = pattern.length as usize;
            if let PatternData::Generative(g) = &mut pattern.data {
                g.generate(length, &scale);
            }
        }
    }

    /// Asks a track to switch to another pattern. While playing the switch
    /// happens on the next bar line, or right away if the bar has only just
    /// begun (so a change sent exactly on the bar line is not a bar late).
    pub fn cue(&mut self, track: usize, pattern: usize) {
        let pattern = pattern.min(PATTERNS - 1) as u8;
        let quantum = self.quantize.ticks();
        let into = self.tick % quantum;
        // A change arriving this soon after the line still counts for it.
        let grace = TICKS_PER_STEP.min(quantum / 4);
        let track = &mut self.tracks[track];
        if !self.playing {
            track.active = pattern;
            track.cued = None;
            track.origin = 0;
        } else if pattern == track.active {
            track.cued = None;
        } else if self.tick > 0 && into <= grace {
            track.active = pattern;
            track.cued = None;
            track.origin = self.tick - into;
        } else {
            track.cued = Some(pattern);
        }
    }
    /// Cues the same pattern number on every track.
    pub fn cue_scene(&mut self, scene: usize) {
        for track in 0..TRACKS {
            self.cue(track, scene);
        }
    }
    /// Resumes playback where it was stopped.
    pub fn resume(&mut self) {
        self.playing = true;
    }
    /// Stops playback and releases all sounding notes.
    pub fn stop(&mut self, out: impl FnMut(NoteEvent)) {
        self.playing = false;
        self.release_notes(out);
    }
    /// Empties the project (all tracks back to their defaults) without
    /// touching the transport.
    pub fn clear(&mut self) {
        self.scale = DEFAULT_SCALE;
        self.swing = 0;
        for (i, track) in self.tracks.iter_mut().enumerate() {
            // One track at a time: a whole sequencer is too big for a stack temporary.
            *track = Track::new(default_kind(i), i as u8);
            track.origin = self.tick;
        }
    }
    /// Ends all sounding notes without stopping playback.
    pub fn release_notes(&mut self, mut out: impl FnMut(NoteEvent)) {
        for (t, track) in self.tracks.iter_mut().enumerate() {
            for voice in track.voices.iter_mut().filter(|v| v.left > 0) {
                voice.left = 0;
                out(NoteEvent { track: t as u8, note: voice.note, velocity: 0, output: track.output });
            }
        }
    }

    /// The step a track is currently on, if playing.
    pub fn position(&self, track: usize) -> Option<usize> {
        if !self.playing || self.tick == 0 {
            return None;
        }
        let track = &self.tracks[track];
        let pattern = track.pat();
        // None until the active pattern has played its first tick.
        let ticks = (self.tick - 1).checked_sub(track.origin)?;
        Some(((ticks / pattern.resolution.ticks()) % pattern.length as u32) as usize)
    }

    /// Advances playback by one tick.
    pub fn tick(&mut self, mut out: impl FnMut(NoteEvent)) {
        if !self.playing {
            return;
        }
        let swing = self.swing.min(MAX_SWING) as i32;
        let scale = self.scale;
        let rng = core::cell::Cell::new(self.rng);
        let random = || {
            // xorshift32
            let mut x = rng.get();
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            rng.set(x);
            x
        };
        let transpose = self.transpose as i32;
        let chance = |probability: u32| probability >= 100 || (random() % 100) < probability;

        for (t, track) in self.tracks.iter_mut().enumerate() {
            let t = t as u8;
            if let (Some(next), true) = (track.cued, self.tick.is_multiple_of(self.quantize.ticks())) {
                track.active = next;
                track.cued = None;
                track.origin = self.tick;
            }
            let Track { output, muted, patterns, active, origin, voices, density, .. } = track;
            let density = (*density).min(100) as u32;
            let chance = |probability: u8| chance(probability.min(100) as u32 * density / 100);
            // Note offs first so a retrigger on the same tick works.
            for voice in voices.iter_mut().filter(|v| v.left > 0) {
                voice.left -= 1;
                if voice.left == 0 {
                    out(NoteEvent { track: t, note: voice.note, velocity: 0, output: *output });
                }
            }
            if *muted {
                continue;
            }
            let pattern = &mut patterns[*active as usize];
            let tps = pattern.resolution.ticks();
            let length = pattern.length as usize;
            let elapsed = self.tick.wrapping_sub(*origin);
            let pos = elapsed % (length as u32 * tps);
            if let PatternData::Generative(g) = &mut pattern.data {
                // Each time the pattern loops, the generator may re-roll notes.
                if pos == 0 && elapsed > 0 && g.evolve > 0 {
                    g.evolve(&random);
                    g.generate(length, &scale);
                }
            }
            let pattern = &*pattern;
            let current = (pos / tps) as usize;
            let offset = (pos % tps) as i32;
            let tps = tps as i32;
            let swing = swing * tps / TICKS_PER_STEP as i32;
            let note_ticks = |step: &Step| (step.length.max(1) as i32 * tps / 4).max(1) as u16;
            // A step fires at grid + swing + nudge. Late steps fire inside
            // their own grid slot, early (negative) ones at the end of the
            // previous slot, so both the current and the next step are candidates.
            for (index, early) in [(current, false), ((current + 1) % length, true)] {
                let due = |step: &Step| {
                    let shift = (if index % 2 == 1 { swing } else { 0 } + step.nudge as i32)
                        .clamp(-(tps - 1), tps - 1);
                    !step.is_empty()
                        && if early { shift < 0 && offset == tps + shift } else { shift >= 0 && offset == shift }
                };
                match &pattern.data {
                    PatternData::Drum(p) => {
                        for lane in 0..LANES {
                            let step = p.steps[lane][index];
                            if due(&step) && !p.is_lane_muted(lane) && chance(step.probability) {
                                fire(t, *output, voices, p.notes[lane], step.velocity, note_ticks(&step), &mut out);
                            }
                        }
                    }
                    PatternData::Melodic(_) | PatternData::Generative(_) => {
                        let ms = match &pattern.data {
                            PatternData::Generative(g) => g.playable(index),
                            PatternData::Melodic(p) => p.steps[index],
                            PatternData::Drum(_) => MelodicStep::EMPTY,
                        };
                        let moved = |pitch: Pitch| {
                            if transpose == 0 || pitch.is_none() {
                                return pitch;
                            }
                            let position = pitch.octave() as i32 * scale.len() as i32 + pitch.degree() as i32;
                            scale.pitch_at(position + transpose).unwrap_or(Pitch::NONE)
                        };
                        // A generated step can be a burst of hits spread
                        // over its slot (generated steps are never early).
                        let burst = match &pattern.data {
                            PatternData::Generative(g) if !ms.step.is_empty() => g.ratchet_at(index) as i32,
                            _ => 1,
                        };
                        if burst > 1 {
                            let shift = (if index % 2 == 1 { swing } else { 0 } + ms.step.nudge as i32).clamp(0, tps - 1);
                            let span = tps - shift;
                            let hit = !early && (0..burst).any(|k| offset == shift + k * span / burst);
                            if hit && chance(ms.step.probability) {
                                let ticks = (span / burst / 2).max(1) as u16;
                                for note in ms.pitches.iter().filter_map(|&pitch| scale.midi(moved(pitch))) {
                                    fire(t, *output, voices, note, ms.step.velocity, ticks, &mut out);
                                }
                            }
                        } else if due(&ms.step) && chance(ms.step.probability) {
                            for note in ms.pitches.iter().filter_map(|&pitch| scale.midi(moved(pitch))) {
                                fire(t, *output, voices, note, ms.step.velocity, note_ticks(&ms.step), &mut out);
                            }
                        }
                    }
                }
            }
        }
        self.rng = rng.get();
        self.tick = self.tick.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `ticks` ticks and returns `(tick, note, velocity)` triples.
    fn run(seq: &mut Sequencer, ticks: u32) -> Vec<(u32, u8, u8)> {
        let mut events = Vec::new();
        for i in 0..ticks {
            seq.tick(|e| events.push((i, e.note, e.velocity)));
        }
        events
    }

    fn drum(seq: &mut Sequencer, track: usize) -> &mut DrumPattern {
        match &mut seq.tracks[track].pat_mut().data {
            PatternData::Drum(p) => p,
            _ => panic!("not a drum track"),
        }
    }
    fn melodic(seq: &mut Sequencer, track: usize) -> &mut MelodicPattern {
        match &mut seq.tracks[track].pat_mut().data {
            PatternData::Melodic(p) => p,
            _ => panic!("not a melodic track"),
        }
    }
    fn ons(events: &[(u32, u8, u8)]) -> Vec<u32> {
        events.iter().filter(|e| e.2 > 0).map(|e| e.0).collect()
    }

    #[test]
    fn steps_trigger_on_time_with_note_off() {
        let mut seq = Sequencer::new();
        *drum(&mut seq, 0).step_mut(0, 0) = Step::new(100, 2);
        *drum(&mut seq, 0).step_mut(2, 4) = Step::new(80, 4);
        assert!(run(&mut seq, 10).is_empty(), "nothing plays while stopped");
        seq.start();
        let ev = run(&mut seq, 32 * TICKS_PER_STEP);
        assert_eq!(ev, vec![(0, 36, 100), (12, 36, 0), (96, 38, 80), (120, 38, 0)]);
    }

    #[test]
    fn loop_length_and_mutes() {
        let mut seq = Sequencer::new();
        seq.tracks[1].pat_mut().set_length(4);
        *drum(&mut seq, 1).step_mut(0, 0) = Step::new(100, 2);
        *drum(&mut seq, 1).step_mut(1, 0) = Step::new(100, 2);
        drum(&mut seq, 1).toggle_lane_mute(1);
        seq.start();
        assert_eq!(ons(&run(&mut seq, 16 * TICKS_PER_STEP)).len(), 4, "4 loops, muted sound silent");
        seq.tracks[1].muted = true;
        assert!(ons(&run(&mut seq, 16 * TICKS_PER_STEP)).is_empty());
    }

    #[test]
    fn swing_and_nudge_shift_steps() {
        let mut seq = Sequencer::new();
        seq.swing = 6;
        for step in 0..4 {
            *drum(&mut seq, 0).step_mut(0, step) = Step::new(100, 1);
        }
        drum(&mut seq, 0).step_mut(0, 2).nudge = -5;
        drum(&mut seq, 0).step_mut(0, 3).nudge = 3;
        seq.start();
        assert_eq!(ons(&run(&mut seq, 96)), vec![0, 24 + 6, 48 - 5, 72 + 6 + 3]);
    }

    #[test]
    fn density_and_transpose_are_performance_controls() {
        let mut seq = Box::new(Sequencer::new());
        // Density scales the probability of every step of a track.
        for step in 0..16 {
            *drum(&mut seq, 0).step_mut(0, step) = Step::new(100, 1);
        }
        seq.tracks[0].pat_mut().length = 16;
        seq.start();
        assert_eq!(ons(&run(&mut seq, 16 * TICKS_PER_STEP)).len(), 16);
        seq.tracks[0].density = 0;
        assert!(ons(&run(&mut seq, 16 * TICKS_PER_STEP)).is_empty());
        seq.tracks[0].density = 50;
        let n = ons(&run(&mut seq, 64 * TICKS_PER_STEP)).len();
        assert!((16..48).contains(&n), "about half of 64 steps, got {n}");
        seq.stop(|_| {});
        seq.tracks[0].muted = true;

        // Transpose moves melodic notes along the scale.
        let melodic = (0..TRACKS).find(|&t| seq.tracks[t].kind() == TrackKind::Melodic).unwrap();
        let scale = seq.scale;
        let pitch = scale.pitch_at(3 * scale.len() as i32).unwrap();
        seq.tracks[melodic].pat_mut().length = 4;
        if let PatternData::Melodic(p) = &mut seq.tracks[melodic].pat_mut().data {
            p.steps[0].add(pitch, 100);
        }
        let first_note = |seq: &mut Sequencer| {
            seq.start();
            let events = run(seq, 4 * TICKS_PER_STEP);
            seq.stop(|_| {});
            events.iter().find(|e| e.2 > 0).map(|e| e.1).unwrap()
        };
        let plain = first_note(&mut seq);
        assert_eq!(Some(plain), scale.midi(pitch));
        seq.transpose = 2;
        assert_eq!(Some(first_note(&mut seq)), scale.midi(scale.pitch_at(3 * scale.len() as i32 + 2).unwrap()));
        seq.transpose = -(scale.len() as i8);
        assert_eq!(first_note(&mut seq), plain - 12, "a whole scale down is an octave");
    }

    #[test]
    fn generated_ratchets_play_as_bursts_inside_the_step() {
        let mut seq = Box::new(Sequencer::new());
        let t = (0..TRACKS).find(|&t| seq.tracks[t].kind() == TrackKind::Melodic).unwrap();
        let mut g = GenPattern::new(28, 9);
        g.pulses = 16;
        g.ratchet = 100; // every step is a burst
        seq.tracks[t].pat_mut().length = 16;
        seq.tracks[t].pat_mut().data = PatternData::Generative(g);
        seq.refresh_generated();
        let PatternData::Generative(g) = &seq.tracks[t].pat().data else { panic!() };
        let hits: Vec<u32> = (0..16).map(|s| g.ratchet_at(s) as u32).collect();
        assert!(hits.iter().all(|&h| (2..=4).contains(&h)));
        seq.start();
        let events = run(&mut seq, 16 * TICKS_PER_STEP);
        let on = ons(&events);
        assert_eq!(on.len() as u32, hits.iter().sum::<u32>(), "one note per hit");
        for (step, &h) in hits.iter().enumerate() {
            let start = step as u32 * TICKS_PER_STEP;
            let inside: Vec<u32> = on.iter().copied().filter(|&tick| (start..start + TICKS_PER_STEP).contains(&tick)).collect();
            assert_eq!(inside.len() as u32, h, "step {step}");
            assert_eq!(inside[0], start, "the first hit is on the grid");
        }
        // Every hit ends before the next one starts.
        let offs = events.iter().filter(|e| e.2 == 0).count();
        assert_eq!(offs, on.len());
    }

    #[test]
    fn probability_thins_out_steps() {
        let mut seq = Sequencer::new();
        seq.tracks[0].pat_mut().set_length(1);
        *drum(&mut seq, 0).step_mut(0, 0) = Step::new(100, 1);
        drum(&mut seq, 0).step_mut(0, 0).probability = 50;
        seq.start();
        let n = ons(&run(&mut seq, 400 * TICKS_PER_STEP)).len();
        assert!((150..=250).contains(&n), "about half of 400 steps, got {n}");
        drum(&mut seq, 0).step_mut(0, 0).probability = 0;
        assert!(ons(&run(&mut seq, 50 * TICKS_PER_STEP)).is_empty());
    }

    #[test]
    fn melodic_chords_follow_the_global_scale() {
        let mut seq = Sequencer::new();
        seq.scale = Scale::new(0, ScaleKind::Major);
        let step = melodic(&mut seq, 4).step_mut(0);
        assert!(step.add(Pitch::new(4, 0), 90));
        assert!(step.add(Pitch::new(4, 2), 90));
        seq.start();
        let ev = run(&mut seq, 30);
        assert_eq!(ev, vec![(0, 48, 90), (0, 52, 90), (24, 48, 0), (24, 52, 0)]);
        // Same pattern, new scale: C major third becomes D minor third.
        seq.scale = Scale::new(2, ScaleKind::Minor);
        seq.start();
        let notes: Vec<u8> = run(&mut seq, 1).iter().map(|e| e.1).collect();
        assert_eq!(notes, vec![50, 53]);
    }

    #[test]
    fn melodic_step_add_remove() {
        let mut s = MelodicStep::EMPTY;
        for d in 0..4 {
            assert!(s.add(Pitch::new(4, d), 100));
        }
        assert!(!s.add(Pitch::new(5, 0), 100), "a step holds four notes");
        assert!(s.has(Pitch::new(4, 1)));
        for d in 0..4 {
            s.remove(Pitch::new(4, d));
        }
        assert_eq!(s, MelodicStep::EMPTY);
    }

    #[test]
    fn resolution_changes_step_length() {
        let mut seq = Sequencer::new();
        seq.tracks[0].pat_mut().resolution = Resolution::EighthTriplet;
        for step in 0..3 {
            *drum(&mut seq, 0).step_mut(0, step) = Step::new(100, 4);
        }
        seq.start();
        let ev = run(&mut seq, 96);
        assert_eq!(ons(&ev), vec![0, 32, 64], "three triplet eighths per quarter");
        assert_eq!(ev[1], (32, 36, 0), "a full step length lasts one triplet eighth");
        for r in Resolution::ALL {
            assert!(r.ticks() % 4 == 0 && r.name().len() <= 5);
        }
    }

    #[test]
    fn pattern_changes_wait_for_the_bar_line() {
        let mut seq = Sequencer::new();
        *drum(&mut seq, 0).step_mut(0, 0) = Step::new(100, 1);
        seq.cue(0, 1);
        assert_eq!(seq.tracks[0].active(), 1, "while stopped the change is immediate");
        *drum(&mut seq, 0).step_mut(1, 0) = Step::new(100, 1);
        seq.cue(0, 0);
        seq.start();
        run(&mut seq, 100); // a good way into bar 1
        seq.cue(0, 1);
        assert_eq!((seq.tracks[0].active(), seq.tracks[0].cued()), (0, Some(1)));
        let ev = run(&mut seq, TICKS_PER_BAR);
        // Pattern 2 (note 37) starts exactly on the bar line at tick 384.
        assert!(ev.contains(&(TICKS_PER_BAR - 100, 37, 100)), "{ev:?}");
        assert_eq!((seq.tracks[0].active(), seq.tracks[0].cued()), (1, None));
        // A change arriving just after a bar line still applies to that bar.
        run(&mut seq, TICKS_PER_BAR - 100 + 5);
        seq.cue_scene(0);
        assert_eq!(seq.tracks[0].active(), 0);
        assert_eq!(seq.position(0), Some(0));
    }

    #[test]
    fn quantize_setting_and_track_type() {
        let mut seq = Sequencer::new();
        seq.start();
        run(&mut seq, 130);
        seq.quantize = Quantize::Beat;
        seq.cue(0, 2);
        assert_eq!(seq.tracks[0].cued(), Some(2));
        run(&mut seq, 96 * 2 - 130 + 1);
        assert_eq!(seq.tracks[0].active(), 2, "switched on the next quarter note");
        seq.quantize = Quantize::Instant;
        seq.cue(0, 5);
        assert_eq!(seq.tracks[0].active(), 5);

        assert!(seq.tracks[0].set_kind(TrackKind::Melodic));
        assert_eq!(seq.tracks[0].kind(), TrackKind::Melodic);
        melodic(&mut seq, 0).step_mut(0).add(Pitch::new(4, 0), 100);
        assert!(!seq.tracks[0].set_kind(TrackKind::Drum), "a track with notes keeps its type");
    }

    #[test]
    fn generative_patterns_play_and_evolve() {
        let mut seq = Sequencer::new();
        seq.scale = Scale::new(0, ScaleKind::Major);
        let mut g = GenPattern::new(28, 5);
        g.pulses = 4;
        g.range = 8;
        g.contour = 100;
        g.harmony = 0;
        let pattern = seq.tracks[4].pat_mut();
        pattern.set_length(8);
        pattern.data = PatternData::Generative(g);
        seq.refresh_generated();
        seq.start();
        let loop_ticks = 8 * TICKS_PER_STEP;
        let first: Vec<(u32, u8)> = run(&mut seq, loop_ticks).iter().filter(|e| e.2 > 0).map(|e| (e.0, e.1)).collect();
        assert_eq!(first.iter().map(|e| e.0).collect::<Vec<_>>(), vec![0, 48, 96, 144], "4 pulses over 8 steps");
        assert!(first.iter().all(|e| (48..=60).contains(&e.1)), "within an octave above C3: {first:?}");
        // Without evolve every loop is identical.
        let second: Vec<u8> = run(&mut seq, loop_ticks).iter().filter(|e| e.2 > 0).map(|e| e.1).collect();
        assert_eq!(second, first.iter().map(|e| e.1).collect::<Vec<_>>());
        // With full evolve the melody changes from loop to loop.
        if let PatternData::Generative(g) = &mut seq.tracks[4].pat_mut().data {
            g.evolve = 100;
        }
        let mut variants = std::collections::HashSet::new();
        for _ in 0..6 {
            let notes: Vec<u8> = run(&mut seq, loop_ticks).iter().filter(|e| e.2 > 0).map(|e| e.1).collect();
            assert_eq!(notes.len(), 4, "the rhythm stays");
            variants.insert(notes);
        }
        assert!(variants.len() >= 3, "got {variants:?}");
        // A dropped note stays silent.
        if let PatternData::Generative(g) = &mut seq.tracks[4].pat_mut().data {
            g.toggle_mute(0);
        }
        assert_eq!(ons(&run(&mut seq, loop_ticks)).len(), 3);
    }

    #[test]
    fn locate_moves_the_playhead() {
        let mut seq = Sequencer::new();
        *drum(&mut seq, 0).step_mut(0, 6) = Step::new(100, 1);
        seq.start();
        seq.locate(6);
        assert_eq!(ons(&run(&mut seq, 2)), vec![0]);
        assert_eq!(seq.position(0), Some(6));
    }

    #[test]
    fn stop_releases_sounding_notes() {
        let mut seq = Sequencer::new();
        *drum(&mut seq, 0).step_mut(0, 0) = Step::new(100, 2);
        seq.start();
        run(&mut seq, 2);
        assert_eq!(seq.position(0), Some(0));
        assert!(seq.tracks[0].is_sounding(36));
        let mut offs = Vec::new();
        seq.stop(|e| offs.push((e.note, e.velocity)));
        assert_eq!(offs, vec![(36, 0)]);
        assert_eq!(seq.position(0), None);
    }
}
