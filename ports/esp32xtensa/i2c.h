#ifndef NRIOS_XTENSA_I2C_H
#define NRIOS_XTENSA_I2C_H

#include <stddef.h>
#include <stdint.h>

enum { NRIOS_I2C_MAX_BYTES = 16 };

uint8_t nrios_i2c_exchange(uint8_t address, const uint8_t *tx, size_t tx_len,
                           uint8_t *rx, size_t rx_len);
uint8_t nrios_i2c_command(uint8_t op, const uint8_t *input, size_t size,
                          uint8_t *output, size_t *written);

#endif
