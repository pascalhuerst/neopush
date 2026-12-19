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
the Push does not react, retry with `--port live` (the default is the User port).

Connection
- [x] `list` shows two "Ableton Push" ports (ALSA: "Live Port" and "User Port")
- [ ] `identify` prints an identity reply (note the firmware bytes)
- [x] Which port works without any mode switch: the **User** port (now the default); Live port did not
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

## Milestone 2 — sequencer foundation (in progress)

Design and decisions live in `docs/DESIGN.md`.

- [x] Owner's direction recorded (8 tracks, MIDI first, clock master + slave, generative goal, pure Rust embedded)
- [x] Clock: internal tempo and external MIDI clock, 96 PPQN, simulated-time tests
- [x] Engine: 8 drum tracks × 16 sounds × 128 steps, swing, mutes, per-track output
- [x] Platform independent `App` (UI logic + rendering) with tests
- [x] Linux: virtual MIDI ports (`neopush out` / `neopush in`), `neopush` binary

To verify on hardware (`cargo run -p neopush`, then connect `neopush out` to a synth, e.g. with `aconnect` or a patchbay):
- [ ] UI appears: step grid, 16 sound pads, track buttons coloured, display labels
- [ ] Tapping steps sets/clears them; Play runs the playhead; notes arrive on the virtual port
- [ ] Track select (lower buttons, Left/Right) and track mute (upper buttons)
- [ ] Tempo / swing encoders, encoders 1-3 (length, channel, clock source) with display feedback
- [ ] Mute + pad, Delete + pad, Accent, page pads, Shift + page pad
- [ ] Are the grey shades (empty step / beat marker) distinguishable and not too bright?
- [ ] Clock master: an external device follows tempo and start/stop
- [ ] Clock slave: set Clock to External, send clock + start to `neopush in`
- [ ] Any LED lag or stuck LEDs while playing at high tempo?

- [x] Per-step editing: hold step + encoders (velocity, length, nudge, chance)
- [x] Melodic track type, global scale (Scales button), track types colour coded
- [x] Left/Right now page through steps; tracks are selected with the lower buttons

To verify on hardware (new in this round)
- [ ] Hold a step, turn encoders 1-4: display switches to Velocity/Length/Nudge/Chance; a short tap still removes a step
- [ ] Nudge and chance are audible; long lengths hold the note
- [ ] Tracks 5-8 (cyan): 8×8 note grid, root rows visible, notes audition when added, chords of up to 4 notes
- [ ] Octave Up/Down and Up/Down scroll the pitch range; status line shows the lowest note
- [ ] Scales: encoder 1 root, encoder 2 scale; melodies follow the change
- [ ] Left/Right page through steps on both track types

- [x] Step resolution per pattern on the scene column
- [x] 8 patterns per track, session view, scenes, bar-quantised switching
- [x] External control: Program Change = scene, CC 20-27 = mutes, Song Position

To verify on hardware (new in this round)
- [ ] Scene column: lit button = resolution; changing it changes the playback speed of that track only
- [ ] Session button: pattern grid appears; tapping a pad switches that track at the next bar; scene buttons switch all tracks
- [ ] Duplicate + pad copies, Delete + pad clears a pattern
- [ ] With the Drop (or any sender) on channel 16: Program Change 0-7 switches scenes on the bar; CC 20-27 mutes tracks
- [ ] Drop as clock master: start/stop followed; beatjump (Song Position enabled on the Drop) moves the playhead

- [x] Scene buttons mapped to their labels (fixed after hardware test: CC 43 = 1/32t)
- [x] Encoders: touch gated, geared down 4:1, coarse value steps, Shift = every value
- [x] Projects: storage trait, sparse file format, project view (Browse), Bank Select = project

To verify on hardware (new in this round)
- [ ] Encoders feel stable now; untouched encoders do nothing; coarse/fine stepping makes sense
- [ ] In session view the TOP scene button is scene 1 (I assumed the 1/32t button is the top one)
- [ ] Browse: Shift+tap saves (pad turns green/blue), tap loads; restart `neopush` and the project is still there
- [ ] Loading while playing switches on the bar line without a hiccup
- [ ] Drop: a snapshot with "Prog + Bank" switches project and scene

- [x] One display screen per mode with a title bar
- [x] Unsaved-edits guard on project load
- [x] Setup screen (Device): control channel, switch timing, track types; device settings persisted

To verify on hardware (new in this round)
- [ ] Title bars show solid blocks; no leftovers when switching screens
- [ ] Browse after an edit: title shows "unsaved edits", first tap warns, second tap loads
- [ ] Device: encoders 1/2 change control channel and switch timing; lower buttons flip empty tracks between Drum and Melodic
- [ ] Settings survive a restart of `neopush`
- [ ] Note and session view while playing: the mute row fills left to right once per cycle of the selected track's pattern (bright = passed, dim = to come), muted tracks stay red
- [ ] Setup: encoder 6 "Velocity" set to Full lights soft and loud notes equally bright (preview and step pads)
- [ ] Setup: encoder 4 changes the note colour, encoder 5 the grid brightness; the top pad row previews both; notes on the step pads follow

