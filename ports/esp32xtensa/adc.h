#ifndef NRIOS_XTENSA_ADC_H
#define NRIOS_XTENSA_ADC_H

#include <stddef.h>
#include <stdint.h>

uint8_t nrios_adc_command(uint8_t op, size_t size, uint8_t *output, size_t *written);

#endif
