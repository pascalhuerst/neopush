//! Output side driver: keeps a shadow of all LEDs and the display and only
//! sends what actually changed. The Push is known to choke when flooded, so
//! redundant traffic must be avoided.

use super::color::{BiLed, MonoLed, Rgb};
use super::command;
use super::controls::{Button, Pad};
use super::display::{Display, LINES};
use crate::hal::MidiOut;

const UNKNOWN: u8 = 0xFF;

pub struct Push<T: MidiOut> {
    out: T,
    pads: [u8; 64],
    cc_leds: [u8; 128],
    /// The display content; call [`Push::flush_display`] after changing it.
    pub display: Display,
}

impl<T: MidiOut> Push<T> {
    pub fn new(out: T) -> Self {
        Self { out, pads: [UNKNOWN; 64], cc_leds: [UNKNOWN; 128], display: Display::new() }
    }

    /// Direct access to the transport for messages the driver does not model.
    pub fn out(&mut self) -> &mut T {
        &mut self.out
    }

    pub fn send_raw(&mut self, bytes: &[u8]) -> Result<(), T::Error> {
        self.out.send(bytes)
    }

    pub fn set_pad(&mut self, pad: Pad, color: Rgb) -> Result<(), T::Error> {
        let value = color.value();
        let slot = &mut self.pads[pad.index() as usize];
        if *slot != value {
            // Shadow only what really went out: a transport with a bounded
            // queue may refuse, and then the next call has to try again.
            self.out.send(&command::pad_led(pad, value))?;
            *slot = value;
        }
        Ok(())
    }

    /// Sets a button LED with a raw value (see `LedKind` for the meaning).
    pub fn set_button_raw(&mut self, button: Button, value: u8) -> Result<(), T::Error> {
        let cc = button.cc();
        let slot = &mut self.cc_leds[cc as usize];
        if *slot != value {
            self.out.send(&command::button_led(cc, value))?;
            *slot = value;
        }
        Ok(())
    }

    pub fn set_button(&mut self, button: Button, led: MonoLed) -> Result<(), T::Error> {
        self.set_button_raw(button, led.value())
    }
    pub fn set_button_bi(&mut self, button: Button, led: BiLed) -> Result<(), T::Error> {
        self.set_button_raw(button, led.value())
    }
    pub fn set_button_rgb(&mut self, button: Button, color: Rgb) -> Result<(), T::Error> {
        self.set_button_raw(button, color.value())
    }

    /// Sends all display lines that changed since the last flush.
    pub fn flush_display(&mut self) -> Result<(), T::Error> {
        for line in 0..LINES {
            if self.display.is_dirty(line) {
                self.out.send(&command::write_line(line as u8, self.display.line(line)))?;
                self.display.mark_clean(line);
            }
        }
        Ok(())
    }

    /// Turns every LED off and blanks the display, regardless of the shadow state.
    pub fn clear_all(&mut self) -> Result<(), T::Error> {
        self.pads = [UNKNOWN; 64];
        self.cc_leds = [UNKNOWN; 128];
        for pad in Pad::all() {
            self.set_pad(pad, Rgb::OFF)?;
        }
        for button in Button::all() {
            self.set_button_raw(button, 0)?;
        }
        self.display.clear();
        self.display.mark_all_dirty();
        self.flush_display()
    }
}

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

    #[test]
    fn leds_are_only_sent_on_change() {
        let mut push = Push::new(Capture::default());
        push.set_pad(Pad::new(1, 0), Rgb::RED).unwrap();
        push.set_pad(Pad::new(1, 0), Rgb::RED).unwrap();
        push.set_button(Button::Play, MonoLed::ON).unwrap();
        push.set_button(Button::Play, MonoLed::ON).unwrap();
        push.set_button(Button::Play, MonoLed::Off).unwrap();
        assert_eq!(push.out().0, vec![vec![0x90, 37, 5], vec![0xB0, 85, 4], vec![0xB0, 85, 0]]);
    }

    #[test]
    fn display_flush_sends_dirty_lines_once() {
        let mut push = Push::new(Capture::default());
        push.flush_display().unwrap();
        assert_eq!(push.out().0.len(), 4, "initial flush sends all lines");
        push.display.write(3, 0, "hello");
        push.flush_display().unwrap();
        push.flush_display().unwrap();
        let sent = &push.out().0;
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[4][4], 0x1B);
        assert_eq!(&sent[4][8..13], b"hello");
    }

    #[test]
    fn clear_all_covers_every_led() {
        let mut push = Push::new(Capture::default());
        push.clear_all().unwrap();
        assert_eq!(push.out().0.len(), 64 + 64 + 4);
    }
}
