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

### Memory

All pattern memory is static: 8 tracks × 8 patterns × (16 sounds × 64 steps
× 4 bytes) ≈ 260 kB. That is fine on Linux but more than the internal RAM of
an STM32F427 (256 kB). For the embedded target either the constants in
`seq.rs` shrink, the step encoding gets denser, or the pattern memory goes
into external RAM (the Axoloti board has SDRAM). To be decided with the board.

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
5. **Encoders: touch, gear down, coarse first.** An encoder only counts
   while a finger is on it (the touch sensor gates it, so a bumped or
   drifting encoder changes nothing). Four raw ticks make one value step.
   Without Shift a turn steps through the commonly used values of the
   parameter (pattern length 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64;
   chance 0, 10, 25, 33, 50 …); with Shift it steps through every single
   value. Every new parameter gets a coarse table. Tempo and swing are
   detented encoders and are not geared down (tempo: 1 BPM, Shift 0.1).
6. **One screen per mode, announced by a title bar.** The normal track
   screen shows encoder parameters, a status line and the track names. Every
   other mode (project, session, global scale, step edit) takes over the
   whole display and puts a title on the top line inside a bar of solid
   blocks. Nothing of another mode stays visible, and controls that have no
   label on the current screen do nothing (encoders in session and project
   view, track buttons in project view). New modes must follow this.
4. **Immediate and reversible.** Every action is audible at once; generative
   actions must be undoable (Undo button) so exploring is safe.

### Decisions (owner, Dec 2026)

- **Track types are fixed per track** and set up with the project. They are
  colour coded: drum = amber, melodic = cyan (generative will get its own).
  Today tracks 1-4 are drum and 5-8 melodic; choosing this per project comes
  with projects.
- **The scale is global**, one per project. Melodic patterns store pitches
  relative to the scale (octave + degree), so changing root or scale moves
  every melody with it.
- **Projects** are the unit of a live set: scale, root, track setup and
  patterns. Moving between projects must be "live set aware" — see the Drop
  companion section.
- Melody generation should grow beyond a first T-1 style version later.
- **Menus with more than eight items page sideways with Left / Right**
  (the same keys that page through steps in the note view). The arrow LEDs
  light only when there is a page in that direction and the title bar shows
  the page, e.g. `SETUP 1/2`. Same rule for every full-display menu. The
  setup screen is the first to use it (settings / track types).
  **In / Out** (next to the display) do the same and work everywhere; the
  generator screen needs them, because Left / Right page through the steps
  there. Their LEDs show whether there is a page in that direction.

### The display cannot do bold / inverse

The Push 1 display is a character display with a fixed character set. As far
as the sources show there is no bold, italic or inverse attribute and no
custom characters; `pushtest charset` shows every glyph it has. The Elektron
style "modified parameter on a black backdrop" is therefore not available.
What can be used instead to mark a modified value:

- a marker glyph in the cell, e.g. `*64` or the full block (code 29) before
  the value, or `>64<` brackets;
- upper/lower case of the parameter name (`VELOCITY` vs `Velocity`);
- the LEDs: the upper display button above a modified parameter lights up,
  and held/locked steps get their own pad colour;
- blinking by redrawing (costs display traffic, use sparingly).

Built: the parameter name in capitals. On the step edit screen `LENGTH`,
`NUDGE` and `CHANCE` are capitalised when the held step's value differs from
what a fresh step has (velocity has no fixed starting value). No extra
display traffic and no doubt about glyphs. The button LEDs above the
encoders are not used for this: that row is the mute row and progress bar.

### Implemented now

All tracks

| Control | Function |
|---|---|
| Lower display buttons | Select track 1–8, coloured by track type |
| Upper display buttons | Mute track (green = on, red = muted) |
| Left / Right | Previous / next page of steps |
| Play | Start / stop (when clock master) |
| Tempo encoder | Tempo ±1 BPM, with Shift ±0.1 |
| Swing encoder | Swing 0–12 ticks on every second sixteenth |
| Encoder 1 / 2 | Loop length in steps / MIDI channel |
| Hold step pad(s) + encoder 1–4 | Velocity / length / nudge / chance of the held steps; the display switches to these while holding |
| Accent | Toggle: new steps get velocity 127 |
| Scales | Opens the global scale: encoder 1 root, encoder 2 scale type |
| Scene column (1/4 … 1/32t) | Step resolution of the active pattern of the selected track; the lit button shows it |
| Session | Toggles the session view (below) |

Generator (melodic tracks)

