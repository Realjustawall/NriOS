#include "clock.h"
#include "codec.h"
#include "i2c.h"
#include "i2c_modules.h"
#include "tasks.h"
#include "../common/bme280_compensation.h"
#include "ssd1306_font.h"

enum {
    CYCLES_PER_MS_MAX = NRIOS_CPU_MAX_HZ / 1000,
    BME_NVM_COPY = 1,
    BME_MEASURING = 8,
    BME_ID_ERROR = 21,
    BME_TIMEOUT = 23,
    SSD_TIMEOUT = 24,
    WIDTH = 128,
    HEIGHT = 64,
    GLYPH_WIDTH = 8,
    MAX_TEXT = WIDTH / GLYPH_WIDTH,
};

static uint8_t module_exchange(uint8_t address, const uint8_t *tx, size_t tx_len,
                               uint8_t *rx, size_t rx_len)
{
    const uint8_t status = nrios_i2c_exchange(address, tx, tx_len, rx, rx_len);
    if (!status) nrios_task_step();
    return status;
}

static uint8_t bme_read(uint8_t address, uint8_t reg, uint8_t *data, size_t size)
{
    return module_exchange(address, &reg, 1, data, size);
}

static uint8_t bme_write(uint8_t address, uint8_t reg, uint8_t value)
{
    const uint8_t packet[] = {reg, value};
    return module_exchange(address, packet, sizeof(packet), NULL, 0);
}

static uint8_t bme_wait(uint8_t address, uint8_t mask, uint32_t settle)
{
    const uint32_t start = nrios_cycles();
    while (nrios_cycles() - start < settle) nrios_task_step();
    do {
        uint8_t flags;
        const uint8_t status = bme_read(address, 0xf3, &flags, 1);
        if (status) return status;
        if (!(flags & mask)) return 0;
    } while (nrios_cycles() - start < 20u * CYCLES_PER_MS_MAX);
    return BME_TIMEOUT;
}

static uint8_t bme_sample(uint8_t address, uint8_t *output)
{
    uint8_t chip, calibration[26], humidity[7], raw[8];
    uint8_t status = bme_read(address, 0xd0, &chip, 1);
    if (status) return status;
    if (chip != 0x60) return BME_ID_ERROR;
    if ((status = bme_wait(address, BME_NVM_COPY, 0)) ||
        (status = bme_write(address, 0xf4, 0)) ||
        (status = bme_wait(address, BME_MEASURING, 0)) ||
        (status = bme_read(address, 0x88, calibration, 16)) ||
        (status = bme_read(address, 0x98, calibration + 16, 10)) ||
        (status = bme_read(address, 0xe1, humidity, sizeof(humidity)))) return status;
    if (!bme_calibration_valid(calibration)) return BME_INVALID_DATA;

    // Forced conversion with oversampling ×1 for all three measurements.
    if ((status = bme_write(address, 0xf5, 0)) ||
        (status = bme_write(address, 0xf2, 1)) ||
        (status = bme_write(address, 0xf4, 0x25)) ||
        (status = bme_wait(address, BME_MEASURING | BME_NVM_COPY, 10u * CYCLES_PER_MS_MAX)) ||
        (status = bme_read(address, 0xf7, raw, sizeof(raw)))) return status;
    return bme_compensate(calibration, humidity, raw, output);
}

static uint8_t ssd_send(uint8_t address, const uint8_t *packet, size_t size, uint32_t start)
{
    if (nrios_cycles() - start >= 300u * CYCLES_PER_MS_MAX) return SSD_TIMEOUT;
    return module_exchange(address, packet, size, NULL, 0);
}

static uint8_t ssd_page(uint8_t address, unsigned page, const uint8_t *text, size_t length,
                        uint32_t start)
{
    const uint8_t command[] = {0x00, 0xb0u | page, 0x00, 0x10};
    uint8_t status = ssd_send(address, command, sizeof(command), start);
    if (status) return status;
    const unsigned width = length * GLYPH_WIDTH;
    const unsigned left = (WIDTH - width) / 2u;
    const uint8_t invert = page == 0 ? 0xff : 0;
    uint8_t packet[NRIOS_I2C_MAX_BYTES] = {0x40};
    for (unsigned column = 0; column < WIDTH;) {
        size_t size = 1;
        while (column < WIDTH && size < sizeof(packet)) {
            const unsigned offset = column++ - left;
            uint8_t pixel = 0;
            if (offset < width) {
                pixel = ssd1306_font[text[offset / GLYPH_WIDTH] - ' '][offset % GLYPH_WIDTH];
            }
            packet[size++] = pixel ^ invert;
        }
        status = ssd_send(address, packet, size, start);
        if (status) return status;
    }
    return 0;
}

static uint8_t ssd_show(uint8_t address, const uint8_t *text, unsigned first, unsigned second)
{
    static const uint8_t setup[] = {
        0x00, 0xae, 0xd5, 0x80, 0xa8, 0x3f, 0xd3, 0x00, 0x40, 0x8d, 0x14, 0x20, 0x02, 0xa1, 0xc8,
    };
    static const uint8_t panel[] = {
        0x00, 0xda, 0x12, 0x81, 0x7f, 0xd9, 0xf1, 0xdb, 0x40, 0xa4, 0xa6, 0x2e,
    };
    static const uint8_t title[] = "NriOS";
    static const uint8_t on[] = {0x00, 0xaf};
    const uint32_t start = nrios_cycles();
    uint8_t status = ssd_send(address, setup, sizeof(setup), start);
    if (status) return status;
    status = ssd_send(address, panel, sizeof(panel), start);
    if (status) return status;
    for (unsigned page = 0; page < HEIGHT / 8; ++page) {
        const uint8_t *line = NULL;
        size_t length = 0;
        if (page == 0) {
            line = title;
            length = sizeof(title) - 1;
        } else if (page == 2) {
            line = text;
            length = first;
        } else if (page == 4) {
            line = text + first;
            length = second;
        }
        status = ssd_page(address, page, line, length, start);
        if (status) return status;
    }
    return ssd_send(address, on, sizeof(on), start);
}

uint8_t nrios_i2c_module_command(uint8_t op, const uint8_t *input, size_t size,
                                uint8_t *output, size_t *written)
{
    switch (op) {
    case 23:
        if (size) return 3;
        output[0] = 0x76;
        output[1] = 0x77;
        *written = 2;
        return 0;
    case 24: {
        if (size != 1 || (input[0] != 0x76 && input[0] != 0x77)) return 3;
        const uint8_t status = bme_sample(input[0], output);
        if (!status) *written = 12;
        return status;
    }
    case 25:
        if (size) return 3;
        output[0] = 0x3c;
        output[1] = 0x3d;
        output[2] = WIDTH;
        output[3] = HEIGHT;
        output[4] = MAX_TEXT;
        *written = 5;
        return 0;
    case 26:
        if (size < 3 || (input[0] != 0x3c && input[0] != 0x3d) ||
            input[1] > MAX_TEXT || input[2] > MAX_TEXT ||
            size != 3u + input[1] + input[2]) return 3;
        for (size_t index = 3; index < size; ++index) {
            if (input[index] < ' ' || input[index] > '~') return 3;
        }
        *written = 0;
        return ssd_show(input[0], input + 3, input[1], input[2]);
    default:
        return 2;
    }
}
