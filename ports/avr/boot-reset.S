/* BOOTRST selects the start of the boot area from BOOTSZ. The linker
   places these entry points at the four device-specific boundaries. */
.macro boot_reset slot
    .section .boot_reset\slot,"ax",@progbits
    .global nrios_boot_reset_\slot
    .type nrios_boot_reset_\slot, @function
nrios_boot_reset_\slot:
    jmp __vectors
    .size nrios_boot_reset_\slot, .-nrios_boot_reset_\slot
.endm

boot_reset 0
boot_reset 1
boot_reset 2
boot_reset 3
