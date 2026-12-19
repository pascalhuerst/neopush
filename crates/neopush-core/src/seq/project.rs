//! Saving and loading a project: everything the sequencer holds (scale,
//! swing, tempo, the eight tracks with their type, output and patterns).
//!
//! The format is a compact, sparse byte stream: only steps that contain
//! notes are stored, so an average project is a few kilobytes.

use super::*;
use crate::hal::Storage;
use crate::scale::ScaleKind;

/// Current format. Version 1 (no generative patterns) and version 2
/// (generator without the later parameters) are still readable.
const MAGIC: &[u8; 4] = b"NPP3";
const MAGIC_V2: &[u8; 4] = b"NPP2";
const MAGIC_V1: &[u8; 4] = b"NPP1";
const TAG_MELODIC: u8 = 0;
const TAG_GENERATIVE: u8 = 1;
const END: &[u8; 3] = b"END";

#[derive(Debug)]
pub enum LoadError<E> {
    Storage(E),
    /// The data is not a project or is damaged.
    Format,
}

struct Writer<'a, St: Storage> {
    storage: &'a mut St,
    buf: [u8; 64],
    len: usize,
}

impl<St: Storage> Writer<'_, St> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), St::Error> {
        for &b in bytes {
            if self.len == self.buf.len() {
                self.flush()?;
            }
            self.buf[self.len] = b;
            self.len += 1;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), St::Error> {
        self.storage.write(&self.buf[..self.len])?;
        self.len = 0;
        Ok(())
    }
}

struct Reader<'a, St: Storage> {
    storage: &'a mut St,
    buf: [u8; 64],
    pos: usize,
    len: usize,
}

impl<St: Storage> Reader<'_, St> {
    fn u8(&mut self) -> Result<u8, LoadError<St::Error>> {
        if self.pos == self.len {
            self.len = self.storage.read(&mut self.buf).map_err(LoadError::Storage)?;
            self.pos = 0;
            if self.len == 0 {
                return Err(LoadError::Format); // unexpected end
            }
        }
        self.pos += 1;
        Ok(self.buf[self.pos - 1])
    }
    fn u16(&mut self) -> Result<u16, LoadError<St::Error>> {
        Ok(self.u8()? as u16 | (self.u8()? as u16) << 8)
    }
    fn expect(&mut self, bytes: &[u8]) -> Result<(), LoadError<St::Error>> {
        for &b in bytes {
            if self.u8()? != b {
                return Err(LoadError::Format);
            }
        }
        Ok(())
    }
    /// A byte that must be below `limit`.
    fn below(&mut self, limit: usize) -> Result<usize, LoadError<St::Error>> {
        let v = self.u8()? as usize;
        if v < limit { Ok(v) } else { Err(LoadError::Format) }
    }
    fn step(&mut self) -> Result<Step, LoadError<St::Error>> {
        let mut step = Step::EMPTY;
        step.set_velocity(self.u8()? as i32);
        step.set_length(self.u8()? as i32);
        step.set_nudge(self.u8()? as i8 as i32);
        step.set_probability(self.u8()? as i32);
        Ok(step)
    }
}

fn step_bytes(step: &Step) -> [u8; 4] {
    [step.velocity, step.length, step.nudge as u8, step.probability]
}

