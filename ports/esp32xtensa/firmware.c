#include "board.h"
#include "adc.h"
#include "codec.h"
#include "journal.h"
#include "ecm.h"
#include "gpio.h"
#include "i2c.h"
#include "i2c_modules.h"
#include "pwm.h"
#include "spi.h"
#include "tasks.h"

#include <stdbool.h>
#include <stddef.h>

enum {
    APP_ABI = 1,
    CODE_LIMIT = NRIOS_CODE_LIMIT,
    STACK_LIMIT = 2048,
    PACKAGE_HEADER = NRIOS_PACKAGE_HEADER,
    PACKAGE_LIMIT = NRIOS_PACKAGE_LIMIT,
    FRAME_HEADER = 6,
    FRAME_CRC = 4,
    FRAME_LIMIT = FRAME_HEADER + PACKAGE_LIMIT + FRAME_CRC,
    FLAG = 0x7e,
    ESC = 0x7d,
    RESPONSE_LIMIT = 65,
};

static volatile uint32_t *const uart = (volatile uint32_t *)NRIOS_UART_BASE;
static struct Slot slots[NRIOS_SLOT_COUNT];
static bool persistent;
static bool storage_blocked;
static uint8_t wire[FRAME_LIMIT];
static uint8_t reply[RESPONSE_LIMIT];

// GCC may emit this helper for aggregate initialization in freestanding code.
void *memset(void *destination, int value, size_t count)
{
    volatile uint8_t *bytes = destination;
    for (size_t index = 0; index < count; ++index) {
        bytes[index] = (uint8_t)value;
    }
    return destination;
}

static uint8_t package_status(const uint8_t *wire_bytes, size_t wire_size)
{
    if (NRIOS_SIGNED && (wire_size < NRIOS_ENVELOPE_HEADER + PACKAGE_HEADER ||
                         le32(wire_bytes) != 0x3253524e)) { // NRS2
        return 13;
    }
    const uint8_t *const data = nrios_package_body(wire_bytes);
    const size_t size = wire_size - NRIOS_ENVELOPE_HEADER;
    if (size < PACKAGE_HEADER || le32(data) != 0x3141524e) { // NRA1
        return 3;
    }
    if (crc32(data, 44) != le32(data + 44)) {
        return 5;
    }
    if (le16(data + 4) != NRIOS_ARCH || le16(data + 6) != APP_ABI || le16(data + 22)) {
        return 4;
    }
    const size_t code = le16(data + 16);
    const size_t entry = le16(data + 18);
    const size_t stack = le16(data + 20);
    if (!le32(data + 8) || !le32(data + 12) || code < 4 || code > CODE_LIMIT ||
        code % 4 || size != PACKAGE_HEADER + code || entry % 4 || entry + 2 > code ||
        stack < 16 || stack > STACK_LIMIT || stack % 16 || !data[24]) {
        return 3;
    }
    bool ended = false;
    for (unsigned index = 24; index < 40; ++index) {
        const uint8_t byte = data[index];
        if (!byte) {
            ended = true;
        } else if (ended || byte < ' ' || byte > '~') {
            return 3;
        }
    }
    if (crc32(data + PACKAGE_HEADER, code) != le32(data + 40)) {
        return 5;
    }
    return nrios_policy_verify(wire_bytes, wire_size) ? 0 : 13;
}

static struct Slot *find_slot(uint32_t app)
{
    for (size_t index = 0; index < NRIOS_SLOT_COUNT; ++index) {
        if (slots[index].size && le32(nrios_package_body(slots[index].bytes) + 8) == app) {
            return &slots[index];
        }
    }
    return NULL;
}

static void metadata(const struct Slot *slot, uint8_t *out)
{
    const uint8_t *body = nrios_package_body(slot->bytes);
    bytes_copy(out, body + 8, 14);
    bytes_copy(out + 14, body + 24, 16);
}

