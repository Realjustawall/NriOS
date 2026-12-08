#include <avr/io.h>

/* Preserve the reset cause and stop the watchdog before CRT data and BSS
   initialization. The CRT's .init2 has already cleared r1 and set SP. */
.section .init3,"ax",@progbits
    in r24, _SFR_IO_ADDR(MCUSR)
    sts avr_reset_flags, r24
    out _SFR_IO_ADDR(MCUSR), r1
    wdr
    ldi r24, (1 << WDCE) | (1 << WDE)
    sts _SFR_MEM_ADDR(WDTCSR), r24
    sts _SFR_MEM_ADDR(WDTCSR), r1

.macro push_pc label
    ldi r18, pm_lo8(\label)
    push r18
    ldi r18, pm_hi8(\label)
    push r18
#if defined(__AVR_3_BYTE_PC__)
    ldi r18, pm_hh8(\label)
    push r18
#endif
.endm

.section .text.avr_context,"ax",@progbits
.global avr_enter
.type avr_enter, @function
avr_enter:
    /* r24: entry, r22: emit, r20: context, r18: stack top (all word pairs). */
    movw r30, r24
    movw r24, r22
    movw r22, r20
    out _SFR_IO_ADDR(SPH), r19
    out _SFR_IO_ADDR(SPL), r18
    sei
#if defined(__AVR_3_BYTE_PC__)
    eicall
#else
    icall
#endif
    cli
    sts avr_exit_code, r22
    sts avr_exit_code+1, r23
    sts avr_exit_code+2, r24
    sts avr_exit_code+3, r25
    ldi r22, 2
    rjmp .Ldispatch_return
.size avr_enter, .-avr_enter

.global TIMER1_COMPA_vect
.type TIMER1_COMPA_vect, @function
TIMER1_COMPA_vect:
    push r0
    in r0, _SFR_IO_ADDR(SREG)
    push r0
    .irp reg,r1,r2,r3,r4,r5,r6,r7,r8,r9,r10,r11,r12,r13,r14,r15,r16,r17,r18,r19,r20,r21,r22,r23,r24,r25,r26,r27,r28,r29,r30,r31
    push \reg
    .endr
#ifdef RAMPZ
    in r0, _SFR_IO_ADDR(RAMPZ)
    push r0
#endif
#ifdef EIND
    in r0, _SFR_IO_ADDR(EIND)
    push r0
#endif

    clr r1
    sts _SFR_MEM_ADDR(TIMSK1), r1
    in r30, _SFR_IO_ADDR(SPL)
    in r31, _SFR_IO_ADDR(SPH)
    sts avr_suspended_sp, r30
    sts avr_suspended_sp+1, r31

    /* Point past the saved registers to the AVR's stacked word PC.
       The interrupt pushes its least significant PC byte first. */
    adiw r30, 33
#ifdef RAMPZ
    adiw r30, 1
#endif
#ifdef EIND
    adiw r30, 1
#endif
#if defined(__AVR_3_BYTE_PC__)
    ldd r20, Z+1
    adiw r30, 1
#else
    clr r20
#endif
    ldd r19, Z+1
    ldd r18, Z+2
    sts avr_interrupted_word_pc, r18
    sts avr_interrupted_word_pc+1, r19
    sts avr_interrupted_word_pc+2, r20
    sts avr_interrupted_word_pc+3, r1

    /* Retire the interrupt without losing the saved app context. */
    push_pc .Lresume_kernel
    reti
.Lresume_kernel:
    cli
    ldi r22, 1
.Ldispatch_return:
    ldi r24, lo8(avr_run_context)
    ldi r25, hi8(avr_run_context)
    clr r23
    jmp longjmp
.size TIMER1_COMPA_vect, .-TIMER1_COMPA_vect

.global avr_resume
.type avr_resume, @function
avr_resume:
    out _SFR_IO_ADDR(SPH), r25
    out _SFR_IO_ADDR(SPL), r24
#ifdef EIND
    pop r0
    out _SFR_IO_ADDR(EIND), r0
#endif
#ifdef RAMPZ
    pop r0
    out _SFR_IO_ADDR(RAMPZ), r0
#endif
    .irp reg,r31,r30,r29,r28,r27,r26,r25,r24,r23,r22,r21,r20,r19,r18,r17,r16,r15,r14,r13,r12,r11,r10,r9,r8,r7,r6,r5,r4,r3,r2,r1
    pop \reg
    .endr
    pop r0
    out _SFR_IO_ADDR(SREG), r0
    pop r0
    sei
    ret
.size avr_resume, .-avr_resume
