#ifndef NRIOS_XTENSA_PWM_H
#define NRIOS_XTENSA_PWM_H

#include <stddef.h>
#include <stdint.h>

uint8_t nrios_pwm_command(uint8_t op, const uint8_t *input, size_t size,
                          uint8_t *output, size_t *written);

#endif
