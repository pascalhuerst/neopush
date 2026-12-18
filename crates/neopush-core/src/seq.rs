//! The sequencer engine: pattern data and tick driven playback.
//!
//! First slice: eight drum tracks, each with 16 lanes (sounds) of up to 128
//! sixteenth-note steps. The engine knows nothing about MIDI ports or the
//! Push; it turns ticks into [`NoteEvent`]s which the caller routes to the
//! track's output.

use crate::clock::PPQN;

pub const TRACKS: usize = 8;
pub const LANES: usize = 16;
pub const MAX_STEPS: usize = 128;
/// Steps are sixteenth notes for now.
pub const TICKS_PER_STEP: u32 = PPQN / 4;
/// How long a triggered drum note is held, in ticks.
pub const GATE_TICKS: u8 = (TICKS_PER_STEP / 2) as u8;
/// Largest swing: delays every second step by half a step.
pub const MAX_SWING: u8 = (TICKS_PER_STEP / 2) as u8;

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
    pub lane: u8,
    pub note: u8,
    pub velocity: u8,
    /// Where the track wants this note sent.
    pub output: Output,
}

#[derive(Clone)]
pub struct Track {
    pub output: Output,
    /// Loop length in steps, `1..=MAX_STEPS`.
    pub length: u16,
    pub muted: bool,
    /// Bit per lane.
    pub lane_muted: u16,
    /// MIDI note of each lane.
    pub notes: [u8; LANES],
    /// Velocity per lane and step, 0 = no note.
    steps: [[u8; MAX_STEPS]; LANES],
    gate_left: [u8; LANES],
}

impl Track {
    pub const fn new(channel: u8) -> Self {
        let mut notes = [0u8; LANES];
        let mut i = 0;
        while i < LANES {
            notes[i] = 36 + i as u8; // General MIDI drum map starts at C1
            i += 1;
        }
        Self {
            output: Output::Midi { channel },
            length: 32,
            muted: false,
            lane_muted: 0,
            notes,
            steps: [[0; MAX_STEPS]; LANES],
            gate_left: [0; LANES],
        }
    }

    pub fn step(&self, lane: usize, step: usize) -> u8 {
        self.steps[lane][step]
    }
    pub fn set_step(&mut self, lane: usize, step: usize, velocity: u8) {
        self.steps[lane][step] = velocity.min(127);
    }
    pub fn clear_lane(&mut self, lane: usize) {
        self.steps[lane] = [0; MAX_STEPS];
    }
    pub fn lane_has_steps(&self, lane: usize) -> bool {
        self.steps[lane][..self.length as usize].iter().any(|&v| v > 0)
    }
    pub fn is_lane_muted(&self, lane: usize) -> bool {
        self.lane_muted & (1 << lane) != 0
    }
    pub fn toggle_lane_mute(&mut self, lane: usize) {
        self.lane_muted ^= 1 << lane;
    }
    /// True while a note triggered by the sequencer is sounding on this lane.
    pub fn lane_is_sounding(&self, lane: usize) -> bool {
        self.gate_left[lane] > 0
    }
    pub fn set_length(&mut self, length: u16) {
        self.length = length.clamp(1, MAX_STEPS as u16);
    }
}

pub struct Sequencer {
    pub tracks: [Track; TRACKS],
    /// Delay of every second step in ticks, `0..=MAX_SWING`.
    pub swing: u8,
    playing: bool,
    tick: u32,
}

impl Default for Sequencer {
    fn default() -> Self {
        Self::new()
    }
}

