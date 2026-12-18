//! USB MIDI 1.0 event packets (USB Device Class Definition for MIDI Devices,
//! chapter 4): conversion between a plain MIDI byte stream and the 4 byte
//! packets that travel over the bulk endpoints.
//!
//! On Linux ALSA does this for us. A bare metal USB host has to do it itself,
//! and since it is pure data shuffling it lives in the core where it can be
//! tested on the laptop.
//!
//! A packet is `[cable << 4 | CIN, b0, b1, b2]`. The cable number selects the
//! virtual port of the device; on the Push 1 cable 0 is the Live port and
//! cable 1 the User port.

/// Size of one USB MIDI event packet.
pub const PACKET_LEN: usize = 4;

/// Returns the cable number and the MIDI bytes carried by one packet.
/// Reserved and empty packets yield an empty slice.
pub fn decode(packet: &[u8; PACKET_LEN]) -> (u8, &[u8]) {
    let len = match packet[0] & 0x0F {
        0x5 | 0xF => 1,
        0x2 | 0x6 | 0xC | 0xD => 2,
        0x3 | 0x4 | 0x7 | 0x8 | 0x9 | 0xA | 0xB | 0xE => 3,
        _ => 0,
    };
    (packet[0] >> 4, &packet[1..1 + len])
}

/// Stateful converter from a MIDI byte stream to USB MIDI packets.
///
/// Handles running status, SysEx of any length (also split over several
/// calls) and realtime bytes interleaved anywhere in the stream.
#[derive(Debug, Clone)]
pub struct Encoder {
    cable: u8,
    status: u8,
    buf: [u8; 3],
    len: u8,
    in_sysex: bool,
}

impl Encoder {
    /// `cable` is the virtual port number, 0..=15.
    pub const fn new(cable: u8) -> Self {
        Self {
            cable: cable & 0x0F,
            status: 0,
            buf: [0; 3],
            len: 0,
            in_sysex: false,
        }
    }

    fn packet(&self, cin: u8, b: [u8; 3]) -> [u8; PACKET_LEN] {
        [self.cable << 4 | cin, b[0], b[1], b[2]]
    }

    /// Number of data bytes that follow a status byte (SysEx excluded).
    fn data_len(status: u8) -> u8 {
        match status {
            0x80..=0xBF | 0xE0..=0xEF | 0xF2 => 2,
            0xC0..=0xDF | 0xF1 | 0xF3 => 1,
            _ => 0,
        }
    }

    /// Feeds one byte; returns a packet when one is complete.
    pub fn feed(&mut self, byte: u8) -> Option<[u8; PACKET_LEN]> {
        if byte >= 0xF8 {
            // Realtime: own packet, does not disturb anything in progress.
            return Some(self.packet(0xF, [byte, 0, 0]));
        }
        if byte & 0x80 != 0 {
            if byte == 0xF7 {
                if !self.in_sysex {
                    return None;
                }
                self.in_sysex = false;
                self.buf[self.len as usize] = 0xF7;
                let cin = 0x5 + self.len; // 5, 6, 7: SysEx ends with 1, 2, 3 bytes
                let mut b = [0; 3];
                b[..=self.len as usize].copy_from_slice(&self.buf[..=self.len as usize]);
                self.len = 0;
                return Some(self.packet(cin, b));
            }
            // Any other status byte aborts a SysEx in progress.
            self.in_sysex = false;
            self.len = 0;
            match byte {
                0xF0 => {
                    self.in_sysex = true;
                    self.status = 0;
                    self.buf[0] = 0xF0;
                    self.len = 1;
                    None
                }
                0xF4..=0xF6 => {
                    // Single byte system common (only F6, tune request, is defined).
                    self.status = 0;
                    Some(self.packet(0x5, [byte, 0, 0]))
                }
                _ => {
                    // System common cancels running status, channel status sets it.
                    self.status = byte;
                    None
                }
            }
        } else if self.in_sysex {
            self.buf[self.len as usize] = byte;
            self.len += 1;
            if self.len == 3 {
                self.len = 0;
                Some(self.packet(0x4, self.buf))
            } else {
                None
            }
        } else {
            let status = self.status;
            let need = Self::data_len(status);
            if need == 0 {
                return None; // data byte without status
            }
            self.buf[self.len as usize] = byte;
            self.len += 1;
            if self.len < need {
                return None;
            }
            self.len = 0;
            let cin = if status >= 0xF0 {
                self.status = 0; // no running status for system common
                if need == 2 {
                    0x3
                } else {
                    0x2
                }
            } else {
                status >> 4
            };
            let b = if need == 2 {
                [status, self.buf[0], self.buf[1]]
            } else {
                [status, self.buf[0], 0]
            };
            Some(self.packet(cin, b))
        }
    }

