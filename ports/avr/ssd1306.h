/* SSD1306 128x64 status display over AVR TWI. */
#include "ssd1306_font.h"

#define SSD_WIDTH 128u
#define SSD_HEIGHT 64u
#define SSD_TEXT_MAX (SSD_WIDTH / 8u)
#define SSD_TIMEOUT_TICKS 18750u // 300 ms at 16 MHz, divided by 256.
#define SSD_PAGE_BYTES (TWI_MAX_BYTES - 1u)

static const uint8_t ssd_setup[] PROGMEM = {
    0x00, 0xae, 0xd5, 0x80, 0xa8, 0x3f, 0xd3, 0x00, 0x40, 0x8d, 0x14, 0x20, 0x02, 0xa1, 0xc8,
};
static const uint8_t ssd_panel[] PROGMEM = {
    0x00, 0xda, 0x12, 0x81, 0x7f, 0xd9, 0xf1, 0xdb, 0x40, 0xa4, 0xa6, 0x2e,
};
static const uint8_t ssd_title[] PROGMEM = {'N', 'r', 'i', 'O', 'S'};

static uint8_t ssd_send(uint8_t address, const uint8_t *packet, uint8_t count) {
    if (TCNT1 >= SSD_TIMEOUT_TICKS) return 24;
    return twi_transfer(address, packet, count, NULL, 0);
}

static uint8_t ssd_page(uint8_t address, uint8_t page, const uint8_t *text, uint8_t length,
                        uint8_t *packet) {
    packet[0] = 0x00;
    packet[1] = 0xb0u | page;
    packet[2] = 0x00;
    packet[3] = 0x10;
    uint8_t status = ssd_send(address, packet, 4);
    if (status) return status;

    const uint8_t inverse = page == 0 ? 0xff : 0;
    const uint8_t width = length * 8u;
    const uint8_t left = (SSD_WIDTH - width) / 2u;
    packet[0] = 0x40;
    for (uint8_t column = 0; column < SSD_WIDTH;) {
        uint8_t count = 0;
        while (count < SSD_PAGE_BYTES && column < SSD_WIDTH) {
            uint8_t pixel = 0;
            const uint8_t relative = column - left;
            if (relative < width) {
                uint8_t index = relative / 8u;
                uint8_t letter = page == 0 ? pgm_read_byte_near(ssd_title + index) : text[index];
                pixel = pgm_read_byte_near(&ssd1306_font[letter - 0x20][relative % 8u]);
            }
            packet[++count] = pixel ^ inverse;
            ++column;
        }
        status = ssd_send(address, packet, count + 1u);
        if (status) return status;
    }
    return 0;
}

static uint8_t ssd_show(uint8_t address, const uint8_t *text, uint8_t first, uint8_t second) {
    uint8_t packet[TWI_MAX_BYTES];

    memcpy_P(packet, ssd_setup, sizeof(ssd_setup));
    uint8_t status = ssd_send(address, packet, sizeof(ssd_setup));
    if (status) return status;
    memcpy_P(packet, ssd_panel, sizeof(ssd_panel));
    status = ssd_send(address, packet, sizeof(ssd_panel));
    if (status) return status;
    for (uint8_t page = 0; page < SSD_HEIGHT / 8u; ++page) {
        uint8_t count = 0;
        const uint8_t *line = NULL;
        switch (page) {
        case 0:
            count = sizeof(ssd_title);
            break;
        case 2:
            line = text;
            count = first;
            break;
        case 4:
            line = text + first;
            count = second;
            break;
        }
        status = ssd_page(address, page, line, count, packet);
        if (status) return status;
    }
    packet[0] = 0x00;
    packet[1] = 0xaf;
    return ssd_send(address, packet, 2);
}

static uint16_t ssd1306_command(uint8_t op, uint8_t *data, uint16_t length) {
    if (op == 25 && !length) {
        data[0] = 0;
        data[1] = 0x3c;
        data[2] = 0x3d;
        data[3] = SSD_WIDTH;
        data[4] = SSD_HEIGHT;
        data[5] = SSD_TEXT_MAX;
        return 6;
    }
    if (op != 26 || length < 3 || (data[0] != 0x3c && data[0] != 0x3d)
        || data[1] > SSD_TEXT_MAX || data[2] > SSD_TEXT_MAX
        || length != 3u + data[1] + data[2]) {
        data[0] = 3;
        return 1;
    }
    for (uint8_t i = 3; i < length; ++i) {
        if (data[i] < 0x20 || data[i] > 0x7e) {
            data[0] = 3;
            return 1;
        }
    }

    // Management runs between native dispatches. Timer1 is stopped here
    // and is reconfigured for each native dispatch.
    TCCR1A = 0;
    TCNT1 = 0;
    TCCR1B = _BV(CS12);
    data[0] = ssd_show(data[0], data + 3, data[1], data[2]);
    TCCR1B = 0;
    return 1;
}
