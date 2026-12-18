//! Scales and scale-relative pitches.
//!
//! Melodic patterns store pitches relative to the global scale (octave +
//! degree), not as MIDI notes. Changing the scale or root therefore moves
//! every melody along with it.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleKind {
    Major,
    Minor,
    Dorian,
    Phrygian,
    Lydian,
    Mixolydian,
    Locrian,
    HarmonicMinor,
    MelodicMinor,
    MajorPentatonic,
    MinorPentatonic,
    Blues,
    WholeTone,
    Chromatic,
}

impl ScaleKind {
    pub const ALL: [ScaleKind; 14] = [
        ScaleKind::Major, ScaleKind::Minor, ScaleKind::Dorian, ScaleKind::Phrygian,
        ScaleKind::Lydian, ScaleKind::Mixolydian, ScaleKind::Locrian, ScaleKind::HarmonicMinor,
        ScaleKind::MelodicMinor, ScaleKind::MajorPentatonic, ScaleKind::MinorPentatonic,
        ScaleKind::Blues, ScaleKind::WholeTone, ScaleKind::Chromatic,
    ];

    /// Semitone offsets from the root.
    pub const fn intervals(self) -> &'static [u8] {
        match self {
            ScaleKind::Major => &[0, 2, 4, 5, 7, 9, 11],
            ScaleKind::Minor => &[0, 2, 3, 5, 7, 8, 10],
            ScaleKind::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            ScaleKind::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            ScaleKind::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            ScaleKind::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            ScaleKind::Locrian => &[0, 1, 3, 5, 6, 8, 10],
            ScaleKind::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            ScaleKind::MelodicMinor => &[0, 2, 3, 5, 7, 9, 11],
            ScaleKind::MajorPentatonic => &[0, 2, 4, 7, 9],
            ScaleKind::MinorPentatonic => &[0, 3, 5, 7, 10],
            ScaleKind::Blues => &[0, 3, 5, 6, 7, 10],
            ScaleKind::WholeTone => &[0, 2, 4, 6, 8, 10],
            ScaleKind::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        }
    }

    /// Name for the display, at most 8 characters.
    pub const fn name(self) -> &'static str {
        match self {
            ScaleKind::Major => "Major",
            ScaleKind::Minor => "Minor",
            ScaleKind::Dorian => "Dorian",
            ScaleKind::Phrygian => "Phrygian",
            ScaleKind::Lydian => "Lydian",
            ScaleKind::Mixolydian => "Mixolyd",
            ScaleKind::Locrian => "Locrian",
            ScaleKind::HarmonicMinor => "HarmMin",
            ScaleKind::MelodicMinor => "MelMin",
            ScaleKind::MajorPentatonic => "MajPent",
            ScaleKind::MinorPentatonic => "MinPent",
            ScaleKind::Blues => "Blues",
            ScaleKind::WholeTone => "WholeTn",
            ScaleKind::Chromatic => "Chromat",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&k| k == self).unwrap_or(0)
    }
}

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// A pitch relative to a scale: octave in the high nibble, scale degree in
/// the low nibble.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pitch(pub u8);

impl Pitch {
    /// Marks an unused note slot.
    pub const NONE: Pitch = Pitch(0xFF);

    pub const fn new(octave: u8, degree: u8) -> Self {
        Pitch((octave << 4) | (degree & 0x0F))
    }
    pub const fn octave(self) -> u8 {
        self.0 >> 4
    }
    pub const fn degree(self) -> u8 {
        self.0 & 0x0F
    }
    pub const fn is_none(self) -> bool {
        self.0 == 0xFF
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    /// Root pitch class, `0..12` (0 = C).
    pub root: u8,
    pub kind: ScaleKind,
}

impl Scale {
    pub const fn new(root: u8, kind: ScaleKind) -> Self {
        Self { root: root % 12, kind }
    }

    /// Notes per octave.
    pub const fn len(&self) -> usize {
        self.kind.intervals().len()
    }
    pub const fn is_empty(&self) -> bool {
        false
    }

    /// The MIDI note of a pitch, if it is in range. Degrees beyond the scale
    /// (patterns written in a larger scale) fold onto the highest degree.
    pub fn midi(&self, pitch: Pitch) -> Option<u8> {
        if pitch.is_none() {
            return None;
        }
        let intervals = self.kind.intervals();
        let degree = (pitch.degree() as usize).min(intervals.len() - 1);
        let note = self.root as u16 + 12 * pitch.octave() as u16 + intervals[degree] as u16;
        (note < 128).then_some(note as u8)
    }

    /// The pitch at a linear position (`octave * len + degree`), used to lay
    /// consecutive scale notes out on pad rows.
    pub fn pitch_at(&self, position: i32) -> Option<Pitch> {
        let n = self.len() as i32;
        if position < 0 {
            return None;
        }
        let pitch = Pitch::new((position / n).min(15) as u8, (position % n) as u8);
        self.midi(pitch).map(|_| pitch)
    }

    /// Highest valid linear position.
    pub fn max_position(&self) -> i32 {
        (0..(11 * self.len() as i32)).rev().find(|&p| self.pitch_at(p).is_some()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitches_follow_the_scale() {
        let c_major = Scale::new(0, ScaleKind::Major);
        let d_minor = Scale::new(2, ScaleKind::Minor);
        let third = Pitch::new(4, 2);
        assert_eq!(c_major.midi(third), Some(52)); // E3
        assert_eq!(d_minor.midi(third), Some(53)); // F3
        assert_eq!(c_major.midi(Pitch::NONE), None);
    }

    #[test]
    fn positions_and_range() {
        let s = Scale::new(0, ScaleKind::MinorPentatonic);
        assert_eq!(s.pitch_at(20), Some(Pitch::new(4, 0)));
        assert_eq!(s.midi(s.pitch_at(21).unwrap()), Some(51));
        assert_eq!(s.pitch_at(-1), None);
        assert_eq!(s.midi(s.pitch_at(s.max_position()).unwrap()), Some(127));
        assert_eq!(s.pitch_at(s.max_position() + 1), None);
        // A degree from a 7 note scale folds onto the top degree of a 5 note scale.
        assert_eq!(s.midi(Pitch::new(4, 6)), Some(58));
    }

    #[test]
    fn every_scale_is_sane() {
        for kind in ScaleKind::ALL {
            let iv = kind.intervals();
            assert!(iv[0] == 0 && iv.windows(2).all(|w| w[0] < w[1]) && *iv.last().unwrap() < 12);
            assert!(kind.name().len() <= 8);
        }
    }
}