/// Writes the project into a storage slot.
pub fn save<St: Storage>(seq: &Sequencer, bpm_tenths: u16, slot: u8, storage: &mut St) -> Result<(), St::Error> {
    storage.begin_write(slot)?;
    let mut w = Writer { storage, buf: [0; 64], len: 0 };
    w.put(MAGIC)?;
    w.put(&[seq.scale.root, seq.scale.kind.index() as u8, seq.swing])?;
    w.put(&bpm_tenths.to_le_bytes())?;
    for track in &seq.tracks {
        let Output::Midi { channel } = track.output;
        let kind = match track.kind() {
            TrackKind::Drum => 0,
            TrackKind::Melodic => 1,
        };
        w.put(&[kind, channel, track.muted as u8, track.active])?;
        for pattern in &track.patterns {
            w.put(&[pattern.length as u8, pattern.resolution.index() as u8])?;
            match &pattern.data {
                PatternData::Drum(p) => {
                    w.put(&p.notes)?;
                    w.put(&p.lane_muted.to_le_bytes())?;
                    let used = || {
                        (0..LANES).flat_map(|l| (0..MAX_STEPS).map(move |s| (l, s))).filter(|&(l, s)| !p.steps[l][s].is_empty())
                    };
                    w.put(&(used().count() as u16).to_le_bytes())?;
                    for (lane, step) in used() {
                        w.put(&[lane as u8, step as u8])?;
                        w.put(&step_bytes(&p.steps[lane][step]))?;
                    }
                }
                PatternData::Generative(g) => {
                    w.put(&[TAG_GENERATIVE])?;
                    w.put(&[g.pulses, g.rotate, g.range, g.contour, g.harmony, g.evolve, g.chance, g.base])?;
                    w.put(&g.seed.to_le_bytes())?;
                    w.put(&g.muted.to_le_bytes())?;
                    w.put(&g.mutations)?;
                    // Later parameters: a count, then the values. A reader
                    // takes what it knows and skips the rest, so adding
                    // parameters needs no new format version.
                    let extra = g.extra();
                    w.put(&[extra.len() as u8])?;
                    w.put(&extra)?;
                }
                PatternData::Melodic(p) => {
                    w.put(&[TAG_MELODIC])?;
                    let used = || (0..MAX_STEPS).filter(|&s| !p.steps[s].step.is_empty());
                    w.put(&(used().count() as u16).to_le_bytes())?;
                    for step in used() {
                        w.put(&[step as u8])?;
                        w.put(&step_bytes(&p.steps[step].step))?;
                        w.put(&p.steps[step].pitches.map(|pitch| pitch.0))?;
                    }
                }
            }
        }
    }
    w.put(END)?;
    w.flush()?;
    storage.end_write()
}

/// Loads a project from a storage slot into the sequencer, keeping the
/// transport running. Returns the project's tempo, or `None` (and leaves the
/// sequencer untouched) if the slot is empty. On an error the sequencer is
/// left as an empty project.
///
/// The caller must release sounding notes first (`Sequencer::release_notes`).
pub fn load<St: Storage>(seq: &mut Sequencer, slot: u8, storage: &mut St) -> Result<Option<u16>, LoadError<St::Error>> {
    if !storage.begin_read(slot).map_err(LoadError::Storage)? {
        return Ok(None);
    }
    let mut r = Reader { storage, buf: [0; 64], pos: 0, len: 0 };
    let result = read_into(seq, &mut r);
    if result.is_err() {
        seq.clear();
    }
    seq.refresh_generated();
    result.map(Some)
}

