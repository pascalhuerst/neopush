//! LED values for the three kinds of LEDs on the Push 1.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blink {
    #[default]
    None,
    Slow,
    Fast,
}

impl Blink {
    const fn offset(self) -> u8 {
        match self {
            Blink::None => 0,
            Blink::Slow => 1,
            Blink::Fast => 2,
        }
    }
}

/// Value for single colour button LEDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonoLed {
    Off,
    Dim(Blink),
    On(Blink),
}

impl MonoLed {
    pub const DIM: MonoLed = MonoLed::Dim(Blink::None);
    pub const ON: MonoLed = MonoLed::On(Blink::None);

    pub const fn value(self) -> u8 {
        match self {
            MonoLed::Off => 0,
            MonoLed::Dim(b) => 1 + b.offset(),
            MonoLed::On(b) => 4 + b.offset(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiColor {
    Red,
    Orange,
    Yellow,
    Green,
}

/// Value for the red/green bi-colour LEDs (upper display row, scene column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiLed {
    Off,
    Dim(BiColor, Blink),
    On(BiColor, Blink),
}

impl BiLed {
    pub const fn dim(color: BiColor) -> Self {
        BiLed::Dim(color, Blink::None)
    }
    pub const fn on(color: BiColor) -> Self {
        BiLed::On(color, Blink::None)
    }
    pub const fn value(self) -> u8 {
        const fn base(c: BiColor) -> u8 {
            match c {
                BiColor::Red => 1,
                BiColor::Orange => 7,
                BiColor::Yellow => 13,
                BiColor::Green => 19,
            }
        }
        match self {
            BiLed::Off => 0,
            BiLed::Dim(c, b) => base(c) + b.offset(),
            BiLed::On(c, b) => base(c) + 3 + b.offset(),
        }
    }
}

/// Palette index `0..128` for RGB LEDs (pads and lower display row).
///
/// From index 4 on the palette comes in groups of four per hue:
/// `[pale, full, dim, dimmer]`. The named constants are the "full" entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8);

impl Rgb {
    pub const OFF: Rgb = Rgb(0);
    pub const DARK_GREY: Rgb = Rgb(1);
    pub const GREY: Rgb = Rgb(2);
    pub const WHITE: Rgb = Rgb(3);
    pub const RED: Rgb = Rgb(5);
    pub const AMBER: Rgb = Rgb(9);
    pub const YELLOW: Rgb = Rgb(13);
    pub const LIME: Rgb = Rgb(17);
    pub const GREEN: Rgb = Rgb(21);
    pub const SPRING: Rgb = Rgb(25);
    pub const TURQUOISE: Rgb = Rgb(29);
    pub const CYAN: Rgb = Rgb(33);
    pub const SKY: Rgb = Rgb(37);
    pub const OCEAN: Rgb = Rgb(41);
    pub const BLUE: Rgb = Rgb(45);
    pub const ORCHID: Rgb = Rgb(49);
    pub const MAGENTA: Rgb = Rgb(53);
    pub const PINK: Rgb = Rgb(57);

    /// The 14 hues in palette order, "full" brightness.
    pub const HUES: [Rgb; 14] = [
        Rgb::RED, Rgb::AMBER, Rgb::YELLOW, Rgb::LIME, Rgb::GREEN, Rgb::SPRING, Rgb::TURQUOISE,
        Rgb::CYAN, Rgb::SKY, Rgb::OCEAN, Rgb::BLUE, Rgb::ORCHID, Rgb::MAGENTA, Rgb::PINK,
    ];

    /// One step darker within a hue group (only meaningful for the named hues).
    pub const fn dim(self) -> Rgb {
        Rgb(self.0 + 1)
    }
    /// Two steps darker within a hue group.
    pub const fn dimmer(self) -> Rgb {
        Rgb(self.0 + 2)
    }
    pub const fn value(self) -> u8 {
        self.0 & 0x7F
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn led_values() {
        assert_eq!(MonoLed::Off.value(), 0);
        assert_eq!(MonoLed::DIM.value(), 1);
        assert_eq!(MonoLed::ON.value(), 4);
        assert_eq!(MonoLed::On(Blink::Fast).value(), 6);
        assert_eq!(BiLed::dim(BiColor::Red).value(), 1);
        assert_eq!(BiLed::on(BiColor::Red).value(), 4);
        assert_eq!(BiLed::dim(BiColor::Green).value(), 19);
        assert_eq!(BiLed::On(BiColor::Green, Blink::Fast).value(), 24);
    }
}
