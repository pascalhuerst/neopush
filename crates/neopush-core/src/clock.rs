//! The musical clock: converts time (internal tempo) or incoming MIDI clock
//! (external sync) into sequencer ticks.

/// Sequencer ticks per quarter note. A multiple of MIDI clock's 24.
pub const PPQN: u32 = 96;
/// Sequencer ticks per MIDI clock pulse.
pub const TICKS_PER_MIDI_CLOCK: u32 = PPQN / 24;

pub const MIDI_CLOCK: u8 = 0xF8;
pub const MIDI_START: u8 = 0xFA;
pub const MIDI_CONTINUE: u8 = 0xFB;
pub const MIDI_STOP: u8 = 0xFC;

pub const MIN_BPM_TENTHS: u16 = 300;
pub const MAX_BPM_TENTHS: u16 = 3000;

/// One tick, expressed in the accumulator unit `µs · bpm/10 · PPQN`.
const ACC_PER_TICK: u64 = 600_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockSource {
    /// neopush is the clock master.
    Internal,
    /// neopush follows incoming MIDI clock and start/stop/continue.
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Start,
    Continue,
    Stop,
}

pub struct Clock {
    source: ClockSource,
    bpm_tenths: u16,
    running: bool,
    last_us: Option<u64>,
    acc: u64,
    ext_last_us: Option<u64>,
    ext_interval_us: u64,
    ext_due: u8,
    ext_remaining: u8,
    ext_next_us: u64,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    pub const fn new() -> Self {
        Self {
            source: ClockSource::Internal,
            bpm_tenths: 1200,
            running: false,
            last_us: None,
            acc: 0,
            ext_last_us: None,
            ext_interval_us: 0,
            ext_due: 0,
            ext_remaining: 0,
            ext_next_us: 0,
        }
    }

    pub fn source(&self) -> ClockSource {
        self.source
    }
    /// Switching the source stops the clock.
    pub fn set_source(&mut self, source: ClockSource) {
        if source != self.source {
            self.source = source;
            self.stop();
        }
    }

