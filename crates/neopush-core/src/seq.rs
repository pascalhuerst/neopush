//! The sequencer engine: pattern data and tick driven playback.
//!
//! Eight tracks, each either a drum track (16 sounds x steps) or a melodic
//! track (up to four scale-relative notes per step). The engine knows
//! nothing about MIDI ports or the Push; it turns ticks into [`NoteEvent`]s
//! which the caller routes to the track's output.

use crate::clock::PPQN;
use crate::scale::{Pitch, Scale, ScaleKind};

pub const TRACKS: usize = 8;
/// Sounds per drum track.
pub const LANES: usize = 16;
pub const MAX_STEPS: usize = 128;
/// Notes a melodic step can hold.
pub const CHORD: usize = 4;
/// Steps are sixteenth notes for now.
pub const TICKS_PER_STEP: u32 = PPQN / 4;
/// Note lengths are stored in quarters of a step.
pub const TICKS_PER_LENGTH_UNIT: u32 = TICKS_PER_STEP / 4;
/// Largest swing: delays every second step by half a step.
pub const MAX_SWING: u8 = (TICKS_PER_STEP / 2) as u8;
/// Largest nudge in ticks, either direction.
pub const MAX_NUDGE: i8 = (TICKS_PER_STEP / 2) as i8 - 1;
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
    /// Note length in quarter steps, `1..=255`.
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

#[derive(Clone)]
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

#[derive(Clone)]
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
}

impl Default for MelodicPattern {
    fn default() -> Self {
        Self::new()
    }
}

/// The type of a track together with its pattern data. A track's type is
/// fixed when the project is set up.
// No allocator, so the large variant cannot be boxed; every track reserves
// the space of a drum pattern.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum Pattern {
    Drum(DrumPattern),
    Melodic(MelodicPattern),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Drum,
    Melodic,
}

#[derive(Clone, Copy)]
struct Voice {
    note: u8,
    /// Remaining ticks, 0 = free.
    left: u16,
}

#[derive(Clone)]
pub struct Track {
    pub output: Output,
    /// Loop length in steps, `1..=MAX_STEPS`.
    pub length: u16,
    pub muted: bool,
    pub pattern: Pattern,
    voices: [Voice; VOICES],
}

impl Track {
    pub const fn new(kind: TrackKind, channel: u8) -> Self {
        Self {
            output: Output::Midi { channel },
            length: 32,
            muted: false,
            pattern: match kind {
                TrackKind::Drum => Pattern::Drum(DrumPattern::new()),
                TrackKind::Melodic => Pattern::Melodic(MelodicPattern::new()),
            },
            voices: [Voice { note: 0, left: 0 }; VOICES],
        }
    }

    pub fn kind(&self) -> TrackKind {
        match self.pattern {
            Pattern::Drum(_) => TrackKind::Drum,
            Pattern::Melodic(_) => TrackKind::Melodic,
        }
    }
    pub fn set_length(&mut self, length: i32) {
        self.length = length.clamp(1, MAX_STEPS as i32) as u16;
    }
    /// True while the sequencer is sounding this MIDI note on the track.
    pub fn is_sounding(&self, note: u8) -> bool {
        self.voices.iter().any(|v| v.left > 0 && v.note == note)
    }
    /// The shared parameters of a step. `lane` is ignored for melodic tracks.
    pub fn step_params_mut(&mut self, lane: usize, step: usize) -> &mut Step {
        match &mut self.pattern {
            Pattern::Drum(p) => p.step_mut(lane, step),
            Pattern::Melodic(p) => &mut p.step_mut(step).step,
        }
    }
    pub fn step_params(&self, lane: usize, step: usize) -> &Step {
        match &self.pattern {
            Pattern::Drum(p) => p.step(lane, step),
            Pattern::Melodic(p) => &p.step(step).step,
        }
    }
}

