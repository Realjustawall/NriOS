#include "board.h"
#include <assert.h>
#include <stdint.h>

static uint32_t sensors[128], rtc_io[64];
#undef NRIOS_SENS_BASE
#undef NRIOS_RTC_IO_BASE
#define NRIOS_SENS_BASE sensors
#define NRIOS_RTC_IO_BASE rtc_io
#if defined(NRIOS_ESP32S3)
static uint32_t gpio_mmio[16], clock_mmio = 1u << 11, reset_mmio = (1u << 28) | 1u;
#undef NRIOS_GPIO_BASE
#undef NRIOS_ADC_CLOCK_REG
#undef NRIOS_ADC_RESET_REG
#define NRIOS_GPIO_BASE gpio_mmio
#define NRIOS_ADC_CLOCK_REG (&clock_mmio)
#define NRIOS_ADC_RESET_REG (&reset_mmio)
#endif
#include "adc.c"

static uint32_t now, sample_register;
static bool completion, saw_start;

uint32_t nrios_cycles(void)
{
    now += 80;
    if (sensors[MEAS] & (1u << 17)) {
        saw_start = true;
        assert((sensors[MEAS] & (0xfffu << 19)) == (1u << (19 + ADC_CHANNEL)));
#if defined(NRIOS_ESP32S3)
        assert((sensors[0x3c / 4] >> 29) == 7);
#else
        assert(((sensors[0x0c / 4] >> 18) & 3u) == 3);
#endif
        if (completion) sensors[MEAS] |= (1u << 16) | sample_register;
    }
    return now;
}

static void assert_idle(void)
{
    assert(sensors[MEAS] == ((1u << 31) | (1u << 18)));
#if defined(NRIOS_ESP32S3)
    assert((sensors[0x3c / 4] >> 29) == 2);
#else
    assert(((sensors[0x0c / 4] >> 18) & 3u) == 2);
#endif
}

int main(void)
{
    uint8_t output[3];
    size_t written = 0;
    assert(nrios_adc_command(17, 0, output, &written) == 0 && written == 3);
#if defined(NRIOS_ESP32S3)
    assert(output[0] == 6 && ADC_CHANNEL == 5 && PAD_CONFIG == 0x9c / 4);
#else
    assert(output[0] == 34 && ADC_CHANNEL == 6 && PAD_CONFIG == 0x80 / 4);
#endif
    assert(output[1] == 12 && output[2] == 2);
    assert(nrios_adc_command(17, 1, output, &written) == 3);
    assert(nrios_adc_command(18, 1, output, &written) == 3);
    assert(!saw_start && now == 0 && sensors[MEAS] == 0 && rtc_io[PAD_CONFIG] == 0);

    // A stalled ADC never gets a trigger and still powers down.
    sensors[BUSY] = 1u << 22;
    now = UINT32_MAX - 200;
    const uint32_t begin = now;
    assert(nrios_adc_command(18, 0, output, &written) == 19 && !saw_start);
    assert(now - begin <= 480240u);
    assert_idle();

    sensors[BUSY] = 0;
    assert(nrios_adc_command(18, 0, output, &written) == 19 && saw_start);
    assert_idle();

    // Recovery after timeout, including the full raw sample endpoints.
    sensors[ATTEN] = 1;
    rtc_io[PAD_CONFIG] = PAD_DIGITAL_MASK;
    completion = true;
    const uint16_t samples[] = {0, 0x05ac, 0x0fff};
    for (unsigned index = 0; index < sizeof(samples) / sizeof(samples[0]); ++index) {
        sample_register = samples[index];
        assert(nrios_adc_command(18, 0, output, &written) == 0 && written == 2);
        assert(le16(output) == samples[index]);
        assert_idle();
    }
    assert(sensors[ATTEN] == ((3u << (ADC_CHANNEL * 2)) | 1u));
    assert(rtc_io[0x14 / 4] == (1u << (RTC_PAD + RTC_ENABLE_SHIFT)));
    assert(rtc_io[PAD_CONFIG] == PAD_MUX_RTC);
#if defined(NRIOS_ESP32S3)
    assert(gpio_mmio[0x28 / 4] == (1u << 6));
    assert(clock_mmio == ((1u << 28) | (1u << 11)) && reset_mmio == 1u);
#endif
}
