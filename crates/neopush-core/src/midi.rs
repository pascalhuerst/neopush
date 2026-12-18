//! Minimal MIDI message model and a byte stream parser.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiMessage<'a> {
    NoteOff { channel: u8, note: u8, velocity: u8 },
    NoteOn { channel: u8, note: u8, velocity: u8 },
    PolyPressure { channel: u8, note: u8, pressure: u8 },
    ControlChange { channel: u8, controller: u8, value: u8 },
    ProgramChange { channel: u8, program: u8 },
    ChannelPressure { channel: u8, pressure: u8 },
    /// 14 bit value, 8192 is the centre.
    PitchBend { channel: u8, value: u16 },
    /// Payload between (not including) `F0` and `F7`.
    SysEx(&'a [u8]),
    /// Song Position Pointer in sixteenth notes since the start.
    SongPosition(u16),
    /// Single byte realtime message (`F8`..`FF`).
    Realtime(u8),
}

/// Streaming MIDI parser with running status support. `N` is the largest
/// SysEx payload that can be received; longer ones are dropped.
pub struct MidiParser<const N: usize = 256> {
    status: u8,
    data: [u8; 2],
    count: usize,
    in_sysex: bool,
    overflow: bool,
    sysex: [u8; N],
    sysex_len: usize,
}

impl<const N: usize> Default for MidiParser<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> MidiParser<N> {
    pub const fn new() -> Self {
        Self {
            status: 0,
            data: [0; 2],
            count: 0,
            in_sysex: false,
            overflow: false,
            sysex: [0; N],
            sysex_len: 0,
        }
    }

    /// Feeds one byte, returning a message when it completes one.
    pub fn feed(&mut self, byte: u8) -> Option<MidiMessage<'_>> {
        if byte >= 0xF8 {
            return Some(MidiMessage::Realtime(byte));
        }
        if byte & 0x80 != 0 {
            match byte {
                0xF0 => {
                    self.in_sysex = true;
                    self.overflow = false;
                    self.sysex_len = 0;
                    self.status = 0;
                }
                0xF7 => {
                    let complete = self.in_sysex && !self.overflow;
                    self.in_sysex = false;
                    if complete {
                        return Some(MidiMessage::SysEx(&self.sysex[..self.sysex_len]));
                    }
                }
                _ => {
                    self.in_sysex = false;
                    // Of the system common messages only Song Position (F2) is
                    // decoded; the others are ignored and cancel running status.
                    self.status = if byte >= 0xF0 && byte != 0xF2 { 0 } else { byte };
                    self.count = 0;
                }
            }
            return None;
        }
        if self.in_sysex {
            if self.sysex_len < N {
                self.sysex[self.sysex_len] = byte;
                self.sysex_len += 1;
            } else {
                self.overflow = true;
            }
            return None;
        }
        if self.status == 0 {
            return None;
        }
        self.data[self.count] = byte;
        self.count += 1;
        let needed = match self.status & 0xF0 {
            0xC0 | 0xD0 => 1,
            _ => 2,
        };
        if self.count < needed {
            return None;
        }
        self.count = 0;
        let [d1, d2] = self.data;
        if self.status == 0xF2 {
            self.status = 0; // no running status for system common
            return Some(MidiMessage::SongPosition((d1 as u16) | ((d2 as u16) << 7)));
        }
        let channel = self.status & 0x0F;
        Some(match self.status & 0xF0 {
            0x80 => MidiMessage::NoteOff { channel, note: d1, velocity: d2 },
            0x90 => MidiMessage::NoteOn { channel, note: d1, velocity: d2 },
            0xA0 => MidiMessage::PolyPressure { channel, note: d1, pressure: d2 },
            0xB0 => MidiMessage::ControlChange { channel, controller: d1, value: d2 },
            0xC0 => MidiMessage::ProgramChange { channel, program: d1 },
            0xD0 => MidiMessage::ChannelPressure { channel, pressure: d1 },
            _ => MidiMessage::PitchBend { channel, value: (d1 as u16) | ((d2 as u16) << 7) },
        })
    }

    /// Feeds a slice, calling `f` for every completed message.
    pub fn parse(&mut self, bytes: &[u8], mut f: impl FnMut(MidiMessage<'_>)) {
        for &b in bytes {
            if let Some(msg) = self.feed(b) {
                f(msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(bytes: &[u8]) -> Vec<String> {
        let mut p = MidiParser::<16>::new();
        let mut out = Vec::new();
        p.parse(bytes, |m| out.push(format!("{m:?}")));
        out
    }

    #[test]
    fn channel_messages_and_running_status() {
        let got = collect(&[0x90, 36, 100, 37, 0, 0xB0, 71, 127]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], "NoteOn { channel: 0, note: 36, velocity: 100 }");
        assert_eq!(got[1], "NoteOn { channel: 0, note: 37, velocity: 0 }");
        assert_eq!(got[2], "ControlChange { channel: 0, controller: 71, value: 127 }");
    }

    #[test]
    fn pitch_bend_and_single_data_byte() {
        let got = collect(&[0xE0, 0x00, 0x40, 0xD0, 55]);
        assert_eq!(got[0], "PitchBend { channel: 0, value: 8192 }");
        assert_eq!(got[1], "ChannelPressure { channel: 0, pressure: 55 }");
    }

    #[test]
    fn sysex_with_interleaved_realtime() {
        let got = collect(&[0xF0, 0x7E, 0xF8, 0x00, 0xF7]);
        assert_eq!(got, vec!["Realtime(248)", "SysEx([126, 0])"]);
    }

    #[test]
    fn song_position() {
        let got = collect(&[0xF2, 0x10, 0x01, 0x05, 0x05, 0x90, 1, 2]);
        assert_eq!(got, vec!["SongPosition(144)", "NoteOn { channel: 0, note: 1, velocity: 2 }"]);
    }

    #[test]
    fn oversized_sysex_is_dropped() {
        let mut bytes = vec![0xF0];
        bytes.extend([1u8; 17]);
        bytes.extend([0xF7, 0x90, 1, 2]);
        let got = collect(&bytes);
        assert_eq!(got, vec!["NoteOn { channel: 0, note: 1, velocity: 2 }"]);
    }
}
