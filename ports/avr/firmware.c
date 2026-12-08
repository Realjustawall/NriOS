/* Arduino Nano and Mega adapter using the AVR-GCC device CRT and SPM ABI. */
#include <avr/boot.h>
#include <avr/interrupt.h>
#include <avr/io.h>
#include <avr/pgmspace.h>
#include <avr/wdt.h>
#include <setjmp.h>
#include <stdint.h>
#include <string.h>

#define STORE_BASE 0x6000u
#define BANK_SIZE (SPM_PAGESIZE * 4u)
#define SLOTS 2u
#define CODE_MAX 384u
#define APP_HEADER 48u
#define MAX_PAYLOAD (APP_HEADER + CODE_MAX)
#define STACK_MAX 256u
#define FRAME_HEADER 6u
#define REG_HEADER 16u
#define FLAG 0x7eu
#define ESC 0x7du

#if defined(__AVR_ATmega328P__)
#define ARCH_ID 2u
#elif defined(__AVR_ATmega2560__)
#define ARCH_ID 3u
#else
#error "Unsupported Nano AVR target"
#endif

static uint8_t frame[FRAME_HEADER + MAX_PAYLOAD + 4];
static uint8_t page[SPM_PAGESIZE];
static uint8_t header[APP_HEADER];

typedef struct {
    uint32_t generation;
    uint32_t id;
    uint16_t address;
    uint16_t length;
    uint8_t bank;
} Record;

static uint16_t le16(const uint8_t *p) {
    return (uint16_t)p[0] | ((uint16_t)p[1] << 8);
}

static uint32_t le32(const uint8_t *p) {
    return (uint32_t)le16(p) | ((uint32_t)le16(p + 2) << 16);
}

static void put16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

static void put32(uint8_t *p, uint32_t v) {
    put16(p, (uint16_t)v);
    put16(p + 2, (uint16_t)(v >> 16));
}

static uint32_t crc_byte(uint32_t state, uint8_t byte) {
    state ^= byte;
    for (uint8_t index = 0; index < 8; ++index) {
        state = (state >> 1) ^ ((state & 1) ? 0xedb88320UL : 0);
    }
    return state;
}

static uint32_t crc_ram(const uint8_t *bytes, uint16_t length) {
    uint32_t state = UINT32_MAX;
    while (length--) {
        state = crc_byte(state, *bytes++);
    }
    return ~state;
}

static uint32_t crc_flash(uint16_t address, uint16_t length) {
    uint32_t state = UINT32_MAX;
    while (length--) {
        state = crc_byte(state, pgm_read_byte_near(address++));
    }
    return ~state;
}

#include "gpio.h"
#include "analog.h"
#include "spi.h"
#include "twi.h"
#include "bme280.h"
#include "ssd1306.h"

static uint8_t package_header(const uint8_t *bytes, uint16_t length) {
    if (memcmp(bytes, "NRA1", 4) != 0) return 3;
    if (crc_ram(bytes, 44) != le32(bytes + 44)) return 5;
    if (le16(bytes + 4) != ARCH_ID || le16(bytes + 6) != 1 || le16(bytes + 22) != 0) return 4;
    uint16_t entry = le16(bytes + 18);
    uint16_t stack = le16(bytes + 20);
    if (!le32(bytes + 8) || !le32(bytes + 12) || length < 4 || length > CODE_MAX
        || length % 4 || le16(bytes + 16) != length || entry % 2 || entry + 2 > length
        || stack < 16 || stack > STACK_MAX || stack % 16 || !bytes[24]) return 3;
    uint8_t padded = 0;
    for (uint8_t i = 24; i < 40; ++i) {
        uint8_t byte = bytes[i];
        if (!byte) padded = 1;
        else if (padded || byte < 32 || byte > 126) return 3;
    }
    return 0;
}

/* Place this routine entirely within the BOOTSZ boot section. Only this routine
 * performs SPM. The generated Intel HEX includes it alongside the Nano kernel. */
__attribute__((section(".bootloader"), noinline))
static void program_page(uint16_t address, const uint8_t *data) {
    uint8_t saved = SREG;
    cli();
    boot_page_erase(address);
    boot_spm_busy_wait();
    for (uint16_t i = 0; i < SPM_PAGESIZE; i += 2) {
        boot_page_fill(address + i, le16(data + i));
    }
    boot_page_write(address);
    boot_spm_busy_wait();
    boot_rww_enable();
    SREG = saved;
}

static uint8_t write_page(uint16_t address) {
    program_page(address, page);
    for (uint16_t i = 0; i < SPM_PAGESIZE; ++i) {
        if (pgm_read_byte_near(address + i) != page[i]) return 0;
    }
    return 1;
}

static uint16_t bank_address(uint8_t slot, uint8_t bank) {
    return STORE_BASE + BANK_SIZE * (slot * 2u + bank);
}

