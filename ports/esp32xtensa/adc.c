#include "adc.h"
#include "board.h"
#include "clock.h"
#include "codec.h"

enum {
#if defined(NRIOS_ESP32S3)
    ADC_PIN = 6,
    ADC_CHANNEL = 5,
    RTC_PAD = 6,
    RTC_ENABLE_SHIFT = 10,
    PAD_CONFIG = 0x9c / 4,
    PAD_MUX_RTC = 1u << 19,
    PAD_DIGITAL_MASK = (3u << 17) | (1u << 16) | (1u << 13) | (3u << 27),
    MEAS = 0x0c / 4,
    ATTEN = 0x14 / 4,
    BUSY = 0x40 / 4,
#else
    ADC_PIN = 34,
    ADC_CHANNEL = 6,
    RTC_PAD = 4,
    RTC_ENABLE_SHIFT = 14,
    PAD_CONFIG = 0x80 / 4,
    PAD_MUX_RTC = 1u << 29,
    PAD_DIGITAL_MASK = (3u << 26) | (1u << 25) | (1u << 23),
    MEAS = 0x54 / 4,
    ATTEN = 0x34 / 4,
    BUSY = 0x3c / 4,
#endif
    RAW_BITS = 12,
    HIGH_ATTEN = 3,
    ADC_TIMEOUT = 19,
    DEADLINE = 2 * (NRIOS_CPU_MAX_HZ / 1000),
};

static volatile uint32_t *const sens = (volatile uint32_t *)NRIOS_SENS_BASE;
static volatile uint32_t *const rtc = (volatile uint32_t *)NRIOS_RTC_IO_BASE;
static const uint32_t sw_control = (1u << 31) | (1u << 18);
static const uint32_t start_bit = 1u << 17;
static const uint32_t done_bit = 1u << 16;

static void field(volatile uint32_t *reg, uint32_t mask, uint32_t value)
{
    *reg = (*reg & ~mask) | value;
}

static void adc_power(bool enabled)
{
#if defined(NRIOS_ESP32S3)
    field(sens + 0x3c / 4, 7u << 29, (enabled ? 7u : 2u) << 29);
#else
    field(sens + 0x0c / 4, 3u << 18, (enabled ? 3u : 2u) << 18);
#endif
}

static void prepare(void)
{
#if defined(NRIOS_ESP32S3)
    volatile uint32_t *const gpio = (volatile uint32_t *)NRIOS_GPIO_BASE;
    gpio[0x28 / 4] = 1u << ADC_PIN;
    *(volatile uint32_t *)NRIOS_ADC_CLOCK_REG |= 1u << 28;
    *(volatile uint32_t *)NRIOS_ADC_RESET_REG &= ~(1u << 28);
    sens[0x104 / 4] |= 1u << 30; // Enable the RTC SAR clock.
    sens[0x10 / 4] &= ~(1u << 31); // RTC controller owns ADC1.
    // Configure the ADC1 amplifier bypass and settle counts.
    sens[0x08 / 4] |= 3u << 24;
    sens[0x20 / 4] &= ~(0xfffu << 8);
    sens[0x18 / 4] = 0x00010001u;
    field(sens + 0x1c / 4, 0xffffu << 16, 1u << 16);
#else
    // Select RTC control and native 12-bit data on ADC1.
    field(sens + 0x00 / 4, (3u << 16) | (3u << 27), (3u << 16) | (1u << 28));
    sens[0x2c / 4] |= 3u;
    sens[0x58 / 4] |= 3u << 26; // Software controls the Hall sensor path.
    sens[0x10 / 4] &= ~(0xfffu << 4);
    sens[0x08 / 4] = 0x00010001u;
    field(sens + 0x0c / 4, (3u << 16) | 0xffffu, (2u << 16) | 1u);
#endif
    rtc[0x14 / 4] = 1u << (RTC_PAD + RTC_ENABLE_SHIFT); // Disable RTC output.
    field(rtc + PAD_CONFIG, PAD_DIGITAL_MASK | PAD_MUX_RTC, PAD_MUX_RTC);
    field(sens + ATTEN, 3u << (ADC_CHANNEL * 2), HIGH_ATTEN << (ADC_CHANNEL * 2));
    adc_power(true);
}

static bool sample(uint16_t *out)
{
    prepare();
    const uint32_t control = sw_control | (1u << (19 + ADC_CHANNEL));
    sens[MEAS] = control;
    const uint32_t started = nrios_cycles();
    bool ok = false;
    // ADC1 must be idle before software can launch a fresh conversion.
    while ((sens[BUSY] & (0xffu << 22)) && nrios_cycles() - started < DEADLINE) {}
    if (nrios_cycles() - started < DEADLINE) {
        sens[MEAS] = control | start_bit;
        while (nrios_cycles() - started < DEADLINE) {
            const uint32_t result = sens[MEAS];
            if (result & done_bit) {
                *out = (uint16_t)(result & ((1u << RAW_BITS) - 1u));
                ok = true;
                break;
            }
        }
    }
    sens[MEAS] = sw_control; // Drop the trigger and channel selection.
    adc_power(false);
    return ok;
}

uint8_t nrios_adc_command(uint8_t op, size_t size, uint8_t *output, size_t *written)
{
    if (size) return 3;
    if (op == 17) {
        output[0] = ADC_PIN;
        output[1] = RAW_BITS;
        output[2] = 2; // Internal analog reference.
        *written = 3;
        return 0;
    }
    uint16_t result;
    if (!sample(&result)) return ADC_TIMEOUT;
    put16(output, result);
    *written = 2;
    return 0;
}
