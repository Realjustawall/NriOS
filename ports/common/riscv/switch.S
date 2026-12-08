/* RV32I task entry and machine trap. The out-of-line function
 * preserves the kernel psABI context and never trusts the task stack. */
.section .nrios_code, "awx", @progbits
.balign 16
.global nrios_code
nrios_code:
.set nrios_bank_offset, 0
.rept 2
    .space 2048
    addi a7, zero, 1
    ecall
    ret
    .balign 16
    addi a7, zero, 2
    ecall
    unimp
    .set nrios_bank_offset, nrios_bank_offset + 4096
    .org nrios_bank_offset
.endr

.section .text.nrios_switch, "ax", @progbits
.balign 4
.global nrios_pmp_config_clear
nrios_pmp_config_clear:
    # Probe only with interrupts masked. A CPU without U-mode or PMP must
    # return false while keeping the normal firmware trap vector intact.
    csrrci t1, mstatus, 8
    csrr t0, mtvec
    la t2, .Lpmp_probe_fault
    csrw mtvec, t2
    li a0, 0
    csrr t2, misa
    li t3, 0x100000
    and t2, t2, t3
    beqz t2, .Lpmp_probe_return
    csrr t2, pmpcfg0
    csrr t3, pmpcfg1
    or t2, t2, t3
    seqz a0, t2
.Lpmp_probe_return:
    csrw mtvec, t0
    csrw mstatus, t1
    ret
.balign 4
.Lpmp_probe_fault:
    li a0, 0
    j .Lpmp_probe_return

.balign 4
.global nrios_enter
nrios_enter:
    addi sp, sp, -80
    sw ra, 0(sp)
    sw gp, 4(sp)
    sw tp, 8(sp)
    sw a0, 60(sp)
    .irp num,0,1,2,3,4,5,6,7,8,9,10,11
        sw s\num, (12 + \num * 4)(sp)
    .endr
    csrr t0, mtvec
    sw t0, 64(sp)
    csrr t0, mstatus
    sw t0, 68(sp)
    csrr t0, mscratch
    sw t0, 72(sp)
    csrw mscratch, sp
    la t0, nrios_vectors
    ori t0, t0, 1
    csrw mtvec, t0
    lw t0, 128(a0)
    csrw mepc, t0
    li t0, 0x21888
    csrc mstatus, t0               # clear MPRV, MPP, MPIE and MIE
    csrs mstatus, a1               # selected MPP and MPIE
    mv t0, a0
    .irp num,1,3,4,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        lw x\num, (\num * 4)(t0)
    .endr
    lw sp, 8(t0)
    lw t0, 20(t0)
    mret

.balign 256
nrios_vectors:
    .option push
    .option norvc
    .rept 32
        j nrios_trap
    .endr
    .option pop
nrios_trap:
    csrrw sp, mscratch, sp
    sw t0, 76(sp)
    lw t0, 60(sp)
    .irp num,1,3,4,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        sw x\num, (\num * 4)(t0)
    .endr
    csrr t1, mscratch
    sw t1, 8(t0)
    lw t1, 76(sp)
    sw t1, 20(t0)
    csrr t1, mepc
    sw t1, 128(t0)
    csrr t1, mtval
    sw t1, 132(t0)
    csrr a0, mcause
    lw t0, 64(sp)
    csrw mtvec, t0
    lw t0, 72(sp)
    csrw mscratch, t0
    # Return to M-mode using a trap return even when the previous task ran in U-mode.
    la t0, nrios_kernel_resume
    csrw mepc, t0
    li t0, 0x1800
    csrs mstatus, t0
    li t0, 128
    csrc mstatus, t0
    mret
nrios_kernel_resume:
    lw t0, 68(sp)
    csrw mstatus, t0
    lw ra, 0(sp)
    lw gp, 4(sp)
    lw tp, 8(sp)
    .irp num,0,1,2,3,4,5,6,7,8,9,10,11
        lw s\num, (12 + \num * 4)(sp)
    .endr
    addi sp, sp, 80
    ret
