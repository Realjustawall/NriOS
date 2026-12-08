/* QEMU generic sim machine only. Not S2's system memory map. */
ENTRY(_start)
MEMORY {
    IRAM (rx) : ORIGIN = 0x40100000, LENGTH = 16K
    DRAM (rw) : ORIGIN = 0x3ffe8000, LENGTH = 16K
}
PHDRS {
    code PT_LOAD FLAGS(5);
    data PT_LOAD FLAGS(6);
}
SECTIONS {
    .text : { *(.literal .literal.*) *(.text .text.*) } > IRAM :code
    fixture_text_end = .;
    .test_exec 0x40102000 (NOLOAD) : {
        KEEP(*(.test_exec))
    } > IRAM :code
    .data ALIGN(ORIGIN(DRAM), 4) : {
        *(.rodata .rodata.* .data .data.* .sdata .sdata.*)
        . = ALIGN(4);
    } > DRAM :data
    .bss (NOLOAD) : ALIGN(4) {
        fixture_bss_start = .;
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(4);
        fixture_bss_end = .;
    } > DRAM :data
    fixture_stack_top = ORIGIN(DRAM) + LENGTH(DRAM);
    /DISCARD/ : { *(.comment .note.GNU-stack .eh_frame .gcc_except_table) }
    ASSERT(fixture_text_end <= 0x40102000, "harness overlaps test code slots")
    ASSERT(SIZEOF(.test_exec) == 4096, "expected two fixed test code slots")
    ASSERT(fixture_stack_top - fixture_bss_end >= 8192, "insufficient fixture kernel stack")
}
