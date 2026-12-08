MEMORY {
    /* Reserve the 16 KiB signed journal and the two 24 KiB development areas. */
    FLASH : ORIGIN = 0x10000000, LENGTH = 0x3F0000
    RAM : ORIGIN = 0x20000000, LENGTH = 520K
}
REGION_ALIAS("REGION_TEXT", FLASH);
REGION_ALIAS("REGION_RODATA", FLASH);
REGION_ALIAS("REGION_DATA", RAM);
REGION_ALIAS("REGION_BSS", RAM);
REGION_ALIAS("REGION_HEAP", RAM);
REGION_ALIAS("REGION_STACK", RAM);

SECTIONS {
    .start_block ORIGIN(FLASH) : {
        LONG(0xffffded3)
        LONG(0x11010142) /* RP2350 RISC-V executable, unspecified Arm security state. */
        LONG(0x00000344) /* ENTRY_POINT, three words. */
        LONG(_start)
        LONG(_stack_start)
        LONG(0x000004ff) /* LAST, four preceding item words. */
        LONG(0)
        LONG(0xab123579)
    } > FLASH
} INSERT BEFORE .text.dummy;

_stext = ALIGN(ORIGIN(FLASH) + SIZEOF(.start_block), 256);
INCLUDE native.x
