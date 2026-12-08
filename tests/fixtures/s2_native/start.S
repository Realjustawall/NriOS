    .text
    .literal_position
    .balign 4
    .global _start
_start:
    movi a1, fixture_stack_top
    movi a2, 15
    wsr.ps a2
    movi a2, 0
    wsr.intenable a2
    rsync
    movi a3, fixture_bss_start
    movi a4, fixture_bss_end
1:
    bgeu a3, a4, 2f
    s32i a2, a3, 0
    addi a3, a3, 4
    j 1b
2:
    call0 s2_fixture_main
3:
    j 3b

    .balign 4
    .global s2_fixture_call
    .type s2_fixture_call, @function
/* a2 = executable entry, a3 = alternate stack top, a4 = emit, a5 = context. */
s2_fixture_call:
    addi a1, a1, -32
    s32i a0, a1, 0
    s32i a12, a1, 4
    mov a12, a1
    mov a8, a2
    mov a1, a3
    mov a2, a4
    mov a3, a5
    callx0 a8
    mov a1, a12
    l32i a0, a1, 0
    l32i a12, a1, 4
    addi a1, a1, 32
    ret
    .size s2_fixture_call, . - s2_fixture_call
