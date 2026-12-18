#!/bin/sh
# Builds one firmware binary and writes it to the Axoloti Core through the
# STM32 ROM bootloader (USB DFU). No debug probe, no C toolchain.
#
#   ./flash.sh bringup        build + flash
#   ./flash.sh bringup build  build only, leaves target/<bin>.bin
#
# Put the board in DFU mode first: hold button S1 while plugging in the micro
# USB cable (it then enumerates as 0483:df11, "STM32 BOOTLOADER").
# THIS REPLACES THE AXOLOTI FIRMWARE. The Axoloti patcher can put the original
# back the same way (Board > Firmware > Flash (Rescue)).
set -eu
cd "$(dirname "$0")"
bin="${1:?usage: flash.sh <binary> [build]}"
cargo build --release --bin "$bin"
objcopy="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-objcopy"
elf="target/thumbv7em-none-eabihf/release/$bin"
"$objcopy" -O binary "$elf" "target/$bin.bin"
echo "target/$bin.bin: $(wc -c < "target/$bin.bin") bytes"
[ "${2:-}" = build ] && exit 0
dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D "target/$bin.bin"
