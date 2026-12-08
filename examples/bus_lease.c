#include "nrios_app.h"
#include "nrios_riscv.h"

#ifndef SENSOR
#define SENSOR 0x76u
#endif
#define OTHER 0x50u

int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {
#ifdef BUS_PEER
    if (nrios_bus_claim(NRIOS_BUS_I2C, SENSOR) != NRIOS_BUS_BUSY ||
        nrios_bus_release(NRIOS_BUS_I2C, SENSOR) != NRIOS_BUS_BUSY ||
        nrios_bus_claim(NRIOS_BUS_SPI, 0) != NRIOS_BUS_BUSY ||
        nrios_spi_exchange(0, 1, 0, 0) != NRIOS_BUS_BUSY ||
        nrios_bus_claim(NRIOS_BUS_I2C, OTHER) != NRIOS_BUS_OK)
        return 21;
    uint32_t status = nrios_i2c_exchange(OTHER, 1, 1, 0, 0);
    if (status != NRIOS_BUS_NACK && status != NRIOS_BUS_TIMEOUT)
        return 22;
    return emit(ctx, 6202);
#else
    if (nrios_bus_claim(NRIOS_BUS_I2C, 1) != NRIOS_BUS_INVALID ||
        nrios_bus_claim(NRIOS_BUS_SPI, 1) != NRIOS_BUS_INVALID ||
        nrios_spi_exchange(0, 1, 0, 0) != NRIOS_BUS_BUSY ||
        nrios_bus_claim(NRIOS_BUS_I2C, SENSOR) != NRIOS_BUS_OK ||
        nrios_bus_claim(NRIOS_BUS_SPI, 0) != NRIOS_BUS_OK ||
        nrios_bus_claim(NRIOS_BUS_I2C, OTHER) != NRIOS_BUS_BUSY)
        return 11;
#ifdef BUS_HOLD
    emit(ctx, 6101);
    for (;;) __asm__ volatile ("nop");
#elif defined(BUS_THROTTLE)
    for (uint32_t count = 0; count < 17; count++)
        if (nrios_spi_exchange(0, 1, 0, 0) != NRIOS_BUS_OK)
            return 15;
    return emit(ctx, 6505);
#elif defined(BUS_FAULT)
    __asm__ volatile ("unimp");
    return 12;
#else
    uint32_t received = 123;
    uint32_t status = nrios_i2c_exchange(SENSOR, 1, 1, 0xd0, 0);
    if ((status != NRIOS_BUS_NACK && status != NRIOS_BUS_TIMEOUT) ||
        nrios_spi_exchange(3, 4, 0x12345678, &received) != NRIOS_BUS_OK ||
        received != 0 ||
        nrios_bus_release(NRIOS_BUS_SPI, 0) != NRIOS_BUS_OK ||
        nrios_spi_exchange(0, 1, 0, 0) != NRIOS_BUS_BUSY)
        return 13;
    return emit(ctx, 6404);
#endif
#endif
}
