/* Flash layout of neopush on the Axoloti Core (STM32F427ZG, 1 MB).
   Keep in sync with ../axoloti-boot/memory.x, which explains it.
   The firmware is linked to run from the ACTIVE partition. */
MEMORY
{
  BOOTLOADER       : ORIGIN = 0x08000000, LENGTH = 64K
  BOOTLOADER_STATE : ORIGIN = 0x08010000, LENGTH = 64K
  FLASH            : ORIGIN = 0x08020000, LENGTH = 384K
  DFU              : ORIGIN = 0x08080000, LENGTH = 512K
  RAM        (rwx) : ORIGIN = 0x20000000, LENGTH = 192K
}

__bootloader_state_start = ORIGIN(BOOTLOADER_STATE) - ORIGIN(BOOTLOADER);
__bootloader_state_end = ORIGIN(BOOTLOADER_STATE) + LENGTH(BOOTLOADER_STATE) - ORIGIN(BOOTLOADER);

__bootloader_dfu_start = ORIGIN(DFU) - ORIGIN(BOOTLOADER);
__bootloader_dfu_end = ORIGIN(DFU) + LENGTH(DFU) - ORIGIN(BOOTLOADER);