fn read_into<St: Storage>(seq: &mut Sequencer, r: &mut Reader<'_, St>) -> Result<u16, LoadError<St::Error>> {
    let mut magic = [0u8; 4];
    for byte in magic.iter_mut() {
        *byte = r.u8()?;
    }
    let version = match &magic {
        m if m == MAGIC => 3,
        m if m == MAGIC_V2 => 2,
        m if m == MAGIC_V1 => 1,
        _ => return Err(LoadError::Format),
    };
    let root = r.below(12)? as u8;
    seq.scale = Scale::new(root, ScaleKind::ALL[r.below(ScaleKind::ALL.len())?]);
    seq.swing = r.u8()?.min(MAX_SWING);
    let bpm = r.u16()?;
    let origin = seq.tick;
    for track in seq.tracks.iter_mut() {
        let kind = if r.below(2)? == 0 { TrackKind::Drum } else { TrackKind::Melodic };
        track.output = Output::Midi { channel: r.below(16)? as u8 };
        track.muted = r.u8()? != 0;
        track.active = r.below(PATTERNS)? as u8;
        track.cued = None;
        track.origin = origin;
        for pattern in track.patterns.iter_mut() {
            *pattern = Pattern::new(kind);
            pattern.set_length(r.u8()? as i32);
            pattern.resolution = Resolution::ALL[r.below(Resolution::ALL.len())?];
            match &mut pattern.data {
                PatternData::Drum(p) => {
                    for note in p.notes.iter_mut() {
                        *note = r.below(128)? as u8;
                    }
                    p.lane_muted = r.u16()?;
                    for _ in 0..r.u16()? {
                        let (lane, step) = (r.below(LANES)?, r.below(MAX_STEPS)?);
                        p.steps[lane][step] = r.step()?;
                    }
                }
                PatternData::Melodic(_) if version >= 2 && r.below(2)? as u8 == TAG_GENERATIVE => {
                    let mut g = GenPattern::new(0, 0);
                    g.pulses = r.u8()?;
                    g.rotate = r.u8()?;
                    g.range = r.u8()?.clamp(1, generate::MAX_RANGE);
                    g.contour = r.u8()?.min(100);
                    g.harmony = r.u8()?.min(100);
                    g.evolve = r.u8()?.min(100);
                    g.chance = r.u8()?.min(100);
                    g.base = r.u8()?;
                    g.seed = r.u16()? as u32 | (r.u16()? as u32) << 16;
                    for shift in [0, 16, 32, 48] {
                        g.muted |= (r.u16()? as u64) << shift;
                    }
                    for mutation in g.mutations.iter_mut() {
                        *mutation = r.u8()?;
                    }
                    if version >= 3 {
                        let mut extra = [0u8; generate::EXTRA];
                        let count = r.u8()? as usize;
                        for i in 0..count {
                            let value = r.u8()?;
                            if let Some(slot) = extra.get_mut(i) {
                                *slot = value;
                            }
                        }
                        g.set_extra(&extra[..count.min(generate::EXTRA)]);
                    }
                    pattern.data = PatternData::Generative(g);
                }
                PatternData::Generative(_) => return Err(LoadError::Format),
                PatternData::Melodic(p) => {
                    for _ in 0..r.u16()? {
                        let step = r.below(MAX_STEPS)?;
                        let params = r.step()?;
                        let mut pitches = [Pitch::NONE; CHORD];
                        for pitch in pitches.iter_mut() {
                            *pitch = Pitch(r.u8()?);
                        }
                        p.steps[step] = MelodicStep { step: params, pitches };
                    }
                }
            }
        }
    }
    r.expect(END)?;
    Ok(bpm)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// In-memory storage for tests.
    #[derive(Default)]
    pub struct MemStorage {
        pub slots: std::collections::HashMap<u8, Vec<u8>>,
        writing: Option<(u8, Vec<u8>)>,
        reading: Vec<u8>,
        pub fail: bool,
    }
    impl Storage for MemStorage {
        type Error = &'static str;
        fn begin_write(&mut self, slot: u8) -> Result<(), Self::Error> {
            if self.fail {
                return Err("write failed");
            }
            self.writing = Some((slot, Vec::new()));
            Ok(())
        }
        fn write(&mut self, data: &[u8]) -> Result<(), Self::Error> {
            self.writing.as_mut().ok_or("not writing")?.1.extend_from_slice(data);
            Ok(())
        }
        fn end_write(&mut self) -> Result<(), Self::Error> {
            let (slot, data) = self.writing.take().ok_or("not writing")?;
            self.slots.insert(slot, data);
            Ok(())
        }
        fn begin_read(&mut self, slot: u8) -> Result<bool, Self::Error> {
            if self.fail {
                return Err("read failed");
            }
            self.reading = self.slots.get(&slot).cloned().unwrap_or_default();
            Ok(self.slots.contains_key(&slot))
        }
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
            let n = buf.len().min(self.reading.len()).min(7); // small chunks on purpose
            buf[..n].copy_from_slice(&self.reading[..n]);
            self.reading.drain(..n);
            Ok(n)
        }
    }

    fn sample() -> Box<Sequencer> {
        let mut seq = Box::new(Sequencer::new());
        seq.scale = Scale::new(7, ScaleKind::Dorian);
        seq.swing = 5;
        seq.tracks[1].output = Output::Midi { channel: 9 };
        seq.tracks[1].muted = true;
        seq.cue(1, 3);
        let pattern = seq.tracks[1].pat_mut();
        pattern.set_length(48);
        pattern.resolution = Resolution::EighthTriplet;
        if let PatternData::Drum(p) = &mut pattern.data {
            p.notes[2] = 60;
            p.toggle_lane_mute(5);
            *p.step_mut(2, 47) = Step { velocity: 99, length: 7, nudge: -9, probability: 33 };
        }
        if let PatternData::Melodic(p) = &mut seq.tracks[6].patterns[7].data {
            p.step_mut(63).add(Pitch::new(5, 3), 77);
            p.step_mut(63).add(Pitch::new(3, 0), 77);
        }
        let mut g = GenPattern::new(30, 0xDEAD_BEEF);
        g.pulses = 7;
        g.evolve = 40;
        g.set_extra(&[71, 13, 17, 6, 19, 23, 29, 31, 4, 37, 9, 41, 2, 2, 8]);
        g.toggle_mute(63);
        g.mutations[3] = 9;
        seq.tracks[5].patterns[2].data = PatternData::Generative(g);
        seq.refresh_generated();
        seq
    }

    #[test]
    fn projects_round_trip() {
        let seq = sample();
        let mut storage = MemStorage::default();
        save(&seq, 1337, 4, &mut storage).unwrap();
        assert!(storage.slots[&4].len() < 2000, "sparse format, got {} bytes", storage.slots[&4].len());

        let mut loaded = Box::new(Sequencer::new());
        assert_eq!(load(&mut loaded, 9, &mut storage).unwrap(), None, "empty slot");
        assert_eq!(load(&mut loaded, 4, &mut storage).unwrap(), Some(1337));
        assert_eq!((loaded.scale, loaded.swing), (seq.scale, 5));
        let track = &loaded.tracks[1];
        assert_eq!((track.output, track.muted, track.active()), (Output::Midi { channel: 9 }, true, 3));
        assert_eq!((track.pat().length, track.pat().resolution), (48, Resolution::EighthTriplet));
        let PatternData::Drum(p) = &track.pat().data else { panic!() };
        assert_eq!((p.notes[2], p.is_lane_muted(5)), (60, true));
        assert_eq!(*p.step(2, 47), Step { velocity: 99, length: 7, nudge: -9, probability: 33 });
        let PatternData::Melodic(p) = &loaded.tracks[6].patterns[7].data else { panic!() };
        assert!(p.step(63).has(Pitch::new(5, 3)) && p.step(63).has(Pitch::new(3, 0)));
        assert_eq!(p.step(63).step.velocity, 77);
        let PatternData::Generative(g) = &loaded.tracks[5].patterns[2].data else { panic!() };
        let PatternData::Generative(original) = &seq.tracks[5].patterns[2].data else { panic!() };
        assert_eq!(g, original, "generator parameters, seed, drops and the melody itself");
        // Saving the loaded project gives identical bytes.
        save(&loaded, 1337, 5, &mut storage).unwrap();
        assert_eq!(storage.slots[&4], storage.slots[&5]);
    }

    #[test]
    fn version_2_projects_still_load() {
        // A version 2 file is a version 3 file without the block of later
        // generator parameters (a count and that many values).
        let seq = sample();
        let mut storage = MemStorage::default();
        save(&seq, 1200, 0, &mut storage).unwrap();
        let v3 = storage.slots[&0].clone();
        let PatternData::Generative(original) = &seq.tracks[5].patterns[2].data else { panic!() };
        let mut block = vec![generate::EXTRA as u8];
        block.extend_from_slice(&original.extra());
        let at = v3.windows(block.len()).position(|w| w == &block[..]).expect("the block is in the file");
        let mut v2 = b"NPP2".to_vec();
        v2.extend_from_slice(&v3[4..at]);
        v2.extend_from_slice(&v3[at + block.len()..]);
        storage.slots.insert(1, v2);
        let mut loaded = Box::new(Sequencer::new());
        assert_eq!(load(&mut loaded, 1, &mut storage).unwrap(), Some(1200));
        let PatternData::Generative(g) = &loaded.tracks[5].patterns[2].data else { panic!() };
        assert_eq!((g.pulses, g.evolve), (7, 40), "what version 2 had is there");
        assert_eq!(g.extra(), GenPattern::new(0, 0).extra(), "the later parameters have their defaults");
        // And a reader skips parameters it does not know yet.
        let mut newer = v3[..at].to_vec();
        newer.push(generate::EXTRA as u8 + 2);
        newer.extend_from_slice(&original.extra());
        newer.extend_from_slice(&[99, 98]);
        newer.extend_from_slice(&v3[at + block.len()..]);
        storage.slots.insert(2, newer);
        assert_eq!(load(&mut loaded, 2, &mut storage).unwrap(), Some(1200));
        let PatternData::Generative(g) = &loaded.tracks[5].patterns[2].data else { panic!() };
        assert_eq!(g.extra(), original.extra());
    }

    #[test]
    fn version_1_projects_still_load() {
        // A version 1 file is a version 2 file without the per-pattern type
        // byte on melodic tracks. Build one from a project without generators.
        let mut seq = Box::new(Sequencer::new());
        if let PatternData::Melodic(p) = &mut seq.tracks[7].patterns[0].data {
            p.step_mut(1).add(Pitch::new(4, 4), 64);
        }
        let mut storage = MemStorage::default();
        save(&seq, 1200, 0, &mut storage).unwrap();
        let v2 = storage.slots[&0].clone();
        let mut v1 = b"NPP1".to_vec();
        let mut i = 4 + 5; // magic + header
        v1.extend_from_slice(&v2[4..i]);
        for track in 0..TRACKS {
            v1.extend_from_slice(&v2[i..i + 4]);
            i += 4;
            for _ in 0..PATTERNS {
                v1.extend_from_slice(&v2[i..i + 2]);
                i += 2;
                if track < 4 {
                    let count = u16::from_le_bytes([v2[i + 18], v2[i + 19]]) as usize;
                    v1.extend_from_slice(&v2[i..i + 20 + count * 6]);
                    i += 20 + count * 6;
                } else {
                    i += 1; // drop the type byte
                    let count = u16::from_le_bytes([v2[i], v2[i + 1]]) as usize;
                    v1.extend_from_slice(&v2[i..i + 2 + count * 9]);
                    i += 2 + count * 9;
                }
            }
        }
        v1.extend_from_slice(&v2[i..]);
        assert_eq!(v1.len(), v2.len() - 32);
        storage.slots.insert(1, v1);
        let mut loaded = Box::new(Sequencer::new());
        assert_eq!(load(&mut loaded, 1, &mut storage).unwrap(), Some(1200));
        let PatternData::Melodic(p) = &loaded.tracks[7].patterns[0].data else { panic!() };
        assert!(p.step(1).has(Pitch::new(4, 4)));
    }

    #[test]
    fn damaged_data_gives_an_empty_project_not_garbage() {
        let seq = sample();
        let mut storage = MemStorage::default();
        save(&seq, 1200, 0, &mut storage).unwrap();
        let good = storage.slots[&0].clone();
        for damage in [good[..good.len() / 2].to_vec(), b"hello".to_vec(), {
            let mut v = good.clone();
            v[4] = 99; // root out of range
            v
        }] {
            storage.slots.insert(1, damage);
            let mut loaded = sample();
            assert!(matches!(load(&mut loaded, 1, &mut storage), Err(LoadError::Format)));
            assert!(loaded.tracks.iter().all(|t| t.patterns.iter().all(|p| p.is_empty())));
        }
    }

    #[test]
    fn loading_while_playing_keeps_the_transport() {
        let mut storage = MemStorage::default();
        save(&sample(), 1200, 0, &mut storage).unwrap();
        let mut seq = Box::new(Sequencer::new());
        seq.start();
        for _ in 0..TICKS_PER_BAR {
            seq.tick(|_| {});
        }
        load(&mut seq, 0, &mut storage).unwrap();
        assert!(seq.is_playing() && seq.ticks() == TICKS_PER_BAR);
        assert_eq!(seq.position(0), None, "the loaded patterns have not played yet");
        seq.tick(|_| {});
        assert_eq!(seq.position(0), Some(0), "patterns restart at the bar line of the load");
    }
}
