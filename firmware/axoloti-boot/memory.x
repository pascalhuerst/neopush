/* Flash layout of neopush on the Axoloti Core (STM32F427IG, 1 MB).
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
  /* The first 256 bytes of RAM are left alone by bootloader and firmware
     alike: the crash record lives there (../axoloti/src/crumb.rs). */
  RAM        (rwx) : ORIGIN = 0x20000100, LENGTH = 192K - 256
}
