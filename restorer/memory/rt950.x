/* The restorer image (Back to stock without Ferrite): the firmware's map (firmware/memory.x), so it loads through the stock
 * bootloader as Ferrite does. The bootloader owns 0x08000000-0x08002FFF and jumps here; it stays below
 * 0x080F0000 (stock's marker sector), which the stock image padding erases on the way back. */
MEMORY
{
  FLASH : ORIGIN = 0x08003000, LENGTH = 948K
  RAM   : ORIGIN = 0x20000000, LENGTH = 96K
}
