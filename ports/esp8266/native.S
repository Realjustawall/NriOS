    .text
    .balign 4
    .global nrios_lx106_call
/* Trusted CALL0 fixture only. a2=entry, a3=stack top, a4=arg, a5=probe. */
nrios_lx106_call:
    addi a1, a1, -32
    s32i a0, a1, 0
    s32i a12, a1, 4
    s32i a13, a1, 8
    s32i a14, a1, 12
    s32i a15, a1, 16
    mov a12, a1
    mov a8, a2
    mov a1, a3
    mov a2, a4
    mov a3, a5
    callx0 a8
    mov a1, a12
    l32i a0, a1, 0
    l32i a12, a1, 4
    l32i a13, a1, 8
    l32i a14, a1, 12
    l32i a15, a1, 16
    addi a1, a1, 32
    ret
