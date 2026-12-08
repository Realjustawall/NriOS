#ifndef NRIOS_XTENSA_SPI_H
#define NRIOS_XTENSA_SPI_H

#include <stddef.h>
#include <stdint.h>

uint8_t nrios_spi_command(uint8_t op, const uint8_t *input, size_t size,
                          uint8_t *output, size_t *written);

#endif
