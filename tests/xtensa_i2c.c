/* Host line model for the Xtensa I2C command path. */
#include "clock.h"
#include "board.h"
#include "gpio.h"
#include "i2c.h"

#include <assert.h>

struct Sample { bool released, level; };
static struct Sample samples[320];
static unsigned sample_count, sample_index;
static bool sda = true, scl = true, available;
static unsigned starts, stops, stretch, setup_calls;
static uint32_t elapsed;

uint32_t nrios_cycles(void)
{
    elapsed += 80;
    return elapsed;
}

bool nrios_gpio_i2c_init(void)
{
    ++setup_calls;
    return available;
}

void nrios_gpio_open_drain(unsigned pin, bool release)
{
    if (pin == NRIOS_I2C_SCL) {
        scl = release;
    } else {
        assert(pin == NRIOS_I2C_SDA);
        if (scl && sda != release) {
            if (release) ++stops;
            else ++starts;
        }
        sda = release;
    }
}

bool nrios_gpio_level(unsigned pin)
{
    assert(scl);
    if (pin == NRIOS_I2C_SCL) {
        if (!stretch) return true;
        --stretch;
        return false;
    }
    assert(pin == NRIOS_I2C_SDA && stretch == 0);
    assert(sample_index < sample_count);
    const struct Sample sample = samples[sample_index++];
    assert(sda == sample.released);
    assert(sda || !sample.level);
    return sample.level;
}

static void expect(bool released, bool level)
{
    assert(sample_count < sizeof(samples) / sizeof(samples[0]));
    samples[sample_count++] = (struct Sample){released, level};
}

static void expect_write(uint8_t value, bool nack)
{
    for (unsigned mask = 128; mask; mask >>= 1) {
        const bool high = (value & mask) != 0;
        expect(high, high);
    }
    expect(true, nack);
}

static void expect_read(uint8_t value, bool nack)
{
    for (unsigned mask = 128; mask; mask >>= 1) {
        expect(true, (value & mask) != 0);
    }
    expect(nack, nack);
}

static void check_lines(unsigned expected_starts, unsigned expected_stops)
{
    assert(starts == expected_starts && stops == expected_stops && sda && scl);
    assert(sample_index == sample_count);
    starts = stops = sample_index = sample_count = 0;
}

int main(void)
{
    uint8_t reply[16];
    size_t count = 0;
    const uint8_t combined[] = {0x76, 1, 2, 0xd0};
    const uint8_t read[] = {0x76, 0, 1};
    const uint8_t write[] = {0x76, 1, 0, 0x55};
    assert(nrios_i2c_command(13, NULL, 0, reply, &count) == 0 && count == 5);
    assert(reply[0] == NRIOS_I2C_SDA && reply[1] == NRIOS_I2C_SCL);
    assert(reply[2] == 16 && reply[3] == 16 && reply[4] == 0 && setup_calls == 0);
    assert(nrios_i2c_command(14, combined, 3, reply, &count) == 3 && setup_calls == 0);
    assert(nrios_i2c_command(14, combined, sizeof(combined), reply, &count) == 10);
    check_lines(0, 0);

    available = true;
    elapsed = UINT32_MAX - 500;
    stretch = 60;
    expect(true, true); // START
    expect_write(0xec, false);
    expect_write(0xd0, false);
    expect(true, true); // Repeated START
    expect_write(0xed, false);
    expect_read(0x60, false);
    expect_read(0xa5, true);
    expect(true, true); // STOP
    assert(nrios_i2c_command(14, combined, sizeof(combined), reply, &count) == 0);
    assert(count == 2 && reply[0] == 0x60 && reply[1] == 0xa5);
    check_lines(2, 1);
    assert(nrios_i2c_command(13, NULL, 0, reply, &count) == 0 && reply[4] == 1);

    expect(true, true);
    expect_write(0xec, true);
    expect(true, true);
    assert(nrios_i2c_command(14, write, sizeof(write), reply, &count) == 16);
    check_lines(1, 1);

    expect(true, false); // SDA held low before START.
    assert(nrios_i2c_command(14, read, sizeof(read), reply, &count) == 15);
    check_lines(0, 0);

    expect(true, true);
    expect(true, false); // Another device drives the first transmitted high bit low.
    assert(nrios_i2c_command(14, write, sizeof(write), reply, &count) == 15);
    check_lines(1, 0);

    stretch = 30000;
    const uint32_t start = elapsed;
    assert(nrios_i2c_command(14, read, sizeof(read), reply, &count) == 17);
    assert(elapsed - start <= 2000080);
    check_lines(0, 0);
    stretch = 0;

    expect(true, true);
    expect_write(0xed, false);
    expect_read(0xc3, true);
    expect(true, true);
    assert(nrios_i2c_command(14, read, sizeof(read), reply, &count) == 0);
    assert(count == 1 && reply[0] == 0xc3);
    check_lines(1, 1);

    uint8_t full[19] = {0x76, 16, 16};
    expect(true, true);
    expect_write(0xec, false);
    for (unsigned index = 0; index < 16; ++index) {
        full[index + 3] = (uint8_t)(0xa0 + index);
        expect_write(full[index + 3], false);
    }
    expect(true, true);
    expect_write(0xed, false);
    for (unsigned index = 0; index < 16; ++index) {
        expect_read((uint8_t)(0x50 + index), index == 15);
    }
    expect(true, true);
    assert(nrios_i2c_command(14, full, sizeof(full), reply, &count) == 0 && count == 16);
    for (unsigned index = 0; index < count; ++index) {
        assert(reply[index] == 0x50 + index);
    }
    check_lines(2, 1);
    assert(setup_calls == 2);
}
