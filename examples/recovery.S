    .section .text.nrios_app_main,"ax",@progbits
    .balign 2
    .global nrios_app_main
    .type nrios_app_main,@function
nrios_app_main:
    addi sp, sp, -16
    lw t0, 0(sp)
    bnez t0, .Lstale
    li t0, 255
    sw t0, 0(sp)
    unimp
.Lstale:
    li a0, 29
    li a7, 2
    ecall
