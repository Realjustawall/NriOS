#include "nrios_app.h"
#include "nrios_riscv.h"

#ifndef LEASE_PIN
#define LEASE_PIN 10u
#endif

int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {
#if defined(PIN_CONFLICT)
    if (nrios_pin_claim(LEASE_PIN, 0) != NRIOS_PIN_BUSY ||
        nrios_pin_write(LEASE_PIN, 0) != NRIOS_PIN_BUSY ||
        nrios_pin_release(LEASE_PIN) != NRIOS_PIN_BUSY)
        return 21;
    return emit(ctx, 5202);
#elif defined(PIN_UNAVAILABLE)
    if (nrios_pin_claim(LEASE_PIN, 1) != NRIOS_PIN_UNAVAILABLE ||
        nrios_bus_claim(NRIOS_BUS_I2C, 0x50) != NRIOS_BUS_UNAVAILABLE ||
        nrios_spi_exchange(0, 1, 0, 0) != NRIOS_BUS_UNAVAILABLE ||
        nrios_data_get(0, 0) != NRIOS_DATA_UNAVAILABLE ||
        nrios_data_set(0, 1) != NRIOS_DATA_UNAVAILABLE)
        return 31;
    return emit(ctx, 5303);
#else
    if (nrios_pin_claim(255, 0) != NRIOS_PIN_INVALID ||
        nrios_pin_claim(LEASE_PIN, 1) != NRIOS_PIN_OK)
        return 11;
#ifdef PIN_HOLD
    emit(ctx, 5101);
    for (;;) __asm__ volatile ("nop");
#elif defined(PIN_FAULT)
    __asm__ volatile ("unimp");
    return 12;
#else
    if (nrios_pin_write(LEASE_PIN, 0) != NRIOS_PIN_OK ||
        nrios_pin_release(LEASE_PIN) != NRIOS_PIN_OK ||
        nrios_pin_write(LEASE_PIN, 1) != NRIOS_PIN_BUSY ||
        nrios_pin_claim(LEASE_PIN, 1) != NRIOS_PIN_OK)
        return 13;
    return emit(ctx, 5404);
#endif
#endif
}
