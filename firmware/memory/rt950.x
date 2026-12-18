/* RT-950 Pro (ferrite_core::model): the stock bootloader owns 0x08000000-0x08002FFF and jumps here. The bootloader itself takes an image to the end
 * of the chip's 1024 KB (0x080FFFFF, image offsets below 0xFD000: 1,012 KB; decision 338), but a 960 KB tx-bench image
 * boot-looped on the black radio (Dec 9, 2026, ferrite#523) while 944.7 KB ran. Until a read-back explains it, the
 * app stops below 0x080F0000, stock's marker sector (one word, UV85/BJ90, only stock firmware writes; BACKUP-12):
 * 948 KB, so an image that would not run doesn't link. tools/btf.py (FERRITE_MAX) and tools/flash.py check the same. */
MEMORY
{
  FLASH : ORIGIN = 0x08003000, LENGTH = 948K
  RAM   : ORIGIN = 0x20000000, LENGTH = 96K
}
