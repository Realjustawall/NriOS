ENTRY(nrios_app_main)
SECTIONS
{
    . = 0;
    .text : {
        KEEP(*(.text.nrios_app_main))
        *(.text .text.*)
        . = ALIGN(4);
    }
    .forbidden : {
        *(.data .data.* .bss .bss.* COMMON)
        *(.rodata .rodata.* .progmem.*)
        *(.ctors .dtors .init_array*)
    }
    ASSERT(SIZEOF(.forbidden) == 0, "Nano ABI requires position-independent code and stack locals")
    ASSERT(SIZEOF(.text) <= 384, "Nano code exceeds 384 bytes")
}
