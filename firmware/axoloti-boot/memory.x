/* Flash layout of neopush on the Axoloti Core (STM32F427ZG, 1 MB).
   Keep in sync with ../axoloti/memory.x.

   Sectors: 0..3 are 16 K, 4 is 64 K, 5..11 are 128 K. Partitions must start
   and end on sector boundaries; ACTIVE and DFU use only 128 K sectors, which
   is the page size the bootloader swaps with, and DFU is one page larger. */
MEMORY
{
  FLASH            : ORIGIN = 0x08000000, LENGTH = 64K   /* sectors 0..3: this bootloader */
  BOOTLOADER_STATE : ORIGIN = 0x08010000, LENGTH = 64K   /* sector 4 */
  ACTIVE           : ORIGIN = 0x08020000, LENGTH = 384K  /* sectors 5..7: running firmware */
  DFU              : ORIGIN = 0x08080000, LENGTH = 512K  /* sectors 8..11: staged update / previous firmware */
  RAM        (rwx) : ORIGIN = 0x20000000, LENGTH = 192K
}

__bootloader_state_start = ORIGIN(BOOTLOADER_STATE) - ORIGIN(FLASH);
__bootloader_state_end = ORIGIN(BOOTLOADER_STATE) + LENGTH(BOOTLOADER_STATE) - ORIGIN(FLASH);

__bootloader_active_start = ORIGIN(ACTIVE) - ORIGIN(FLASH);
__bootloader_active_end = ORIGIN(ACTIVE) + LENGTH(ACTIVE) - ORIGIN(FLASH);

__bootloader_dfu_start = ORIGIN(DFU) - ORIGIN(FLASH);
__bootloader_dfu_end = ORIGIN(DFU) + LENGTH(DFU) - ORIGIN(FLASH);
