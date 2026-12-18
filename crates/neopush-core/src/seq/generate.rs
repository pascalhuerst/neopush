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
    /// Scale position of the lowest possible note.
    pub base: u8,
    pub seed: u32,
    /// Bit per step: notes the player dropped.
    pub muted: u64,
    /// How often each note has been re-rolled.
    pub(super) mutations: [u8; MAX_STEPS],
    /// The generated result.
    steps: [MelodicStep; MAX_STEPS],
}

pub const MAX_RANGE: u8 = 24;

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
            base,
            seed,
            muted: 0,
            mutations: [0; MAX_STEPS],
            steps: [MelodicStep::EMPTY; MAX_STEPS],
        }
    }

    /// The generated note of a step (also present when the step is muted).
    pub fn step(&self, step: usize) -> &MelodicStep {
        &self.steps[step]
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
        let length = length.clamp(1, MAX_STEPS);
        let pulses = (self.pulses as usize).min(length);
        let range = self.range.clamp(1, MAX_RANGE) as i32;
        let max_jump = 1 + self.contour.min(100) as i32 * (range - 1) / 100;
        let mut position = 0i32; // start on the lowest note, the root by default
        let mut pulse = 0u32;
        for step in 0..length {
            // Euclidean rhythm, rotated.
            let shifted = (step + length - self.rotate as usize % length) % length;
            if (shifted * pulses) % length >= pulses {
                continue;
            }
            let h = hash(self.seed, pulse, self.mutations[pulse as usize] as u32);
            pulse += 1;
            // Move towards a random target, but no further than the contour allows.
            let target = (h % range as u32) as i32;
            position += (target - position).clamp(-max_jump, max_jump);
            let mut note = position;
            if (h >> 16) % 100 < self.harmony as u32 {
                // Pull onto the nearest chord tone inside the range.
                let base = self.base as i32;
                note = (0..range)
                    .flat_map(|d| [position - d, position + d])
                    .find(|&p| (0..range).contains(&p) && is_chord_tone(scale, base + p))
                    .unwrap_or(position);
            }
            let Some(pitch) = scale.pitch_at(self.base as i32 + note) else { continue };
            let velocity = if step % 4 == 0 { 110 } else { 90 };
            let mut params = Step::new(velocity, MelodicPattern::DEFAULT_LENGTH);
            params.probability = self.chance.min(100);
            self.steps[step] = MelodicStep { step: params, pitches: [pitch, Pitch::NONE, Pitch::NONE, Pitch::NONE] };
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
