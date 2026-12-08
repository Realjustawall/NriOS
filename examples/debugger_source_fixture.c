/* Bare-metal source/debug-line acceptance fixture for disposable RISC-V QEMU. */
#include <stdint.h>

volatile uint32_t debug_value;

__attribute__((noinline)) static uint32_t increment(uint32_t value) {
    return value + 1; /* DEBUG_STEP_INSIDE */
}

__attribute__((noinline)) void debug_fixture(void) {
    debug_value = 10; /* DEBUG_BREAK_FIRST */
    debug_value = increment(debug_value); /* DEBUG_CALL */
    debug_value += 10; /* DEBUG_BREAK_LAST */
    for (;;) {
        __asm__ volatile ("nop");
    }
}
