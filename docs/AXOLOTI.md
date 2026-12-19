# neopush on the Axoloti Core

Goal: the Axoloti Core board as the standalone host
for the Push 1, running the same `neopush-core` as the Linux app, in pure
Rust without ChibiOS or any C code.

Status legend: **built** = compiles, never run; **verified** = the owner saw
it work on the board.

## The board

Facts read from the original firmware (`/home/paso/development/axoloti/firmware`,
GPL, used as a pin and register reference only; no code is copied).

| Function | Details | Status |
|---|---|---|
| MCU | STM32F427IG (176 pins: port H is in use), Cortex-M4F, 1 MB flash, 192 kB RAM + 64 kB CCM | from linker script and pin table |
| Clock | 8 MHz crystal; PLL M=8 N=336 P=2 Q=7: 168 MHz core, 48 MHz USB | built |
| LEDs | LED1 green PG6, LED2 red PC6 | built |
| Button S2 | PA10, pull-down (shares the pin with OTG_FS ID) | built |
| Button S1 | BOOT0: held at power-up starts the ROM DFU bootloader | from memory, unverified |
| DIN MIDI | USART6, 31250 baud; PG14 TX open drain, PG9 RX pull-up | built |
| USB host (type A) | OTG_HS core with its internal full speed PHY; PB15 D+, PB14 D- | built |
| Host port power | switch on PD7 (low = on), over-current flag on PD5 | built, polarity unverified |
| USB device (micro) | OTG_FS; PA12 D+, PA11 D-; no VBUS sensing | built |
| SDRAM | 8 MB, 16 bit, FMC SDRAM bank 1 at `0xC000_0000`; 12 row / 8 column bits, 4 internal banks, CAS 2 | not used yet |
| SD card | SDIO 4 bit: PC8..PC11 data, PC12 clock, PD2 command, DMA2 stream 3. No card-detect switch in use | built |
| Audio codec | ADAU1961 on SAI1 + I2C | not needed |
| Debug | SWD on PA13 / PA14 (header on the board) | not used |

So yes: it has external RAM (8 MB, far more than the ~260 kB the sequencer's
pattern memory needs) and DIN MIDI in and out on board.

SDRAM pins for later (all alternate function 12): address PF0..PF5,
PF12..PF15, PG0, PG1; bank address PG4, PG5; data PD14, PD15, PD0, PD1,
PE7..PE15, PD8..PD10; byte lanes PE0, PE1; clock PG8; SDNRAS PF11, SDNCAS
PG15, SDNWE PH5, SDNE0 PH3, SDCKE0 PH2.

Not PC0 / PC2 / PC3: the original `board.h` sets those to the memory
function too, but `adc_init` then turns PC0..PC5 into the analog inputs of
the pin header. The first attempt used them and the memory never answered
(every read returned whatever was last on the data bus).

## Strategy

1. **Pure Rust on Embassy, bare metal.** No RTOS: Embassy's async executor is
   a cooperative scheduler and its STM32 HAL covers every peripheral we need
   (UART, both USB cores, FMC, SDIO). No C compiler is involved; flashing
   uses the ROM bootloader through `dfu-util`.
2. **The core does not change.** The firmware is one more platform behind the
   same `hal` traits. The only addition to `neopush-core` on this branch is
   `usbmidi`, the USB MIDI packet codec: on Linux ALSA does that job, a bare
   metal host has to do it itself, and as pure logic it belongs in the core
   where it is tested on the laptop. This is why the branch can move
   independently of `main`.
3. **Async at the edge, synchronous core.** Driver tasks (USB host, UART)
   are async and sit on one end of a byte pipe; the core's non-blocking
   `MidiOut` / `MidiIn` sit on the other (`bridge.rs`). The application task
   has the same shape as the Linux main loop: wake up periodically, feed
   input, `poll(now_us)`, render. Time comes from Embassy's 1 MHz time driver.
4. **Own workspace.** `firmware/axoloti` is excluded from the root workspace,
   has its own target, lock file and pinned toolchain. `cargo test` at the
   root never builds it.
