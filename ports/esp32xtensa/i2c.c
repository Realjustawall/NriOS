#include "board.h"
#include "clock.h"
#include "gpio.h"
#include "i2c.h"

enum {
    HALF_PERIOD = 6 * (NRIOS_CPU_MAX_HZ / 1000000), // At least 6 us at the maximum supported 240 MHz CPU clock.
    DEADLINE = 2000000,
    BUS_ERROR = 15,
    NO_ACK = 16,
    TIMEOUT = 17,
};

static bool active;

static bool delay(uint32_t started)
{
    const uint32_t begin = nrios_cycles();
    uint32_t now;
    do {
        now = nrios_cycles();
        if (now - started >= DEADLINE) return false;
    } while (now - begin < HALF_PERIOD);
    return true;
}

static bool raise_clock(uint32_t started)
{
    nrios_gpio_open_drain(NRIOS_I2C_SCL, true);
    do {
        if (nrios_cycles() - started >= DEADLINE) return false;
    } while (!nrios_gpio_level(NRIOS_I2C_SCL));
    return true;
}

static uint8_t start(uint32_t started)
{
    nrios_gpio_open_drain(NRIOS_I2C_SDA, true);
    if (!delay(started) || !raise_clock(started) || !delay(started)) return TIMEOUT;
    if (!nrios_gpio_level(NRIOS_I2C_SDA)) return BUS_ERROR;
    nrios_gpio_open_drain(NRIOS_I2C_SDA, false);
    if (!delay(started)) return TIMEOUT;
    nrios_gpio_open_drain(NRIOS_I2C_SCL, false);
    return 0;
}

static uint8_t stop(uint32_t started)
{
    nrios_gpio_open_drain(NRIOS_I2C_SDA, false);
    if (!delay(started) || !raise_clock(started) || !delay(started)) return TIMEOUT;
    nrios_gpio_open_drain(NRIOS_I2C_SDA, true);
    if (!delay(started)) return TIMEOUT;
    return nrios_gpio_level(NRIOS_I2C_SDA) ? 0 : BUS_ERROR;
}

enum Bit { LOW, HIGH, READ };

static uint8_t bit(uint32_t started, enum Bit direction, bool *sample)
{
    nrios_gpio_open_drain(NRIOS_I2C_SDA, direction != LOW);
    if (!delay(started) || !raise_clock(started) || !delay(started)) return TIMEOUT;
    *sample = nrios_gpio_level(NRIOS_I2C_SDA);
    if (direction == HIGH && !*sample) return BUS_ERROR;
    nrios_gpio_open_drain(NRIOS_I2C_SCL, false);
    return 0;
}

static uint8_t write_byte(uint32_t started, uint8_t byte)
{
    bool sample;
    for (unsigned mask = 128; mask; mask >>= 1) {
        const uint8_t status = bit(started, (byte & mask) ? HIGH : LOW, &sample);
        if (status) return status;
    }
    const uint8_t status = bit(started, READ, &sample);
    return status ? status : sample ? NO_ACK : 0;
}

static uint8_t read_byte(uint32_t started, uint8_t *value, bool last)
{
    bool sample;
    uint8_t byte = 0;
    for (unsigned index = 0; index < 8; ++index) {
        const uint8_t status = bit(started, READ, &sample);
        if (status) return status;
        byte = (uint8_t)((byte << 1) | sample);
    }
    *value = byte;
    return bit(started, last ? HIGH : LOW, &sample);
}

static uint8_t transfer(uint32_t started, uint8_t address, const uint8_t *tx, size_t tx_len,
                        uint8_t *rx, size_t rx_len)
{
    uint8_t status = start(started);
    if (tx_len && !status) {
        status = write_byte(started, address << 1);
        for (size_t index = 0; index < tx_len && !status; ++index) {
            status = write_byte(started, tx[index]);
        }
        if (rx_len && !status) status = start(started);
    }
    if (rx_len && !status) {
        status = write_byte(started, (address << 1) | 1);
        for (size_t index = 0; index < rx_len && !status; ++index) {
            status = read_byte(started, &rx[index], index + 1 == rx_len);
        }
    }
    return status;
}

uint8_t nrios_i2c_exchange(uint8_t address, const uint8_t *tx, size_t tx_len,
                           uint8_t *rx, size_t rx_len)
{
    if (!active) {
        if (!nrios_gpio_i2c_init()) return 10;
        active = true;
    }
    const uint32_t started = nrios_cycles();
    uint8_t status = transfer(started, address, tx, tx_len, rx, rx_len);
    if (!status || status == NO_ACK) {
        const uint8_t stop_status = stop(started);
        if (stop_status) status = stop_status;
    }
    // A stalled clock or another controller may own the lines.
    nrios_gpio_open_drain(NRIOS_I2C_SDA, true);
    nrios_gpio_open_drain(NRIOS_I2C_SCL, true);
    return status;
}

uint8_t nrios_i2c_command(uint8_t op, const uint8_t *input, size_t size,
                          uint8_t *output, size_t *written)
{
    if (op == 13) {
        if (size) return 3;
        output[0] = NRIOS_I2C_SDA;
        output[1] = NRIOS_I2C_SCL;
        output[2] = output[3] = NRIOS_I2C_MAX_BYTES;
        output[4] = active;
        *written = 5;
        return 0;
    }
    if (size < 3 || input[0] > 127 || input[1] > NRIOS_I2C_MAX_BYTES || input[2] > NRIOS_I2C_MAX_BYTES ||
        size != 3u + input[1] || (!input[1] && !input[2])) return 3;
    const uint8_t status = nrios_i2c_exchange(input[0], input + 3, input[1], output, input[2]);
    if (!status) *written = input[2];
    return status;
}
