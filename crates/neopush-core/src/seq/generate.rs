//! Generative patterns: a melody computed from a handful of musical
//! parameters instead of entered note by note.
//!
//! The result is deterministic: the same parameters, seed and scale always
//! give the same melody. `evolve` re-rolls a share of the notes each time
//! the pattern loops, and single notes can be dropped by the player.

use super::{MelodicPattern, MelodicStep, Step, MAX_STEPS};
use crate::scale::{Pitch, Scale};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GenPattern {
    /// Number of notes, spread as evenly as possible over the steps.
    pub pulses: u8,
    /// Shifts the rhythm by this many steps.
    pub rotate: u8,
    /// Pitch range in scale notes, `1..=MAX_RANGE`.
    pub range: u8,
    /// `0..=100`: 0 moves stepwise, 100 leaps across the whole range.
    pub contour: u8,
    /// `0..=100`: share of notes pulled onto chord tones (root, third, fifth).
    pub harmony: u8,
    /// `0..=100`: share of notes re-rolled each time the pattern loops.
    pub evolve: u8,
    /// `0..=100`: chance of each note to play.
    pub chance: u8,
    /// Shape: velocity of an ordinary note, `1..=127`.
    pub velocity: u8,
    /// Shape, `0..=100`: how much louder the notes on the beat are.
    pub accent: u8,
    /// Shape, `0..=100`: random variation of the velocity, note by note.
    pub vel_var: u8,
    /// Shape: note length in quarter steps, like a step's length.
    pub length: u8,
    /// Shape, `0..=100`: share of notes whose length differs: half of them
    /// short (staccato), the others held until the next note (legato).
    pub len_var: u8,
    /// Phrase, `0..=100`: share of notes left out. Unlike `chance` the
    /// holes are part of the melody: the same ones every time round.
    pub rests: u8,
    /// Phrase, `0..=100`: share of notes that repeat the note before.
    pub repeat: u8,
    /// Phrase, `0..=100`: share of notes played as a quick burst of two to
    /// four hits inside their step.
    pub ratchet: u8,
    /// Motif: the melody is a figure of this many notes that comes again
    /// and again. `0` = off (every note on its own), else `2..=MAX_MOTIF`.
    pub motif: u8,
    /// Motif, `0..=100`: share of notes in the repetitions that differ from
    /// the figure.
    pub variation: u8,
    /// Motif: each repetition is this many scale notes higher (or lower)
    /// than the one before, `-MAX_SEQUENCE..=MAX_SEQUENCE`.
    pub sequence: i8,
    /// Chords, `0..=100`: share of notes that become a chord.
    pub chords: u8,
    /// Chords: notes per chord, `2..=4`, stacked in thirds of the scale.
    pub chord_size: u8,
    /// Call and response: which phrases this pattern plays in.
    pub role: Role,
    /// Call and response: phrase length in steps.
    pub phrase: u8,
    /// Scale position of the lowest possible note.
    pub base: u8,
    pub seed: u32,
    /// Bit per step: notes the player dropped.
    pub muted: u64,
    /// How often each note has been re-rolled.
    pub(super) mutations: [u8; MAX_STEPS],
    /// The generated result.
    steps: [MelodicStep; MAX_STEPS],
    /// Hits per step of the generated result (0 and 1 both mean one).
    ratchets: [u8; MAX_STEPS],
}

/// Which phrases a pattern plays in. Two patterns on different tracks, one
/// `Call` and one `Answer` with the same phrase length, take turns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Plays all the time.
    Solo,
    /// Plays in the first, third, ... phrase.
    Call,
    /// Plays in the second, fourth, ... phrase.
    Answer,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Solo, Role::Call, Role::Answer];
    pub const fn name(self) -> &'static str {
        match self {
            Role::Solo => "Solo",
            Role::Call => "Call",
            Role::Answer => "Answer",
        }
    }
}

pub const MAX_RANGE: u8 = 24;
pub const MAX_MOTIF: u8 = 8;
pub const MAX_SEQUENCE: i8 = 7;
/// Largest velocity change by `accent` and by `vel_var`, at 100 %.
const MAX_ACCENT: i32 = 40;
const MAX_VEL_VAR: i32 = 40;
/// Number of shape parameters in [`GenPattern::extra`].
pub const EXTRA: usize = 15;
/// Most hits a ratcheted step has.
pub const MAX_RATCHET: u8 = 4;