5. **De-risk first.** The one thing that could sink this plan is the USB host
   stack with the Push, so that is stage 2, before any sequencer work.

### The main risk: USB host (retired)

Embassy's host support is new, and this was the go/no-go question. Answer:
**go**. The Push 1 enumerates on the Axoloti's host port, and the unchanged
core Push driver runs over it in both directions (verified by the owner,
Dec 2026: up to 3 kB/s out in 133 transfers, nothing queued or refused).

What it took, for the record:

- The STM32 host glue (`HostDriver::new_fs_host`) exists only on Embassy's
  git main, hence the pinned revision and Rust 1.100.
- Embassy's MIDI host class ends every OUT transfer that is a multiple of
  the packet size with a zero length packet. The Push stops accepting data
  after two of those. `pushusb.rs` keeps transfers at 60 bytes.
- One byte of MIDI can become one USB MIDI packet (end of SysEx, realtime),
  so the transfer buffer is filled packet by packet, not sized by bytes.
- The driver retries NAKed bulk IN in a busy loop, so the executor never
  sleeps while a device is attached. Harmless for now; worth revisiting
  for power and for timing measurements (stage 6).

Still unverified: hot-plug (unplug and replug the Push), behaviour under a
flood of pad pressure data, and powering the Push from the host port when
the board runs from a DC supply.

### Stages

| # | Stage | Binary | Status |
|---|---|---|---|
| 1 | Clock, LEDs, button, log console, DIN MIDI | `board-test` | verified |
| 2 | Push on the USB host port, core Push driver over it | `push-test` | verified: enumeration, display, input and sustained output |
| 3 | SDRAM up, memory test, the sequencer state placed in it | `neopush` | verified |
| 4 | The real app: `neopush-core::app::App`, DIN MIDI as synth port, MIDI clock in/out | `neopush` | runs on the board; clock, hot-plug and drop counter not yet checked one by one |
| 5 | Projects and settings on the SD card (`Storage` trait) | `neopush` | storing and loading verified |
| 6 | Use without a laptop: status on the Push display; hot-plug robustness, timing measurements | `neopush` | display status built; power from the DC jack untested |
| side | Bootloader with swap + rollback, updates over USB without the button | `bootloader` + `update.rs` | install, boot, update and rollback verified |
| later | CV / gate / trigger outputs (the board has two DAC pins and plenty of GPIO) | | open |

Stage 3: the sequencer state (`App`, about 260 kB) lives at the start of the
SDRAM. It is created at run time, not stored in the firmware image, and
creating it needs about 530 kB of stack, so that one call runs on a stack in
the SDRAM as well (`memory.rs`). Every boot tests all 8 MB first; a failure
is reported on the console and the red LED, and the firmware stays up for
updates.

Open: one build (`a4531f8`) crashed in the write loop of the memory test on
its first start and was rolled back; the builds before it, with the same
memory code, did not. Cause unknown. Since then bus errors during the memory
test are counted instead of crashing (`fault.rs`), so the firmware stays up
and prints what the CPU reported, and every crash record carries the CPU's
fault status.

Stage 4: `neopush` is the Linux main loop transplanted: every 500 µs it
feeds Push and DIN input into the core, calls `poll(now_us)` and renders.
The synth side is DIN MIDI (notes and clock out; clock, transport and remote
control in). Differences from Linux, all in the platform:

- Nothing blocks. If the DIN queue is full a message is dropped and counted
  (console, red LED) instead of stalling the sequencer.
- The Push may come and go. The sequencer keeps running without it and
  redraws from scratch when it is attached.
- Storage is the SD card and works in the background, see stage 5.

Stage 5: the SD card (`card.rs`). Pure Rust: Embassy's SDIO driver, the
`sdio` crate for the card protocol and `embedded-fatfs` for FAT16/FAT32, no
heap.

- **On the card:** directory `NEOPUSH` with `PROJ01.NPP` .. `PROJ64.NPP` and
  `SETTINGS.NPS`. The content is the same as the Linux app's
  `project-01.npp` / `settings.nps`, so files can be copied between laptop
  and card (rename them). The card must be FAT formatted; the directory is
  created on first use. Files get a fixed date: the board has no clock.
