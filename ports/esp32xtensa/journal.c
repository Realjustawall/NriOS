#include "codec.h"
#include "journal.h"
#include "spi_flash.h"

enum {
    HEADER = 20,
    MAGIC = 0x3153524e, // NRS1
};

struct Record {
    uint32_t generation;
    unsigned bank;
};

#if defined(NRIOS_LX6_JOURNAL) && defined(NRIOS_SIGNED_APPS)
static const uint8_t marker[] = "NRIOS-LX-SIGNED!";
#elif defined(NRIOS_LX6_JOURNAL)
static const uint8_t marker[] = "NRIOS-LX-JOURNAL";
#elif defined(NRIOS_SIGNED_APPS)
static const uint8_t marker[] = "NRIOS-S3-SIGNED!";
#else
static const uint8_t marker[] = "NRIOS-S3-JOURNAL";
#endif
static struct Record current[NRIOS_SLOT_COUNT];
static uint8_t scratch[NRIOS_PACKAGE_LIMIT];

static uint32_t bank_address(unsigned slot, unsigned bank)
{
    return NRIOS_JOURNAL_BASE + (slot * 2 + bank) * NRIOS_JOURNAL_SECTOR;
}

static bool scan_bank(unsigned slot, unsigned bank, struct Slot *value, NriosPackageStatus check)
{
    const uint32_t address = bank_address(slot, bank);
    uint8_t header[HEADER];
    if (!nrios_flash_read(address, header, sizeof(header))) {
        return false;
    }
    const uint32_t generation = le32(header + 4);
    const uint32_t size = le32(header + 8);
    if (le32(header) != MAGIC || crc32(header, 16) != le32(header + 16) ||
        !generation || size > NRIOS_PACKAGE_LIMIT) {
        return true;
    }
    if (!nrios_flash_read(address + HEADER, scratch, size)) {
        return false;
    }
    if (crc32(scratch, size) != le32(header + 12)) {
        return true;
    }
    if (size ? check(scratch, size) != 0 : NRIOS_SIGNED) {
        return !NRIOS_SIGNED;
    }

    struct Record *saved = &current[slot];
    if (saved->generation == generation) {
        return false;
    }
    bool newer = generation > saved->generation;
    if (NRIOS_SIGNED && value->size) {
        const uint32_t version = le32(nrios_package_body(scratch) + 12);
        const uint32_t old_version = le32(nrios_package_body(value->bytes) + 12);
        if (version == old_version && (size != value->size || !equal_bytes(scratch, value->bytes, size))) {
            return false;
        }
        if (version != old_version) {
            newer = version > old_version;
        }
    }
    if (newer) {
        saved->generation = generation;
        saved->bank = bank;
        value->size = size;
        bytes_copy(value->bytes, scratch, size);
    }
    return true;
}

enum NriosJournalMount nrios_journal_mount(struct Slot slots[NRIOS_SLOT_COUNT], NriosPackageStatus check)
{
    uint8_t check_marker[sizeof(marker) - 1];
    if (!nrios_flash_detect() ||
        !nrios_flash_read(NRIOS_JOURNAL_MARKER, check_marker, sizeof(check_marker)) ||
        !equal_bytes(marker, check_marker, sizeof(check_marker))) {
        return NRIOS_JOURNAL_ABSENT;
    }
    for (unsigned slot = 0; slot < NRIOS_SLOT_COUNT; ++slot) {
        for (unsigned bank = 0; bank < 2; ++bank) {
            if (!scan_bank(slot, bank, &slots[slot], check)) {
                goto corrupt;
            }
        }
    }
    if (slots[0].size && slots[1].size && le32(nrios_package_body(slots[0].bytes) + 8) == le32(nrios_package_body(slots[1].bytes) + 8)) {
        goto corrupt;
    }
    return NRIOS_JOURNAL_READY;

corrupt:
    for (unsigned slot = 0; slot < NRIOS_SLOT_COUNT; ++slot) {
        slots[slot].size = 0;
    }
    return NRIOS_JOURNAL_DAMAGED;
}

uint8_t nrios_journal_commit(unsigned slot, const uint8_t *bytes, size_t size)
{
    struct Record *saved = &current[slot];
    if (saved->generation == UINT32_MAX) {
        return 9;
    }
    const unsigned bank = saved->generation ? 1 - saved->bank : 0;
    const uint32_t address = bank_address(slot, bank);
    const uint32_t generation = saved->generation + 1;
    if (!nrios_flash_erase(address) ||
        !nrios_flash_write(address + HEADER, bytes, size) ||
        !nrios_flash_read(address + HEADER, scratch, size) ||
        !equal_bytes(bytes, scratch, size)) {
        return 6;
    }
    uint8_t header[HEADER];
    put32(header, MAGIC);
    put32(header + 4, generation);
    put32(header + 8, (uint32_t)size);
    put32(header + 12, crc32(bytes, size));
    put32(header + 16, crc32(header, 16));
    uint8_t verified[sizeof(header)];
    if (!nrios_flash_write(address, header, sizeof(header)) ||
        !nrios_flash_read(address, verified, sizeof(verified)) ||
        !equal_bytes(header, verified, sizeof(verified))) {
        return 6;
    }
    saved->generation = generation;
    saved->bank = bank;
    return 0;
}
