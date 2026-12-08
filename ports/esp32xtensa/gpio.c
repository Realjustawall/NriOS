#include "board.h"
#include "gpio.h"

#include <stdbool.h>

enum {
    PIN_COUNT = 2,
    GPIO_LIST = 6,
    GPIO_CONFIGURE = 7,
    GPIO_WRITE = 8,
    UNUSED = 0,
    INPUT = 1,
    OUTPUT = 2,
    FLOATING = 0,
    PULL_UP = 1,
    PULL_DOWN = 2,
};

static volatile uint32_t *const gpio = (volatile uint32_t *)NRIOS_GPIO_BASE;
static volatile uint32_t *const iomux = (volatile uint32_t *)NRIOS_IOMUX_BASE;
static const uint8_t pins[PIN_COUNT] = NRIOS_GPIO_PINS;
static const uint8_t mux_offset[PIN_COUNT] = NRIOS_IOMUX_OFFSETS;

struct Config {
    uint8_t mode;
    uint8_t initial;
    uint8_t pull;
};

static struct Config configs[PIN_COUNT];
static bool available;

void nrios_gpio_drive(unsigned pin, bool high)
{
    gpio[(high ? 0x08 : 0x0c) / 4] = 1u << pin;
}

static void matrix_output(unsigned pin)
{
    gpio[NRIOS_GPIO_MATRIX_OFFSET / 4 + pin] = 256u | (1u << 10);
}

static void push_pull(unsigned pin)
{
    gpio[NRIOS_GPIO_PIN_OFFSET / 4 + pin] &= ~(1u << 2);
}

static void configure(unsigned index)
{
    const unsigned pin = pins[index];
    const struct Config config = configs[index];
    const uint32_t mask = 1u << pin;
    gpio[0x28 / 4] = mask; // Disable the driver before changing the pad.
    uint32_t mux = NRIOS_GPIO_MUX << 12; // IO_MUX GPIO function.
    if (config.mode == INPUT) {
        mux |= 1u << 9;
        if (config.pull == PULL_UP) {
            mux |= 1u << 8;
        } else if (config.pull == PULL_DOWN) {
            mux |= 1u << 7;
        }
    }
    iomux[mux_offset[index] / 4] = mux | (2u << 10);
    if (config.mode == OUTPUT) {
        matrix_output(pin);
        nrios_gpio_drive(pin, config.initial);
        gpio[0x24 / 4] = mask;
    }
}

void nrios_gpio_init(void)
{
    for (unsigned index = 0; index < PIN_COUNT; ++index) {
        configure(index);
    }
    // Probe the latch while its output driver is disabled. Some ESP32 QEMU
    // releases expose the GPIO address window without implementing the latch.
    const uint32_t mask = 1u << pins[0];
    nrios_gpio_drive(pins[0], true);
    const bool set = (gpio[0x04 / 4] & mask) != 0;
    nrios_gpio_drive(pins[0], false);
    available = set && (gpio[0x04 / 4] & mask) == 0;
}

bool nrios_gpio_available(void)
{
    return available;
}

void nrios_gpio_pwm_route(void)
{
    const uint32_t mask = 1u << NRIOS_PWM_PIN;
    gpio[0x28 / 4] = mask;
    nrios_gpio_drive(NRIOS_PWM_PIN, false);
    push_pull(NRIOS_PWM_PIN);
    gpio[NRIOS_GPIO_MATRIX_OFFSET / 4 + NRIOS_PWM_PIN] = NRIOS_PWM_MATRIX_SIGNAL | (1u << 10);
    iomux[NRIOS_PWM_PIN_MUX / 4] = (NRIOS_GPIO_MUX << 12) | (2u << 10);
    gpio[0x24 / 4] = mask;
}

bool nrios_gpio_i2c_init(void)
{
    if (!available) return false;
    const uint32_t mask = (1u << NRIOS_I2C_SDA) | (1u << NRIOS_I2C_SCL);
    gpio[0x28 / 4] = mask;
    gpio[0x0c / 4] = mask;
    matrix_output(NRIOS_I2C_SDA);
    matrix_output(NRIOS_I2C_SCL);
    const uint32_t mux = (NRIOS_GPIO_MUX << 12) | (2u << 10) | (1u << 9);
    iomux[NRIOS_I2C_SDA_MUX / 4] = mux;
    iomux[NRIOS_I2C_SCL_MUX / 4] = mux;
    return true;
}