A pattern on a melodic track is either played by hand (notes) or by the
generator. The generator is a state of the *pattern*, not a third track type,
so one track can hold hand-made and generated patterns side by side, and a
generated melody can be frozen into notes in place.

| Control | Function |
|---|---|
| Automation | Turn the generator on for the active pattern (must be empty). Lit while it is on |
| In / Out | Turn between the three parameter pages, NOTES, SHAPE and MOTIF (Left / Right page through the steps here, as in every note view) |
| **Page 1, NOTES** | |
| Encoder 1 Steps | Pattern length |
| Encoder 2 Pulses | Number of notes, spread evenly over the steps (euclidean) |
| Encoder 3 Rotate | Shift the rhythm |
| Encoder 4 Range | Pitch range in scale notes (1–24) above the lowest note |
| Encoder 5 Contour | 0 % = stepwise motion, 100 % = leaps across the range |
| Encoder 6 Harmony | Share of notes pulled onto root, third or fifth of the scale |
| Encoder 7 Evolve | Share of notes re-rolled each time the pattern loops (0 = fixed) |
| Encoder 8 Chance | Chance of each note to play |
| **Page 2, SHAPE** | |
| Encoder 1 Velocity | Velocity of an ordinary note (1–127, default 90) |
| Encoder 2 Accent | How much louder notes on the beat (every fourth step) are: 0 % = not at all, 100 % = +40 (default 50 %) |
| Encoder 3 Vel Var | Random variation of the velocity from note to note, up to ±40 at 100 % |
| Encoder 4 Length | Note length in steps (default 1.00) |
| Encoder 5 Len Var | Share of notes with another length: half of them short (half the length), the others held until the next note |
| Encoder 6 Rests | Share of notes left out. The holes belong to the melody: the same ones every time round (Chance on page 1 rolls anew each time). The first note always plays |
| Encoder 7 Repeat | Share of notes that repeat the note before them |
| Encoder 8 Ratchet | Share of notes played as a burst of two to four quick hits inside their step |
| **Page 3, MOTIF** | |
| Encoder 1 Motif | Off, or a figure of 2–8 notes that the melody keeps repeating instead of running on freely |
| Encoder 2 Variatn | Share of notes in the repetitions that differ from the figure (the first statement is never varied) |
| Encoder 3 Sequence | Each repetition is moved by this many scale notes (−7…+7): a rising or falling sequence, kept inside Range |
| Encoder 4 Chords | Share of notes that become a chord |
| Encoder 5 Size | Notes per chord (2–4), stacked in thirds of the global scale above the melody note |
| Encoder 6 Role | Solo = plays always. Call = plays in the 1st, 3rd, … phrase; Answer = in the 2nd, 4th, … |
| Encoder 7 Phrase | Phrase length in steps for Call / Answer (default 16) |
| New | New seed: another melody with the same settings |
| Octave / Up / Down | Move the melody's register (and the view with it) |
| Any pad in a note's column | Drop that note / bring it back (dropped notes show red) |
| Fixed Length | Freeze: the melody as heard becomes ordinary editable notes |

The result is deterministic: parameters + seed + scale always give the same
melody, and everything (including what Evolve has changed so far) is saved
with the project. Generated notes are magenta on the grid; generative
patterns are magenta in the session view. Each parameter of page 2 has its
own random numbers: turning one never changes the other notes of the melody.
Ratchets are not shown on the pads, and freezing a melody into notes turns
a burst into a single note (hand-made steps cannot ratchet yet). The MIDI channel of the
track cannot be changed while the generator screen is shown (all eight
encoders are taken); set it before, or freeze first.

Call and response is two generated patterns on two tracks, one set to Call
and one to Answer, with the same Phrase length, step resolution and pattern
length: they take turns and never play together. The answer is its own
melody (its own seed and settings); it does not imitate the call. Give both
the same Motif settings and a different seed for a related answer. A pattern
shorter than two phrases only ever reaches the first phrase, so an Answer
there stays silent.

Session view

| Control | Function |
|---|---|
| Pads | Column = track, row = pattern 1–8 (1 at the top). Tap = switch that track to that pattern. Green = active, white = waiting for the bar line, track colour = has notes, grey = empty |
| Scene column | Scene 1–8: switch every track to that pattern number. Green = all tracks on it, yellow = waiting |
| Mute row | Mutes, as in the note view. While playing its brightness is a progress bar in both views: it fills left to right once per cycle of the selected track's active pattern, whatever its length; green / red still tells unmuted / muted |
| Duplicate + pad | Copy the track's active pattern into that slot |
| Delete + pad | Clear that pattern |

