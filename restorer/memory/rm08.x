/* RM-08 (ferrite_core::model): the stock bootloader owns 0x08000000-0x08003FFF and starts the app at 0x08004000.
 * Stops below 0x080F0000 as the RT-950's does, until the RM-08's top sectors are known. */
MEMORY
{
  FLASH : ORIGIN = 0x08004000, LENGTH = 944K
  RAM   : ORIGIN = 0x20000000, LENGTH = 96K
}
