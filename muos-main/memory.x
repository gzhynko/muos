MEMORY {
  /*
    * The RP2350 has either external or internal flash.
    *
    * 2 MiB is a safe default here, although a Pico 2 has 4 MiB.
    */
  FLASH : ORIGIN = 0x10000000, LENGTH = 2048K
  /*
    * RAM consists of 8 banks, SRAM0-SRAM7, with a striped mapping.
    * This is usually good for performance, as it distributes load on
    * those banks evenly.
    */
  RAM : ORIGIN = 0x20000000, LENGTH = 512K
  /*
    * RAM banks 8 and 9 use a direct mapping. They can be used to have
    * memory areas dedicated for some specific job, improving predictability
    * of access times.
    * Example: Separate stacks for core0 and core1.
    */
  SRAM8 : ORIGIN = 0x20080000, LENGTH = 4K
  SRAM9 : ORIGIN = 0x20081000, LENGTH = 4K
}

_muos_flash_base = ORIGIN(FLASH);
_muos_flash_size = LENGTH(FLASH);
_muos_flash_end = ORIGIN(FLASH) + LENGTH(FLASH);

_muos_sram_base = ORIGIN(RAM);
_muos_sram_size = LENGTH(RAM);
_muos_sram_end = ORIGIN(RAM) + LENGTH(RAM);

_stack_start = ORIGIN(SRAM9) + LENGTH(SRAM9);
_stack_end = ORIGIN(SRAM9);
ASSERT(_stack_start >= _stack_end, "Error: _stack_start is less than _stack_end");

SECTIONS {
  /* ### Boot ROM info
    *
    * Goes after .vector_table, to keep it in the first 4K of flash
    * where the Boot ROM (and picotool) can find it
    */
  .start_block : ALIGN(4)
  {
    __start_block_addr = .;
    KEEP(*(.start_block));
    KEEP(*(.boot_info));
  } > FLASH
} INSERT AFTER .vector_table;

/* move .text to start /after/ the boot info */
_stext = ADDR(.start_block) + SIZEOF(.start_block);

SECTIONS {
  .app_data :
  {
    . = ALIGN(32);
    _muos_sapp_data = .;
    *(.app_data .app_data.*);
    . = ALIGN(32); /* 32-byte align the end (VMA) of this section */
    _muos_eapp_data = .;
  } > RAM AT>FLASH
} INSERT AFTER .data;

SECTIONS {
  /* ### Picotool 'Binary Info' Entries
    *
    * Picotool looks through this block (as we have pointers to it in our
    * header) to find interesting information.
    */
  .bi_entries : ALIGN(4)
  {
    /* We put this in the header */
    __bi_entries_start = .;
    /* Here are the entries */
    KEEP(*(.bi_entries));
    /* Keep this block a nice round size */
    . = ALIGN(4);
    /* We put this in the header */
    __bi_entries_end = .;
  } > FLASH
} INSERT AFTER .text;

SECTIONS {
  /* ### Boot ROM extra info
    *
    * Goes after everything in our program, so it can contain a signature.
    */
  .end_block : ALIGN(4)
  {
    __end_block_addr = .;
    KEEP(*(.end_block));
  } > FLASH
} INSERT AFTER .uninit;

SECTIONS {
  .stacks (NOLOAD) : ALIGN(32)
  {
    _muos_sstacks = .;
    KEEP(*(.stacks .stacks.*));
    . = ALIGN(32);
    _muos_estacks = .;
    _muos_free_start = .;
  } > RAM
} INSERT AFTER .uninit;

/* check that stacks + preceding RAM sections didn't overflow the 512K RAM bank */
ASSERT(_muos_free_start <= ORIGIN(RAM) + LENGTH(RAM), "Error: RAM overflowed by .stacks section");

PROVIDE(start_to_end = __end_block_addr - __start_block_addr);
PROVIDE(end_to_start = __start_block_addr - __end_block_addr);
