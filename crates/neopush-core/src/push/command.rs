//! Encoding of the messages sent to the Push. Everything is returned as
//! fixed size arrays so no allocation is needed.

use super::controls::Pad;
use super::display::{LINES, LINE_LEN};

/// SysEx header shared by all Push 1 specific messages.
pub const SYSEX_HEADER: [u8; 4] = [0xF0, 0x47, 0x7F, 0x15];
/// Universal device inquiry; the Push answers with its identity and firmware version.
pub const IDENTITY_REQUEST: [u8; 6] = [0xF0, 0x7E, 0x00, 0x06, 0x01, 0xF7];

/// SysEx command ids (the byte after the header).
pub mod id {
    pub const WRITE_LINE: u8 = 0x18; // + line
    pub const CLEAR_LINE: u8 = 0x1C; // + line
    pub const AFTERTOUCH_MODE: u8 = 0x5C;
    pub const PAD_SENSITIVITY: u8 = 0x5D;
    pub const MODE: u8 = 0x62;
    pub const TOUCH_STRIP_MODE: u8 = 0x63;
    pub const TOUCH_STRIP_LEDS: u8 = 0x64;
    pub const CONTRAST: u8 = 0x7A;
    pub const BRIGHTNESS: u8 = 0x7C;
}

/// Sets a pad LED to a palette index.
pub const fn pad_led(pad: Pad, value: u8) -> [u8; 3] {
    [0x90, pad.note(), value & 0x7F]
}

/// Sets a button LED. The meaning of `value` depends on the LED kind.
pub const fn button_led(cc: u8, value: u8) -> [u8; 3] {
    [0xB0, cc & 0x7F, value & 0x7F]
}

/// Writes a complete display line (`line` in `0..4`, 0 = top).
pub fn write_line(line: u8, text: &[u8; LINE_LEN]) -> [u8; 77] {
    debug_assert!((line as usize) < LINES);
    let mut msg = [0u8; 77];
    msg[..4].copy_from_slice(&SYSEX_HEADER);
    msg[4] = id::WRITE_LINE + line;
    msg[5] = 0;
    msg[6] = (LINE_LEN + 1) as u8; // payload length: offset byte + characters
    msg[7] = 0; // start offset within the line
    for (dst, &c) in msg[8..76].iter_mut().zip(text) {
        *dst = c & 0x7F;
    }
    msg[76] = 0xF7;
    msg
}

pub const fn clear_line(line: u8) -> [u8; 8] {
    [0xF0, 0x47, 0x7F, 0x15, id::CLEAR_LINE + line, 0, 0, 0xF7]
}

/// A Push SysEx with a single parameter byte: `F0 47 7F 15 <id> 00 01 <value> F7`.
pub const fn single_byte(id: u8, value: u8) -> [u8; 9] {
    [0xF0, 0x47, 0x7F, 0x15, id, 0, 1, value & 0x7F, 0xF7]
}

/// Which USB MIDI port the Push talks on. `Live` is port 1, `User` port 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Live = 0,
    User = 1,
}

pub const fn set_mode(mode: Mode) -> [u8; 9] {
    single_byte(id::MODE, mode as u8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aftertouch {
    Poly = 0,
    Channel = 1,
}

pub const fn set_aftertouch(mode: Aftertouch) -> [u8; 9] {
    single_byte(id::AFTERTOUCH_MODE, mode as u8)
}

pub const fn set_contrast(value: u8) -> [u8; 9] {
    single_byte(id::CONTRAST, value)
}

pub const fn set_brightness(value: u8) -> [u8; 9] {
    single_byte(id::BRIGHTNESS, value)
}

pub const fn set_touch_strip_mode(mode: u8) -> [u8; 9] {
    single_byte(id::TOUCH_STRIP_MODE, mode)
}

/// Sets the 24 touch strip LEDs (index 0 = bottom), each `0` off, `1` dim,
/// `2`/`3` bright. Only has an effect in a host controlled strip mode.
/// UNVERIFIED: taken from memory of Ableton's remote script, test with pushtest.
pub fn touch_strip_leds(leds: &[u8; 24]) -> [u8; 16] {
    let mut msg = [0u8; 16];
    msg[..4].copy_from_slice(&SYSEX_HEADER);
    msg[4] = id::TOUCH_STRIP_LEDS;
    msg[5] = 0;
    msg[6] = 8;
    for (i, chunk) in leds.chunks(3).enumerate() {
        msg[7 + i] = (chunk[0] & 3) | ((chunk[1] & 3) << 2) | ((chunk[2] & 3) << 4);
    }
    msg[15] = 0xF7;
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_message_matches_reference_projects() {
        let msg = write_line(2, &[b' '; LINE_LEN]);
        assert_eq!(&msg[..8], &[240, 71, 127, 21, 26, 0, 69, 0]);
        assert!(msg[8..76].iter().all(|&c| c == 32));
        assert_eq!(msg[76], 247);
    }

    #[test]
    fn mode_message_matches_hardpush() {
        assert_eq!(set_mode(Mode::Live), [240, 71, 127, 21, 98, 0, 1, 0, 247]);
        assert_eq!(set_aftertouch(Aftertouch::Channel), [240, 71, 127, 21, 92, 0, 1, 1, 247]);
    }
}