Each track has 8 patterns; each pattern has its own length and resolution.
The active pattern is the one that plays and is edited. While playing, a
switch happens on the next bar line (4/4), or immediately if the bar began
less than a sixteenth ago; while stopped it is immediate.

External control (MIDI into `neopush in`)

| Message | Effect |
|---|---|
| Clock, Start, Continue, Stop | Followed when Clock is set to External |
| Song Position | Moves the playhead (External clock only) |
| Program Change 0–7 on the control channel (16) | Switch to scene 1–8, quantised as above |
| CC 20–27 on the control channel | Mute (≥ 64) / unmute track 1–8 |
| CC 28 on the control channel | Swing: 0 = none … 127 = maximum |
| CC 29 on the control channel | Transpose all melodic tracks along the scale: 64 = none, 65 = one scale note up, 63 = one down, at most 14 either way (two octaves of a seven note scale). Drum tracks are not affected |
| CC 30–37 on the control channel | Density of track 1–8: 127 = every step as programmed, 0 = silent, in between steps are left out at random (the step's own probability is scaled) |
| CC 0 (Bank Select) 0–63 on the control channel | Load project 1–64 at the next bar line. A Program Change that follows selects the scene of the new project |

Transpose and density are performance controls for snapshots and fades from
outside: they are not stored in a project, a project load keeps them, and
they are not shown on the Push yet. Swing from outside sets the project's
swing, the same value as the swing encoder.

Project view (Browse button)

| Control | Function |
|---|---|
| Pads | 64 project slots, slot 1 top left. Green = current, blue = saved project, white = about to load, grey = empty |
| Tap | Load that project (at the next bar line while playing). An empty slot gives an empty project. If the current project has unsaved edits the title shows it, the first tap only warns, and a second tap on the same pad loads. A Bank Select from outside always loads |
| Shift + tap | Save the current project into that slot; it becomes the current slot |

Setup screen (Device button), two pages turned with Left / Right

Page 1, settings:

| Control | Function |
|---|---|
| Encoder 1 | Control channel 1–16 for Program Change, Bank Select and control CCs |
| Encoder 2 | Switch: when pattern, scene and project changes apply — Bar, Beat or Instant |
| Encoder 3 | Clock source: Internal (master) or External (slave). Not stored |
| Encoder 4 | Notes: colour of notes on the step pads, any of the 14 hues (default yellow) |
| Encoder 5 | Grid: brightness of empty steps. Dark = empty steps off, beat markers faint (default); Even = all faint, no beat markers; Bright = faint, beat markers half bright |
| Encoder 6 | Velocity: Dimmed = softer notes are dimmer on the step pads (three levels, default); Full = every note at full brightness |
| Top pad row | Preview of eight steps: beat marker, loud / medium / soft note, beat marker, empty, playhead on a note, empty |
| Title | Page, and what the app runs on (board and firmware build on the Axoloti) |

Page 2, track types:

| Control | Function |
|---|---|
| Lower display buttons | Track type drum ↔ melodic. Only for a track whose patterns are all empty |

Control channel, switch timing and the pad colours are device settings: saved when the setup
screen is left (`settings.nps` next to the projects) and restored at start.
Track types belong to the project.

A project is everything the sequencer holds: scale and root, swing, tempo,
and the eight tracks with type, MIDI channel, mutes and all patterns. Tempo
is only applied on load when neopush is the clock master. On Linux projects
are files in `~/.local/share/neopush/projects` (`--projects <dir>` to change).
Loading keeps the transport running; sounding notes are cut at the switch.
Saving is always explicit; there is no autosave.

**Undo** puts a pattern back as it was before the last gesture that
changed it: a tap, a button press, or one touch of an encoder with all its
turning. Pressing Undo again brings the change back (redo). It covers
everything that edits a pattern, including a new or frozen generator melody
and Delete / Duplicate on a pattern in the session view. One level; the
button is lit while there is something to undo. Not covered: scale,
swing, tempo, mutes, track types, and loading a project (which clears it).

A tap on an empty step creates a note, a tap on a note removes it. Holding a
note and turning an encoder edits it and keeps it.

Drum tracks

| Control | Function |
|---|---|
| Top 4 pad rows | 32 steps of the selected sound. Note colour (setup screen, default yellow; brighter = louder), green/white = playhead, faint grey = beat marker, off = empty or beyond loop |
| Bottom-left 4×4 | 16 sounds: tap selects and auditions. Sky = selected, amber = has steps, red = muted, green = sounding |
| Bottom-right, top row | 4 pages of 32 steps; tap = view, Shift+tap = set loop length to that page |
| Encoder 4 | MIDI note of the selected sound |
| Mute + sound pad | Mute that sound |
| Delete + sound pad | Clear that sound's steps |

Melodic tracks

| Control | Function |
|---|---|
| All 64 pads | 8 steps (columns) × 8 consecutive scale notes (rows, low at the bottom). Up to 4 notes per step; adding a note auditions it. Cyan rows = root |
| Octave Up / Down | Scroll the pitch range by an octave, with Shift by one scale note |
| Up / Down | Scroll by one scale note |

Known limitation: if a pattern was written in a 7-note scale and the scale is
switched to one with fewer notes, the degrees that no longer exist play as the
highest degree and are not shown on the grid.

### Next (*proposal*, in rough order)

1. Project names and copy.
2. More external control: CCs for density, swing, transpose.
3. Richer melody generation (the owner wants to go well beyond the first
   version): velocity and note length shaping, repeats/ratchets, rests and
   phrasing, chords, motif repetition and variation, call and response
   between tracks, per-parameter locks, a second page of parameters.
4. Ratchets, parameter (CC) lanes. (Undo: done, one level.)

## Companion to the Neuzeit Drop (*proposal*)

From the Drop manual v2.03 (read as text; only the parts quoted here were
checked):

- The Drop is a MIDI performance controller. It runs a **cycle** of 1–32
  bars and can be the master clock (MIDI clock, start/stop, optional Song
  Position on "beatjump") or sync to external MIDI/CV clock.
- **Snapshots** hold values for its controls. In *Jump* mode a snapshot fires
  now (optionally quantised 1/16 … 1 bar) and can fade over time; in *Drop*
  mode it is scheduled and fires with no fade when the cycle wraps — "the
  drop".
- A snapshot can contain **Program Change** or **Prog + Bank** (Bank Select
  then Program Change) messages, meant to switch patterns on grooveboxes.
  A per-device **Program Change Pre-Delay** sends them slightly early (a
  fixed time or e.g. 3/16 notes) so a sequencer can prepare the change for
  its pattern end.
- It has USB (host or device), 4 TRS MIDI in/out, 2 CV in / 2 CV out (0–5 V).

Status: items 1–3 below exist in a first form (clock slave, Song Position,
Program Change = scene with bar quantisation, mute CCs) and item 4 too
(Bank Select = project, swapped in at the bar line). Item 5 has swing,
transpose and per-track density (CC 28, 29, 30–37). Not built yet: the
blinking "armed" display, CCs for the generator parameters, and showing
transpose / density on the Push.

So yes: Program Change is the right mechanism, it is what the Drop is built
around. What neopush needs to be a good partner:

1. **Clock slave to the Drop**: clock + start/stop (exists). Add Song
   Position so a beatjump on the Drop moves neopush's playhead too.
2. **Program Change = scene, Bank Select = project.** A scene is one pattern
   choice per track plus mutes. Received on a configurable control channel.
3. **Quantised switching with the pre-delay in mind.** A Program Change is
   armed when it arrives and applied at the next bar line (setting:
   immediately / next bar / end of the longest pattern). If it arrives just
   *after* a bar line (the Drop fired exactly on its cycle top without
   pre-delay) it is applied at once, as long as it is within a small window.
   The armed scene is shown on the Push (blinking), so the performer sees
   what the Drop is about to do.
4. **Project change without a gap**: the next project is loaded while the
   current one keeps playing and swapped in at the bar line, including its
   scale and root.
5. **CC control of performance parameters**, so Drop snapshots and fades can
   morph neopush: per-track mute, per-track density/probability scaling,
   swing, transpose, and later the generative parameters. Fixed, documented
   CC numbers so they can be added to the Drop's device database.
6. Sending in the other direction is not required; the Drop is the master.

Open: how the Drop's cycle length relates to neopush's pattern lengths (the
simple rule is "patterns restart on scene change"), and whether neopush
should also be able to *send* Program Changes to other gear on a scene change
when it runs without a Drop.

## Open design questions

- What do the touch strip and pad pressure do while sequencing (fills,
  ratchets, performance mutes)?
- How should a modified parameter be marked on the display (see above)?
- Scenes: one pattern choice per track, or simply "pattern N on all tracks"?
