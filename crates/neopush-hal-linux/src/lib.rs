//! Linux HAL: MIDI over the ALSA sequencer (via `midir`).
//!
//! The Push 1 shows up as two ports, typically named
//! `Ableton Push:Ableton Push MIDI 1 <client>:0` (Live port) and
//! `... MIDI 2 <client>:1` (User port).

pub mod storage;

use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

use midir::os::unix::{VirtualInput, VirtualOutput};
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use neopush_core::hal::{MidiIn, MidiOut};

/// Default substring used to find the Push among the MIDI ports.
pub const PUSH_PORT_PATTERN: &str = "Ableton Push";

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

fn err(e: impl std::fmt::Display) -> Error {
    Error(e.to_string())
}

#[derive(Debug, Clone)]
pub struct PortList {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

/// Lists the names of all MIDI ports on the system.
pub fn list_ports() -> Result<PortList, Error> {
    let input = MidiInput::new("neopush-list").map_err(err)?;
    let output = MidiOutput::new("neopush-list").map_err(err)?;
    Ok(PortList {
        inputs: input.ports().iter().filter_map(|p| input.port_name(p).ok()).collect(),
        outputs: output.ports().iter().filter_map(|p| output.port_name(p).ok()).collect(),
    })
}

pub struct LinuxMidiOut {
    conn: MidiOutputConnection,
    pub port_name: String,
}

impl MidiOut for LinuxMidiOut {
    type Error = Error;
    fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.conn.send(bytes).map_err(err)
    }
}

pub struct LinuxMidiIn {
    _conn: MidiInputConnection<()>,
    rx: Receiver<Vec<u8>>,
    pending: VecDeque<u8>,
    pub port_name: String,
}

impl LinuxMidiIn {
    /// Blocks until a chunk of MIDI data arrives or the timeout expires.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, Error> {
        if !self.pending.is_empty() {
            return Ok(Some(self.pending.drain(..).collect()));
        }
        match self.rx.recv_timeout(timeout) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Error("MIDI input closed".into())),
        }
    }
}

impl MidiIn for LinuxMidiIn {
    type Error = Error;
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        while let Ok(bytes) = self.rx.try_recv() {
            self.pending.extend(bytes);
        }
        let n = buf.len().min(self.pending.len());
        for (dst, src) in buf.iter_mut().zip(self.pending.drain(..n)) {
            *dst = src;
        }
        Ok(n)
    }
}

/// Opens the `index`-th input and output port whose name contains `pattern`.
/// For the Push, index 0 is the Live port and index 1 the User port.
pub fn open(pattern: &str, index: usize) -> Result<(LinuxMidiIn, LinuxMidiOut), Error> {
    let mut input = MidiInput::new("neopush").map_err(err)?;
    input.ignore(Ignore::None); // we want SysEx
    let output = MidiOutput::new("neopush").map_err(err)?;

    let not_found = |dir: &str| {
        Error(format!(
            "no MIDI {dir} port #{index} matching \"{pattern}\" (is the Push connected? try `pushtest list`)"
        ))
    };
    let in_port = input
        .ports()
        .into_iter()
        .filter(|p| input.port_name(p).is_ok_and(|n| n.contains(pattern)))
        .nth(index)
        .ok_or_else(|| not_found("input"))?;
    let out_port = output
        .ports()
        .into_iter()
        .filter(|p| output.port_name(p).is_ok_and(|n| n.contains(pattern)))
        .nth(index)
        .ok_or_else(|| not_found("output"))?;
    let in_name = input.port_name(&in_port).map_err(err)?;
    let out_name = output.port_name(&out_port).map_err(err)?;

    let (tx, rx) = channel();
    let in_conn = input
        .connect(&in_port, "neopush-in", move |_ts, msg, _| drop(tx.send(msg.to_vec())), ())
        .map_err(err)?;
    let out_conn = output.connect(&out_port, "neopush-out").map_err(err)?;

    Ok((
        LinuxMidiIn { _conn: in_conn, rx, pending: VecDeque::new(), port_name: in_name },
        LinuxMidiOut { conn: out_conn, port_name: out_name },
    ))
}

/// Creates a virtual MIDI port pair other applications (a DAW, a soft synth,
/// `aconnect` to a hardware interface) can connect to. The output carries the
/// sequencer's notes and clock, the input is used for external clock sync.
/// Both show up under the client name `neopush`.
pub fn open_virtual(port_name: &str) -> Result<(LinuxMidiIn, LinuxMidiOut), Error> {
    let mut input = MidiInput::new("neopush").map_err(err)?;
    input.ignore(Ignore::None); // we want clock and start/stop
    let output = MidiOutput::new("neopush").map_err(err)?;
    let (tx, rx) = channel();
    let in_name = format!("{port_name} in");
    let out_name = format!("{port_name} out");
    let in_conn = input
        .create_virtual(&in_name, move |_ts, msg, _| drop(tx.send(msg.to_vec())), ())
        .map_err(err)?;
    let out_conn = output.create_virtual(&out_name).map_err(err)?;
    Ok((
        LinuxMidiIn { _conn: in_conn, rx, pending: VecDeque::new(), port_name: in_name },
        LinuxMidiOut { conn: out_conn, port_name: out_name },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_ports_are_visible_and_loop_back() {
        let Ok((_a_in, mut a_out)) = open_virtual("hal-test") else {
            eprintln!("no ALSA sequencer available, skipping");
            return;
        };
        let ports = list_ports().unwrap();
        // Our output is something others read from, so it lists as an input.
        assert!(ports.inputs.iter().any(|p| p.contains("hal-test out")), "{ports:?}");
        assert!(ports.outputs.iter().any(|p| p.contains("hal-test in")), "{ports:?}");

        // Connect a second client to the virtual output and receive a note.
        let (mut b_in, _b_out) = open("hal-test out", 0).or_else(|_| open("hal-test", 0)).unwrap();
        a_out.send(&[0x90, 36, 100]).unwrap();
        let got = b_in.recv_timeout(Duration::from_millis(500)).unwrap();
        assert_eq!(got, Some(vec![0x90, 36, 100]));
    }
}
