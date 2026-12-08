MEMORY {
    /* Reserve the 16 KiB signed Hazard3 journal and two 24 KiB board areas. */
    FLASH : ORIGIN = 0x10000000, LENGTH = 0x3F0000
    RAM : ORIGIN = 0x20000000, LENGTH = 520K
}

SECTIONS {
    .start_block : ALIGN(4) {
        KEEP(*(.start_block))
    } > FLASH
} INSERT AFTER .vector_table;

_stext = ALIGN(ADDR(.start_block) + SIZEOF(.start_block), 32);
ASSERT(ADDR(.start_block) + SIZEOF(.start_block) <= ORIGIN(FLASH) + 4096,
       "RP2350 boot metadata must fit in the first 4 KiB");
