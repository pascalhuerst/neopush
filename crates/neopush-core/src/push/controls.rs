//! The physical controls of the Push 1 and their MIDI addresses.

/// One of the 64 pads. `x` is the column from the left, `y` the row from the
/// bottom, both `0..8`. The bottom left pad is MIDI note 36.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pad {
    pub x: u8,
    pub y: u8,
}

impl Pad {
    pub const FIRST_NOTE: u8 = 36;
    pub const LAST_NOTE: u8 = 99;

    pub const fn new(x: u8, y: u8) -> Self {
        assert!(x < 8 && y < 8);
        Self { x, y }
    }
    /// Index `0..64`, counted left to right, bottom to top.
    pub const fn index(self) -> u8 {
        self.y * 8 + self.x
    }
    pub const fn from_index(index: u8) -> Self {
        Self::new(index % 8, index / 8)
    }
    pub const fn note(self) -> u8 {
        Self::FIRST_NOTE + self.index()
    }
    pub const fn from_note(note: u8) -> Option<Self> {
        if note >= Self::FIRST_NOTE && note <= Self::LAST_NOTE {
            Some(Self::from_index(note - Self::FIRST_NOTE))
        } else {
            None
        }
    }
    pub fn all() -> impl Iterator<Item = Pad> {
        (0..64).map(Pad::from_index)
    }
}

/// What kind of LED sits behind a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedKind {
    /// Single colour, see [`super::MonoLed`].
    Mono,
    /// Red/orange/yellow/green, see [`super::BiLed`].
    BiColor,
    /// Full palette like the pads, see [`super::Rgb`].
    Rgb,
}

macro_rules! plain_buttons {
    ($($variant:ident = $cc:literal, $name:literal;)*) => {
        /// Every button on the Push 1. All buttons send CC on channel 1
        /// (127 = pressed, 0 = released) and their LED is set with the same CC.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Button {
            $($variant,)*
            /// Upper row under the display ("selection"), `0..8` from the left. CC 20..=27.
            Upper(u8),
            /// Lower row under the display ("state"), `0..8` from the left. CC 102..=109.
            Lower(u8),
            /// Scene / time division column right of the pads, `0..8`:
            /// 0 = CC 43 = the button labelled "1/32t" ... 7 = CC 36 = "1/4"
            /// (verified on hardware). Assumed to run top to bottom.
            Scene(u8),
        }

        impl Button {
            const PLAIN: &'static [Button] = &[$(Button::$variant,)*];

            pub const fn cc(self) -> u8 {
                match self {
                    $(Button::$variant => $cc,)*
                    Button::Upper(i) => 20 + i,
                    Button::Lower(i) => 102 + i,
                    Button::Scene(i) => 43 - i,
                }
            }

            pub const fn from_cc(cc: u8) -> Option<Button> {
                match cc {
                    $($cc => Some(Button::$variant),)*
                    20..=27 => Some(Button::Upper(cc - 20)),
                    102..=109 => Some(Button::Lower(cc - 102)),
                    36..=43 => Some(Button::Scene(43 - cc)),
                    _ => None,
                }
            }

            /// The label printed on the device.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Button::$variant => $name,)*
                    Button::Upper(_) => "Upper row",
                    Button::Lower(_) => "Lower row",
                    Button::Scene(_) => "Scene",
                }
            }
        }
    };
}

plain_buttons! {
    TapTempo = 3, "Tap Tempo";
    Metronome = 9, "Metronome";
    Master = 28, "Master";
    Stop = 29, "Stop";
    Left = 44, "Left";
    Right = 45, "Right";
    Up = 46, "Up";
    Down = 47, "Down";
    Select = 48, "Select";
    Shift = 49, "Shift";
    Note = 50, "Note";
    Session = 51, "Session";
    AddEffect = 52, "Add Effect";
    AddTrack = 53, "Add Track";
    OctaveDown = 54, "Octave Down";
    OctaveUp = 55, "Octave Up";
    Repeat = 56, "Repeat";
    Accent = 57, "Accent";
    Scales = 58, "Scales";
    User = 59, "User";
    Mute = 60, "Mute";
    Solo = 61, "Solo";
    In = 62, "In";
    Out = 63, "Out";
    Play = 85, "Play";
    Record = 86, "Record";
    New = 87, "New";
    Duplicate = 88, "Duplicate";
    Automation = 89, "Automation";
    FixedLength = 90, "Fixed Length";
    Device = 110, "Device";
    Browse = 111, "Browse";
    Track = 112, "Track";
    Clip = 113, "Clip";
    Volume = 114, "Volume";
    PanSend = 115, "Pan & Send";
    Quantize = 116, "Quantize";
    Double = 117, "Double";
    Delete = 118, "Delete";
    Undo = 119, "Undo";
}

