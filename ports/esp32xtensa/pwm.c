#include "board.h"
#include "codec.h"
#include "gpio.h"
#include "pwm.h"

enum {
#if defined(NRIOS_ESP32S3)
    CHANNEL = 0x00 / 4,
    TIMER = 0xa0 / 4,
    GLOBAL = 0xd0 / 4,
    CLOCK_SELECT = 3, // 40 MHz XTAL.
    CLOCK_HZ = 40000000,
    DIV_SHIFT = 4,
    TIMER_RESET = 1u << 23,
    TIMER_UPDATE = 1u << 25,
#else
    CHANNEL = 0xa0 / 4,
    TIMER = 0x160 / 4,
    GLOBAL = 0x190 / 4,
    CLOCK_SELECT = 1, // Global APB selection permits the timer's 1 MHz REF_TICK.
    CLOCK_HZ = 1000000,
    DIV_SHIFT = 5,
    TIMER_RESET = 1u << 24,
    TIMER_UPDATE = 1u << 26,
#endif
    PWM_HZ = 1000,
    DUTY_BITS = 8,
    PWM_PERIOD = 1u << DUTY_BITS,
    // The divider has eight fractional bits, matching the 8-bit PWM period.
    TIMER_DIVIDER = CLOCK_HZ / PWM_HZ,
    CHANNEL_ENABLE = 1u << 2,
    CHANNEL_UPDATE = 1u << 4,
    LEDC_CLOCK = 1u << 11,
};

static volatile uint32_t *const ledc = (volatile uint32_t *)NRIOS_LEDC_BASE;
static volatile uint32_t *const clock_enable = (volatile uint32_t *)NRIOS_LEDC_CLOCK_REG;
static volatile uint32_t *const reset_enable = (volatile uint32_t *)NRIOS_LEDC_RESET_REG;
static bool active;
static uint8_t duty;

static bool prepare(void)
{
    if (!nrios_gpio_available()) return false;
    *clock_enable |= LEDC_CLOCK;
    *reset_enable &= ~LEDC_CLOCK;
    ledc[GLOBAL] = CLOCK_SELECT;
    ledc[CHANNEL] = 0; // Channel 0, timer 0 and idle low until duty is ready.
    ledc[CHANNEL + 1] = 0; // HPOINT.
    const uint32_t config = (TIMER_DIVIDER << DIV_SHIFT) | DUTY_BITS;
    ledc[TIMER] = config | TIMER_RESET | TIMER_UPDATE;
    ledc[TIMER] = config | TIMER_UPDATE;
    const uint32_t mask = (0x3ffffu << DIV_SHIFT) | ((1u << DIV_SHIFT) - 1u);
    return (ledc[TIMER] & mask) == config;
}

static void apply(uint8_t value)
{
    const uint32_t ticks = ((uint32_t)value * PWM_PERIOD + 127u) / 255u;
    ledc[CHANNEL + 2] = ticks << 4; // Four fractional duty bits.
    // Start the duty update with a zero-sized fade step.
    ledc[CHANNEL + 3] = (1u << 31) | (1u << 30) | (1u << 20) | (1u << 10);
    ledc[CHANNEL] = CHANNEL_ENABLE | CHANNEL_UPDATE;
}

uint8_t nrios_pwm_command(uint8_t op, const uint8_t *input, size_t size,
                          uint8_t *output, size_t *written)
{
    if (op == 15) {
        if (size) return 3;
    } else {
        if (size != 1) return 3;
        if (!active && !prepare()) return 10;
        apply(input[0]);
        if (!active) {
            nrios_gpio_pwm_route();
            active = true;
        }
        duty = input[0];
    }
    output[0] = NRIOS_PWM_PIN;
    put16(output + 1, PWM_HZ);
    output[3] = duty;
    output[4] = active;
    *written = 5;
    return 0;
}