fn hash(seed: u32, index: u32, mutation: u32) -> u32 {
    let mut x = seed ^ index.wrapping_mul(0x9E37_79B1) ^ mutation.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^ (x >> 16)
}

/// Root, third (minor or major) or fifth of the scale.
fn is_chord_tone(scale: &Scale, position: i32) -> bool {
    let intervals = scale.kind.intervals();
    matches!(intervals[position.rem_euclid(intervals.len() as i32) as usize], 0 | 3 | 4 | 7)
}

impl GenPattern {
    pub const fn new(base: u8, seed: u32) -> Self {
        Self {
            pulses: 5,
            rotate: 0,
            range: 8,
            contour: 33,
            harmony: 50,
            evolve: 0,
            chance: 100,
            velocity: 90,
            accent: 50,
            vel_var: 0,
            length: MelodicPattern::DEFAULT_LENGTH,
            len_var: 0,
            rests: 0,
            repeat: 0,
            ratchet: 0,
            motif: 0,
            variation: 0,
            sequence: 0,
            chords: 0,
            chord_size: 3,
            role: Role::Solo,
            phrase: 16,
            base,
            seed,
            muted: 0,
            mutations: [0; MAX_STEPS],
            steps: [MelodicStep::EMPTY; MAX_STEPS],
            ratchets: [1; MAX_STEPS],
        }
    }

    /// The parameters added after the first file format, in file order.
    /// New ones are appended; old files simply have fewer.
    pub fn extra(&self) -> [u8; EXTRA] {
        [
            self.velocity, self.accent, self.vel_var, self.length, self.len_var, self.rests, self.repeat, self.ratchet,
            self.motif, self.variation, (self.sequence + MAX_SEQUENCE) as u8, self.chords, self.chord_size,
            self.role as u8, self.phrase,
        ]
    }

    /// Takes over as many of [`GenPattern::extra`] as `values` has.
    pub fn set_extra(&mut self, values: &[u8]) {
        let get = |i: usize, default: u8| values.get(i).copied().unwrap_or(default);
        self.velocity = get(0, self.velocity).clamp(1, 127);
        self.accent = get(1, self.accent).min(100);
        self.vel_var = get(2, self.vel_var).min(100);
        self.length = get(3, self.length).max(1);
        self.len_var = get(4, self.len_var).min(100);
        self.rests = get(5, self.rests).min(100);
        self.repeat = get(6, self.repeat).min(100);
        self.ratchet = get(7, self.ratchet).min(100);
        self.motif = match get(8, self.motif) {
            0 | 1 => 0,
            n => n.min(MAX_MOTIF),
        };
        self.variation = get(9, self.variation).min(100);
        self.sequence = get(10, (self.sequence + MAX_SEQUENCE) as u8).min(2 * MAX_SEQUENCE as u8) as i8 - MAX_SEQUENCE;
        self.chords = get(11, self.chords).min(100);
        self.chord_size = get(12, self.chord_size).clamp(2, 4);
        self.role = Role::ALL[(get(13, self.role as u8) as usize).min(Role::ALL.len() - 1)];
        self.phrase = get(14, self.phrase).clamp(1, MAX_STEPS as u8);
    }

    /// The generated note of a step (also present when the step is muted).
    pub fn step(&self, step: usize) -> &MelodicStep {
        &self.steps[step]
    }
    /// How many hits the step is played with, `1..=MAX_RATCHET`.
    pub fn ratchet_at(&self, step: usize) -> u8 {
        self.ratchets[step].clamp(1, MAX_RATCHET)
    }
    pub fn is_muted(&self, step: usize) -> bool {
        self.muted & (1 << step) != 0
    }
    pub fn toggle_mute(&mut self, step: usize) {
        self.muted ^= 1 << step;
    }

    /// A fresh melody: new seed, nothing re-rolled or dropped.
    pub fn reseed(&mut self) {
        self.seed = hash(self.seed, 0xA5A5, 1);
        self.mutations = [0; MAX_STEPS];
        self.muted = 0;
    }

    /// Re-rolls a share of the notes. `random` supplies random numbers.
    pub fn evolve(&mut self, mut random: impl FnMut() -> u32) {
        for mutation in self.mutations.iter_mut().take(self.pulses as usize) {
            if random() % 100 < self.evolve as u32 {
                *mutation = mutation.wrapping_add(1);
            }
        }
    }

