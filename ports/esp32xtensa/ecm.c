#include "codec.h"
#include "ecm.h"

enum {
    SECURE_BOOT = 1u << 0,
    PAD_JTAG_DISABLED = 1u << 2,
    FLASH_ENCRYPTION = 1u << 7,
    USB_JTAG_DISABLED = 1u << 8,
    SOFT_JTAG_DISABLED = 1u << 9,
};

static bool odd_count(uint32_t bits)
{
    bits ^= bits >> 4;
    bits ^= bits >> 2;
    bits ^= bits >> 1;
    return (bits & 1u) != 0;
}

void nrios_ecm_report(uint8_t output[NRIOS_ECM_REPORT_SIZE])
{
    // Read only the documented block 0 shadow registers containing policy
    // flags. The read path does not issue eFuse controller commands.
#if defined(NRIOS_ESP32S3)
    const volatile uint32_t *const efuse = (const volatile uint32_t *)0x60007000;
    const uint32_t repeat0 = efuse[0x30 / 4];
    const uint32_t repeat1 = efuse[0x34 / 4];
    const uint32_t repeat2 = efuse[0x38 / 4];
    const uint8_t source = 8;
    const uint16_t known = SECURE_BOOT | PAD_JTAG_DISABLED | FLASH_ENCRYPTION |
                           USB_JTAG_DISABLED | SOFT_JTAG_DISABLED;
    const uint16_t set = ((repeat2 & (1u << 20)) ? SECURE_BOOT : 0)
        | ((repeat0 & (1u << 19)) ? PAD_JTAG_DISABLED : 0)
        | (odd_count((repeat1 >> 18) & 7u) ? FLASH_ENCRYPTION : 0)
        | ((repeat2 & (1u << 22)) ? USB_JTAG_DISABLED : 0)
        | (odd_count((repeat0 >> 16) & 7u) ? SOFT_JTAG_DISABLED : 0);
#else
    const volatile uint32_t *const efuse = (const volatile uint32_t *)0x3ff5a000;
    const uint32_t word0 = efuse[0x00 / 4];
    const uint32_t word6 = efuse[0x18 / 4];
    const uint8_t source = 7;
    const uint16_t known = SECURE_BOOT | PAD_JTAG_DISABLED | FLASH_ENCRYPTION;
    // ABS_DONE_0 and ABS_DONE_1 denote the two secure-boot enable fuses.
    const uint16_t set = ((word6 & (3u << 4)) ? SECURE_BOOT : 0)
        | ((word6 & (1u << 6)) ? PAD_JTAG_DISABLED : 0)
        | (odd_count((word0 >> 20) & 0x7fu) ? FLASH_ENCRYPTION : 0);
#endif
    output[0] = 1;
    output[1] = source;
    put16(output + 2, known);
    put16(output + 4, set);
    output[6] = 0;
    output[7] = 0;
}

#if defined(NRIOS_ESP32S3) || defined(NRIOS_LX6_JOURNAL)
bool nrios_ecm_plain_flash(void)
{
    uint8_t report[NRIOS_ECM_REPORT_SIZE];
    nrios_ecm_report(report);
    return (le16(report + 4) & (SECURE_BOOT | FLASH_ENCRYPTION)) == 0;
}
#endif
