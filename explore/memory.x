/* rm08-explore: the RM-08's MEMORY (reader/memory/rm08.x, app at 0x08004000 after the 16 KB bootloader), which
 * build.rs copies in as radio.x. The rest is the reader's map. */
INCLUDE radio.x

/* Code starts after the model tags at image offsets 0x3E0 (the stock updater reads it) and 0x7E0 (the bootloader
 * compares it at every power-on). */
_stext = ORIGIN(FLASH) + 0x800;

SECTIONS
{
  .model_tag ORIGIN(FLASH) + 0x3E0 :
  {
    KEEP(*(.model_tag));
  } > FLASH
  .model_tag_boot ORIGIN(FLASH) + 0x7E0 :
  {
    KEEP(*(.model_tag_boot));
  } > FLASH
} INSERT AFTER .vector_table;

/* The fonts (ferrite-ui's `.slow_rodata` statics) right after the other constants: one contiguous binary. */
SECTIONS
{
  .slow_rodata : ALIGN(4)
  {
    *(.slow_rodata .slow_rodata.*);
    . = ALIGN(4);
    __eslow_rodata = .;
  } > FLASH
} INSERT AFTER .rodata;

/* Small enough to run whole from the zero-wait flash (0x08000000 + 256 KB). */
ASSERT(__eslow_rodata <= 0x08040000, "rm08-explore runs past the 256 KB zero-wait flash");
