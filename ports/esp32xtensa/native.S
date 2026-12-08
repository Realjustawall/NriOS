    .bss
    .balign 4
kernel_sp:
    .space 4
active_context:
    .space 4

    // Context offsets are checked against the C definition in tasks.c.
    .equ CTX_PC,     64
    .equ CTX_SAR,    68
    .equ CTX_LBEG,   72
    .equ CTX_LEND,   76
    .equ CTX_LCOUNT, 80
    .equ CTX_BR,     84
    .equ CTX_ACCLO,  88
    .equ CTX_ACCHI,  92
    .equ CTX_M0,     96
    .equ CTX_M1,    100
    .equ CTX_M2,    104
    .equ CTX_M3,    108
    .equ CTX_CAUSE, 112
    .equ CTX_VADDR, 116

    .macro save_special reg, offset, base
    rsr.\reg a3
    s32i a3, \base, \offset
    .endm
    .macro restore_special reg, offset, base
    l32i a3, \base, \offset
    wsr.\reg a3
    .endm

    .text
    .balign 4
    .global nrios_xtensa_dispatch
    // a2 application context, a3 cycle budget. Returns the dispatch reason.
nrios_xtensa_dispatch:
    addi a1, a1, -64
    s32i a0, a1, 0
    s32i a12, a1, 4
    s32i a13, a1, 8
    s32i a14, a1, 12
    s32i a15, a1, 16

    mov a15, a3

    save_special sar, 20, a1
    save_special lbeg, 24, a1
    save_special lend, 28, a1
    save_special lcount, 32, a1
    save_special br, 36, a1
    save_special acclo, 40, a1
    save_special acchi, 44, a1
    save_special m0, 48, a1
    save_special m1, 52, a1
    save_special m2, 56, a1
    save_special m3, 60, a1

    movi a4, kernel_sp
    s32i a1, a4, 0
    movi a4, active_context
    s32i a2, a4, 0

    mov a0, a2
    restore_special epc1, CTX_PC, a0
    restore_special sar, CTX_SAR, a0
    restore_special lbeg, CTX_LBEG, a0
    restore_special lend, CTX_LEND, a0
    restore_special lcount, CTX_LCOUNT, a0
    restore_special br, CTX_BR, a0
    restore_special acclo, CTX_ACCLO, a0
    restore_special acchi, CTX_ACCHI, a0
    restore_special m0, CTX_M0, a0
    restore_special m1, CTX_M1, a0
    restore_special m2, CTX_M2, a0
    restore_special m3, CTX_M3, a0

    movi a3, 0
    wsr.excvaddr a3
1:
    rsr.ccount a4
    add a4, a4, a15
    wsr.ccompare0 a4
    rsync
    // If CCOUNT passed the deadline while arming, retry instead of
    // waiting for a full counter wrap. The timer is still masked.
    rsr.ccount a5
    sub a5, a5, a4
    bgez a5, 1b
    movi a3, 64
    wsr.intenable a3
    movi a3, 16
    wsr.ps a3 // EXCM masks the level-one timer until RFE enters the app.
    rsync
    l32i a1, a0, 4
    l32i a2, a0, 8
    l32i a3, a0, 12
    l32i a4, a0, 16
    l32i a5, a0, 20
    l32i a6, a0, 24
    l32i a7, a0, 28
    l32i a8, a0, 32
    l32i a9, a0, 36
    l32i a10, a0, 40
    l32i a11, a0, 44
    l32i a12, a0, 48
    l32i a13, a0, 52
    l32i a14, a0, 56
    l32i a15, a0, 60
    l32i a0, a0, 0
    rfe

    .balign 4
    .global nrios_xtensa_exit
nrios_xtensa_exit:
    rsil a3, 15
    movi a0, active_context
    l32i a0, a0, 0
    s32i a2, a0, 8
    movi a2, 0
    j leave_app

    .global nrios_xtensa_trap
nrios_xtensa_trap:
    wsr.excsave1 a0
    rsync
    movi a0, active_context
    l32i a0, a0, 0
    beqz a0, kernel_trap
    s32i a1, a0, 4
    s32i a2, a0, 8
    s32i a3, a0, 12
    s32i a4, a0, 16
    s32i a5, a0, 20
    s32i a6, a0, 24
    s32i a7, a0, 28
    s32i a8, a0, 32
    s32i a9, a0, 36
    s32i a10, a0, 40
    s32i a11, a0, 44
    s32i a12, a0, 48
    s32i a13, a0, 52
    s32i a14, a0, 56
    s32i a15, a0, 60
    rsr.excsave1 a3
    s32i a3, a0, 0
    save_special epc1, CTX_PC, a0
    save_special sar, CTX_SAR, a0
    save_special lbeg, CTX_LBEG, a0
    save_special lend, CTX_LEND, a0
    save_special lcount, CTX_LCOUNT, a0
    save_special br, CTX_BR, a0
    save_special acclo, CTX_ACCLO, a0
    save_special acchi, CTX_ACCHI, a0
    save_special m0, CTX_M0, a0
    save_special m1, CTX_M1, a0
    save_special m2, CTX_M2, a0
    save_special m3, CTX_M3, a0
    save_special excvaddr, CTX_VADDR, a0
    rsr.exccause a3
    s32i a3, a0, CTX_CAUSE
    movi a2, 1
    bnei a3, 4, leave_app
    movi a2, 2

leave_app:
    movi a3, 0
    wsr.intenable a3
    movi a4, 15
    wsr.ps a4
    rsync
    movi a4, active_context
    s32i a3, a4, 0
    movi a4, kernel_sp
    l32i a1, a4, 0
    restore_special sar, 20, a1
    restore_special lbeg, 24, a1
    restore_special lend, 28, a1
    restore_special lcount, 32, a1
    restore_special br, 36, a1
    restore_special acclo, 40, a1
    restore_special acchi, 44, a1
    restore_special m0, 48, a1
    restore_special m1, 52, a1
    restore_special m2, 56, a1
    restore_special m3, 60, a1
    l32i a0, a1, 0
    l32i a12, a1, 4
    l32i a13, a1, 8
    l32i a14, a1, 12
    l32i a15, a1, 16
    addi a1, a1, 64
    rsync
    ret

kernel_trap:
    j kernel_trap

#if defined(NRIOS_SIGNED_APPS)
    .macro reverse_word source, dest, scratch
    slli \dest, \source, 24
    extui \scratch, \source, 8, 8
    slli \scratch, \scratch, 16
    or \dest, \dest, \scratch
    extui \scratch, \source, 16, 8
    slli \scratch, \scratch, 8
    or \dest, \dest, \scratch
    srli \scratch, \source, 24
    or \dest, \dest, \scratch
    .endm

    .balign 4
    .global __bswapsi2
    // GCC folds the SHA-512 helpers into byte swaps. Define them directly
    // so the compiler cannot lower an aid back into a call to itself.
__bswapsi2:
    reverse_word a2, a3, a4
    mov a2, a3
    ret

    .balign 4
    .global __bswapdi2
__bswapdi2:
    reverse_word a2, a5, a4
    reverse_word a3, a2, a4
    mov a3, a5
    ret
#endif
