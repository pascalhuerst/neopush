//! Output side driver: keeps a shadow of all LEDs and the display and only
//! sends what actually changed. The Push is known to choke when flooded, so
//! redundant traffic must be avoided.
//!
//! The shadow is what we *sent*, not what the Push shows: a message can get
//! lost on the way or be ignored by a Push that is busy or still starting.
//! Nothing reports that, and an LED or display line that never changes
//! again would stay wrong for good. [`Push::refresh`] therefore repeats the
//! whole state slowly in the background, a few items at a time.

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
    /// Where [`Push::refresh`] continues.
    refresh_at: u8,
}

/// Things `refresh` cycles through: pads, CC LEDs, display lines.
const REFRESH_SLOTS: usize = 64 + 128 + LINES;

impl<T: MidiOut> Push<T> {
    pub fn new(out: T) -> Self {
        Self { out, pads: [UNKNOWN; 64], cc_leds: [UNKNOWN; 128], display: Display::new(), refresh_at: 0 }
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

    /// Sends up to `items` things again that were sent before (LED values,
    /// display lines), continuing where the last call stopped. Called at a
    /// steady slow rate this repairs anything the Push missed, within one
    /// cycle of everything (about 130 items when all LEDs are in use).
    /// A transport that is full simply ends the call; nothing is lost.
    pub fn refresh(&mut self, items: usize) {
        let mut sent = 0;
        for _ in 0..REFRESH_SLOTS {
            if sent == items {
                break;
            }
            let slot = self.refresh_at as usize;
            let result = if slot < 64 {
                match self.pads[slot] {
                    UNKNOWN => None,
                    value => Some(self.out.send(&command::pad_led(Pad::from_index(slot as u8), value))),
                }
            } else if slot < 64 + 128 {
                match self.cc_leds[slot - 64] {
                    UNKNOWN => None,
                    value => Some(self.out.send(&command::button_led((slot - 64) as u8, value))),
                }
            } else {
                let line = slot - (64 + 128);
                self.display.sent_line(line).map(|text| self.out.send(&command::write_line(line as u8, text)))
            };
            match result {
                Some(Err(_)) => return, // try this one again next time
                Some(Ok(())) => sent += 1,
                None => {}
            }
            self.refresh_at = ((slot + 1) % REFRESH_SLOTS) as u8;
        }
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
    fn refresh_repeats_what_was_sent() {
        let mut push = Push::new(Capture::default());
        push.refresh(100);
        assert!(push.out().0.is_empty(), "nothing was sent yet, nothing to repeat");
        push.set_pad(Pad::new(1, 0), Rgb::RED).unwrap();
        push.set_button(Button::Play, MonoLed::ON).unwrap();
        push.display.write(3, 0, "hello");
        push.flush_display().unwrap();
        let first = push.out().0.clone();
        assert_eq!(first.len(), 2 + 4);
        // Two items per call: after three calls everything went out again.
        push.refresh(2);
        assert_eq!(push.out().0.len(), first.len() + 2);
        push.refresh(2);
        push.refresh(2);
        let mut again = push.out().0[first.len()..].to_vec();
        let mut expected = first.clone();
        again.sort();
        expected.sort();
        assert_eq!(again, expected);
        // And it goes round.
        push.refresh(1);
        assert_eq!(push.out().0.last(), Some(&vec![0x90, 37, 5]));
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
