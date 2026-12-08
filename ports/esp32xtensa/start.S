    .section .vectors,"ax",@progbits
    .global nrios_vectors
nrios_vectors:
    .org 0x300
    j nrios_xtensa_trap
    .org 0x340
    j nrios_xtensa_trap
    .org 0x3c0
    j nrios_xtensa_trap
    .org 0x400

    .text
    .balign 4
    .global _start
_start:
    movi a1, __stack_top
    movi a2, 15
    wsr.ps a2
    movi a2, 0
    wsr.intenable a2
    wsr.cpenable a2
    movi a2, nrios_vectors
    wsr.vecbase a2
    rsync
    movi a3, __bss_start
    movi a4, __bss_end
    movi a2, 0
1:
    bgeu a3, a4, 2f
    s32i a2, a3, 0
    addi a3, a3, 4
    j 1b
2:
    call0 nrios_main
3:
    j 3b