static Record scan(uint8_t slot, uint8_t bank) {
    Record record = {0, 0, bank_address(slot, bank), 0, bank};
    memcpy_P(page, (PGM_P)(uintptr_t)record.address, REG_HEADER + APP_HEADER);
    if (memcmp(page, "NRV1", 4) || crc_ram(page, 12) != le32(page + 12)) return record;
    uint32_t generation = le32(page + 4);
    uint32_t length = le32(page + 8);
    if (!generation || length > CODE_MAX) return record;
    if (length) {
        uint8_t *app = page + REG_HEADER;
        if (package_header(app, (uint16_t)length)
            || crc_flash(record.address + SPM_PAGESIZE, (uint16_t)length) != le32(app + 40)) return record;
        record.id = le32(app + 8);
        record.length = (uint16_t)length;
    }
    record.generation = generation;
    return record;
}

static Record current(uint8_t slot) {
    Record a = scan(slot, 0);
    Record b = scan(slot, 1);
    return b.generation > a.generation ? b : a;
}

#include "ecm.h"

static uint8_t commit(uint8_t slot, Record previous, const uint8_t *bytes, uint16_t length) {
    if (avr_app_flash_locked()) return AVR_FLASH_WRITE_LOCKED;
    if (previous.generation == UINT32_MAX) return 9;
    uint16_t base = bank_address(slot, previous.generation ? 1u - previous.bank : 0u);
    for (uint16_t offset = 0; offset < length; offset += SPM_PAGESIZE) {
        uint16_t left = length - offset;
        uint16_t count = left < SPM_PAGESIZE ? left : SPM_PAGESIZE;
        memset(page, 0xff, SPM_PAGESIZE);
        memcpy(page, bytes + APP_HEADER + offset, count);
        if (!write_page(base + SPM_PAGESIZE + offset)) return 6;
    }
    memset(page, 0xff, SPM_PAGESIZE);
    memcpy(page, "NRV1", 4);
    put32(page + 4, previous.generation + 1);
    put32(page + 8, length);
    put32(page + 12, crc_ram(page, 12));
    if (length) memcpy(page + REG_HEADER, bytes, APP_HEADER);
    return write_page(base) ? 0 : 6;
}

static void metadata(const uint8_t *source, uint8_t *out) {
    memmove(out, source + 8, 14);
    memmove(out + 14, source + 24, 16);
}

#include "watchdog.h"
#include "scheduler.h"

static uint16_t command(uint8_t version, uint8_t op, uint8_t *data, uint16_t length,
                        uint16_t request_id) {
    if (version != 1) {
        data[0] = 1;
        return 1;
    }
    switch (op) {
    case 1:
        if (length) break;
        data[0] = 0;
        put16(data + 1, ARCH_ID);
        put16(data + 3, 1);
        data[5] = SLOTS;
        put16(data + 6, CODE_MAX);
        put16(data + 8, STACK_MAX);
        put32(data + 10, (uint32_t)FLASHEND + 1);
        put32(data + 14, (uint32_t)RAMEND - RAMSTART + 1);
        put32(data + 18, BANK_SIZE * 2u * SLOTS);
        return 22;
    case 2: {
        if (length) break;
        uint8_t count = 0;
        for (uint8_t i = 0; i < SLOTS; ++i) {
            Record app = current(i);
            if (app.id) {
                memcpy_P(header, (PGM_P)(uintptr_t)(app.address + REG_HEADER), APP_HEADER);
                metadata(header, data + 2u + 30u * count++);
            }
        }
        data[0] = 0;
        data[1] = count;
        return 2u + 30u * count;
    }
    case 3: {
        if (length < APP_HEADER) break;
        uint16_t code_length = length - APP_HEADER;
        uint8_t status = package_header(data, code_length);
        if (!status && crc_ram(data + APP_HEADER, code_length) != le32(data + 40)) status = 5;
        if (status) {
            data[0] = status;
            return 1;
        }
        uint32_t id = le32(data + 8);
        if (task_active(id)) {
            data[0] = 12;
            return 1;
        }
        uint8_t selected = SLOTS;
        Record previous = {0};
        for (uint8_t i = 0; i < SLOTS; ++i) {
            Record existing = current(i);
            if (existing.id == id) {
                selected = i;
                previous = existing;
                break;
            }
            if (!existing.id && selected == SLOTS) {
                selected = i;
                previous = existing;
            }
        }
        if (selected == SLOTS) {
            data[0] = 7;
            return 1;
        }
        status = commit(selected, previous, data, code_length);
        if (!status) {
            memcpy(header, data, APP_HEADER);
            metadata(header, data + 1);
        }
        data[0] = status;
        return status ? 1 : 31;
    }
    case 4:
    case 5: {
        if (length != 4) break;
        uint32_t id = le32(data);
        for (uint8_t i = 0; i < SLOTS; ++i) {
            Record app = current(i);
            if (!id || app.id != id) continue;
            if (task_active(id)) {
                data[0] = 12;
                return 1;
            }
            if (op == 4) {
                data[0] = commit(i, app, 0, 0);
                return 1;
            }
            Events events = {{0}, 0};
            memset(app_stacks[i], 0, APP_STACK_BYTES);
            watchdog_prepare(id, request_id, WATCHDOG_RUN);
            if (dispatch(i, 0, native_entry(app), emit, &events, RUN_COMPARE) == DISPATCH_TIMER) {
                last_fault_id = id;
                last_fault_pc = 2u * avr_interrupted_word_pc;
                last_fault_kind = NATIVE_FAULT_TIMER;
                data[0] = 11;
                return 1;
            }
            data[0] = 0;
            put32(data + 1, (uint32_t)avr_exit_code);
            data[5] = events.count;
            for (uint8_t j = 0; j < events.count; ++j) {
                put32(data + 6u + j * 4u, events.values[j]);
            }
            return 6u + events.count * 4u;
        }
        data[0] = 8;
        return 1;
    }
    case 6:
    case 7:
    case 8:
        return gpio_command(op, data, length);
    case 9:
    case 10:
    case 11:
    case 12:
        return task_command(op, data, length);
    case 13:
    case 14:
        return twi_command(op, data, length);
    case 15:
    case 16:
    case 17:
    case 18:
        return analog_command(op, data, length);
    case 20:
        if (length) break;
        data[0] = 0;
        if (!last_fault_id) return 1;
        put32(data + 1, last_fault_id);
        data[5] = last_fault_kind;
        put32(data + 6, last_fault_pc);
        return 10;
    case 21:
    case 22:
        return spi_command(op, data, length);
    case 23:
    case 24:
        return bme280_command(op, data, length);
    case 25:
    case 26:
        return ssd1306_command(op, data, length);
    case 27:
        return ecm_command(data, length);
    default:
        data[0] = 2;
        return 1;
    }
    data[0] = 3;
    return 1;
}