    /// Computes the melody for a pattern of `length` steps in `scale`.
    pub fn generate(&mut self, length: usize, scale: &Scale) {
        self.steps = [MelodicStep::EMPTY; MAX_STEPS];
        self.ratchets = [1; MAX_STEPS];
        let mut previous: Option<Pitch> = None;
        let length = length.clamp(1, MAX_STEPS);
        let pulses = (self.pulses as usize).min(length);
        let range = self.range.clamp(1, MAX_RANGE) as i32;
        let max_jump = 1 + self.contour.min(100) as i32 * (range - 1) / 100;
        let mut position = 0i32; // start on the lowest note, the root by default
        let mut pulse = 0u32;
        // Euclidean rhythm, rotated.
        let has_pulse = |step: usize| {
            let shifted = (step + length - self.rotate as usize % length) % length;
            (shifted * pulses) % length < pulses
        };
        for step in 0..length {
            if !has_pulse(step) {
                continue;
            }
            // With a motif the notes of the figure come round again: the
            // random numbers are taken by the place in the figure instead of
            // the place in the pattern, and the walk starts over with each
            // repetition. A varied note uses its own number.
            let motif = self.motif as u32;
            let (place, round) = if motif >= 2 { (pulse % motif, pulse / motif) } else { (pulse, 0) };
            let varied = round > 0 && hash(self.seed ^ 0x0071_F000, pulse, 0) % 100 < self.variation as u32;
            let source = if varied { 0x1000 + pulse } else { place };
            let h = hash(self.seed, source, self.mutations[pulse as usize] as u32);
            if motif >= 2 && place == 0 {
                position = 0;
            }
            pulse += 1;
            // Move towards a random target, but no further than the contour allows.
            let target = (h % range as u32) as i32;
            position += (target - position).clamp(-max_jump, max_jump);
            // Each repetition of the figure a few notes higher or lower.
            let position = (position + round as i32 * self.sequence as i32).clamp(0, range - 1);
            let mut note = position;
            if (h >> 16) % 100 < self.harmony as u32 {
                // Pull onto the nearest chord tone inside the range.
                let base = self.base as i32;
                note = (0..range)
                    .flat_map(|d| [position - d, position + d])
                    .find(|&p| (0..range).contains(&p) && is_chord_tone(scale, base + p))
                    .unwrap_or(position);
            }
            let Some(mut pitch) = scale.pitch_at(self.base as i32 + note) else { continue };
            // Phrase. Again with random numbers of its own: a rest or a
            // repeat replaces one note and leaves all the others as they are.
            let phrase = hash(self.seed ^ 0xF4A5_E000, pulse - 1, self.mutations[pulse as usize - 1] as u32);
            let walked = pitch;
            if (phrase >> 8) % 100 < self.repeat as u32 {
                pitch = previous.unwrap_or(pitch);
            }
            previous = Some(walked);
            // The first note always plays, so a phrase has a beginning.
            if pulse > 1 && phrase % 100 < self.rests as u32 {
                continue;
            }
            if (phrase >> 16) % 100 < self.ratchet as u32 {
                self.ratchets[step] = 2 + ((phrase >> 24) % (MAX_RATCHET as u32 - 1)) as u8;
            }
            // Shape. Its random numbers are independent of the pitch's, so
            // turning a shape parameter never changes the notes.
            let shape = hash(self.seed ^ 0x5A17_E000, pulse - 1, self.mutations[pulse as usize - 1] as u32);
            let mut velocity = self.velocity as i32;
            if step % 4 == 0 {
                velocity += self.accent.min(100) as i32 * MAX_ACCENT / 100;
            }
            let spread = self.vel_var.min(100) as i32 * MAX_VEL_VAR / 100;
            velocity += (shape % (2 * spread as u32 + 1)) as i32 - spread;
            let mut note_length = self.length.max(1) as u32;
            if (shape >> 8) % 100 < self.len_var as u32 {
                if (shape >> 16) & 1 == 0 {
                    note_length = (note_length / 2).max(1);
                } else {
                    // Legato: hold until the next note (which may be the
                    // first one again, after the loop point).
                    let gap = (1..=length).find(|&d| has_pulse((step + d) % length)).unwrap_or(length);
                    note_length = (gap as u32 * 4).min(255);
                }
            }
            let mut params = Step::new(velocity.clamp(1, 127) as u8, note_length as u8);
            params.probability = self.chance.min(100);
            // Call and response: silent in the other pattern's phrases.
            let odd_phrase = (step / self.phrase.max(1) as usize) % 2 == 1;
            match self.role {
                Role::Call if odd_phrase => continue,
                Role::Answer if !odd_phrase => continue,
                _ => {}
            }
            let mut pitches = [pitch, Pitch::NONE, Pitch::NONE, Pitch::NONE];
            if (phrase >> 4) % 100 < self.chords as u32 {
                // Stack thirds of the scale on the note, as far as they exist.
                let root = pitch.octave() as i32 * scale.len() as i32 + pitch.degree() as i32;
                for (i, slot) in pitches.iter_mut().enumerate().take(self.chord_size.clamp(2, 4) as usize).skip(1) {
                    *slot = scale.pitch_at(root + 2 * i as i32).unwrap_or(Pitch::NONE);
                }
            }
            self.steps[step] = MelodicStep { step: params, pitches };
        }
    }

