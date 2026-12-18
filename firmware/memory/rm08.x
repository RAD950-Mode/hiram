/* RM-08 (ferrite_core::model): the stock bootloader owns 0x08000000-0x08003FFF (16 KB, with its USB stack; never
 * written) and starts the app at 0x08004000. The flash ends at 0x080F0000 (960 KB: the size register, the
 * bootloader's own limit of 0xEC000 bytes from the app base, and a read past it faults; bench, Dec 7, 2026), so the
 * app has 944 KB. Stock's menu icons sit at 0x08080000-0x080A7FBF (not in Radtel's .binX; going back to stock
 * puts them back: tools/rm08.py stock-image). */
MEMORY
{
  FLASH : ORIGIN = 0x08004000, LENGTH = 944K
  RAM   : ORIGIN = 0x20000000, LENGTH = 96K
}
