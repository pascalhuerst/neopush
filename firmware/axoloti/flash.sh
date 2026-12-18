#!/bin/sh
# Builds a firmware binary and gets it onto the Axoloti Core. Pure Rust
# toolchain plus dfu-util; no debug probe, no C compiler.
#
#   ./flash.sh <binary>          build and load, picking the way that fits
#   ./flash.sh <binary> build    build only -> target/<binary>.bin
#   ./flash.sh <binary> install  force the first-time installation
#
# Two ways of loading, chosen by what is on USB:
#
# update   The board runs neopush firmware (16c0:0442 with a DFU interface).
#          The image is sent to the running firmware, which stores it and
#          resets; the bootloader swaps it in (green LED on for some seconds).
#          No button. If the new firmware does not stay up for 5 seconds the
#          bootloader brings the previous one back at the next reset.
#
# install  The board is in the chip's ROM bootloader (0483:df11): unplug,
#          hold S1, plug the micro USB cable in. Writes the neopush
#          bootloader, clears the update state and writes the firmware.
#          Needed once, and as the way out if nothing else works.
#          THIS REPLACES THE AXOLOTI FIRMWARE; the Axoloti patcher can put
#          the original back the same way.
set -eu
cd "$(dirname "$0")"
bin="${1:?usage: flash.sh <binary> [build|install]}"
mode="${2:-auto}"

APP_ID=16c0:0442
ROM_ID=0483:df11
BOOT_ADDR=0x08000000
STATE_ADDR=0x08010000 STATE_SIZE=65536
APP_ADDR=0x08020000 APP_MAX=393216

objcopy="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-objcopy"

cargo build --release --bin "$bin"
"$objcopy" -O binary "target/thumbv7em-none-eabihf/release/$bin" "target/$bin.bin"
size=$(wc -c < "target/$bin.bin")
echo "target/$bin.bin: $size bytes (partition: $APP_MAX)"
[ "$size" -le "$APP_MAX" ] || { echo "firmware does not fit its partition" >&2; exit 1; }
[ "$mode" = build ] && exit 0

devices="$(dfu-util -l 2>/dev/null || true)"
if [ "$mode" = auto ]; then
    case "$devices" in
        *"[$APP_ID]"*) mode=update ;;
        *"[$ROM_ID]"*) mode=install ;;
        *)
            echo "No board found that can take firmware." >&2
            echo "First time, or stuck: unplug, hold S1, plug in micro USB, run this again." >&2
            exit 1 ;;
    esac
fi

case "$mode" in
update)
    echo "== update through the running firmware"
    # The board resets as soon as it has the image, so dfu-util may report
    # an error for the final status request. The download itself must succeed.
    dfu-util -d "$APP_ID" -D "target/$bin.bin" || echo "(an error after 'Download done' is expected: the board has reset)"
    echo "The bootloader now swaps the firmware in: green LED on, about 10 to 20 seconds."
    ;;
install)
    echo "== first-time installation through the ROM bootloader"
    (cd ../axoloti-boot && cargo build --release)
    "$objcopy" -O binary ../axoloti-boot/target/thumbv7em-none-eabihf/release/bootloader target/bootloader.bin
    head -c "$STATE_SIZE" /dev/zero | tr '\000' '\377' > target/blank-state.bin
    dfu-util -d "$ROM_ID" -a 0 -s "$APP_ADDR" -D "target/$bin.bin"
    dfu-util -d "$ROM_ID" -a 0 -s "$STATE_ADDR" -D target/blank-state.bin
    # Last, and with "leave": start the bootloader, which starts the firmware.
    dfu-util -d "$ROM_ID" -a 0 -s "$BOOT_ADDR:leave" -D target/bootloader.bin
    ;;
*)
    echo "unknown mode: $mode" >&2; exit 1 ;;
esac
