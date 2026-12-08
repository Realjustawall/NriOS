ENTRY(_start)
PHDRS {
    code PT_LOAD FLAGS(5);
    data PT_LOAD FLAGS(6);
    descriptor PT_LOAD FLAGS(4);
    flash_code PT_LOAD FLAGS(5);
}
SECTIONS {
    .vectors ORIGIN(IRAM) : {
        KEEP(*(.vectors))
    } > IRAM :code
    .text : {
        *(.literal .literal.*)
        *(.text .text.*)
    } > IRAM :code
    .data ALIGN(ORIGIN(DRAM), 4) : {
        *(.rodata .rodata.* .data .data.*)
    } > DRAM :data
    .bss (NOLOAD) : ALIGN(4) {
        __bss_start = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(4);
        __bss_end = .;
    } > DRAM :data
    __stack_top = ORIGIN(DRAM) + LENGTH(DRAM);
    __app_code = ORIGIN(APP);
    .flash.appdesc __flash_descriptor : {
        KEEP(*(.flash.appdesc))
    } :descriptor
    .flash.text __flash_text : {
        KEEP(*(.flash.text))
    } :flash_code
    ASSERT(LENGTH(APP) == 4096, "expected two 2048-byte native code arenas")
    /DISCARD/ : { *(.comment .note.GNU-stack .eh_frame .gcc_except_table) }
    ASSERT(__stack_top - __bss_end >= 16384, "insufficient kernel stack")
}
