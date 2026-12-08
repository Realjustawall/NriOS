#include "board.h"
#include "clock.h"
#include "codec.h"
#include "gpio.h"
#include "spi.h"

#include <assert.h>

static uint32_t now, last_edge;
static bool available, selected, sck, mosi, idle, trailing, inject_timeout, timed_out;
static unsigned initializations, selects, deselects, edges, samples;
static const uint8_t *tx, *rx;
static size_t bytes;

uint32_t nrios_cycles(void)
{
    now += 40;
    if (inject_timeout && selected && edges == 1) {
        now += 2000000;
        inject_timeout = false;
        timed_out = true;
    }
    return now;
}

bool nrios_gpio_spi_init(bool idle_high)
{
    ++initializations;
    if (!available) return false;
    assert(!selected && idle_high == idle);
    sck = idle_high;
    mosi = false;
    return true;
}

void nrios_gpio_drive(unsigned pin, bool high)
{
    if (pin == NRIOS_SPI_CS) {
        if (!high) {
            assert(!selected && sck == idle);
            assert(now - last_edge >= 240);
            selected = true;
            last_edge = now;
            ++selects;
        } else {
            assert(selected);
            if (timed_out) {
                assert(sck != idle && edges == 1);
            } else {
                assert(sck == idle && edges == bytes * 16 && samples == bytes * 8);
                assert(now - last_edge >= 240);
            }
            selected = false;
            ++deselects;
        }
    } else if (pin == NRIOS_SPI_SCK) {
        if (selected) {
            assert(high != sck && high == (edges % 2 ? idle : !idle));
            assert(now - last_edge >= 240);
            assert(samples == edges / 2 + (!trailing && edges % 2));
            ++edges;
        }
        sck = high;
        last_edge = now;
    } else {
        assert(pin == NRIOS_SPI_MOSI);
        if (selected) assert(sck == (trailing ? !idle : idle));
        mosi = high;
    }
}

bool nrios_gpio_level(unsigned pin)
{
    assert(pin == NRIOS_SPI_MISO && selected && samples < bytes * 8);
    assert(sck == (trailing ? idle : !idle));
    assert(now - last_edge >= 240);
    const unsigned mask = 128u >> (samples % 8);
    assert(mosi == ((tx[samples / 8] & mask) != 0));
    const bool incoming = (rx[samples / 8] & mask) != 0;
    ++samples;
    return incoming;
}

static void prepare(unsigned mode, const uint8_t *request, const uint8_t *incoming, size_t length)
{
    idle = (mode & 2) != 0;
    trailing = (mode & 1) != 0;
    timed_out = false;
    edges = samples = 0;
    tx = request + 1;
    rx = incoming;
    bytes = length;
    assert(!selected);
}

int main(void)
{
    uint8_t output[32], request[33], incoming[32];
    size_t written;
    assert(nrios_spi_command(21, NULL, 0, output, &written) == 0 && written == 9);
    assert(output[0] == NRIOS_SPI_SCK && output[1] == NRIOS_SPI_MOSI);
    assert(output[2] == NRIOS_SPI_MISO && output[3] == NRIOS_SPI_CS);
    assert(output[4] == 32 && le32(output + 5) == 500000);
    assert(nrios_spi_command(21, (const uint8_t[]){0}, 1, output, &written) == 3);
    assert(nrios_spi_command(22, (const uint8_t[]){4, 0}, 2, output, &written) == 3);
    assert(nrios_spi_command(22, (const uint8_t[]){0}, 1, output, &written) == 3);
    assert(nrios_spi_command(22, (const uint8_t[34]){0}, 34, output, &written) == 3);
    assert(initializations == 0);
    assert(nrios_spi_command(22, (const uint8_t[]){0, 0}, 2, output, &written) == 10);
    assert(initializations == 1 && !selected && selects == 0);

    available = true;
    now = UINT32_MAX - 500;
    for (unsigned index = 0; index < 32; ++index) {
        request[index + 1] = (uint8_t)(0xa6u + index * 53);
        incoming[index] = (uint8_t)(0x39u - index * 19);
    }
    for (unsigned mode = 0; mode < 4; ++mode) {
        request[0] = (uint8_t)mode;
        prepare(mode, request, incoming, 32);
        assert(nrios_spi_command(22, request, sizeof(request), output, &written) == 0);
        assert(written == 32 && !selected && !mosi && sck == idle);
        for (unsigned i = 0; i < written; ++i) assert(output[i] == incoming[i]);
    }
    assert(initializations == 2 && selects == 4 && deselects == 4);

    request[0] = 3;
    prepare(3, request, incoming, 1);
    inject_timeout = true;
    assert(nrios_spi_command(22, request, 2, output, &written) == 20);
    assert(timed_out && !selected && sck == idle && !mosi);
    assert(selects == 5 && deselects == 5);
    prepare(3, request, incoming, 1);
    assert(nrios_spi_command(22, request, 2, output, &written) == 0);
    assert(written == 1 && output[0] == incoming[0]);
    assert(selects == 6 && deselects == 6 && initializations == 2);
}
