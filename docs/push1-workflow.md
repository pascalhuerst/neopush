# Push 1 original workflow (digest of the Ableton manual)

Source: https://www.ableton.com/en/manual/using-push-1/ — condensed to what
matters for a standalone sequencer. This is input for the product design, not
a spec.

## Drum step sequencer ("Loop Selector" layout)

- Grid split: lower-left 4×4 = drum pads, lower-right 4×4 = loop length /
  page pads, upper 4 rows (32 pads) = steps of the selected drum pad.
- Tap an empty step to add a note, tap a filled step to remove it.
- Step resolution comes from the scene column (1/4 … 1/32t). With triplets
  only the first six columns are usable.
- Hold a step + turn encoders: nudge (± % off grid), coarse length, fine
  length, velocity. Several held steps are edited together; holding an empty
  step and turning creates a note.
- Mute + step: deactivate without deleting. Mute/Solo + drum pad: mute/solo
  the sound. Delete + drum pad: remove all its notes. Select + drum pad:
  select without triggering / edit all its notes.
- Duplicate + step → step copies it. Double doubles loop content and length.
- Loop pads: each is one page (2 bars at 1/16). Hold one + tap another sets
  the loop range, double tap = exactly that page, single tap = view that page.
- Hold Note: "16 velocities" layout for the selected pad. Accent = full
  velocity. Note pressed again: 64 pad mode.
- Colours — steps: off empty, blue note (darker = louder), dull yellow muted,
  green playhead. Drum pads: yellow has sound, light blue selected, green
  playing, dark blue soloed, orange muted. Loop pads: white in loop, dull
  yellow visible page, green playing page.

## Melodic sequencer

- Whole grid: 8 pitch rows × 8 step columns; root rows highlighted; Octave
  buttons / touch strip scroll the pitch range. One page = 8 steps.
- "+ 32 Notes" variant: bottom half selects notes (isomorphic layout), top
  half are 32 steps; tapping a step adds all selected notes.
- Real-time note mode: isomorphic layout in fourths, in-key or chromatic,
  scale and root via Scales button; root blue, in-scale white, playing green.

## Global functions

- Repeat: held pads retrigger at the scene-column rate, pressure = velocity,
  swing encoder applies.
- Quantize (hold for settings), Fixed Length (preset clip length), Undo,
  Delete, Tap Tempo, Metronome, tempo and swing encoders.
- Automation: per-step parameter values by holding steps and turning encoders
  (parameter locks, in effect).
- Session view: pads launch clips, scene column launches scenes — the natural
  place for pattern selection / chaining in neopush.
- Display: 4 lines; line 4/3 label the 8 encoders, the two button rows below
  select and toggle.
