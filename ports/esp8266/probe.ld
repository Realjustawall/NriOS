/* Conservative subset of the ESP8266 RTOS SDK IRAM and DRAM windows. */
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
    .text : {
        *(.literal .literal.*)
        *(.text .text.* .iram.text .iram.text.*)
    } > IRAM :code
    __iram_end = .;
    .exec_fixture 0x40103f00 (NOLOAD) : { KEEP(*(.exec_fixture)) } > IRAM :code
    ASSERT(__iram_end <= 0x40103f00, "IRAM overlaps trusted test arena")
    .data ALIGN(ORIGIN(DRAM), 4) : {
        *(.rodata .rodata.* .data .data.* .sdata .sdata.*)
        . = ALIGN(4);
    } > DRAM :data
    .bss (NOLOAD) : ALIGN(4) {
        __bss_start = .;
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(4);
        __bss_end = .;
    } > DRAM :data
    __stack_top = ORIGIN(DRAM) + LENGTH(DRAM);
    /DISCARD/ : { *(.comment .note.GNU-stack .eh_frame .gcc_except_table) }
    ASSERT(__stack_top - __bss_end >= 8192, "insufficient ESP8266 probe stack")
}
