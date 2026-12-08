.syntax unified
.thumb
.section .text.nrios_thumb_context,"ax",%progbits

.equ SYST_CSR, 0xe000e010
.equ SCB_ICSR, 0xe000ed04
.equ PENDSTCLR, 0x02000000
.equ THREAD_MSP, 0xfffffff9
.equ THREAD_PSP, 0xfffffffd
.equ USART1_CR1, {uart_cr1}
.equ RXNEIE, 0x20

// r0: Context pointer, r1: SysTick reload, r2: arm USART1 RX IRQ.
.global nrios_thumb_enter
.thumb_func
nrios_thumb_enter:
    push {{r3-r7, lr}}
    mov r4, r8
    mov r5, r9
    mov r6, r10
    mov r7, r11
    push {{r4-r7}}
    svc #0
    pop {{r4-r7}}
    mov r8, r4
    mov r9, r5
    mov r10, r6
    mov r11, r7
    pop {{r3-r7, pc}}

// Keep the only callable privileged gateways in a dedicated 32-byte region.
.if {protected}
.balign 32
.global nrios_thumb_gateway
nrios_thumb_gateway:
.global nrios_thumb_emit
.thumb_func
nrios_thumb_emit:
    svc #1
.global nrios_thumb_after_emit
nrios_thumb_after_emit:
    bx lr
.global nrios_thumb_exit
.thumb_func
nrios_thumb_exit:
    svc #0
.global nrios_thumb_after_exit
nrios_thumb_after_exit:
    b .
    .space 32 - (. - nrios_thumb_gateway), 0
.else
.global nrios_thumb_exit
.thumb_func
nrios_thumb_exit:
    svc #0
    b .
.endif

.global SVCall
.thumb_func
SVCall:
    mov r3, r2
    ldr r2, =THREAD_MSP
    cmp lr, r2
    bne app_exit
    mov r2, r3
    // Keep the kernel exception frame on MSP while the app runs on PSP.
    ldr r3, [r0, #0]
    msr psp, r3
    .if {protected_v8}
    ldr r3, [r0, #36]
    msr psplim, r3
    .endif
    .if {uart_cr1}
    cmp r2, #0
    beq 1f
    ldr r3, =USART1_CR1
    ldr r4, [r3]
    movs r5, #RXNEIE
    orrs r4, r5
    str r4, [r3]
1:
    .endif
    ldr r3, =SYST_CSR
    str r1, [r3, #4]
    movs r4, #0
    str r4, [r3, #8]
    // Wait for the first reload before enabling the timer interrupt.
    movs r4, #5
    str r4, [r3]
2:
    ldr r4, [r3, #8]
    cmp r4, #0
    beq 2b
    movs r4, #7
    str r4, [r3]
    ldr r4, [r0, #20]
    mov r8, r4
    ldr r4, [r0, #24]
    mov r9, r4
    ldr r4, [r0, #28]
    mov r10, r4
    ldr r4, [r0, #32]
    mov r11, r4
    ldr r4, [r0, #4]
    ldr r5, [r0, #8]
    ldr r6, [r0, #12]
    ldr r7, [r0, #16]
    .if {protected}
    movs r3, #1
    msr control, r3
    isb
    .endif
    ldr r3, =THREAD_PSP
    bx r3

app_exit:
    .if {protected}
    ldr r2, =THREAD_PSP
    cmp lr, r2
    bne invalid_frame
    mrs r0, psp
    ldr r1, [sp, #0]
    push {{r3, lr}}
    bl nrios_thumb_syscall
    pop {{r2, r3}}
    mov lr, r3
    cmp r0, #4
    bne leave_app
    bx lr
    .else
    movs r0, #0
    b leave_app
    .endif

.global HardFault
.thumb_func
HardFault:
    .if {fault_status}
    ldr r0, =0xe000ed28
    ldr r1, [r0]
    .if {protected_v8}
    mov r2, r1
    .endif
    str r1, [r0]
    ldr r1, [r0, #4]
    str r1, [r0, #4]
    .endif
    .if {protected_v8}
    ldr r0, =0xe000ede4
    ldr r1, [r0]
    str r1, [r0]
    // A stacking fault can leave PSP pointing into a valid but stale frame.
    // The mask is checked against the copy taken before clearing CFSR.
    ldr r1, =0x00103838
    tst r2, r1
    bne invalid_frame
    .endif
    movs r0, #1
    b leave_app

.global SysTick
.thumb_func
SysTick:
    movs r0, #2
    b leave_app

.if {uart_cr1}
.global nrios_usart1_interrupt
.thumb_func
nrios_usart1_interrupt:
    ldr r1, =USART1_CR1
    ldr r2, [r1]
    movs r3, #RXNEIE
    bics r2, r3
    str r2, [r1]
    mov r1, lr
    ldr r2, =THREAD_PSP
    cmp r1, r2
    bne 3f
    movs r0, #3
    b leave_app
3:
    bx lr
.endif

leave_app:
    mov r1, lr
    ldr r2, =THREAD_PSP
    cmp r1, r2
    bne invalid_frame
    ldr r2, [sp, #0] // Context, from the parked kernel exception frame.
    mov r12, r2
    mrs r3, psp
    ldr r1, [r2, #36]
    cmp r3, r1
    blo invalid_frame
    ldr r1, [r2, #40]
    cmp r3, r1
    bhi invalid_frame
    str r3, [r2, #0]
    str r4, [r2, #4]
    str r5, [r2, #8]
    str r6, [r2, #12]
    str r7, [r2, #16]
    mov r4, r8
    str r4, [r2, #20]
    mov r4, r9
    str r4, [r2, #24]
    mov r4, r10
    str r4, [r2, #28]
    mov r4, r11
    str r4, [r2, #32]
    str r0, [sp, #4]
    cmp r0, #0
    beq 4f
    ldr r1, [r3, #24] // Interrupted PC.
    b 5f
4:
    ldr r1, [r3, #0] // Application exit code.
5:
    str r1, [sp, #0]
finish_app:
    .if {protected}
    movs r1, #0
    msr control, r1
    isb
    .endif
    .if {uart_cr1}
    ldr r1, =USART1_CR1
    ldr r2, [r1]
    movs r3, #RXNEIE
    bics r2, r3
    str r2, [r1]
    .endif
    ldr r1, =SYST_CSR
    cmp r0, #3
    bne 6f
    // Save the current count before stopping an interrupted time slice.
    ldr r2, [r1, #8]
    mov r3, r12
    str r2, [r3, #44]
6:
    movs r2, #0
    str r2, [r1]
    ldr r1, =SCB_ICSR
    ldr r2, =PENDSTCLR
    str r2, [r1]
    ldr r1, =THREAD_MSP
    bx r1

invalid_frame:
    .if {protected}
    ldr r1, =THREAD_PSP
    cmp lr, r1
    bne 7f
    // A corrupted app stack must never be dereferenced by a handler.
    movs r1, #0
    str r1, [sp, #0]
    movs r0, #1
    str r0, [sp, #4]
    b finish_app
7:
    .endif
    b invalid_frame
.ltorg
