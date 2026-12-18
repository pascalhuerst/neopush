/* Flash layout of neopush on the Axoloti Core (STM32F427IG, 1 MB).
   Keep in sync with ../axoloti-boot/memory.x, which explains it.
   The firmware is linked to run from the ACTIVE partition. */
MEMORY
{
  BOOTLOADER       : ORIGIN = 0x08000000, LENGTH = 64K
  BOOTLOADER_STATE : ORIGIN = 0x08010000, LENGTH = 64K
  FLASH            : ORIGIN = 0x08020000, LENGTH = 384K
  DFU              : ORIGIN = 0x08080000, LENGTH = 512K
  /* The first 256 bytes of RAM are left alone by bootloader and firmware
     alike: the crash record lives there (../axoloti/src/crumb.rs). */
  RAM        (rwx) : ORIGIN = 0x20000100, LENGTH = 192K - 256
}