    /// Converts `bytes`, handing every completed packet to `f`.
    pub fn encode(&mut self, bytes: &[u8], mut f: impl FnMut([u8; PACKET_LEN])) {
        for &b in bytes {
            if let Some(p) = self.feed(b) {
                f(p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn enc(cable: u8, bytes: &[u8]) -> Vec<[u8; 4]> {
        let mut out = Vec::new();
        Encoder::new(cable).encode(bytes, |p| out.push(p));
        out
    }

    fn roundtrip(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for p in enc(1, bytes) {
            let (cable, data) = decode(&p);
            assert_eq!(cable, 1);
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn channel_messages() {
        assert_eq!(enc(0, &[0x90, 60, 100]), [[0x09, 0x90, 60, 100]]);
        assert_eq!(enc(1, &[0xB3, 71, 1]), [[0x1B, 0xB3, 71, 1]]);
        assert_eq!(enc(1, &[0xC2, 5]), [[0x1C, 0xC2, 5, 0]]);
        assert_eq!(enc(0, &[0xE0, 0, 64]), [[0x0E, 0xE0, 0, 64]]);
    }

    #[test]
    fn running_status() {
        assert_eq!(
            enc(0, &[0x90, 60, 100, 62, 0]),
            [[0x09, 0x90, 60, 100], [0x09, 0x90, 62, 0]]
        );
    }

    #[test]
    fn realtime_inside_message() {
        assert_eq!(
            enc(0, &[0x90, 60, 0xF8, 100]),
            [[0x0F, 0xF8, 0, 0], [0x09, 0x90, 60, 100]]
        );
    }

    #[test]
    fn system_common() {
        assert_eq!(enc(0, &[0xF2, 1, 2]), [[0x03, 0xF2, 1, 2]]);
        assert_eq!(enc(0, &[0xF3, 9]), [[0x02, 0xF3, 9, 0]]);
        assert_eq!(enc(0, &[0xF6]), [[0x05, 0xF6, 0, 0]]);
    }

    #[test]
    fn sysex_all_tail_lengths() {
        // ends with 1 byte: F0 a b | F7
        assert_eq!(
            enc(0, &[0xF0, 1, 2, 0xF7]),
            [[0x04, 0xF0, 1, 2], [0x05, 0xF7, 0, 0]]
        );
        // ends with 2 bytes
        assert_eq!(
            enc(0, &[0xF0, 1, 2, 3, 0xF7]),
            [[0x04, 0xF0, 1, 2], [0x06, 3, 0xF7, 0]]
        );
        // ends with 3 bytes
        assert_eq!(
            enc(0, &[0xF0, 1, 2, 3, 4, 0xF7]),
            [[0x04, 0xF0, 1, 2], [0x07, 3, 4, 0xF7]]
        );
        // shortest ones
        assert_eq!(enc(0, &[0xF0, 0xF7]), [[0x06, 0xF0, 0xF7, 0]]);
        assert_eq!(enc(0, &[0xF0, 1, 0xF7]), [[0x07, 0xF0, 1, 0xF7]]);
    }

    #[test]
    fn push_display_line_roundtrip() {
        // F0 47 7F 15 18 00 45 00 <68 chars> F7 = 77 bytes -> 26 packets
        let mut msg = Vec::from([0xF0, 0x47, 0x7F, 0x15, 0x18, 0x00, 0x45, 0x00]);
        msg.extend(core::iter::repeat_n(b'x', 68));
        msg.push(0xF7);
        assert_eq!(enc(1, &msg).len(), 26);
        assert_eq!(roundtrip(&msg), msg);
    }

    #[test]
    fn sysex_split_over_calls() {
        let mut e = Encoder::new(0);
        let mut out = Vec::new();
        e.encode(&[0xF0, 1], |p| out.push(p));
        e.encode(&[2, 3, 0xF7, 0x80, 1, 2], |p| out.push(p));
        assert_eq!(
            out,
            [[0x04, 0xF0, 1, 2], [0x06, 3, 0xF7, 0], [0x08, 0x80, 1, 2]]
        );
    }

    #[test]
    fn decode_ignores_reserved() {
        assert_eq!(decode(&[0x00, 1, 2, 3]).1, &[] as &[u8]);
        assert_eq!(decode(&[0x1F, 0xF8, 0, 0]), (1, &[0xF8][..]));
    }
}
