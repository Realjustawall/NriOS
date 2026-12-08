#include "nrios_app.h"

int32_t nrios_app_main(nrios_emit_fn emit, void *context) {
#if defined(TASK_STACK_PROBE)
    volatile uint8_t stack_probe[TASK_STACK_PROBE];
    for (unsigned int i = 0; i < sizeof(stack_probe); i++) {
        stack_probe[i] = 0x5a;
    }
#endif
#if defined(TASK_FAULT)
    emit(context, 707);
    __asm__ volatile ("unimp");
    return 0;
#elif defined(TASK_SPIN)
    emit(context, 606);
    for (;;) {
        __asm__ volatile ("nop");
    }
#else
    return emit(context, 505);
#endif
}