static void send_byte(uint8_t byte) {
    while (!(UCSR0A & _BV(UDRE0))) {}
    UDR0 = byte;
}

static void send_response(uint16_t reply) {
    frame[0] = 1;
    frame[1] |= 0x80;
    put16(frame + 4, reply);
    put32(frame + FRAME_HEADER + reply, crc_ram(frame, FRAME_HEADER + reply));
    send_byte(FLAG);
    for (uint16_t i = 0; i < FRAME_HEADER + reply + 4u; ++i) {
        uint8_t byte = frame[i];
        if (byte == ESC || byte == FLAG) {
            send_byte(ESC);
            byte ^= 0x20;
        }
        send_byte(byte);
    }
    send_byte(FLAG);
}

static void respond(uint16_t received) {
    if (received < FRAME_HEADER + 4 || frame[1] & 0x80) return;
    uint16_t length = le16(frame + 4);
    if (length != received - FRAME_HEADER - 4
        || crc_ram(frame, received - 4) != le32(frame + received - 4)) return;
    send_response(command(frame[0], frame[1], frame + FRAME_HEADER, length, le16(frame + 2)));
}

int main(void) {
    gpio_init();
    UCSR0A = _BV(U2X0);
    UBRR0 = 16;
    UCSR0B = _BV(RXEN0) | _BV(TXEN0);
    UCSR0C = _BV(UCSZ01) | _BV(UCSZ00);
    uint16_t request_id;
    uint8_t recovery = watchdog_recover(&last_fault_id, &request_id);
    if (recovery) last_fault_kind = NATIVE_FAULT_WATCHDOG;
    if (recovery == WATCHDOG_RUN) {
        frame[1] = 5;
        put16(frame + 2, request_id);
        frame[FRAME_HEADER] = 11;
        send_response(1);
    }
    uint8_t active = 0, escaped = 0;
    uint16_t received = 0;
    for (;;) {
        if (!(UCSR0A & _BV(RXC0))) {
            schedule();
            continue;
        }
        uint8_t errors = UCSR0A & (_BV(FE0) | _BV(DOR0) | _BV(UPE0));
        uint8_t byte = UDR0;
        if (errors) {
            active = 0;
            continue;
        }
        if (byte == FLAG) {
            if (active && !escaped) respond(received);
            active = 1;
            escaped = 0;
            received = 0;
        } else if (active) {
            if (escaped) {
                escaped = 0;
                byte ^= 0x20;
                if (byte != FLAG && byte != ESC) {
                    active = 0;
                    continue;
                }
            } else if (byte == ESC) {
                escaped = 1;
                continue;
            }
            if (received < sizeof(frame)) frame[received++] = byte;
            else active = 0;
        }
    }
}
