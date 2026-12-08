#include "clock.h"
#include "codec.h"
#include "i2c.h"
#include "i2c_modules.h"

#include <assert.h>
#include <string.h>

static uint8_t sensor[256], display[8][128];
static uint8_t peer, transport_error;
static bool force_busy, display_on;
static unsigned page, column, transactions, steps;
static uint32_t clock_value, clock_step = 10000, forced_at;

uint32_t nrios_cycles(void)
{
    clock_value += clock_step;
    return clock_value;
}

void nrios_task_step(void)
{
    ++steps;
}

uint8_t nrios_i2c_exchange(uint8_t address, const uint8_t *tx, size_t tx_len,
                           uint8_t *rx, size_t rx_len)
{
    assert(address == peer && tx_len <= NRIOS_I2C_MAX_BYTES && rx_len <= NRIOS_I2C_MAX_BYTES);
    ++transactions;
    if (transport_error) return transport_error;
    if (address >= 0x76) {
        const uint8_t reg = tx[0];
        if (rx_len) {
            assert(tx_len == 1);
            if (reg == 0xf3) {
                *rx = force_busy ? 1 : 0;
            } else {
                if (reg == 0xf7) {
                    assert(clock_value - forced_at >= 2400000u);
                    assert(sensor[0xf2] == 1 && sensor[0xf4] == 0x25 && sensor[0xf5] == 0);
                }
                memcpy(rx, sensor + reg, rx_len);
            }
        } else {
            assert(tx_len == 2);
            sensor[reg] = tx[1];
            if (reg == 0xf4 && tx[1] == 0x25) forced_at = clock_value;
        }
        return 0;
    }
    assert(rx_len == 0 && tx_len >= 2);
    if (tx[0] == 0x40) {
        assert(page < 8 && !display_on && column + tx_len - 1 <= 128);
        memcpy(display[page] + column, tx + 1, tx_len - 1);
        column += tx_len - 1;
    } else {
        assert(tx[0] == 0);
        if (tx[1] == 0xae) {
            assert(tx_len == 15);
            display_on = false;
            page = 8;
        } else if (tx[1] == 0xaf) {
            assert(page == 7 && column == 128);
            display_on = true;
        } else if (tx[1] >= 0xb0 && tx[1] <= 0xb7) {
            assert(tx_len == 4 && tx[2] == 0 && tx[3] == 0x10);
            assert((page == 8 && tx[1] == 0xb0) || (column == 128 && tx[1] == 0xb1 + page));
            page = tx[1] - 0xb0;
            column = 0;
        } else {
            assert(tx[1] == 0xda && page == 8);
        }
    }
    return 0;
}

uint64_t __udivdi3(uint64_t numerator, uint64_t divisor);
uint64_t __umoddi3(uint64_t numerator, uint64_t divisor);

int main(void)
{
    uint8_t output[12];
    size_t size;
    assert(nrios_i2c_module_command(23, NULL, 0, output, &size) == 0);
    assert(size == 2 && output[0] == 0x76 && output[1] == 0x77);
    assert(nrios_i2c_module_command(25, NULL, 0, output, &size) == 0);
    const uint8_t capabilities[] = {0x3c, 0x3d, 128, 64, 16};
    assert(size == sizeof(capabilities) && !memcmp(output, capabilities, size));
    assert(nrios_i2c_module_command(24, (const uint8_t[]){0x75}, 1, output, &size) == 3);
    assert(nrios_i2c_module_command(26, (const uint8_t[]){0x3c, 1, 0, '\n'}, 4, output, &size) == 3);
    assert(transactions == 0 && steps == 0);

    // Bosch example calibration, with humidity and raw data from the shared board fixtures.
    const int16_t coefficients[] = {27504, 26435, -1000, (int16_t)36477, -10685, 3024,
                                    2855, 140, -7, 15500, -14600, 6000};
    for (size_t index = 0; index < sizeof(coefficients) / sizeof(coefficients[0]); ++index) {
        put16(sensor + 0x88 + index * 2, (uint16_t)coefficients[index]);
    }
    memcpy(sensor + 0xe1, (const uint8_t[]){0x6a, 0x01, 0, 0x14, 0x2e, 0x03, 30}, 7);
    memcpy(sensor + 0xf7, (const uint8_t[]){0x65, 0x5a, 0xc0, 0x7e, 0xed, 0x00, 0x75, 0x30}, 8);
    sensor[0xa1] = 75;
    peer = 0x76;
    assert(nrios_i2c_module_command(24, &peer, 1, output, &size) == 21);
    sensor[0xd0] = 0x60;
    clock_value = UINT32_MAX - 100000;
    assert(nrios_i2c_module_command(24, &peer, 1, output, &size) == 0);
    assert(size == 12 && le32(output) == 2508 && le32(output + 4) == 100653);
    assert(le32(output + 8) == 47515 && steps > transactions);
    force_busy = true;
    assert(nrios_i2c_module_command(24, &peer, 1, output, &size) == 23);
    force_busy = false;
    peer = 0x77;
    sensor[0xfd] = 0x80;
    sensor[0xfe] = 0;
    assert(nrios_i2c_module_command(24, &peer, 1, output, &size) == 22);

    peer = 0x3d;
    const uint8_t message[] = {0x3d, 1, 1, 'A', 'z'};
    assert(nrios_i2c_module_command(26, message, sizeof(message), output, &size) == 0);
    assert(display_on && size == 0 && page == 7 && column == 128);
    assert(display[0][0] == 0xff && display[1][0] == 0);
    assert(display[2][59] == 0 && display[2][68] == 0);
    assert(memcmp(display[2] + 60, (const uint8_t[8]){0}, 8));
    assert(memcmp(display[2] + 60, display[4] + 60, 8));
    transport_error = 16;
    assert(nrios_i2c_module_command(26, message, sizeof(message), output, &size) == 16);
    transport_error = 0;
    clock_step = 25000000;
    assert(nrios_i2c_module_command(26, message, sizeof(message), output, &size) == 24);
    assert(!display_on);
    clock_step = 10000;
    assert(nrios_i2c_module_command(26, message, sizeof(message), output, &size) == 0);

    // Verify the call0 helpers around their 32- and 64-bit boundaries.
    assert(__udivdi3(UINT64_MAX, 3125) == UINT64_MAX / 3125);
    assert(__umoddi3(UINT64_MAX, 3125) == UINT64_MAX % 3125);
    assert(__udivdi3(UINT64_MAX, UINT64_C(1) << 63) == 1);
    assert(__umoddi3(UINT64_MAX, UINT64_C(1) << 63) == (UINT64_MAX >> 1));
}