- [x] Generator on melodic tracks (first version): 8 parameters, seed, evolve, drop notes, freeze
- [x] Clock source moved to the setup screen (encoder 3)

To verify on hardware (new in this round)
- [ ] Melodic track, empty pattern, Automation: GENERATOR screen appears, magenta notes on the grid
- [ ] Each of the 8 encoders does what its label says, audibly
- [ ] New gives a different melody; Evolve > 0 changes it from loop to loop
- [ ] Tapping a column with a note drops it (red), tapping again brings it back
- [ ] Fixed Length freezes; the notes can then be edited as usual
- [ ] Save and reload a project with a generative pattern: same melody
- [ ] Is the result musically useful? What is missing first?

Next steps

Printable test sheet for the open hardware checks below: `docs/testsheet/testsheet.pdf`
(source `testsheet.tex`, rebuild with `pdflatex testsheet.tex`). Keep it in step with this list.

- [ ] Richer generation, in five steps (owner wants all of them):
  - [x] Shaping: velocity, accent, velocity variation, note length, length variation (second generator page, In / Out)
  - [x] Phrasing: rests, repeats, ratchets (same page, encoders 6–8)
  - [x] Motifs: a figure that repeats, varies and moves in sequence (third generator page)
  - [x] Chords: a share of the notes, 2–4 notes in scale thirds
  - [x] Call and response between two tracks: Role and Phrase (the answer does not imitate the call; imitation is open)
- [ ] Hardware: generator on, Out shows `GENERATOR 2/3 SHAPE`; Velocity / Accent change the brightness of the generated notes and what is heard; Len Var makes some notes short and some held; In goes back
- [ ] Hardware: Rests leaves fixed holes, Repeat doubles notes, Ratchet plays audible bursts that stay inside their step also at fast tempo and with swing
- [ ] Hardware: Out twice shows `GENERATOR 3/3 MOTIF`; Motif 4 makes a four-note figure that is heard (and seen on the pads) again and again, Variatn changes single notes of the repetitions, Sequence moves each repetition up or down
- [ ] Hardware: Chords 100 % stacks 3 notes on every generated note (pads show them), Size 2 / 4 changes it
- [ ] Hardware: two generated patterns of 32 steps on tracks 5 and 6, Role Call and Answer, Phrase 16: they alternate bar by bar and never sound together
- [ ] Hardware: a project saved before this firmware still loads; a project with motif settings comes back the same after a power cycle
- [x] Mark modified parameters on the display (step edit: name in capitals)
- [x] More CCs for the Drop: swing (28), transpose (29), track density (30–37); generator parameters still open
- [ ] Hardware: from the Drop or a controller on the control channel, CC 30 thins out track 1, CC 29 moves the melodic tracks in key, CC 28 changes swing
- [x] Undo / redo of the last pattern edit (one level, per gesture)
- [ ] Hardware: tap a step, Undo removes it, Undo again restores it; Undo after turning an encoder restores the old value; the Undo button is lit only when there is something to undo

## Milestone 3 — embedded target

Platform: Axoloti Core, pure Rust on Embassy. Strategy, pin map and the
hardware checklist per stage are in `docs/AXOLOTI.md`.

- [x] Study the board (clock, USB host, DIN MIDI, SDRAM, SD card)
- [x] Framework chosen: Embassy at a pinned git revision, flashing via ROM DFU
- [x] Firmware crate `firmware/axoloti` with board support and HAL bridges (builds)
- [x] Stage 1 `board-test` confirmed on the board (LEDs, console, DIN MIDI)
- [x] Stage 2 `push-test` confirmed: Push on the USB host port (go/no-go: go)
- [x] Bootloader with swap + rollback, install verified
- [x] Update without the button confirmed on the board
- [x] Rollback of a bad update confirmed on the board (it happened: crashing build, previous firmware came back)
- [x] Stage 3: SDRAM, sequencer state placed in it
- [x] Stage 4: firmware binary `neopush` running `neopush-core::app` unchanged (owner: "seems to work fine"; detailed checks in AXOLOTI.md still open)
- [x] Stage 5: projects and settings on the SD card (owner: storing and loading projects works; remaining checks in AXOLOTI.md)
- [ ] Later: CV / gate outputs

## Open questions for the owner

See "Open design questions" in `docs/DESIGN.md`. Also still open from milestone 1:
the hardware checklist above has only been confirmed as "works with the User port".
