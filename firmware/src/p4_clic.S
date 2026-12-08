/* ESP32-P4 single-core task transition test. No untrusted app entry. */
.section .text.nrios_p4_switch, "ax", @progbits
.option push
.option norelax
.balign 4
.global nrios_p4_enter
nrios_p4_enter:
    addi sp, sp, -112
    sw ra, 0(sp)
    sw gp, 4(sp)
    sw tp, 8(sp)
    .irp num,0,1,2,3,4,5,6,7,8,9,10,11
        sw s\num, (12 + \num * 4)(sp)
    .endr
    sw a0, 60(sp)
    csrr t0, mtvec
    sw t0, 64(sp)
    csrr t0, mstatus
    sw t0, 68(sp)
    csrr t0, mscratch
    sw t0, 72(sp)
    csrr t0, 0x307              # mtvt
    sw t0, 76(sp)
    csrr t0, mcause
    sw t0, 80(sp)
    csrr t0, mepc
    sw t0, 84(sp)
    csrr t0, mtval
    sw t0, 88(sp)
    csrr t0, 0x347              # mintthresh
    sw t0, 96(sp)
    csrw mscratch, sp
    la t0, nrios_p4_irqs
    csrw 0x307, t0
    la t0, nrios_p4_trap
    ori t0, t0, 3               # stay in CLIC mode
    csrw mtvec, t0
    lw t0, 128(a0)
    csrw mepc, t0
    li t0, 0x227888
    csrc mstatus, t0            # TW, MPRV, FS, MPP, MPIE, MIE
    slli t0, a1, 17
    li t1, 0x30000000
    and t0, t0, t1
    li t1, 0x08000000
    or t0, t0, t1
    csrw mcause, t0             # MINHV=0, MPIL=0; mirror requested MPP and MPIE
    csrs mstatus, a1
    mv t0, a0
    .irp num,1,3,4,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        lw x\num, (\num * 4)(t0)
    .endr
    lw sp, 8(t0)
    lw t0, 20(t0)
    csrw 0x347, zero           # allow slice IRQs only once app context is live
    mret

/* Exception entry uses mtvec, hardware-vectored interrupts read an address
   from mtvt. Both must save the app's registers without trusting app SP. */
.balign 256
nrios_p4_trap:
    csrrw sp, mscratch, sp
    sw t0, 92(sp)
    li t0, 255
    csrw 0x347, t0             # block nested CLIC IRQs during kernel return
    lw t0, 60(sp)
    .irp num,1,3,4,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        sw x\num, (\num * 4)(t0)
    .endr
    csrr t1, mscratch
    sw t1, 8(t0)
    lw t1, 92(sp)
    sw t1, 20(t0)
    csrr t1, mepc
    sw t1, 128(t0)
    csrr t1, mtval
    sw t1, 132(t0)
    csrr a0, mcause
    la t0, nrios_p4_resume
    csrw mepc, t0
    li t0, 0x30000000
    csrw mcause, t0             # return to M at interrupt level zero, MIE masked
    li t0, 128
    csrc mstatus, t0
    li t0, 0x1800
    csrs mstatus, t0
    mret

nrios_p4_resume:
    lw t0, 64(sp)
    csrw mtvec, t0
    lw t0, 72(sp)
    csrw mscratch, t0
    lw t0, 76(sp)
    csrw 0x307, t0
    lw t0, 80(sp)
    csrw mcause, t0
    lw t0, 84(sp)
    csrw mepc, t0
    lw t0, 88(sp)
    csrw mtval, t0
    lw t0, 96(sp)
    csrw 0x347, t0
    lw t0, 68(sp)
    csrw mstatus, t0
    lw ra, 0(sp)
    lw gp, 4(sp)
    lw tp, 8(sp)
    .irp num,0,1,2,3,4,5,6,7,8,9,10,11
        lw s\num, (12 + \num * 4)(sp)
    .endr
    addi sp, sp, 112
    ret

.balign 256
nrios_p4_irqs:
    .rept 48
        .word nrios_p4_trap
    .endr

/* Executable SRAM is included by the existing ESP HAL linker hook. */
.pushsection .nrios_code, "awx", @progbits
.balign 256
.global nrios_p4_exec_buffer
nrios_p4_exec_buffer:
    .space 256
.popsection

/* Two integer-only, position-independent fixtures; no firmware-side callbacks. */
.option norvc
.balign 4
.global nrios_p4_fixture
nrios_p4_fixture:
    addi a0, a0, 1
    ecall
    addi a0, a0, 2
    ecall
    .word 0xe0000553           # fmv.x.w a0, f0: must trap with FS off
    .word 0                    # illegal integer encoding
.global nrios_p4_spin
nrios_p4_spin:
    addi a0, a0, 1
    j nrios_p4_spin
.global nrios_p4_stack_rw
nrios_p4_stack_rw:
    sw a0, -4(sp)
    lw a0, -4(sp)
    ecall
.global nrios_p4_load
nrios_p4_load:
    lw a0, 0(a1)
    ecall
.global nrios_p4_store
nrios_p4_store:
    sw a0, 0(a1)
    ecall
.global nrios_p4_wait
nrios_p4_wait:
    wfi
    ecall
.global nrios_p4_fixture_end
nrios_p4_fixture_end:
.option pop