/// Starts a note on a track, handling retriggers and voice stealing.
fn fire(
    track: u8,
    output: Output,
    voices: &mut [Voice; VOICES],
    note: u8,
    velocity: u8,
    length: u8,
    out: &mut impl FnMut(NoteEvent),
) {
    let ticks = (length.max(1) as u32 * TICKS_PER_LENGTH_UNIT) as u16;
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

pub struct Sequencer {
    pub tracks: [Track; TRACKS],
    /// The global scale all melodic tracks play in.
    pub scale: Scale,
    /// Delay of every second step in ticks, `0..=MAX_SWING`.
    pub swing: u8,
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
    /// Tracks 1-4 are drum tracks on MIDI channels 1-4, tracks 5-8 melodic on 5-8.
    pub const fn new() -> Self {
        Self {
            tracks: [
                Track::new(TrackKind::Drum, 0), Track::new(TrackKind::Drum, 1),
                Track::new(TrackKind::Drum, 2), Track::new(TrackKind::Drum, 3),
                Track::new(TrackKind::Melodic, 4), Track::new(TrackKind::Melodic, 5),
                Track::new(TrackKind::Melodic, 6), Track::new(TrackKind::Melodic, 7),
            ],
            scale: Scale::new(0, ScaleKind::Minor),
            swing: 0,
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
        self.tick = 0;
        self.playing = true;
    }
    /// Resumes playback where it was stopped.
    pub fn resume(&mut self) {
        self.playing = true;
    }
    /// Stops playback and releases all sounding notes.
    pub fn stop(&mut self, mut out: impl FnMut(NoteEvent)) {
        self.playing = false;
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
        let length = self.tracks[track].length as u32;
        Some((((self.tick - 1) / TICKS_PER_STEP) % length) as usize)
    }

    /// Advances playback by one tick.
    pub fn tick(&mut self, mut out: impl FnMut(NoteEvent)) {
        if !self.playing {
            return;
        }
        let swing = self.swing.min(MAX_SWING) as i32;
        let scale = self.scale;
        let rng = &mut self.rng;
        let mut chance = |probability: u8| {
            // xorshift32
            *rng ^= *rng << 13;
            *rng ^= *rng >> 17;
            *rng ^= *rng << 5;
            probability >= 100 || (*rng % 100) < probability as u32
        };
        const TPS: i32 = TICKS_PER_STEP as i32;

        for (t, track) in self.tracks.iter_mut().enumerate() {
            let t = t as u8;
            let Track { output, length, muted, pattern, voices } = track;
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
            let length = *length as usize;
            let pos = self.tick % (length as u32 * TICKS_PER_STEP);
            let current = (pos / TICKS_PER_STEP) as usize;
            let offset = (pos % TICKS_PER_STEP) as i32;
            // A step fires at grid + swing + nudge. Late steps fire inside
            // their own grid slot, early (negative) ones at the end of the
            // previous slot, so both the current and the next step are candidates.
            for (index, early) in [(current, false), ((current + 1) % length, true)] {
                let due = |step: &Step| {
                    let shift = (if index % 2 == 1 { swing } else { 0 } + step.nudge as i32)
                        .clamp(-(TPS - 1), TPS - 1);
                    !step.is_empty()
                        && if early { shift < 0 && offset == TPS + shift } else { shift >= 0 && offset == shift }
                };
                match pattern {
                    Pattern::Drum(p) => {
                        for lane in 0..LANES {
                            let step = p.steps[lane][index];
                            if due(&step) && !p.is_lane_muted(lane) && chance(step.probability) {
                                fire(t, *output, voices, p.notes[lane], step.velocity, step.length, &mut out);
                            }
                        }
                    }
                    Pattern::Melodic(p) => {
                        let ms = p.steps[index];
                        if due(&ms.step) && chance(ms.step.probability) {
                            for note in ms.pitches.iter().filter_map(|&pitch| scale.midi(pitch)) {
                                fire(t, *output, voices, note, ms.step.velocity, ms.step.length, &mut out);
                            }
                        }
                    }
                }
            }
        }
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
        match &mut seq.tracks[track].pattern {
            Pattern::Drum(p) => p,
            _ => panic!("not a drum track"),
        }
    }
    fn melodic(seq: &mut Sequencer, track: usize) -> &mut MelodicPattern {
        match &mut seq.tracks[track].pattern {
            Pattern::Melodic(p) => p,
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
        seq.tracks[1].set_length(4);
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
    fn probability_thins_out_steps() {
        let mut seq = Sequencer::new();
        seq.tracks[0].set_length(1);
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
