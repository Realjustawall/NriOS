#ifndef NRIOS_XTENSA_I2C_MODULES_H
#define NRIOS_XTENSA_I2C_MODULES_H

#include <stddef.h>
#include <stdint.h>

uint8_t nrios_i2c_module_command(uint8_t op, const uint8_t *input, size_t size,
                                uint8_t *output, size_t *written);

#endif