impl Sequencer {
    pub const fn new() -> Self {
        Self {
            tracks: [
                Track::new(0), Track::new(1), Track::new(2), Track::new(3),
                Track::new(4), Track::new(5), Track::new(6), Track::new(7),
            ],
            swing: 0,
            playing: false,
            tick: 0,
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }
    /// Ticks processed since the last start.
    pub fn ticks(&self) -> u32 {
        self.tick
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
            for lane in 0..LANES {
                if track.gate_left[lane] > 0 {
                    track.gate_left[lane] = 0;
                    out(NoteEvent { track: t as u8, lane: lane as u8, note: track.notes[lane], velocity: 0, output: track.output });
                }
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
        let swing = self.swing.min(MAX_SWING) as u32;
        for (t, track) in self.tracks.iter_mut().enumerate() {
            // Note offs first so a retrigger on the same tick works.
            for lane in 0..LANES {
                if track.gate_left[lane] > 0 {
                    track.gate_left[lane] -= 1;
                    if track.gate_left[lane] == 0 {
                        out(NoteEvent { track: t as u8, lane: lane as u8, note: track.notes[lane], velocity: 0, output: track.output });
                    }
                }
            }
            let pos = self.tick % (track.length as u32 * TICKS_PER_STEP);
            let step = (pos / TICKS_PER_STEP) as usize;
            let offset = if step % 2 == 1 { swing } else { 0 };
            if pos % TICKS_PER_STEP != offset || track.muted {
                continue;
            }
            for lane in 0..LANES {
                let velocity = track.steps[lane][step];
                if velocity == 0 || track.is_lane_muted(lane) {
                    continue;
                }
                let note = track.notes[lane];
                if track.gate_left[lane] > 0 {
                    out(NoteEvent { track: t as u8, lane: lane as u8, note, velocity: 0, output: track.output });
                }
                track.gate_left[lane] = GATE_TICKS;
                out(NoteEvent { track: t as u8, lane: lane as u8, note, velocity, output: track.output });
            }
        }
        self.tick = self.tick.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `ticks` ticks and returns `(tick, event)` pairs.
    fn run(seq: &mut Sequencer, ticks: u32) -> Vec<(u32, NoteEvent)> {
        let mut events = Vec::new();
        for i in 0..ticks {
            seq.tick(|e| events.push((i, e)));
        }
        events
    }

    #[test]
    fn steps_trigger_on_time_with_note_off() {
        let mut seq = Sequencer::new();
        seq.tracks[0].set_step(0, 0, 100);
        seq.tracks[0].set_step(2, 4, 80);
        assert!(run(&mut seq, 10).is_empty(), "nothing plays while stopped");
        seq.start();
        let ev = run(&mut seq, 32 * TICKS_PER_STEP);
        let got: Vec<(u32, u8, u8)> = ev.iter().map(|(t, e)| (*t, e.note, e.velocity)).collect();
        assert_eq!(got, vec![(0, 36, 100), (12, 36, 0), (96, 38, 80), (108, 38, 0)]);
    }

    #[test]
    fn loop_length_and_mutes() {
        let mut seq = Sequencer::new();
        seq.tracks[1].set_length(4);
        seq.tracks[1].set_step(0, 0, 100);
        seq.tracks[1].set_step(1, 0, 100);
        seq.tracks[1].toggle_lane_mute(1);
        seq.start();
        let ons = run(&mut seq, 16 * TICKS_PER_STEP).iter().filter(|(_, e)| e.velocity > 0).count();
        assert_eq!(ons, 4, "4 loops of a 4 step pattern, muted lane silent");
        seq.tracks[1].muted = true;
        assert!(run(&mut seq, 16 * TICKS_PER_STEP).iter().all(|(_, e)| e.velocity == 0));
    }

    #[test]
    fn swing_delays_odd_steps() {
        let mut seq = Sequencer::new();
        seq.swing = 6;
        seq.tracks[0].set_step(0, 0, 100);
        seq.tracks[0].set_step(0, 1, 100);
        seq.start();
        let ons: Vec<u32> = run(&mut seq, 48).iter().filter(|(_, e)| e.velocity > 0).map(|(t, _)| *t).collect();
        assert_eq!(ons, vec![0, 24 + 6]);
    }

    #[test]
    fn stop_releases_sounding_notes() {
        let mut seq = Sequencer::new();
        seq.tracks[0].set_step(0, 0, 100);
        seq.start();
        run(&mut seq, 2);
        assert_eq!(seq.position(0), Some(0));
        let mut offs = Vec::new();
        seq.stop(|e| offs.push(e));
        assert_eq!(offs, vec![NoteEvent { track: 0, lane: 0, note: 36, velocity: 0, output: Output::Midi { channel: 0 } }]);
        assert_eq!(seq.position(0), None);
    }
}
