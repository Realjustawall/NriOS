ENTRY(nrios_app_main)
PHDRS { code PT_LOAD FLAGS(5); }
SECTIONS {
    . = 0;
    .text : {
        *(.literal .literal.*)
        . = ALIGN(4);
        KEEP(*(.text.nrios_app_main))
        *(.text .text.*)
        . = ALIGN(4);
    } :code
    .forbidden : {
        *(.data .data.* .bss .bss.* COMMON)
        *(.rodata .rodata.* .got* .plt* .init_array*)
    } :NONE
    /DISCARD/ : { *(.comment .note.GNU-stack .eh_frame .gcc_except_table .xtensa.info .xt.prop .xt.lit) }
    ASSERT(SIZEOF(.forbidden) == 0, "Xtensa apps require position-independent code and stack locals")
    ASSERT(SIZEOF(.text) <= 2048, "Xtensa code exceeds 2048 bytes")
    ASSERT(nrios_app_main % 4 == 0, "Xtensa app entry must be word-aligned")
}
