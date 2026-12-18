# neopush design

Status: working draft. The owner's direction (Dec 2026) is recorded first,
then the concept that follows from it. Sections marked *proposal* are not
agreed yet.

## Direction from the owner

- The project lives or dies with its UI/UX. It should feel like playing an
  instrument. **As much state as possible must be visible** on the device.
- Start with MIDI. On Linux the instrument output is a virtual MIDI device.
- Eight tracks to start with. One track is selected; all controls then show
  and edit that track. Each track is configured with where its data goes:
  MIDI + channel now, CV/gate/trigger later.
- Clock: both MIDI clock master and slave, like common standalone gear.
  Analog trigger sync later if the hardware permits.
- Beyond step sequencing of drums and harmonies, the long-term goal is
  **generative melody exploration**: produce melodies from musical parameters
  (scale, register, density, "temper", …), then tweak and strip them back —
  playfully finding ideas, from complex jazzy lines to simple pop melodies.
  The Torso T-1 is a reference for this kind of parameter-driven sequencing.
- Traditional MIDI recording is probably out of scope.
- Embedded target: pure Rust, no C/C++ libraries or compiler, no ChibiOS.
  Bare metal preferred; an OS only if really needed (then something with a
  large community such as Zephyr). Follow the Embedded Rust Book practices.
  A solid architecture to build on matters more than early features.

## Architecture

### Layers

```
 apps/neopush (Linux main loop)      firmware/<board> (later, bare metal)
        |                                   |
        +----------------+------------------+
                         |
 neopush-core  (no_std, no alloc, no unsafe, no time source, no I/O)
   app     UI: Push events -> model edits, model -> pads/LEDs/display
   seq     pattern data + tick driven playback -> NoteEvents with an Output
   clock   internal tempo / external MIDI clock -> ticks (96 PPQN)
   push    Push 1 protocol + shadowing driver
   midi    parser
   hal     traits the platform implements
```

Rules that keep this portable and testable:

1. **The core never reads time or does I/O by itself.** The platform loop
   passes `now_us` in and hands over outputs as trait objects/generics.
   Every behaviour is therefore reproducible in unit tests with simulated
   time (see the tests in `clock`, `seq`, `app`).
2. **No allocation.** All pattern storage is fixed size and `const`
   constructible, so it can live in a `static` on a microcontroller.
3. **Poll based, non-blocking.** `App::poll(now)` + event callbacks. This
   maps directly onto a bare-metal super loop, onto RTIC tasks, and onto an
   Embassy async task — the choice of executor does not leak into the core.
4. **Render from state.** The UI is redrawn completely from the model after
   each change; the `Push` driver diffs against its shadow and only sends
   what changed. No incremental LED bookkeeping, no stale LEDs.
5. **Outputs are data.** The engine emits `NoteEvent { output, .. }`; a
   track's `Output` (today `Midi { channel }`, later `CvGate { .. }`,
   `Trigger { .. }`) decides where the platform sends it.

### Timing

- 96 PPQN internal resolution: 4 ticks per MIDI clock pulse, 24 per
  sixteenth. Enough for swing and nudge; triplet divisions divide evenly.
- Master: internal tempo with an exact fractional accumulator (no drift),
  sends MIDI clock, start and stop.
- Slave: each incoming clock pulse yields 4 ticks, the three in between are
  interpolated from the last pulse interval and never run ahead of the
  master. Start/continue/stop are followed.
- On Linux the loop runs at ~2 kHz; jitter is bounded by that. On a
  microcontroller ticks should come from a hardware timer.

### Embedded target (*proposal*, nothing built yet)

- Pure Rust, bare metal, following the Embedded Rust Book layering: PAC →
  HAL → board support crate → firmware binary; `embedded-hal` traits at the
  seams; `defmt` + `probe-rs` for logging and flashing; `panic-probe`.
- Recommended framework: **Embassy** (async executor + `embassy-stm32` HAL,
  pure Rust, no RTOS and no C). RTIC is the alternative if hard real-time
  priorities turn out to matter more than async convenience. Neither choice
  affects `neopush-core`.
- The Axoloti Core is an STM32F427 with 8 MHz HSE, USB host port, DIN MIDI,
  SDRAM and SD card (from `/home/paso/development/axoloti/firmware`). Its
  ChibiOS firmware is only a pin/peripheral reference.
- **Main risk: USB host.** The Push needs a USB *host* with a MIDI class
  driver. Host support is the least mature part of the pure-Rust embedded
  ecosystem. Before committing to any board, a spike must prove: enumerate
  the Push, open the User port endpoints, exchange MIDI at full rate. If
  that fails on STM32, options are another MCU family with better Rust host
  support or the Raspberry Pi (Linux HAL, already working).
- Power: the Push 1 is bus powered for the logic but wants its own supply
  for full LED brightness; the host port must supply 500 mA.

## UI concept

### Principles

1. **Everything visible.** Every parameter an encoder edits has its name and
   value on the display above it. Every pad colour means something. Modes
   are shown by lit buttons, never hidden.
2. **One track in focus.** The eight lower display buttons select the track
   (each track has its own colour); the upper row mutes. The display's
   bottom line labels them. Left/Right also step through tracks.
3. **Hold to modify, never menu-dive.** Hold a step and turn = edit that
   step. Hold Mute/Delete/Select and tap = apply to the tapped thing.
4. **Immediate and reversible.** Every action is audible at once; generative
   actions must be undoable (Undo button) so exploring is safe.

### Implemented now (first slice, drum track type)

| Control | Function |
|---|---|
| Top 4 pad rows | 32 steps of the selected sound; tap to set (pad velocity) / clear. Blue = note (brighter = louder), green/white = playhead, grey = beat marker, off = beyond loop |
| Bottom-left 4×4 | 16 sounds: tap selects and auditions. Sky = selected, yellow = has steps, amber = muted, green = sounding |
| Bottom-right, top row | 4 pages of 32 steps; tap = view, Shift+tap = set loop length to that page |
| Lower display buttons | Select track 1–8 |
| Upper display buttons | Mute track (green = on, red = muted) |
| Left / Right | Previous / next track |
| Play | Start / stop (when clock master) |
| Tempo encoder | Tempo ±1 BPM, with Shift ±0.1 |
| Swing encoder | Swing 0–12 ticks on every second sixteenth |
| Encoder 1 / 2 / 3 | Loop length in steps / MIDI channel / clock source |
| Accent | Toggle: new steps get velocity 127 |
| Mute + sound pad | Mute that sound |
| Delete + sound pad | Clear that sound's steps |

### Next (*proposal*, in rough order)

1. Hold step + encoders: velocity, length, nudge, probability, ratchet.
2. Scene column: step resolution per track (1/4 … 1/32t).
3. Melodic track type: 8 pitch rows × 8 steps in a scale (Scales button),
   octave buttons / touch strip to scroll; chords per step.
4. Patterns per track and pattern chaining (Session button view).
5. Generative track type, T-1 inspired: encoders shape a pattern instead of
   placing notes — steps, pulses (euclidean), rotation, density, pitch
   range, scale/harmony, contour, repeats, randomness with a lockable seed.
   The pad grid shows the result live as a piano roll; pads then edit or
   remove single notes ("generate, then strip away"); "freeze" turns the
   result into an ordinary editable pattern.
6. Persistence (projects), undo.

## Open design questions

- Track types: fixed per track or switchable (drum / melodic / generative)?
- Should all tracks share one global scale and root, with per-track override?
- What do the touch strip and pad pressure do while sequencing (fills,
  ratchets, performance mutes)?
- Song structure: is pattern chaining enough, or scenes across all tracks?