- **The sequencer never waits for the card.** A background task owns the
  card and moves whole files between it and a 512 kB buffer in the SDRAM;
  the core saves into and loads from that buffer, which takes no time. A
  project chosen for the next bar line is fetched as soon as it is chosen,
  so the switch is on time. If the fetch is not finished at the bar line
  (very late tap, or a save in between) the project switches when it is.
- **Saving** shows "Project saved" when the data is handed over. If the
  card then fails, the display says "SAVE FAILED - SD card error" and the
  project counts as unsaved again.
- **Safe against power loss and pulled cards:** a file is written under a
  temporary name and renamed when complete (an interrupted rename is
  finished at the next start); the file system is mounted anew for every
  operation, nothing stays open or cached. An idle card is checked every
  2 s, so inserting, pulling and swapping cards is noticed.
- **Safe against a bad card:** if the firmware crashes or hangs in the
  middle of a card operation, the next start says so and leaves the card
  alone (one start only), instead of crashing in a loop.
- Console: `card: N MB, M projects` when a card is mounted, one line per
  fetch and store with its duration, `card: gone` when it disappears.

The firmware image grew from 165 kB to 289 kB with this; with the full
generator it is 306 kB (the partition is 384 kB). If space gets tight this is the first place to look.

Stage 6: without a laptop there is no console, so what matters about a
start is also put on the Push display:

- Setup screen (Device): the title shows the board and firmware build,
  e.g. `SETUP   Axoloti 2918464 12:03 UTC`.
- Project screen (Browse): `NO SD CARD - ...` instead of the usage hint for
  as long as there is no usable card.
- One-off notices on the status line, until the next press: "UPDATE FAILED
  - the previous firmware was restored", "Restarted after a crash", "SD
  card removed".
- If the sequencer cannot start at all (memory failure, or the safe mode
  after a crash during memory set-up) the display says `NEOPUSH CANNOT
  START` with the reason, instead of staying dark.
- Red LED: also on when the host port's power switch reports an overload.

Whether the micro USB port should also be a USB MIDI device ("neopush", as
on Linux) is postponed; that port is the console and update channel for now.

## Using it

1. Push 1 into the big USB host socket, the synth or drum machine on DIN
   MIDI out (and a clock source on DIN MIDI in, if neopush is to be a slave).
2. Micro USB to the laptop: power, console and updates.
3. `cd firmware/axoloti && ./flash.sh neopush` loads the sequencer;
   `cat /dev/ttyACM0` shows the boot report, `neopush: SDRAM ok ...`,
   `neopush: running` and a statistics line every 10 s.

The Push then behaves as described in `docs/DESIGN.md`. Projects and the
setup screen's settings are stored on the SD card (below); without a card
everything works except saving and loading.

## Building, installing, updating

```
cd firmware/axoloti
./flash.sh push-test build   # build only -> target/push-test.bin
./flash.sh push-test         # build and load (update or install, see below)
cargo clippy --release        # lint (there is no test harness on the target)
```

First use installs Rust 1.100 with the `thumbv7em-none-eabihf` target through
rustup, automatically, from `rust-toolchain.toml`.

The log console is a USB serial port on the micro USB cable:
`cat /dev/ttyACM0` (messages are buffered until the port is opened).

### Updates without the button

Flash layout (`firmware/axoloti-boot/memory.x`):

| Partition | Address | Size | Content |
|---|---|---|---|
| bootloader | `0x0800_0000` | 64 K | `firmware/axoloti-boot`, about 8 K used |
| state | `0x0801_0000` | 64 K | what the bootloader has to do, and swap progress |
| ACTIVE | `0x0802_0000` | 384 K | the firmware that runs |
| DFU | `0x0808_0000` | 512 K | the staged update; after a swap, the previous firmware |

How an update goes:

1. `./flash.sh <binary>` sends the image with `dfu-util` to the **running**
   firmware (USB DFU interface next to the console, `firmware/axoloti/src/update.rs`).
