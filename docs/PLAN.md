# neopush plan

## Architecture

```
            +---------------------------+
            |  neopush (product binary) |   later: one per platform
            +-------------+-------------+
                          |
   +----------------------v----------------------+
   | neopush-core  (no_std, no alloc)            |
   |  midi      parser / message model           |
   |  push      controls, events, LEDs, display  |
   |  (later)   sequencer engine, UI, outputs    |
   |  hal       traits: MidiIn, MidiOut, ...     |
   +----------------------+----------------------+
                          |
     +--------------------+--------------------+
     | neopush-hal-linux  | hal-stm32/axoloti  |  hal-rpi = hal-linux
     | ALSA via midir     | (later)            |
     +--------------------+--------------------+
```

The HAL grows only when a platform-independent feature needs it. Expected
traits: `MidiIn`/`MidiOut` (exists), a monotonic clock / tick source, gate and
CV outputs, non-volatile storage.

## Milestone 0 — foundation (done)

- [x] Cargo workspace, git repository
- [x] Project brief and references recorded (`CLAUDE.md`)
- [x] Protocol reference collected from hardpush, axoloti objects (`docs/push1-protocol.md`)
- [x] Manual digest (`docs/push1-workflow.md`)

## Milestone 1 — all hardware features usable in `pushtest`

Code exists for all of the items below and is unit tested, but **nothing has
been run against a real Push yet**. Each line is a test for the owner; tick it
when the observed behaviour matches, otherwise note what happened.

Run with `cargo run -p pushtest -- <command>`. If a command reports nothing or
the Push does not react, retry with `--port user`.

Connection
- [ ] `list` shows two "Ableton Push" ports
- [ ] `identify` prints an identity reply (note the firmware bytes)
- [ ] Which port works without any mode switch: live / user / both?
- [ ] What pressing the **User** button does to the connection

Input (`monitor`, or `explore` for feedback on the device)
- [ ] All 64 pads report the right x/y (x0 y0 = bottom left) and velocity
- [ ] Pad pressure arrives as channel pressure; `set aftertouch poly` switches to per-pad pressure
- [ ] Every button reports the name printed on it (40 named + 8 upper + 8 lower + 8 scene; Scene 1 = top)
- [ ] Encoders 1-8, Tempo, Swing, Master: clockwise is positive, fast turns give larger deltas
- [ ] Touching each encoder reports touched/untouched with the right name
- [ ] Touch strip: touch/release and value range (bottom, top, centre)
- [ ] Footswitches 1 and 2 (if a pedal is at hand)

Output
- [ ] `explore`: pads light up by velocity colour, turn white on release
- [ ] `explore`: every button is dim when idle and bright while held; which buttons have no LED at all?
- [ ] `leds`: step encoder 1 through 0-24 and beyond; confirm mono values (1 dim, 4 on, 2/3/5/6 blink) and bi-colour values (red 1-6, orange 7-12, yellow 13-18, green 19-24)
- [ ] `palette`: both pages; confirm hue groups of four and what indices 60-127 look like
- [ ] `text 0 "hello"` … `text 3 "hello"`: line 0 is the top line
- [ ] `charset`: note the special glyphs; the ruler on line 3 shows where the block gaps are
- [ ] `explore`: encoder values appear in the cell above the right encoder (cell alignment)
- [ ] `set contrast N`, `set brightness N` have a visible effect
- [ ] `set strip-mode 0..9`: what each mode does to strip LEDs and reported values
- [ ] `clear` turns everything off
- [ ] Stress: mash pads and spin encoders in `explore` for a minute — any stuck LEDs, lag or lock-up?

Still to build in this milestone (after the first hardware round, because they depend on its results)
- [ ] Touch strip LED control (needs the working strip mode)
- [ ] RGB blink / pulse, if the device supports it
- [ ] Pad sensitivity / velocity curve SysEx
- [ ] Output pacing in the driver, sized by what the stress test shows
- [ ] Start-up sequence (mode, aftertouch, strip mode, clear) as one `Push::init`
- [ ] Hot-plug: detect disconnect / reconnect and re-initialise

## Milestone 2 — product design

Once milestone 1 is ticked off: decide the feature set and UI of the
sequencer. Topics to settle then:

- Track model: how many tracks, drum vs. melodic, per-track output (MIDI channel / CV+gate / trigger)
- Pattern model: steps, resolution, length/pages, per-step velocity, length, nudge, probability, parameter locks
- Clock: internal tempo + swing, MIDI clock in/out, analog clock/reset
- UI mapping: which Push workflows to keep (see `push1-workflow.md`), what the display shows per mode
- Persistence: pattern/project storage (needs a HAL storage trait)
- Engine design: tick-driven, deterministic, testable without hardware (simulated time)
- A second HAL-level test tool or simulator for outputs (virtual MIDI port on Linux)

## Milestone 3+ — outline

3. Sequencer engine in `neopush-core` with simulated-time tests; MIDI out via a second ALSA port
4. Push UI for the sequencer (drum steps first, then melodic), `neopush` binary on Linux
5. Persistence, pattern chaining, parameter locks
6. Target hardware: choose platform, write its HAL (USB host MIDI, DIN MIDI, CV/gate), port

## Open questions for the owner

1. Outputs: how many CV/gate pairs and trigger outs do you have in mind, and is DIN MIDI the primary output?
2. Clock: should neopush be clock master only, or also follow external MIDI/analog clock?
3. Where is the Axoloti firmware source? (The path given was the same as the push objects path.)
4. Scope of "simplified": drums + melodic step sequencing with patterns, or also real-time note play / recording?
