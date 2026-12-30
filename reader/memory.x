/* The radio's MEMORY (where the stock bootloader starts the app, how far it may run): memory/<radio>.x, which
 * build.rs copies in as radio.x (ferrite_core::model). Everything below is the same on every radio. */
INCLUDE radio.x

/* Code starts after the model tags at image offsets 0x3E0 (the stock updater reads it) and 0x7E0 (the bootloader
 * compares it at every power-on: "Firmware Error!" when it differs). */
_stext = ORIGIN(FLASH) + 0x800;

SECTIONS
{
  .model_tag ORIGIN(FLASH) + 0x3E0 :
  {
    KEEP(*(.model_tag));
  } > FLASH
  /* The version marker (ferrite_core::VERSION_MARK, ferrite#518), in the padding before the bootloader's tag. Not
   * right after the first tag: the updater sends the 32 bytes from 0x3E0 as the model. */
  .version_mark ORIGIN(FLASH) + 0x7C0 :
  {
    KEEP(*(.version_mark));
  } > FLASH
  .model_tag_boot ORIGIN(FLASH) + 0x7E0 :
  {
    KEEP(*(.model_tag_boot));
  } > FLASH
} INSERT AFTER .vector_table;

/* The fonts (ferrite-ui's `.slow_rodata` statics) right after the other constants: the image stays one contiguous
 * binary for the bootloader. */
SECTIONS
{
  .slow_rodata : ALIGN(4)
  {
    *(.slow_rodata .slow_rodata.*);
    . = ALIGN(4);
    __eslow_rodata = .;
  } > FLASH
} INSERT AFTER .rodata;

/* Small enough to run whole from the zero-wait flash (0x08000000 + 256 KB): no fast/slow split needed. */
ASSERT(__eslow_rodata <= 0x08040000, "the reader runs past the 256 KB zero-wait flash");