2. The firmware writes it to the DFU partition, marks it pending and resets.
3. The bootloader swaps DFU and ACTIVE (green LED on, 10 to 20 s) and starts
   the new firmware, which is now on probation.
4. After 5 s of uptime with the USB task alive the firmware marks itself
   good. A reset before that, for any reason (crash, panic, the 8 s watchdog
   after a hang, pulling the plug), makes the bootloader swap the previous
   firmware back.

This is the RAUC idea (two slots, mark-good, automatic fallback) with one
difference: the slots are swapped instead of booted alternately. A
microcontroller executes in place from a fixed address, so "boot slot B"
would need every image linked twice; swapping gives the same guarantees with
one image. The swap is resumable after power loss. Built on `embassy-boot`
and `embassy-usb-dfu`; images are not signed.

"Good" deliberately means "can still take the next update". A firmware that
is confirmed and then turns out to be musically wrong can simply be replaced.

What the console says at every start (`update.rs`, `crumb.rs`):

```
== neopush (built 0050d0f 15:27 UTC) ==
boot: reset by software; this firmware is NEW and on probation (rolled back if it resets before confirming)
previous run: ended by an update
update: new firmware confirmed as good
```

- The second line is one of: confirmed good / new and on probation / the
  last update failed and was rolled back.
- `previous run` reports how the run before this reset ended, even if that
  was a different firmware that has been rolled back since: the stage it was
  in, panic or hard fault, and the address of the failing instruction. This
  is the replacement for a debugger. It survives resets, not power-off.
- A firmware that crashed while setting up its memory starts in **safe mode**
  the next time (console and updates only) instead of crashing in a loop.
- The watchdog starts first thing in `main`, so a crash before any task has
  run still ends in a reset, and for an unconfirmed firmware in a rollback.

There are no "slots A and B" to report: the bootloader swaps, so the running
firmware is always in the same place. The three states above are the
equivalent information.

What the LEDs say:

| LEDs | Meaning |
|---|---|
| green on, steady, for seconds | bootloader is swapping firmware |
| red blinks N times, pause, repeats | bootloader failed at stage N (1 start-up, 2 flash driver, 3 partition table, 4 swap/state, 5 starting the firmware) |
| red and green alternate quickly | bootloader crashed (hard fault) |
| red on, green as the firmware left it | firmware panicked; the watchdog resets it within 8 s |
| both on, steady | firmware crashed (hard fault); the watchdog resets it within 8 s |

The safety net below all of this is the chip's ROM bootloader, which cannot
be erased: unplug, hold **S1**, plug in the micro USB cable, release
(`lsusb` shows `0483:df11`), then `./flash.sh <binary>` installs bootloader
and firmware from scratch. This is also the one-time first installation, and
it **replaces the Axoloti firmware**; the Axoloti patcher can restore the
original in the same mode.

The firmware currently uses the Axoloti's own USB ID (`16c0:0442`) so that
the udev rule Axoloti users already have gives `dfu-util` access without
root. Development choice; the Axoloti patcher will not recognise the board
while neopush is on it.

## Hardware checklist

Stage 1, `./flash.sh board-test` (owner: "bringup works", not itemised):

- [x] Board enters DFU mode with S1 held (`0483:df11`).
- [x] Flashing succeeds and the firmware starts by itself.
- [x] Green LED blinks exactly once per second (clock tree is right; a wrong
      crystal setting shows as a wrong tempo or no start at all).
- [x] Red LED is on while S2 is held.
- [x] `/dev/ttyACM*` appears and prints `neopush board-test, second N`.
- [x] A synth on DIN MIDI out plays middle C, half a second on, half off.
- [x] Notes played into DIN MIDI in show up in the console.

Stage 2, `./flash.sh push-test` (Push in the big USB socket, console open):

