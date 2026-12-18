//! Decoding of what the Push sends into typed events.

use super::controls::{Button, Encoder, Pad, FOOTSWITCH_CC, TOUCH_STRIP_NOTE};
use crate::midi::MidiMessage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushEvent {
    PadPressed { pad: Pad, velocity: u8 },
    PadReleased { pad: Pad },
    /// Polyphonic aftertouch (only in poly pressure mode).
    PadPressure { pad: Pad, pressure: u8 },
    /// Channel aftertouch: the hardest pressed pad (default mode).
    ChannelPressure { pressure: u8 },
    ButtonPressed(Button),
    ButtonReleased(Button),
    /// Relative movement, positive = clockwise.
    EncoderTurned { encoder: Encoder, delta: i8 },
    EncoderTouched { encoder: Encoder, touched: bool },
    TouchStripTouched { touched: bool },
    /// Raw 14 bit value as sent via pitch bend; meaning depends on the strip mode.
    TouchStrip { value: u16 },
    Footswitch { index: u8, pressed: bool },
}

impl PushEvent {
    /// Decodes a MIDI message from the Push. Returns `None` for anything
    /// that is not a known control (SysEx replies, unknown CCs, ...).
    pub fn from_midi(msg: &MidiMessage<'_>) -> Option<PushEvent> {
        match *msg {
            MidiMessage::NoteOn { note, velocity, .. } => Self::note(note, velocity),
            MidiMessage::NoteOff { note, .. } => Self::note(note, 0),
            MidiMessage::PolyPressure { note, pressure, .. } => {
                Pad::from_note(note).map(|pad| PushEvent::PadPressure { pad, pressure })
            }
            MidiMessage::ChannelPressure { pressure, .. } => {
                Some(PushEvent::ChannelPressure { pressure })
            }
            MidiMessage::PitchBend { value, .. } => Some(PushEvent::TouchStrip { value }),
            MidiMessage::ControlChange { controller, value, .. } => {
                if let Some(encoder) = Encoder::from_cc(controller) {
                    // 7 bit two's complement: 1..63 clockwise, 127..64 counter clockwise.
                    let delta = if value < 64 { value as i8 } else { (value as i16 - 128) as i8 };
                    Some(PushEvent::EncoderTurned { encoder, delta })
                } else if let Some(button) = Button::from_cc(controller) {
                    Some(if value > 0 {
                        PushEvent::ButtonPressed(button)
                    } else {
                        PushEvent::ButtonReleased(button)
                    })
                } else {
                    FOOTSWITCH_CC
                        .iter()
                        .position(|&cc| cc == controller)
                        .map(|i| PushEvent::Footswitch { index: i as u8, pressed: value >= 64 })
                }
            }
            _ => None,
        }
    }

    fn note(note: u8, velocity: u8) -> Option<PushEvent> {
        if let Some(pad) = Pad::from_note(note) {
            Some(if velocity > 0 {
                PushEvent::PadPressed { pad, velocity }
            } else {
                PushEvent::PadReleased { pad }
            })
        } else if let Some(encoder) = Encoder::from_touch_note(note) {
            Some(PushEvent::EncoderTouched { encoder, touched: velocity > 0 })
        } else if note == TOUCH_STRIP_NOTE {
            Some(PushEvent::TouchStripTouched { touched: velocity > 0 })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(controller: u8, value: u8) -> Option<PushEvent> {
        PushEvent::from_midi(&MidiMessage::ControlChange { channel: 0, controller, value })
    }
    fn on(note: u8, velocity: u8) -> Option<PushEvent> {
        PushEvent::from_midi(&MidiMessage::NoteOn { channel: 0, note, velocity })
    }

    #[test]
    fn pads() {
        assert_eq!(on(36, 90), Some(PushEvent::PadPressed { pad: Pad::new(0, 0), velocity: 90 }));
        assert_eq!(on(99, 0), Some(PushEvent::PadReleased { pad: Pad::new(7, 7) }));
    }

    #[test]
    fn encoders() {
        let e = Encoder::Track(0);
        assert_eq!(cc(71, 1), Some(PushEvent::EncoderTurned { encoder: e, delta: 1 }));
        assert_eq!(cc(71, 127), Some(PushEvent::EncoderTurned { encoder: e, delta: -1 }));
        assert_eq!(cc(14, 125), Some(PushEvent::EncoderTurned { encoder: Encoder::Tempo, delta: -3 }));
        assert_eq!(on(0, 127), Some(PushEvent::EncoderTouched { encoder: e, touched: true }));
        assert_eq!(on(10, 0), Some(PushEvent::EncoderTouched { encoder: Encoder::Tempo, touched: false }));
    }

    #[test]
    fn buttons_strip_and_pedals() {
        assert_eq!(cc(85, 127), Some(PushEvent::ButtonPressed(Button::Play)));
        assert_eq!(cc(85, 0), Some(PushEvent::ButtonReleased(Button::Play)));
        assert_eq!(cc(102, 127), Some(PushEvent::ButtonPressed(Button::Lower(0))));
        assert_eq!(on(12, 127), Some(PushEvent::TouchStripTouched { touched: true }));
        assert_eq!(cc(69, 127), Some(PushEvent::Footswitch { index: 1, pressed: true }));
        assert_eq!(cc(100, 127), None);
    }
}
