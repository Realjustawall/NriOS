/* AVR implementation of the BME280 forced-sample protocol in
 * ports/common/bme280.rs, using the existing TWI transaction driver. */
#include <util/delay.h>
#include "../common/bme280_compensation.h"

enum {
    BME_CHIP_ID = 0xd0, BME_STATUS = 0xf3, BME_CTRL_HUM = 0xf2,
    BME_CTRL_MEAS = 0xf4, BME_CONFIG = 0xf5, BME_DATA = 0xf7,
    BME_NVM_COPY = 1, BME_MEASURING = 8,
    BME_WRONG_CHIP = 21, BME_TIMEOUT = 23,
};

static uint8_t bme_read(uint8_t address, uint8_t reg, uint8_t *bytes, uint8_t count) {
    return twi_transfer(address, &reg, 1, bytes, count);
}

static uint8_t bme_write(uint8_t address, uint8_t reg, uint8_t value) {
    const uint8_t message[] = {reg, value};
    return twi_transfer(address, message, sizeof(message), NULL, 0);
}

static uint8_t bme_wait(uint8_t address, uint8_t mask, uint8_t attempts) {
    for (uint8_t i = 0; i < attempts; ++i) {
        uint8_t state;
        uint8_t error = bme_read(address, BME_STATUS, &state, 1);
        if (error) return error;
        if (!(state & mask)) return 0;
        _delay_ms(1);
    }
    return BME_TIMEOUT;
}

// Keep the compensation call's scratch space out of the main loop frame.
__attribute__((noinline))
static uint8_t bme_sample(uint8_t address, uint8_t *reply) {
    uint8_t chip;
    uint8_t error = bme_read(address, BME_CHIP_ID, &chip, 1);
    if (error) return error;
    if (chip != 0x60) return BME_WRONG_CHIP;

    uint8_t coefficients[26], humidity_coefficients[7], raw[8];
    if ((error = bme_wait(address, BME_NVM_COPY, 20))
        || (error = bme_write(address, BME_CTRL_MEAS, 0))
        || (error = bme_wait(address, BME_MEASURING, 20))
        || (error = bme_read(address, 0x88, coefficients, 16))
        || (error = bme_read(address, 0x98, coefficients + 16, 10))
        || (error = bme_read(address, 0xe1, humidity_coefficients, 7))) return error;
    if (!bme_calibration_valid(coefficients)) return BME_INVALID_DATA;

    if ((error = bme_write(address, BME_CONFIG, 0))
        || (error = bme_write(address, BME_CTRL_HUM, 1))
        || (error = bme_write(address, BME_CTRL_MEAS, 0x25))) return error;
    _delay_ms(10); // The ×1 forced conversion can take 9.3 ms.
    if ((error = bme_wait(address, BME_MEASURING | BME_NVM_COPY, 10))
        || (error = bme_read(address, BME_DATA, raw, sizeof(raw)))) return error;

    return bme_compensate(coefficients, humidity_coefficients, raw, reply);
}

static uint16_t bme280_command(uint8_t op, uint8_t *data, uint16_t length) {
    if (op == 23 && !length) {
        data[0] = 0;
        data[1] = 0x76;
        data[2] = 0x77;
        return 3;
    }
    if (op != 24 || length != 1 || (data[0] != 0x76 && data[0] != 0x77)) {
        data[0] = 3;
        return 1;
    }
    data[0] = bme_sample(data[0], data + 1);
    return data[0] ? 1 : 13;
}
