/* Register fixture for the two Xtensa LEDC profiles. */
#include "board.h"
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>

static uint32_t registers[128], gpio_registers[512], iomux_registers[64];
static uint32_t clock_register = 1u << 3;
static uint32_t reset_register = (1u << 11) | (1u << 7);
#undef NRIOS_LEDC_BASE
#undef NRIOS_LEDC_CLOCK_REG
#undef NRIOS_LEDC_RESET_REG
#undef NRIOS_GPIO_BASE
#undef NRIOS_IOMUX_BASE
#define NRIOS_LEDC_BASE registers
#define NRIOS_LEDC_CLOCK_REG (&clock_register)
#define NRIOS_LEDC_RESET_REG (&reset_register)
#define NRIOS_GPIO_BASE gpio_registers
#define NRIOS_IOMUX_BASE iomux_registers
#include "gpio.c"
#include "pwm.c"

int main(void)
{
#if defined(NRIOS_ESP32S3)
    const unsigned pin = 14, channel = 0, timer = 0xa0 / 4, global = 0xd0 / 4;
    const uint32_t timer_config = 0x0209c408, clock_config = 3;
    const unsigned matrix = 0x554 / 4, mux = 0x3c / 4, signal = 73;
#else
    const unsigned pin = 4, channel = 0xa0 / 4, timer = 0x160 / 4, global = 0x190 / 4;
    const uint32_t timer_config = 0x04007d08, clock_config = 1;
    const unsigned matrix = 0x530 / 4, mux = 0x48 / 4, signal = 79;
#endif
    uint8_t reply[5];
    size_t written = 0;
    uint8_t value = 128;
    assert(nrios_pwm_command(15, NULL, 0, reply, &written) == 0 && written == 5);
    assert(reply[0] == pin && le16(reply + 1) == 1000 && reply[3] == 0 && reply[4] == 0);
    assert(nrios_pwm_command(15, &value, 1, reply, &written) == 3);
    assert(nrios_pwm_command(16, NULL, 0, reply, &written) == 3);
    assert(nrios_pwm_command(16, &value, 1, reply, &written) == 10);
    assert(clock_register == (1u << 3));
    assert(reset_register == ((1u << 11) | (1u << 7)));
    assert(gpio_registers[0x24 / 4] == 0 && registers[timer] == 0);

    available = true; // The fixture supplies a GPIO controller with a working latch.
    gpio_registers[NRIOS_GPIO_PIN_OFFSET / 4 + pin] = 0x0c;
    assert(nrios_pwm_command(16, &value, 1, reply, &written) == 0);
    assert(reply[3] == 128 && reply[4] == 1 && registers[channel + 2] == 129u * 16);
    assert(clock_register == ((1u << 3) | (1u << 11)));
    assert(reset_register == (1u << 7));
    assert(registers[global] == clock_config && registers[timer] == timer_config);
    assert(registers[channel] == 0x14 && registers[channel + 1] == 0);
    assert(registers[channel + 3] == 0xc0100400);
    assert(gpio_registers[matrix + pin] == (signal | (1u << 10)));
    assert(iomux_registers[mux] == ((NRIOS_GPIO_MUX << 12) | (2u << 10)));
    assert(gpio_registers[NRIOS_GPIO_PIN_OFFSET / 4 + pin] == 0x08);
    assert(gpio_registers[0x0c / 4] == (1u << pin)); // Low latch.
    assert(gpio_registers[0x24 / 4] == (1u << pin)); // Enable pad output.
    gpio_registers[0x24 / 4] = 0; // Model the write-only register taking effect.
    for (unsigned raw = 0; raw <= 255; ++raw) {
        value = (uint8_t)raw;
        assert(nrios_pwm_command(16, &value, 1, reply, &written) == 0);
        assert(written == 5 && reply[3] == value && reply[4] == 1);
        const unsigned ticks = raw + (raw >= 128);
        assert(registers[channel + 2] == ticks * 16);
        assert(gpio_registers[0x24 / 4] == 0 && registers[timer] == timer_config);
    }
    assert(nrios_pwm_command(15, NULL, 0, reply, &written) == 0 && reply[3] == 255 && reply[4] == 1);
}