impl Button {
    pub const fn led_kind(self) -> LedKind {
        match self {
            Button::Upper(_) | Button::Scene(_) => LedKind::BiColor,
            Button::Lower(_) => LedKind::Rgb,
            _ => LedKind::Mono,
        }
    }

    /// All 64 buttons.
    pub fn all() -> impl Iterator<Item = Button> {
        Self::PLAIN
            .iter()
            .copied()
            .chain((0..8).map(Button::Upper))
            .chain((0..8).map(Button::Lower))
            .chain((0..8).map(Button::Scene))
    }
}

/// The eleven endless, touch sensitive encoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoder {
    /// Leftmost small encoder (detented). CC 14, touch note 10.
    Tempo,
    /// Second small encoder. CC 15, touch note 9.
    Swing,
    /// The eight encoders above the display, `0..8`. CC 71..=78, touch notes 0..=7.
    Track(u8),
    /// Rightmost encoder. CC 79, touch note 8.
    Master,
}

impl Encoder {
    pub const fn cc(self) -> u8 {
        match self {
            Encoder::Tempo => 14,
            Encoder::Swing => 15,
            Encoder::Track(i) => 71 + i,
            Encoder::Master => 79,
        }
    }
    pub const fn from_cc(cc: u8) -> Option<Encoder> {
        match cc {
            14 => Some(Encoder::Tempo),
            15 => Some(Encoder::Swing),
            71..=78 => Some(Encoder::Track(cc - 71)),
            79 => Some(Encoder::Master),
            _ => None,
        }
    }
    pub const fn touch_note(self) -> u8 {
        match self {
            Encoder::Track(i) => i,
            Encoder::Master => 8,
            Encoder::Swing => 9,
            Encoder::Tempo => 10,
        }
    }
    pub const fn from_touch_note(note: u8) -> Option<Encoder> {
        match note {
            0..=7 => Some(Encoder::Track(note)),
            8 => Some(Encoder::Master),
            9 => Some(Encoder::Swing),
            10 => Some(Encoder::Tempo),
            _ => None,
        }
    }
    /// Index `0..11` in the order Tempo, Swing, Track 1-8, Master.
    pub const fn index(self) -> usize {
        match self {
            Encoder::Tempo => 0,
            Encoder::Swing => 1,
            Encoder::Track(i) => 2 + i as usize,
            Encoder::Master => 10,
        }
    }
}

/// Note sent when the touch strip is touched / released.
pub const TOUCH_STRIP_NOTE: u8 = 12;
/// CCs of the two footswitch jacks.
pub const FOOTSWITCH_CC: [u8; 2] = [64, 69];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_cc_roundtrip_and_uniqueness() {
        let mut seen = [false; 128];
        let mut count = 0;
        for b in Button::all() {
            assert_eq!(Button::from_cc(b.cc()), Some(b));
            assert!(!seen[b.cc() as usize], "duplicate cc {}", b.cc());
            assert!(Encoder::from_cc(b.cc()).is_none());
            seen[b.cc() as usize] = true;
            count += 1;
        }
        assert_eq!(count, 64);
    }

    #[test]
    fn pad_mapping() {
        assert_eq!(Pad::new(0, 0).note(), 36);
        assert_eq!(Pad::new(7, 7).note(), 99);
        assert_eq!(Pad::from_note(44), Some(Pad::new(0, 1)));
        assert_eq!(Pad::from_note(35), None);
        assert_eq!(Pad::from_note(100), None);
    }

    #[test]
    fn scene_buttons_count_from_the_top() {
        assert_eq!(Button::Scene(0).cc(), 43);
        assert_eq!(Button::Scene(7).cc(), 36);
    }
}
