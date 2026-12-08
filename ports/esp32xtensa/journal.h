#ifndef NRIOS_XTENSA_JOURNAL_H
#define NRIOS_XTENSA_JOURNAL_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "policy.h"

enum {
    NRIOS_SLOT_COUNT = 2,
    NRIOS_CODE_LIMIT = 2048,
    NRIOS_PACKAGE_HEADER = 48,
    NRIOS_PACKAGE_LIMIT = NRIOS_ENVELOPE_HEADER + NRIOS_PACKAGE_HEADER + NRIOS_CODE_LIMIT,
    NRIOS_FLASH_BYTES = 4 * 1024 * 1024,
    NRIOS_JOURNAL_SECTOR = 4096,
    NRIOS_JOURNAL_MARKER = 0x300000,
    NRIOS_JOURNAL_BASE = NRIOS_JOURNAL_MARKER + NRIOS_JOURNAL_SECTOR,
    NRIOS_JOURNAL_BYTES = NRIOS_JOURNAL_SECTOR * 2 * NRIOS_SLOT_COUNT,
};

struct Slot {
    size_t size;
    uint8_t bytes[NRIOS_PACKAGE_LIMIT];
};
typedef uint8_t (*NriosPackageStatus)(const uint8_t *, size_t);
enum NriosJournalMount { NRIOS_JOURNAL_ABSENT, NRIOS_JOURNAL_READY, NRIOS_JOURNAL_DAMAGED };

#if defined(NRIOS_ESP32S3) || defined(NRIOS_LX6_JOURNAL)
enum NriosJournalMount nrios_journal_mount(struct Slot slots[NRIOS_SLOT_COUNT], NriosPackageStatus check);
uint8_t nrios_journal_commit(unsigned slot, const uint8_t *bytes, size_t count);
#else
static inline enum NriosJournalMount nrios_journal_mount(struct Slot slots[NRIOS_SLOT_COUNT], NriosPackageStatus check)
{
    (void)slots;
    (void)check;
    return NRIOS_JOURNAL_ABSENT;
}
static inline uint8_t nrios_journal_commit(unsigned slot, const uint8_t *bytes, size_t count)
{
    (void)slot;
    (void)bytes;
    (void)count;
    return 6;
}
#endif

#endif
