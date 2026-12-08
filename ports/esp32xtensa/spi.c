#include "board.h"
#include "clock.h"
#include "codec.h"
#include "gpio.h"
#include "spi.h"

enum {
    MAX_BYTES = 32,
    CLOCK_LIMIT_HZ = 500000,
    HALF_PERIOD = NRIOS_CPU_MAX_HZ / (2 * CLOCK_LIMIT_HZ),
    DEADLINE = 2000000,
    SPI_TIMEOUT = 20,
};

static bool prepared;

static bool half_period(uint32_t start)
{
    const uint32_t edge = nrios_cycles();
    uint32_t now;
    do {
        now = nrios_cycles();
        if (now - start >= DEADLINE) return false;
    } while (now - edge < HALF_PERIOD);
    return true;
}

static bool transfer(uint32_t start, bool idle, bool trailing, const uint8_t *tx,
                     uint8_t *rx, size_t bytes)
{
    if (!half_period(start)) return false;
    for (size_t index = 0; index < bytes; ++index) {
        uint8_t received = 0;
        for (unsigned mask = 128; mask; mask >>= 1) {
            if (trailing) nrios_gpio_drive(NRIOS_SPI_SCK, !idle);
            nrios_gpio_drive(NRIOS_SPI_MOSI, (tx[index] & mask) != 0);
            if (!half_period(start)) return false;
            nrios_gpio_drive(NRIOS_SPI_SCK, trailing ? idle : !idle);
            if (!half_period(start)) return false;
            received = (uint8_t)((received << 1) | nrios_gpio_level(NRIOS_SPI_MISO));
            if (!trailing) nrios_gpio_drive(NRIOS_SPI_SCK, idle);
        }
        rx[index] = received;
    }
    return half_period(start);
}

uint8_t nrios_spi_command(uint8_t op, const uint8_t *input, size_t size,
                          uint8_t *output, size_t *written)
{
    if (op == 21) {
        if (size) return 3;
        output[0] = NRIOS_SPI_SCK;
        output[1] = NRIOS_SPI_MOSI;
        output[2] = NRIOS_SPI_MISO;
        output[3] = NRIOS_SPI_CS;
        output[4] = MAX_BYTES;
        put32(output + 5, CLOCK_LIMIT_HZ);
        *written = 9;
        return 0;
    }
    if (size < 2 || size > MAX_BYTES + 1 || input[0] > 3) return 3;
    const bool idle = (input[0] & 2u) != 0;
    if (!prepared) {
        if (!nrios_gpio_spi_init(idle)) return 10;
        prepared = true;
    }
    const uint32_t start = nrios_cycles();
    nrios_gpio_drive(NRIOS_SPI_SCK, idle);
    if (!half_period(start)) return SPI_TIMEOUT;
    nrios_gpio_drive(NRIOS_SPI_CS, false);
    const bool ok = transfer(start, idle, (input[0] & 1u) != 0, input + 1, output, size - 1);
    // Deselect before restoring the clock, even after a timeout mid-bit.
    nrios_gpio_drive(NRIOS_SPI_CS, true);
    nrios_gpio_drive(NRIOS_SPI_SCK, idle);
    nrios_gpio_drive(NRIOS_SPI_MOSI, false);
    if (!ok) return SPI_TIMEOUT;
    *written = size - 1;
    return 0;
}
