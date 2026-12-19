<p align="center">
  <img src="assets/banner.svg" alt="neopush" width="720">
</p>

**neopush** turns an old Ableton Push 1 into a standalone sequencer for
hardware synths and drum machines — no computer, no Ableton Live. A small
host device talks to the Push over USB and plays your gear over MIDI (CV/gate
is planned).

> **Status: work in progress, not released.** It runs on a Linux machine
> today. Most features have been tested in software only and are still being
> checked on the real hardware. The standalone hardware does not exist yet.

The aim is an instrument, not a remote control: as much state as possible is
visible on the pads and the display, and melodies can be *generated* from a
few musical parameters, then shaped and stripped back by hand.

## What it does today

- **8 tracks**, each a drum track (16 sounds) or a melodic track, colour coded.
- **Step sequencing** on the pad grid, close to the original Push workflow:
  tap steps, hold a step and turn encoders for velocity, length, nudge and
  chance.
- **Melodic tracks** in one global scale and root; change the scale and every
  melody follows.
- **Melody generator**: three pages of parameters produce a repeatable
  melody. Notes (steps, pulses, rotate, range, contour, harmony, evolve,
  chance), shape (velocity, accents, note lengths, rests, repeats, ratchets)
  and motif (a repeating figure with variation and sequence, chords, call
  and response between two tracks). Roll a new one, drop single notes, let
  it evolve from loop to loop, or freeze it into ordinary notes.
- **Undo / redo** of the last pattern edit.
- **8 patterns per track**, a session view with scenes, changes quantised to
  the bar.
- **Projects** with save and load, switched on the bar line while playing.
- **Clock** master or slave (MIDI clock, start/stop, song position).
- **External control** for live sets: Program Change selects a scene, Bank
  Select a project, CCs mute tracks and set swing, transpose and density.
  Designed as a companion to the Neuzeit
  Drop.

The controls of every screen are described in [docs/DESIGN.md](docs/DESIGN.md).

## Requirements

- An Ableton Push 1, connected by USB (with its power supply for full LED
  brightness).
- Linux with ALSA, and the ALSA development headers (`alsa-lib-devel` on
  Fedora, `libasound2-dev` on Debian/Ubuntu).
- A recent Rust toolchain.

## Running it

```sh
cargo run --release -p neopush
```

neopush opens the Push on its User port and creates two virtual MIDI ports:

- `neopush out` — notes and clock for your instruments
- `neopush in` — clock, start/stop, Program Change and control CCs

Connect them to your MIDI interface or soft synth with `aconnect` or a
patchbay such as qpwgraph. Projects are stored in
`~/.local/share/neopush/projects`.

To check the controller itself there is a test tool:

```sh
cargo run -p pushtest -- explore     # every pad, button and encoder gives feedback
cargo run -p pushtest -- --help      # palette, LED values, display, raw MIDI ...
```

## How it is built

```
apps/neopush             Linux main loop (ALSA, files)
tools/pushtest           hardware exploration and test tool
crates/neopush-hal-linux Linux implementation of the hardware traits
crates/neopush-core      everything else: no_std, no allocation, no unsafe
firmware/axoloti         standalone hardware: firmware for the Axoloti Core board
firmware/axoloti-boot    its bootloader (updates over USB with automatic rollback)
```

All behaviour — the Push protocol, the sequencer engine, the generator, the
user interface — lives in `neopush-core`, which never reads a clock or touches
a device itself. The platform passes time and MIDI in and out through a few
traits. That keeps the core testable with simulated time and lets the same
code run on a microcontroller: the first standalone target is the Axoloti
Core (STM32F427), in pure Rust on bare metal with Embassy. The sequencer
runs there with the Push on the USB host port and the synths on DIN MIDI;
projects are stored on its SD card.

```sh
cargo test
cargo clippy --all-targets
```

## Documentation

- [docs/DESIGN.md](docs/DESIGN.md) — goals, architecture rules, UI concept, all controls
- [docs/PLAN.md](docs/PLAN.md) — roadmap and the hardware verification checklists
- [docs/AXOLOTI.md](docs/AXOLOTI.md) — the Axoloti Core as standalone host: board facts, firmware, updates
- [docs/push1-protocol.md](docs/push1-protocol.md) — what is known about the Push 1 MIDI protocol, and how sure
- [docs/push1-workflow.md](docs/push1-workflow.md) — digest of the original Push 1 workflow

## Roadmap

- Finish verifying everything on the real controller (printable checklist: [docs/testsheet/testsheet.pdf](docs/testsheet/testsheet.pdf))
- Generator: answers that imitate the call, parameter locks, external control of its parameters
- Project names and copy, parameter (CC) lanes
- Standalone hardware: the sequencer runs on the Axoloti Core with projects on its SD card; next are CV/gate outputs

## Acknowledgements

There is no official documentation for the Push 1. This project builds on
what others worked out before:

- [hardpush](https://github.com/Carlborg/hardpush) by Carlborg
- the Push objects for Axoloti by Robert Schirmer (rbrt)

The generator takes inspiration from the Torso T-1.

neopush is an independent project. It is not affiliated with or endorsed by
Ableton; "Ableton" and "Push" are trademarks of Ableton AG.

## License

MIT OR Apache-2.0