    /// The step as it should be played: nothing if the player dropped it.
    pub fn playable(&self, step: usize) -> MelodicStep {
        if self.is_muted(step) { MelodicStep::EMPTY } else { self.steps[step] }
    }

    /// Turns the current result into an ordinary, editable melodic pattern.
    pub fn freeze(&self) -> MelodicPattern {
        let mut pattern = MelodicPattern::new();
        for step in 0..MAX_STEPS {
            *pattern.step_mut(step) = self.playable(step);
        }
        pattern
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::ScaleKind;

    const C_MINOR: Scale = Scale::new(0, ScaleKind::Minor);

    fn notes(g: &GenPattern, length: usize, scale: &Scale) -> Vec<Option<u8>> {
        (0..length).map(|s| scale.midi(g.step(s).pitches[0])).collect()
    }
    fn rhythm(g: &GenPattern, length: usize) -> String {
        (0..length).map(|s| if g.step(s).step.is_empty() { '.' } else { 'x' }).collect()
    }

    #[test]
    fn rhythm_is_euclidean_and_rotates() {
        let mut g = GenPattern::new(28, 1);
        g.pulses = 3;
        g.generate(8, &C_MINOR);
        assert_eq!(rhythm(&g, 8), "x..x..x.");
        g.rotate = 1;
        g.generate(8, &C_MINOR);
        assert_eq!(rhythm(&g, 8), ".x..x..x");
        g.pulses = 200;
        g.generate(8, &C_MINOR);
        assert_eq!(rhythm(&g, 8), "xxxxxxxx", "never more notes than steps");
        g.pulses = 0;
        g.generate(8, &C_MINOR);
        assert_eq!(rhythm(&g, 8), "........");
    }

    #[test]
    fn deterministic_and_seed_dependent() {
        let mut a = GenPattern::new(28, 7);
        a.pulses = 16;
        let mut b = a.clone();
        a.generate(16, &C_MINOR);
        b.generate(16, &C_MINOR);
        assert_eq!(a, b, "same parameters and seed, same melody");
        b.reseed();
        b.generate(16, &C_MINOR);
        assert_ne!(notes(&a, 16, &C_MINOR), notes(&b, 16, &C_MINOR));
    }

    #[test]
    fn range_contour_and_harmony_shape_the_melody() {
        let mut g = GenPattern::new(28, 3);
        g.pulses = 32;
        g.harmony = 0;
        for (range, contour) in [(1, 0), (5, 0), (8, 100), (24, 50)] {
            g.range = range;
            g.contour = contour;
            g.generate(32, &C_MINOR);
            let positions: Vec<i32> = (0..32)
                .map(|s| {
                    let p = g.step(s).pitches[0];
                    p.octave() as i32 * 7 + p.degree() as i32 - 28
                })
                .collect();
            assert!(positions.iter().all(|p| (0..range as i32).contains(p)), "inside the range: {positions:?}");
            let max_jump = 1 + contour as i32 * (range as i32 - 1) / 100;
            assert!(positions.windows(2).all(|w| (w[1] - w[0]).abs() <= max_jump), "jumps: {positions:?}");
            if range > 1 {
                assert!(positions.iter().any(|&p| p != positions[0]), "it moves: {positions:?}");
            }
        }
        // Full harmony: only root, third and fifth of C minor.
        g.range = 12;
        g.harmony = 100;
        g.generate(32, &C_MINOR);
        assert!(notes(&g, 32, &C_MINOR).iter().all(|n| matches!(n.unwrap() % 12, 0 | 3 | 7)));
    }

    #[test]
    fn shape_sets_velocity_and_length_without_touching_the_notes() {
        let mut g = GenPattern::new(28, 5);
        g.pulses = 8;
        g.generate(16, &C_MINOR);
        let melody = notes(&g, 16, &C_MINOR);
        let velocities = |g: &GenPattern| (0..16).step_by(2).map(|s| g.step(s).step.velocity).collect::<Vec<_>>();
        let lengths = |g: &GenPattern| (0..16).step_by(2).map(|s| g.step(s).step.length).collect::<Vec<_>>();
        // The defaults are what the first generator did: 110 on the beat, 90 off it.
        assert_eq!(velocities(&g), [110, 90, 110, 90, 110, 90, 110, 90]);
        assert_eq!(lengths(&g), [MelodicPattern::DEFAULT_LENGTH; 8]);

        g.velocity = 60;
        g.accent = 0;
        g.length = 2;
        g.generate(16, &C_MINOR);
        assert_eq!(velocities(&g), [60; 8]);
        assert_eq!(lengths(&g), [2; 8]);

        g.accent = 100;
        g.generate(16, &C_MINOR);
        assert_eq!(velocities(&g), [100, 60, 100, 60, 100, 60, 100, 60]);

        g.accent = 0;
        g.vel_var = 50;
        g.generate(16, &C_MINOR);
        let v = velocities(&g);
        assert!(v.iter().all(|v| (40..=80).contains(v)), "within the spread: {v:?}");
        assert!(v.iter().any(|&x| x != v[0]), "it varies: {v:?}");

        g.len_var = 100;
        g.generate(16, &C_MINOR);
        let l = lengths(&g);
        assert!(l.iter().all(|&x| x == 1 || x == 8), "short, or held to the next note two steps on: {l:?}");
        assert!(l.contains(&1) && l.contains(&8), "{l:?}");

        assert_eq!(notes(&g, 16, &C_MINOR), melody, "shaping never changes the pitches");
        // The file representation round-trips; shorter (older) data keeps the rest.
        let mut other = GenPattern::new(28, 5);
        other.set_extra(&g.extra());
        assert_eq!(other.extra(), g.extra());
        other.set_extra(&[33]);
        assert_eq!((other.velocity, other.vel_var), (33, 50));
        assert_eq!(GenPattern::new(0, 0).extra().len(), EXTRA);
    }

    #[test]
    fn phrase_adds_rests_repeats_and_ratchets() {
        let mut g = GenPattern::new(28, 9);
        g.pulses = 16;
        g.range = 12;
        g.contour = 100;
        g.harmony = 0;
        g.generate(16, &C_MINOR);
        let plain = notes(&g, 16, &C_MINOR);
        assert!((0..16).all(|s| g.ratchet_at(s) == 1));

        // Rests take notes out; the ones that stay are the same as before.
        g.rests = 50;
        g.generate(16, &C_MINOR);
        let rested = notes(&g, 16, &C_MINOR);
        let holes = rested.iter().filter(|n| n.is_none()).count();
        assert!((3..13).contains(&holes), "about half, got {holes}");
        assert!(rested[0].is_some(), "the first note always plays");
        assert!(rested.iter().zip(&plain).all(|(r, p)| r.is_none() || r == p));
        let again = {
            g.generate(16, &C_MINOR);
            notes(&g, 16, &C_MINOR)
        };
        assert_eq!(again, rested, "the holes are fixed, not rolled each time");
        g.rests = 0;

        // Repeats copy the note before; all other notes stay.
        g.repeat = 50;
        g.generate(16, &C_MINOR);
        let repeated = notes(&g, 16, &C_MINOR);
        let changed: Vec<usize> = (0..16).filter(|&s| repeated[s] != plain[s]).collect();
        assert!(!changed.is_empty());
        assert!(changed.iter().all(|&s| repeated[s] == plain[s - 1]), "a changed note is the one before it");
        g.repeat = 100;
        g.generate(16, &C_MINOR);
        assert_eq!(notes(&g, 16, &C_MINOR)[1..], plain[..15]);
        g.repeat = 0;

        // Ratchets: some steps get two to four hits, the notes stay.
        g.ratchet = 50;
        g.generate(16, &C_MINOR);
        assert_eq!(notes(&g, 16, &C_MINOR), plain);
        let bursts: Vec<u8> = (0..16).map(|s| g.ratchet_at(s)).collect();
        assert!(bursts.iter().all(|b| (1..=MAX_RATCHET).contains(b)));
        let n = bursts.iter().filter(|&&b| b > 1).count();
        assert!((3..13).contains(&n), "about half, got {bursts:?}");
    }

    #[test]
    fn motif_repeats_a_figure_with_variation_and_sequence() {
        let mut g = GenPattern::new(28, 21);
        g.pulses = 16;
        g.range = 12;
        g.contour = 100;
        g.harmony = 0;
        g.motif = 4;
        g.generate(16, &C_MINOR);
        let n = notes(&g, 16, &C_MINOR);
        assert!(n[..4].iter().any(|&x| x != n[0]), "the figure is not one note: {n:?}");
        for round in 1..4 {
            assert_eq!(n[round * 4..round * 4 + 4], n[..4], "repetition {round}: {n:?}");
        }
        // Variation changes some notes of the repetitions, never the first statement.
        g.variation = 50;
        g.generate(16, &C_MINOR);
        let v = notes(&g, 16, &C_MINOR);
        assert_eq!(v[..4], n[..4]);
        let changed = (4..16).filter(|&s| v[s] != n[s]).count();
        assert!((1..12).contains(&changed), "some notes vary, got {changed}: {v:?}");
        // Sequence: each repetition one scale note higher.
        g.variation = 0;
        g.sequence = 1;
        g.range = 24;
        g.contour = 20;
        g.generate(16, &C_MINOR);
        let position = |g: &GenPattern, s: usize| {
            let p = g.step(s).pitches[0];
            p.octave() as i32 * 7 + p.degree() as i32
        };
        for s in 0..12 {
            assert_eq!(position(&g, s + 4), position(&g, s) + 1, "step {s}");
        }
    }

    #[test]
    fn chords_and_call_and_response() {
        let mut g = GenPattern::new(28, 4);
        g.pulses = 16;
        g.generate(16, &C_MINOR);
        let melody = notes(&g, 16, &C_MINOR);
        assert!((0..16).all(|s| g.step(s).pitches[1].is_none()), "single notes by default");

        g.chords = 100;
        g.chord_size = 3;
        g.generate(16, &C_MINOR);
        assert_eq!(notes(&g, 16, &C_MINOR), melody, "the melody is the lowest note of each chord");
        for s in 0..16 {
            let p = g.step(s).pitches;
            let at = |i: usize| p[i].octave() as i32 * 7 + p[i].degree() as i32;
            assert_eq!((at(1) - at(0), at(2) - at(0)), (2, 4), "thirds of the scale");
            assert!(p[3].is_none());
        }
        g.chords = 0;

        // Call and Answer with the same phrase length never play together
        // and together cover what Solo plays.
        g.phrase = 4;
        g.role = Role::Call;
        g.generate(16, &C_MINOR);
        assert_eq!(rhythm(&g, 16), "xxxx....xxxx....");
        let call = notes(&g, 16, &C_MINOR);
        g.role = Role::Answer;
        g.generate(16, &C_MINOR);
        assert_eq!(rhythm(&g, 16), "....xxxx....xxxx");
        let answer = notes(&g, 16, &C_MINOR);
        assert!((0..16).all(|s| call[s].or(answer[s]) == melody[s]));
    }

    #[test]
    fn evolve_changes_some_notes_and_muting_survives() {
        let mut g = GenPattern::new(28, 11);
        g.pulses = 16;
        g.range = 12;
        g.contour = 100;
        g.harmony = 0;
        g.generate(16, &C_MINOR);
        let before = notes(&g, 16, &C_MINOR);
        g.toggle_mute(3);
        // evolve = 0: nothing changes, whatever the random numbers are.
        g.evolve(|| 0);
        g.generate(16, &C_MINOR);
        assert_eq!(notes(&g, 16, &C_MINOR), before);
        // evolve = 25 with a counter as "random": every fourth-ish note is re-rolled.
        g.evolve = 25;
        let mut n = 0;
        g.evolve(|| {
            n += 13;
            n
        });
        g.generate(16, &C_MINOR);
        let after = notes(&g, 16, &C_MINOR);
        let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        assert!((1..16).contains(&changed), "some but not all notes change, got {changed}");
        assert!(g.is_muted(3) && g.playable(3) == MelodicStep::EMPTY);
        // Freezing keeps what is heard: the muted step is gone, the rest stays.
        let frozen = g.freeze();
        assert!(frozen.step(3).step.is_empty());
        assert_eq!(frozen.step(0), g.step(0));
    }
}
