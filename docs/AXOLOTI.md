# neopush on the Axoloti Core

Branch `axoloti-host`. Goal: the Axoloti Core board as the standalone host
for the Push 1, running the same `neopush-core` as the Linux app, in pure
Rust without ChibiOS or any C code.

Status legend: **built** = compiles, never run; **verified** = the owner saw
it work on the board.

## The board

Facts read from the original firmware (`/home/paso/development/axoloti/firmware`,
GPL, used as a pin and register reference only; no code is copied).

| Function | Details | Status |
|---|---|---|
| MCU | STM32F427ZG, Cortex-M4F, 1 MB flash, 192 kB RAM + 64 kB CCM | from linker script |
| Clock | 8 MHz crystal; PLL M=8 N=336 P=2 Q=7: 168 MHz core, 48 MHz USB | built |
| LEDs | LED1 green PG6, LED2 red PC6 | built |
| Button S2 | PA10, pull-down (shares the pin with OTG_FS ID) | built |
| Button S1 | BOOT0: held at power-up starts the ROM DFU bootloader | from memory, unverified |
| DIN MIDI | USART6, 31250 baud; PG14 TX open drain, PG9 RX pull-up | built |
| USB host (type A) | OTG_HS core with its internal full speed PHY; PB15 D+, PB14 D- | built |
| Host port power | switch on PD7 (low = on), over-current flag on PD5 | built, polarity unverified |
| USB device (micro) | OTG_FS; PA12 D+, PA11 D-; no VBUS sensing | built |
| SDRAM | 8 MB, 16 bit, FMC SDRAM bank 1 at `0xC000_0000`; 12 row / 8 column bits, 4 internal banks, CAS 2 | not used yet |
| SD card | SDIO 4 bit: PC8..PC11 data, PC12 clock, PD2 command | not used yet |
| Audio codec | ADAU1961 on SAI1 + I2C | not needed |
| Debug | SWD on PA13 / PA14 (header on the board) | not used |

So yes: it has external RAM (8 MB, far more than the ~260 kB the sequencer's
pattern memory needs) and DIN MIDI in and out on board.

SDRAM pins for later (all alternate function 12): address PF0..PF5,
PF12..PF15, PG0, PG1; bank address PG4, PG5; data PD14, PD15, PD0, PD1,
PE7..PE15, PD8..PD10; byte lanes PE0, PE1; clock PG8; SDNRAS PF11, SDNCAS
PG15, SDNWE PC0, SDNE0 PC2, SDCKE0 PC3.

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

### The main risk: USB host

Embassy's host support is new. What was checked in the source:

- `embassy-usb` has a host stack and a MIDI 1.0 host class (`MidiHost`).
- `embassy-usb-synopsys-otg` has the host driver for the OTG core in the F4.
- The STM32 glue (`HostDriver::new_fs_host`) exists **only on Embassy's git
  main**, not in a crates.io release. Hence the pinned git revision, and
  Rust 1.100 (pinned in `firmware/axoloti/rust-toolchain.toml`).
- Embassy's own example is a CDC device on OTG_FS of an F429. OTG_HS with the
  internal PHY (our port) has explicit handling in the driver, but nobody is
  known to have run MIDI on it. **Unverified until the Push lights up.**

Fallbacks if it does not work, in order: debug the driver with the log
console (it is ~1900 lines of Rust); use the micro USB port in host mode
with an OTG adapter and external power; write a minimal host for the one
device class we need.

### Stages

| # | Stage | Binary | Status |
|---|---|---|---|
| 1 | Clock, LEDs, button, log console, DIN MIDI | `bringup` | verified |
| 2 | Push on the USB host port, core Push driver over it | `push_spike` | display verified; output queue overflows under investigation |
| 3 | SDRAM up, memory test, the sequencer state placed in it | | open |
| 4 | The real app: `neopush-core::app::App`, DIN MIDI as synth port, MIDI clock in/out | | open |
| 5 | Projects and settings on the SD card (`Storage` trait) | | open |
| 6 | Power-up without a laptop, hot-plug robustness, timing measurements | | open |
| later | CV / gate / trigger outputs (the board has two DAC pins and plenty of GPIO) | | open |

Stage 3 note: `App` is about 260 kB and does not fit in internal RAM, but
`App::new()` is a `const fn`, so it can be a `static` that the linker places
in an SDRAM section. The firmware must bring up the FMC before touching it.
Timing critical state stays as it is; SDRAM at 84 MHz is fast enough for a
sequencer (the original firmware ran audio delay lines from it).

Stage 4 note: with the laptop out of the picture the synth side is DIN MIDI.
Whether the micro USB port should also appear as a USB MIDI device (so a
computer sees "neopush" like on Linux) is an open product question.

## Building and flashing

```
cd firmware/axoloti
./flash.sh bringup build     # build only -> target/bringup.bin
./flash.sh bringup           # build and flash
cargo clippy --release       # lint (there is no test harness on the target)
```

First use installs Rust 1.100 with the `thumbv7em-none-eabihf` target through
rustup, automatically, from `rust-toolchain.toml`.

Flashing **replaces the Axoloti firmware** on the board. Patches stored in
the upper half of the flash are not erased by a 70..130 kB image, but treat
them as lost. To go back, flash the original firmware from the Axoloti
patcher in the same DFU mode.

1. Unplug the board. Hold **S1**, plug the micro USB cable into the laptop,
   release. `lsusb` must now show `0483:df11` instead of `16c0:0442`.
2. `./flash.sh <binary>`. dfu-util writes the image and starts it.
3. If dfu-util lacks permission: the Axoloti udev rule
   (`platform_linux/49-axoloti.rules` in the Axoloti repository) covers
   `0483:df11`.

The log console is a USB serial port on the same micro USB cable:
`cat /dev/ttyACM0` (messages are buffered until the port is opened).

## Hardware checklist

Stage 1, `./flash.sh bringup` (owner: "bringup works", not itemised):

- [x] Board enters DFU mode with S1 held (`0483:df11`).
- [x] Flashing succeeds and the firmware starts by itself.
- [x] Green LED blinks exactly once per second (clock tree is right; a wrong
      crystal setting shows as a wrong tempo or no start at all).
- [x] Red LED is on while S2 is held.
- [x] `/dev/ttyACM*` appears and prints `neopush bring-up, second N`.
- [x] A synth on DIN MIDI out plays middle C, half a second on, half off.
- [x] Notes played into DIN MIDI in show up in the console.

Stage 2, `./flash.sh push_spike` (Push in the big USB socket, console open):

- [ ] Push powers up from the host port (if not: PD7 polarity is wrong, or
      the port cannot supply enough current; use the Push's power supply).
- [ ] Console prints `enumerated 09e8:0015 ... (Push 1)` and the port counts.
- [ ] Console prints one `push usb/s:` line per second; `refused` stays 0.
- [x] Push display shows `neopush on Axoloti` (so enumeration, bulk OUT and SysEx work).
- [ ] Green LED on.
- [ ] Pads light green while held and play on DIN MIDI out.
- [ ] Buttons light while held; encoders count on display line 4.
- [ ] Unplug and replug the Push: it comes back by itself.
- [ ] No stuck or lost LED updates when mashing many pads (USB throughput).

When something fails, the console output is what to send back.
