#ifndef NRIOS_XTENSA_SPI_FLASH_H
#define NRIOS_XTENSA_SPI_FLASH_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

bool nrios_flash_detect(void);
bool nrios_flash_read(uint32_t address, uint8_t *data, size_t size);
bool nrios_flash_write(uint32_t address, const uint8_t *data, size_t size);
bool nrios_flash_erase(uint32_t address);

#endif
