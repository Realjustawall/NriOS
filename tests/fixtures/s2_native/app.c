#include "nrios_app.h"

#ifndef __XTENSA_CALL0_ABI__
#error "The ESP32-S2 application fixture requires the CALL0 ABI"
#endif

extern uint32_t fixture_value(void);

int32_t nrios_app_main(nrios_emit_fn emit, void *context)
{
    volatile uint32_t local = fixture_value();
    return emit(context, local) == 0 ? (int32_t)(local + 1) : -1;
}
