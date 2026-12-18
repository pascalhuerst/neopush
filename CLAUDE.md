# neopush

Turns an old **Ableton Push 1** into a standalone controller / step sequencer
for analog synths and drum machines. A host device with USB host capability
talks to the Push over USB MIDI and drives external gear via MIDI and
CV/trigger outputs. No computer, no Ableton Live.

## Project brief (from the owner, Dec 2026)

- Language: Rust. Developed and tested on a Linux laptop first.
- Final hardware is **not decided**. Candidates: bare metal STM32, a
  Raspberry Pi with Linux, or a dead-stock **Axoloti** board (STM32F427 with
  USB host, DIN MIDI, DACs; its firmware is unmaintained). All business logic
  must therefore be platform independent; platforms plug in through a HAL.
  The Linux HAL comes first.
- Product goal: a sophisticated step sequencer, with a workflow close to (a
  possibly simplified version of) the original Push 1 sequencing workflow.
- Order of work:
  1. Building blocks + a test tool (`pushtest`) to exercise the Push and each
     feature independently.
  2. Milestone 1: every hardware feature of the controller (pads, buttons,
     encoders, touch strip, display, LEDs) usable and explorable in the tool.
  3. Only then: design the actual product / business logic, as a separate
     cargo target.
- **The owner tests on hardware; Claude cannot touch the device.** Every
  hardware-facing change needs a concrete "run this, expect that" instruction,
  and protocol facts stay marked unverified until the owner confirms them.

## Layout

- `crates/neopush-core` — `no_std`, no alloc, no unsafe. HAL traits (`hal`),
  MIDI parser (`midi`), Push 1 protocol and driver (`push`). Business logic
  will live here too (or in sibling no_std crates).
- `crates/neopush-hal-linux` — HAL implementation on ALSA via `midir`.
- `tools/pushtest` — hardware exploration / test CLI.
- `docs/PLAN.md` — roadmap and the hardware verification checklist. Keep it
  current: tick items when the owner confirms them.
- `docs/push1-protocol.md` — protocol reference with verification status.
- `docs/push1-workflow.md` — digest of the original Push 1 manual.

## Rules

- `neopush-core` must stay `no_std` and allocation free; `std` only in tests.
- Never flood the Push: LED/display writes go through the shadowing `Push`
  driver so only changes are sent.
- Checks: `cargo test`, `cargo clippy --all-targets` (keep it warning free).

## References

- Manual: https://www.ableton.com/en/manual/using-push-1/
- hardpush (Teensy + USB host, Arduino): https://github.com/Carlborg/hardpush
- Axoloti Push objects by rbrt (C snippets inside `.axo` XML):
  `/home/paso/development/axoloti-contrib/objects/rbrt/push`
- Axoloti firmware source: location not known yet (the path given for it was
  the same as the objects path above) — ask the owner when the Axoloti HAL
  becomes relevant.
