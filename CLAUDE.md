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
- `apps/neopush` — the sequencer on Linux: main loop only, all behaviour is
  in `neopush-core::app`. Creates virtual MIDI ports `neopush out` / `neopush in`.
- `tools/pushtest` — hardware exploration / test CLI.
- `firmware/axoloti` — firmware for the Axoloti Core (STM32F427), Embassy,
  its own workspace and pinned toolchain; build with `./flash.sh <bin> build`.
  `./flash.sh <bin>` without `build` writes to the owner's board: only on request.
- `firmware/axoloti-boot` — its bootloader (swap + rollback, `embassy-boot`).
  Firmware binaries: `neopush` (the sequencer), `board-test`, `push-test`.
  Strategy, pin map and bring-up checklist: `docs/AXOLOTI.md`.
- `docs/DESIGN.md` — owner's direction, architecture rules, UI concept.
- `docs/PLAN.md` — roadmap and the hardware verification checklist. Keep it
  current: tick items when the owner confirms them.
- `docs/testsheet/` — printable sheet (`testsheet.tex` → PDF) of the open
  hardware checks; keep in step with `docs/PLAN.md`.
- `docs/push1-protocol.md` — protocol reference with verification status.
- `docs/push1-workflow.md` — digest of the original Push 1 manual.

## Rules

- `neopush-core` must stay `no_std` and allocation free; `std` only in tests.
- The Push is used on its **User port** (ALSA port index 1); that is the
  default in both binaries.
- The core never reads time or does I/O itself; see the architecture rules
  in `docs/DESIGN.md`.
- Running `pushtest` or `neopush` takes over the owner's Push if it is
  plugged in. Only start them deliberately, and stop them with SIGINT so the
  device is cleared.
- Never flood the Push: LED/display writes go through the shadowing `Push`
  driver so only changes are sent. The driver's slow background
  `refresh` (a few items per call) is the one deliberate exception: it
  repairs what the Push missed.
- Checks: `cargo test`, `cargo clippy --all-targets` (keep it warning free).

## References

- Manual: https://www.ableton.com/en/manual/using-push-1/
- hardpush (Teensy + USB host, Arduino): https://github.com/Carlborg/hardpush
- Axoloti Push objects by rbrt (C snippets inside `.axo` XML):
  `/home/paso/development/axoloti-contrib/objects/rbrt/push`
- Axoloti firmware (ChibiOS, STM32F427; pin/peripheral reference only):
  `/home/paso/development/axoloti/firmware`
- Embedded Rust Book (practices to follow): https://docs.rust-embedded.org/book/
- Neuzeit Drop manual (live set master controller neopush must partner with;
  16 MB PDF, too big for web fetch: download and run `pdftotext`):
  https://www.neuzeit-instruments.com/mediafiles/Manuals/Drop/Drop_Manual_v2_03_EN.pdf
- Torso T-1 (reference for generative sequencing): https://docs.torsoelectronics.com/t1/introduction/
