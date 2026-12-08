#include "nrios_app.h"

#ifndef APP_VALUE
#define APP_VALUE 101
#endif

int32_t nrios_app_main(nrios_emit_fn emit, void *context) {
    volatile uint32_t value = APP_VALUE;
    return emit(context, value) == 0 ? (int32_t)(value + 1) : -1;
}
