/* The initialized trampolines must execute in writable RAM. They have
   a separate LMA because riscv-rt 0.12 copies only the .data section. */
SECTIONS {
    .native : ALIGN(4096) {
        _snative = .;
        KEEP(*(.nrios_code))
        _enative = .;
    } > RAM AT > FLASH
} INSERT AFTER .data;

_sinative = LOADADDR(.native);