bool nrios_gpio_spi_init(bool idle_high)
{
    if (!available) return false;
    const uint32_t outputs = (1u << NRIOS_SPI_CS) | (1u << NRIOS_SPI_SCK) | (1u << NRIOS_SPI_MOSI);
    gpio[0x28 / 4] = outputs | (1u << NRIOS_SPI_MISO);
    nrios_gpio_drive(NRIOS_SPI_CS, true);
    nrios_gpio_drive(NRIOS_SPI_SCK, idle_high);
    nrios_gpio_drive(NRIOS_SPI_MOSI, false);
    push_pull(NRIOS_SPI_CS);
    push_pull(NRIOS_SPI_SCK);
    push_pull(NRIOS_SPI_MOSI);
    matrix_output(NRIOS_SPI_CS);
    matrix_output(NRIOS_SPI_SCK);
    matrix_output(NRIOS_SPI_MOSI);
    const uint32_t mux = (NRIOS_GPIO_MUX << 12) | (2u << 10);
    iomux[NRIOS_SPI_CS_MUX / 4] = mux;
    iomux[NRIOS_SPI_SCK_MUX / 4] = mux;
    iomux[NRIOS_SPI_MOSI_MUX / 4] = mux;
    iomux[NRIOS_SPI_MISO_MUX / 4] = mux | (1u << 9);
    gpio[0x24 / 4] = outputs;
    return true;
}

void nrios_gpio_open_drain(unsigned pin, bool release)
{
    // The output latch stays low. Disabling the driver lets the pull-up
    // release the line without actively driving it high.
    gpio[(release ? 0x28 : 0x24) / 4] = 1u << pin;
}

bool nrios_gpio_level(unsigned pin)
{
    return (gpio[0x3c / 4] & (1u << pin)) != 0;
}

static int pin_index(uint8_t pin)
{
    for (unsigned index = 0; index < PIN_COUNT; ++index) {
        if (pins[index] == pin) {
            return (int)index;
        }
    }
    return -1;
}

uint8_t nrios_gpio_command(uint8_t operation, const uint8_t *input, size_t size,
                           uint8_t *output, size_t *written)
{
    if (!available) {
        return 2;
    }
    if (operation == GPIO_LIST) {
        if (size != 0) {
            return 3;
        }
    } else {
        const int configure_request = operation == GPIO_CONFIGURE;
        if (size != (configure_request ? 4u : 2u)) {
            return 3;
        }
        const int index = pin_index(input[0]);
        if (index < 0) {
            return 10;
        }
        if (configure_request) {
            const struct Config config = {input[1], input[2], input[3]};
            if (config.mode > OUTPUT || config.initial > 1 || config.pull > PULL_DOWN ||
                (config.mode != OUTPUT && config.initial) || (config.mode != INPUT && config.pull)) {
                return 3;
            }
            configs[index] = config;
            configure((unsigned)index);
        } else {
            if (input[1] > 1) {
                return 3;
            }
            if (configs[index].mode != OUTPUT) {
                return 10;
            }
            nrios_gpio_drive(pins[index], input[1]);
        }
    }

    output[0] = PIN_COUNT;
    const uint32_t sampled = gpio[0x3c / 4];
    const uint32_t latched = gpio[0x04 / 4];
    for (unsigned index = 0; index < PIN_COUNT; ++index) {
        uint8_t *row = output + 1 + index * 5;
        const struct Config config = configs[index];
        const uint32_t mask = 1u << pins[index];
        row[0] = pins[index];
        row[1] = config.mode;
        row[2] = config.initial;
        row[3] = config.pull;
        row[4] = config.mode == OUTPUT ? (latched & mask) != 0 :
                 config.mode == INPUT && (sampled & mask) != 0;
    }
    *written = 1 + PIN_COUNT * 5;
    return 0;
}