    /// Tempo in tenths of a BPM. With external sync this is the measured tempo.
    pub fn bpm_tenths(&self) -> u16 {
        self.bpm_tenths
    }
    pub fn set_bpm_tenths(&mut self, bpm: u16) {
        self.bpm_tenths = bpm.clamp(MIN_BPM_TENTHS, MAX_BPM_TENTHS);
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Starts the clock. With the internal source the first tick is due immediately.
    pub fn start(&mut self) {
        self.running = true;
        self.last_us = None;
        self.acc = ACC_PER_TICK;
        self.ext_due = 0;
        self.ext_remaining = 0;
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.ext_due = 0;
        self.ext_remaining = 0;
    }

    /// Returns `true` if a tick is due. Call repeatedly until it returns `false`.
    pub fn poll(&mut self, now_us: u64) -> bool {
        if !self.running {
            return false;
        }
        match self.source {
            ClockSource::Internal => {
                let dt = self.last_us.map_or(0, |last| now_us.saturating_sub(last));
                self.last_us = Some(now_us);
                // Never queue more than a quarter note after a stall.
                self.acc = (self.acc + dt * self.bpm_tenths as u64 * PPQN as u64)
                    .min(ACC_PER_TICK * PPQN as u64);
                if self.acc >= ACC_PER_TICK {
                    self.acc -= ACC_PER_TICK;
                    true
                } else {
                    false
                }
            }
            ClockSource::External => {
                if self.ext_due > 0 {
                    self.ext_due -= 1;
                    true
                } else if self.ext_remaining > 0 && now_us >= self.ext_next_us {
                    self.ext_remaining -= 1;
                    self.ext_next_us = self.ext_next_us.saturating_add(self.ext_interval_us);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Feeds an incoming MIDI realtime byte. Only acts with the external
    /// source; returns a transport change the caller must apply to the sequencer.
    pub fn on_realtime(&mut self, byte: u8, now_us: u64) -> Option<Transport> {
        if self.source != ClockSource::External {
            return None;
        }
        match byte {
            MIDI_CLOCK => {
                let interval = self.ext_last_us.map(|last| now_us.saturating_sub(last));
                self.ext_last_us = Some(now_us);
                // Slower than 5 BPM is treated as a restart of the clock, not a tempo.
                let interval = interval.filter(|&iv| iv > 0 && iv < 500_000);
                if let Some(iv) = interval {
                    self.bpm_tenths = (25_000_000 / iv).min(u16::MAX as u64) as u16;
                }
                if self.running {
                    // Sub-ticks not yet interpolated are owed now, plus the pulse itself.
                    self.ext_due += self.ext_remaining + 1;
                    self.ext_remaining = 0;
                    self.ext_remaining = TICKS_PER_MIDI_CLOCK as u8 - 1;
                    match interval {
                        Some(iv) => {
                            self.ext_interval_us = iv / TICKS_PER_MIDI_CLOCK as u64;
                            self.ext_next_us = now_us + self.ext_interval_us;
                        }
                        // Tempo unknown yet: the sub-ticks are delivered with the next pulse.
                        None => self.ext_next_us = u64::MAX,
                    }
                }
                None
            }
            MIDI_START => {
                self.start();
                self.acc = 0;
                Some(Transport::Start)
            }
            MIDI_CONTINUE => {
                self.start();
                self.acc = 0;
                Some(Transport::Continue)
            }
            MIDI_STOP => {
                self.stop();
                Some(Transport::Stop)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_ticks(clock: &mut Clock, from_us: u64, to_us: u64) -> u32 {
        let mut n = 0;
        let mut t = from_us;
        while t <= to_us {
            while clock.poll(t) {
                n += 1;
            }
            t += 250;
        }
        n
    }

    #[test]
    fn internal_tempo_is_exact() {
        let mut c = Clock::new();
        assert!(!c.poll(0), "stopped clock does not tick");
        c.start();
        // 120 BPM = 2 quarters/s = 192 ticks/s, plus the immediate first tick.
        assert_eq!(count_ticks(&mut c, 0, 10_000_000), 1920 + 1);
        c.set_bpm_tenths(905);
        c.start();
        // 90.5 BPM for 60 s = 90.5 quarters.
        assert_eq!(count_ticks(&mut c, 0, 60_000_000), 905 * 96 / 10 + 1);
    }

    #[test]
    fn external_clock_gives_four_ticks_per_pulse() {
        let mut c = Clock::new();
        c.set_source(ClockSource::External);
        assert_eq!(c.on_realtime(MIDI_START, 0), Some(Transport::Start));
        let pulse = 20_833; // 120 BPM
        let mut ticks = 0;
        for i in 0..48u64 {
            let t = i * pulse;
            c.on_realtime(MIDI_CLOCK, t);
            ticks += count_ticks(&mut c, t, t + pulse - 250);
        }
        // Two quarter notes; the very first pulse has no measured interval yet
        // and its sub-ticks are delivered with the second pulse.
        assert_eq!(ticks, 2 * PPQN);
        assert!((1195..=1205).contains(&c.bpm_tenths()), "bpm {}", c.bpm_tenths());
        assert_eq!(c.on_realtime(MIDI_STOP, 0), Some(Transport::Stop));
        assert!(!c.is_running());
    }

    #[test]
    fn external_ticks_never_exceed_pulses() {
        let mut c = Clock::new();
        c.set_source(ClockSource::External);
        c.on_realtime(MIDI_START, 0);
        // Jittery pulses: ticks must stay locked to 4 per pulse.
        let times = [0u64, 20_000, 43_000, 61_000, 85_000, 104_000];
        let mut ticks = 0;
        for w in times.windows(2) {
            c.on_realtime(MIDI_CLOCK, w[0]);
            ticks += count_ticks(&mut c, w[0], w[1] - 250);
        }
        assert!((17..=20).contains(&ticks), "ticks {ticks}");
    }

    #[test]
    fn internal_source_ignores_midi_clock() {
        let mut c = Clock::new();
        assert_eq!(c.on_realtime(MIDI_START, 0), None);
        assert!(!c.is_running());
    }
}
