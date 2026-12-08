    .text
    .literal_position
    .balign 4
    .global _start
_start:
    rsil a2, 15
    movi a1, __stack_top
    movi a2, 0
    wsr.intenable a2
    rsync
    movi a3, __bss_start
    movi a4, __bss_end
1:
    bgeu a3, a4, 2f
    s32i a2, a3, 0
    addi a3, a3, 4
    j 1b
2:
    call0 nrios_lx106_main
3:
    j 3b