- [x] Push powers up from the host port (if not: PD7 polarity is wrong, or
      the port cannot supply enough current; use the Push's power supply).
- [x] Console prints `enumerated 09e8:0015 ... (Push 1)` and the port counts.
- [x] Console prints one `push usb/s:` line per second; `refused` stays 0.
- [x] Push display shows `neopush on Axoloti` (so enumeration, bulk OUT and SysEx work).
- [ ] Green LED on.
- [ ] Pads light green while held and play on DIN MIDI out.
- [ ] Buttons light while held; encoders count on display line 4.
- [ ] Unplug and replug the Push: it comes back by itself.
- [ ] No stuck or lost LED updates when mashing many pads (USB throughput).

Stages 3 and 4, `./flash.sh neopush` (Push on the host port, a synth on DIN
MIDI out, console open):

- [x] Console prints `neopush: SDRAM ok, sequencer state is N bytes` and
      `neopush: running`.
- [ ] The Push shows the same screen as with the Linux app; green LED on.
- [ ] Entering steps and pressing Play plays the synth on DIN MIDI out.
- [ ] Tempo feels right and steady (compare against the Linux app or a
      metronome: the board's clock, not the laptop's, now sets it).
- [ ] MIDI clock out drives a slaved device; as a slave, neopush follows
      clock and start/stop on DIN MIDI in.
- [ ] Unplug the Push while playing: the synth keeps playing. Replug: the
      display and pads come back complete.
- [ ] The line printed every 10 s shows `din dropped 0`.

Stage 5, `./flash.sh neopush` with a FAT formatted SD card in the slot:

- [x] Console prints `card: N MB, 0 projects` shortly after `neopush: running`.
- [x] Browse, Shift + tap a pad: "Project saved", console prints
      `card: stored slot 0 (N bytes) in T ms`, the pad turns green.
- [x] Power-cycle: the console shows `1 projects`, the pad is blue, a tap
      loads the project back.
- [ ] Change something on the setup screen (Device), leave it, power-cycle:
      the setting is still there.
- [ ] While playing, tap another saved project: console prints
      `card: fetched slot ...` right away, the switch happens on the bar
      line without a hiccup.
- [ ] Saving while playing causes no audible stutter and `din dropped 0`.
- [ ] Pull the card: `card: gone` within 2 s, saving now says SAVE FAILED.
      Put it back: `card: N MB, M projects` and the pads show the projects.
- [ ] In the laptop the card shows `NEOPUSH/PROJ01.NPP`; copied to
      `~/.local/share/neopush/projects/project-01.npp` the Linux app loads it.

Power-up (board and Push powered together):

- [ ] After a power cycle every button that should be lit is lit within a
      second or two without touching it (Shift, Session, ... dim). They
      were dark until pressed; the whole state is now repeated in the
      background, see `Push::refresh`.

Without the laptop (board on the DC jack, micro USB unplugged):

- [ ] The board starts and the Push comes up on its own; the sequencer
      plays on DIN MIDI out.
- [ ] The Push gets enough power from the host port (it does not reset or
      flicker with all pads lit; red LED stays off). If not: use the Push's
      own power supply.
- [ ] Device: the title shows `Axoloti <build>`.
- [ ] Browse without a card: `NO SD CARD ...`; with the card back in, the
      usage hint returns and the pads show the projects.
- [ ] `./flash.sh push-test` still behaves as before (it now shares the
      sequencer's USB host code), then `./flash.sh neopush` again.

Updates (after one `./flash.sh push-test` in ROM mode):

- [x] Install in ROM mode works; firmware starts through the bootloader;
      console prints `update: running confirmed firmware` (or `new firmware
      confirmed as good` right after a swap).
- [x] Update without touching the board: download, swap, new firmware starts
      and prints `update: new firmware confirmed as good` (seen with `neopush`).
- [ ] `./flash.sh push-test` the same way brings the spike back.
- [x] Rollback happened for real: a `neopush` build that crashed at start
      was replaced by the previous firmware after a power cycle.
- [ ] Fallback: update, then pull the USB cable while both LEDs are on or
      within 5 s after they go off; after replugging, the *previous* firmware
      runs (possibly after another swap).

When something fails, the console output is what to send back.
