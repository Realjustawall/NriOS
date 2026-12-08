ENTRY(nrios_app_main)
PHDRS { code PT_LOAD FLAGS(5); }
SECTIONS
{
    . = 0;
    .text : {
        KEEP(*(.text.nrios_app_main))
        *(.text .text.*)
        . = ALIGN(4);
    } :code
    .forbidden : {
        *(.data .data.* .bss .bss.* COMMON)
        *(.rodata .rodata.* .got* .plt* .init_array*)
    } :NONE
    /DISCARD/ : { *(.ARM.exidx* .ARM.extab* .comment .note.GNU-stack) }
    ASSERT(SIZEOF(.forbidden) == 0, "Cortex-M app must use position-independent code and stack locals")
    ASSERT(SIZEOF(.text) <= 2048, "Cortex-M code exceeds 2048 bytes")
}
