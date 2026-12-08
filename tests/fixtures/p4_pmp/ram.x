ENTRY(start)
MEMORY {
    SRAM (rwx) : ORIGIN = 0x4ff44000, LENGTH = 64K
}
SECTIONS {
    .text : { KEEP(*(.entry)) *(.text .text.*) } > SRAM
    .rodata : { *(.rodata .rodata.* .srodata .srodata.*) } > SRAM
    .data : { *(.data .data.* .sdata .sdata.*) } > SRAM
    .nrios_code : { KEEP(*(.nrios_code)) } > SRAM
    .bss (NOLOAD) : { *(.bss .bss.* .sbss .sbss.*) } > SRAM
    ASSERT(. <= 0x4ff50000, "P4 fixture overlaps its stack")
    _stack = 0x4ff53000;
    /DISCARD/ : { *(.eh_frame .eh_frame_hdr) }
}
