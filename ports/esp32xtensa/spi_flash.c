#include "codec.h"
#include "ecm.h"
#include "journal.h"
#include "spi_flash.h"

enum {
    CMD = 0x00 / 4,
    ADDR = 0x04 / 4,
#if defined(NRIOS_ESP32)
    USER = 0x1c / 4,
    USER1 = 0x20 / 4,
    USER2 = 0x24 / 4,
    MOSI = 0x28 / 4,
    MISO = 0x2c / 4,
    FIFO = 0x80 / 4,
    CS_DISABLED = 6u,
    // The LX6 controller sends the high 24 bits of ADDR in this mode.
    ADDRESS_SHIFT = 8,
#else
    USER = 0x18 / 4,
    USER1 = 0x1c / 4,
    USER2 = 0x20 / 4,
    MOSI = 0x24 / 4,
    MISO = 0x28 / 4,
    FIFO = 0x58 / 4,
    CS_DISABLED = 2u,
    ADDRESS_SHIFT = 0,
#endif
    CS_CONFIG = 0x34 / 4,
    USR_START = 1u << 18,
    USR_COMMAND = 1u << 31,
    USR_ADDRESS = 1u << 30,
    USR_MISO = 1u << 28,
    USR_MOSI = 1u << 27,
    FIFO_SIZE = 64,
    PAGE_SIZE = 256,
};

#if defined(NRIOS_ESP32)
static volatile uint32_t *const spi = (volatile uint32_t *)0x3ff42000;
#else
static volatile uint32_t *const spi = (volatile uint32_t *)0x60002000;
#endif
static const uint32_t journal_end = NRIOS_JOURNAL_BASE + NRIOS_JOURNAL_BYTES;

static bool in_journal(uint32_t address, size_t size)
{
    return address >= NRIOS_JOURNAL_BASE && address <= journal_end && size <= journal_end - address;
}

static uint32_t cycles(void)
{
    uint32_t value;
    __asm__ volatile ("rsr.ccount %0" : "=a"(value));
    return value;
}

static bool wait_idle(void)
{
    const uint32_t start = cycles();
    while (spi[CMD] & USR_START) {
        if (cycles() - start > 1000000u) {
            return false;
        }
    }
    return true;
}

static bool transfer(uint8_t command, bool address_phase, uint32_t address,
                     const uint8_t *tx, uint8_t *rx, size_t count)
{
    if (count > FIFO_SIZE || !wait_idle()) {
        return false;
    }
    spi[CS_CONFIG] = (spi[CS_CONFIG] & ~1u) | CS_DISABLED; // Select only the flash chip on CS0.
    spi[ADDR] = address << ADDRESS_SHIFT;
    spi[USER1] = 23u << 26;
    spi[USER2] = (7u << 28) | command;
    uint32_t flags = USR_COMMAND | (address_phase ? USR_ADDRESS : 0);
    if (tx && count) {
        flags |= USR_MOSI;
        spi[MOSI] = (uint32_t)(count * 8 - 1);
        for (size_t index = 0; index < count; index += 4) {
            uint32_t word = 0;
            for (size_t byte = 0; byte < 4 && index + byte < count; ++byte) {
                word |= (uint32_t)tx[index + byte] << (byte * 8);
            }
            spi[FIFO + index / 4] = word;
        }
    }
    if (rx && count) {
        flags |= USR_MISO;
        spi[MISO] = (uint32_t)(count * 8 - 1);
    }
    spi[USER] = flags;
    spi[CMD] = USR_START;
    if (!wait_idle()) {
        return false;
    }
    if (rx) {
        for (size_t index = 0; index < count; index += 4) {
            const uint32_t word = spi[FIFO + index / 4];
            for (size_t byte = 0; byte < 4 && index + byte < count; ++byte) {
                rx[index + byte] = (uint8_t)(word >> (byte * 8));
            }
        }
    }
    return true;
}

static bool flash_ready(void)
{
    const uint32_t start = cycles();
    do {
        uint8_t status;
        if (!transfer(0x05, false, 0, NULL, &status, 1)) {
            return false;
        }
        if (!(status & 1u)) {
            return true;
        }
    } while (cycles() - start < 120000000u);
    return false;
}

bool nrios_flash_detect(void)
{
    if (!nrios_ecm_plain_flash()) {
        return false;
    }
    uint8_t id[3];
    return transfer(0x9f, false, 0, NULL, id, sizeof(id)) &&
           id[0] == 0xc8 && id[1] == 0x40 && id[2] == 0x16; // GD25Q32
}

bool nrios_flash_read(uint32_t address, uint8_t *data, size_t size)
{
    if (address < NRIOS_JOURNAL_MARKER || address > journal_end || size > journal_end - address) {
        return false;
    }
    while (size) {
        const size_t count = size > FIFO_SIZE ? FIFO_SIZE : size;
        if (!transfer(0x03, true, address, NULL, data, count)) {
            return false;
        }
        address += (uint32_t)count;
        data += count;
        size -= count;
    }
    return true;
}

bool nrios_flash_write(uint32_t address, const uint8_t *data, size_t size)
{
    if (!in_journal(address, size) || !nrios_ecm_plain_flash()) {
        return false;
    }
    while (size) {
        const size_t page_left = PAGE_SIZE - address % PAGE_SIZE;
        size_t count = page_left < FIFO_SIZE ? page_left : FIFO_SIZE;
        if (count > size) {
            count = size;
        }
        if (!transfer(0x06, false, 0, NULL, NULL, 0) ||
            !transfer(0x02, true, address, data, NULL, count) ||
            !flash_ready()) {
            return false;
        }
        address += (uint32_t)count;
        data += count;
        size -= count;
    }
    return true;
}

bool nrios_flash_erase(uint32_t address)
{
    return address % NRIOS_JOURNAL_SECTOR == 0 && in_journal(address, NRIOS_JOURNAL_SECTOR) &&
           nrios_ecm_plain_flash() &&
           transfer(0x06, false, 0, NULL, NULL, 0) &&
           transfer(0x20, true, address, NULL, NULL, 0) &&
           flash_ready();
}
