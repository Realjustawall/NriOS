#ifndef NRIOS_ESP32_GPIO_H
#define NRIOS_ESP32_GPIO_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void nrios_gpio_init(void);
bool nrios_gpio_available(void);
void nrios_gpio_pwm_route(void);
bool nrios_gpio_i2c_init(void);
bool nrios_gpio_spi_init(bool idle_high);
void nrios_gpio_open_drain(unsigned pin, bool release);
void nrios_gpio_drive(unsigned pin, bool high);
bool nrios_gpio_level(unsigned pin);
uint8_t nrios_gpio_command(uint8_t operation, const uint8_t *input, size_t size,
                           uint8_t *output, size_t *written);

#endif
