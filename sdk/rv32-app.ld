OUTPUT_ARCH(riscv)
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
        *(.data .data.* .sdata .sdata.* .bss .bss.* .sbss .sbss.* COMMON)
        *(.rodata .rodata.* .srodata .srodata.*)
        *(.got .got.* .plt .plt.* .eh_frame .eh_frame_hdr .gcc_except_table*)
        *(.init_array* .fini_array* .preinit_array* .tdata* .tbss*)
    } :NONE
    /DISCARD/ : { *(.comment .note.GNU-stack) }
    ASSERT(SIZEOF(.forbidden) == 0, "NriOS RV32 ABI 1 requires self-contained code and stack locals")
    ASSERT(SIZEOF(.text) <= 2048, "NriOS application code exceeds 2048 bytes")
}
