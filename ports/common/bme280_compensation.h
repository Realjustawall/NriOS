#ifndef NRIOS_BME280_COMPENSATION_H
#define NRIOS_BME280_COMPENSATION_H

/* Integer compensation shared by the C board adapters.
 * Include after the adapter's little-endian codec. */
#include <stdbool.h>
#include <stdint.h>

enum { BME_INVALID_DATA = 22 };

static bool bme_calibration_valid(const uint8_t coefficients[26])
{
    const uint16_t t1 = le16(coefficients);
    const uint16_t p1 = le16(coefficients + 6);
    if (!t1 || !p1) return false;
    if (t1 == UINT16_MAX && p1 == UINT16_MAX) {
        uint8_t index = 0;
        while (index < 26 && coefficients[index] == 0xff) ++index;
        if (index == 26) return false;
    }
    return true;
}

static int64_t bme_raw20(const uint8_t *bytes) {
    return ((uint32_t)bytes[0] << 12) | ((uint16_t)bytes[1] << 4) | (bytes[2] >> 4);
}

static int64_t bme_signed(const uint8_t *bytes) {
    return (int16_t)le16(bytes);
}

static int64_t bme_signed12(uint16_t value) {
    return (int16_t)(value ^ 0x800u) - 0x800;
}

static uint8_t bme_pressure(int64_t raw, int64_t fine, const uint8_t *c, uint32_t *pascals) {
    const int64_t delta = fine - 128000;
    const int64_t square = delta * delta;
    const int64_t offset = square * bme_signed(c + 16)
        + delta * bme_signed(c + 14) * 131072L + bme_signed(c + 12) * (INT64_C(1) << 35);
    const int64_t gain = ((square * bme_signed(c + 10)) >> 8)
        + delta * bme_signed(c + 8) * 4096;
    const int64_t gain_base = (INT64_C(1) << 47) + gain;
    if (gain_base <= 0) return BME_INVALID_DATA;
    const uint64_t divisor = ((uint64_t)gain_base * le16(c + 6)) >> 33;
    const int64_t numerator = (1048576L - raw) * (INT64_C(1) << 31) - offset;
    if (!divisor || numerator <= 0) return BME_INVALID_DATA;

    // Split the exact positive quotient before multiplying by 3125.
    // Reject implausible pressure intermediates before compensating further.
    const uint64_t max_linear = UINT64_C(1) << 36;
    const uint64_t integral = (uint64_t)numerator / divisor;
    if (integral > max_linear / 3125u) return BME_INVALID_DATA;
    const int64_t linear = integral * 3125u + ((uint64_t)numerator % divisor) * 3125u / divisor;
    if (linear > (int64_t)max_linear) return BME_INVALID_DATA;
    const int64_t reduced = linear >> 13;
    const int64_t correction = (bme_signed(c + 22) * reduced * reduced) >> 25;
    const int64_t scaled = ((linear + correction + ((bme_signed(c + 20) * linear) >> 19)) >> 8)
        + bme_signed(c + 18) * 16;
    const int64_t rounded = (scaled + 128) >> 8;
    if (rounded < 30000L || rounded > 110000L) return BME_INVALID_DATA;
    *pascals = rounded;
    return 0;
}

static uint32_t bme_humidity(uint16_t raw, int64_t fine, uint8_t h1, const uint8_t *h) {
    const int64_t h4 = bme_signed12(((uint16_t)h[3] << 4) | (h[4] & 15u));
    const int64_t h5 = bme_signed12(((uint16_t)h[5] << 4) | (h[4] >> 4));
    const int64_t delta = fine - 76800;
    const int64_t reading = (((int64_t)raw << 14) - h4 * 1048576L - h5 * delta + 16384) >> 15;
    const int64_t correction = (delta * (int8_t)h[6]) >> 10;
    const int64_t sensitivity = ((correction * (((delta * h[2]) >> 11) + 32768L)) >> 10)
        + 2097152L;
    const int64_t combined = reading * ((sensitivity * bme_signed(h) + 8192) >> 14);
    const int64_t reduced = combined >> 15;
    const int64_t compensated = combined - (((reduced * reduced >> 7) * h1) >> 4);
    if (compensated <= 0) return 0;
    if (compensated >= 419430400L) return 100000L;
    return ((uint32_t)(compensated >> 12) * 1000u + 512u) / 1024u;
}

static uint8_t bme_compensate(const uint8_t coefficients[26],
                              const uint8_t humidity_coefficients[7],
                              const uint8_t raw[8], uint8_t *reply)
{
    const uint16_t t1 = le16(coefficients);
    const int64_t pressure = bme_raw20(raw);
    const int64_t temperature = bme_raw20(raw + 3);
    const uint16_t humidity = ((uint16_t)raw[6] << 8) | raw[7];
    if (pressure == 0x80000L || temperature == 0x80000L || humidity == 0x8000u) {
        return BME_INVALID_DATA;
    }
    const int64_t delta = (temperature >> 4) - t1;
    const int64_t fine = (((temperature >> 3) - 2L * t1) * bme_signed(coefficients + 2)) / 2048
        + ((delta * delta / 4096) * bme_signed(coefficients + 4)) / 16384;
    const int64_t centi_c = (fine * 5 + 128) >> 8;
    if (centi_c < -4000 || centi_c > 8500) return BME_INVALID_DATA;

    uint32_t pascals;
    const uint8_t error = bme_pressure(pressure, fine, coefficients, &pascals);
    if (error) return error;
    put32(reply, (uint32_t)centi_c);
    put32(reply + 4, pascals);
    put32(reply + 8, bme_humidity(humidity, fine, coefficients[25], humidity_coefficients));
    return 0;
}

#endif