static uint8_t command(uint8_t op, const uint8_t *data, size_t size, uint8_t *out, size_t *written)
{
    if (NRIOS_SIGNED && (op == 4 || op == 7 || op == 8 || op == 14 || op == 16 ||
                         op == 22 || op == 24 || op == 26)) {
        return 13;
    }
    if (storage_blocked && (op == 3 || op == 5 || op == 10)) {
        return 6;
    }
    switch (op) {
    case 1:
        if (size) return 3;
        put16(out, NRIOS_ARCH);
        put16(out + 2, APP_ABI);
        out[4] = NRIOS_SLOT_COUNT;
        put16(out + 5, CODE_LIMIT);
        put16(out + 7, STACK_LIMIT);
        put32(out + 9, persistent ? NRIOS_FLASH_BYTES : 0);
        put32(out + 13, NRIOS_SRAM_BYTES);
        put32(out + 17, persistent ? NRIOS_JOURNAL_BYTES : 0);
        *written = 21;
        return 0;
    case 2:
        if (size) return 3;
        out[0] = 0;
        for (size_t index = 0; index < NRIOS_SLOT_COUNT; ++index) {
            if (slots[index].size) {
                metadata(&slots[index], out + 1 + out[0]++ * 30);
            }
        }
        *written = 1 + out[0] * 30;
        return 0;
    case 3: {
        const uint8_t status = package_status(data, size);
        if (status) return status;
        const uint8_t *body = nrios_package_body(data);
        const uint32_t id = le32(body + 8);
        if (nrios_task_active(id)) return 12;
        struct Slot *slot = find_slot(id);
        if (NRIOS_SIGNED && slot) {
            const uint32_t incoming = le32(body + 12);
            const uint32_t installed = le32(nrios_package_body(slot->bytes) + 12);
            if (incoming < installed) return 14;
            if (incoming == installed) {
                if (size != slot->size || !equal_bytes(data, slot->bytes, size)) return 14;
                metadata(slot, out);
                *written = 30;
                return 0;
            }
        }
        if (!slot) {
            for (size_t index = 0; index < NRIOS_SLOT_COUNT; ++index) {
                if (!slots[index].size) {
                    slot = &slots[index];
                    break;
                }
            }
        }
        if (!slot) return 7;
        if (persistent) {
            const uint8_t status = nrios_journal_commit((unsigned)(slot - slots), data, size);
            if (status) return status;
        }
        bytes_copy(slot->bytes, data, size);
        slot->size = size;
        metadata(slot, out);
        *written = 30;
        return 0;
    }
    case 4:
    case 5: {
        if (size != 4) return 3;
        const uint32_t id = le32(data);
        struct Slot *slot = find_slot(id);
        if (!slot) return 8;
        if (op == 5) {
            if (NRIOS_SIGNED && !nrios_policy_verify(slot->bytes, slot->size)) return 13;
            return nrios_task_run(slot, out, written);
        }
        if (nrios_task_active(id)) return 12;
        if (persistent) {
            const uint8_t status = nrios_journal_commit((unsigned)(slot - slots), NULL, 0);
            if (status) return status;
        }
        slot->size = 0;
        return 0;
    }
    case 6:
    case 7:
    case 8:
        return nrios_gpio_command(op, data, size, out, written);
    case 9:
        if (size) return 3;
        *written = nrios_tasks_snapshot(out);
        return 0;
    case 10:
    case 11: {
        if (size != 4) return 3;
        const uint32_t id = le32(data);
        uint8_t status;
        if (op == 10) {
            const struct Slot *slot = find_slot(id);
            if (!slot) return 8;
            if (NRIOS_SIGNED && !nrios_policy_verify(slot->bytes, slot->size)) return 13;
            status = nrios_task_start(slot);
        } else {
            status = nrios_task_stop(id);
        }
        if (status) return status;
        *written = nrios_tasks_snapshot(out);
        return 0;
    }
    case 12:
        if (size) return 3;
        out[0] = NRIOS_SIGNED;
        out[1] = 0;
        *written = 2;
        return 0;
    case 13:
    case 14:
        return nrios_i2c_command(op, data, size, out, written);
    case 15:
    case 16:
        return nrios_pwm_command(op, data, size, out, written);
    case 17:
    case 18:
        return nrios_adc_command(op, size, out, written);
    case 20:
        if (size) return 3;
        *written = nrios_task_last_fault(out);
        return 0;
    case 21:
    case 22:
        return nrios_spi_command(op, data, size, out, written);
    case 23:
    case 24:
    case 25:
    case 26:
        return nrios_i2c_module_command(op, data, size, out, written);
    case 27:
        if (size) return 3;
        nrios_ecm_report(out);
        *written = NRIOS_ECM_REPORT_SIZE;
        return 0;
    case 28:
        if (size) return 3;
        *written = nrios_task_last_fault_location(out);
        return 0;
    default:
        return 2;
    }
}

