/* S2 aliases IRAM 0x40020000 and DRAM 0x3ffb0000.
 * Start above 32 KiB of possible cache reservations and keep offsets disjoint. */
ENTRY(_start)
MEMORY {
    IRAM (rx) : ORIGIN = 0x40028000, LENGTH = 32K
    DRAM (rw) : ORIGIN = 0x3ffc8000, LENGTH = 32K
    DROM (r) : ORIGIN = 0x3f000020, LENGTH = 256
    IROM (rx) : ORIGIN = 0x40080020, LENGTH = 4K
}
PHDRS {
    code PT_LOAD FLAGS(5);
    data PT_LOAD FLAGS(6);
    desc PT_LOAD FLAGS(4);
    flash PT_LOAD FLAGS(5);
}
SECTIONS {
    .vectors ORIGIN(IRAM) : { KEEP(*(.vectors)) } > IRAM :code
    .text : { *(.literal .literal.*) *(.text .text.*) } > IRAM :code
    .data ALIGN(ORIGIN(DRAM), 4) : {
        *(.rodata .rodata.* .data .data.* .sdata .sdata.*)
    } > DRAM :data
    .bss (NOLOAD) : ALIGN(4) {
        __bss_start = .;
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(4);
        __bss_end = .;
    } > DRAM :data
    __stack_top = ORIGIN(DRAM) + LENGTH(DRAM);
    .flash.appdesc : { KEEP(*(.flash.appdesc)) } > DROM :desc
    .flash.text : { KEEP(*(.flash.text)) } > IROM :flash
    /DISCARD/ : { *(.comment .note.GNU-stack .eh_frame .gcc_except_table) }
    ASSERT(SIZEOF(.vectors) == 0x400, "expected S2 exception vector layout")
    ASSERT(ORIGIN(IRAM) - 0x40020000 + LENGTH(IRAM) <= ORIGIN(DRAM) - 0x3ffb0000,
           "IRAM and DRAM windows alias the same physical SRAM")
    ASSERT(__stack_top - __bss_end >= 16384, "insufficient S2 probe stack")
}