static void send_byte(uint8_t byte)
{
    while ((uart[0x1c / 4] >> 16) & NRIOS_UART_COUNT_MASK) {}
    uart[0] = byte;
}

static void send_escaped(uint8_t byte)
{
    if (byte == ESC || byte == FLAG) {
        send_byte(ESC);
        byte ^= 0x20;
    }
    send_byte(byte);
}

static void respond(size_t length)
{
    const size_t size = le16(wire + 4);
    if (length != FRAME_HEADER + size + FRAME_CRC || (wire[1] & 0x80) ||
        crc32(wire, FRAME_HEADER + size) != le32(wire + FRAME_HEADER + size)) {
        return;
    }
    size_t count = 0;
    reply[0] = wire[0] == 1 ? command(wire[1], wire + FRAME_HEADER, size, reply + 1, &count) : 1;
    const size_t reply_len = reply[0] ? 1 : count + 1;
    const uint8_t header[FRAME_HEADER] = {
        1, (uint8_t)(wire[1] | 0x80), wire[2], wire[3], (uint8_t)reply_len, 0,
    };
    uint32_t crc = UINT32_MAX;
    send_byte(FLAG);
    for (size_t index = 0; index < FRAME_HEADER; ++index) {
        crc = crc_byte(crc, header[index]);
        send_escaped(header[index]);
    }
    for (size_t index = 0; index < reply_len; ++index) {
        crc = crc_byte(crc, reply[index]);
        send_escaped(reply[index]);
    }
    for (unsigned shift = 0; shift < 32; shift += 8) {
        send_escaped((uint8_t)(~crc >> shift));
    }
    send_byte(FLAG);
}

void nrios_main(void)
{
    nrios_policy_init();
    nrios_gpio_init();
    const enum NriosJournalMount store = nrios_journal_mount(slots, package_status);
    persistent = store == NRIOS_JOURNAL_READY;
    storage_blocked = NRIOS_SIGNED && store == NRIOS_JOURNAL_DAMAGED;
    size_t length = 0;
    enum { IDLE, RECEIVING, ESCAPED } state = IDLE;
    for (;;) {
        if ((uart[0x1c / 4] & NRIOS_UART_COUNT_MASK) == 0) {
            nrios_task_step();
            continue;
        }
        uint8_t byte = (uint8_t)uart[0];
        if (byte == FLAG) {
            if (state == RECEIVING && length >= FRAME_HEADER + FRAME_CRC) {
                respond(length);
                nrios_task_step();
            }
            length = 0;
            state = RECEIVING;
            continue;
        }
        if (state == IDLE) continue;
        if (state == ESCAPED) {
            byte ^= 0x20;
            if (byte != FLAG && byte != ESC) {
                state = IDLE;
                continue;
            }
            state = RECEIVING;
        } else if (byte == ESC) {
            state = ESCAPED;
            continue;
        }
        if (length == sizeof(wire)) {
            state = IDLE;
            continue;
        }
        wire[length++] = byte;
    }
}
