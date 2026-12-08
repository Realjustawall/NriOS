#include <stddef.h>
#include <stdint.h>

// ESP-IDF's 256-byte application descriptor at the start of the first segment.
struct AppDescriptor {
    uint32_t magic;
    uint32_t secure_version;
    uint32_t reserved1[2];
    char version[32];
    char project[32];
    char time[16];
    char date[16];
    char idf_version[32];
    uint8_t elf_sha256[32];
    uint16_t min_efuse_revision;
    uint16_t max_efuse_revision;
    uint8_t mmu_page_shift;
    uint8_t reserved2[3];
    uint32_t reserved3[18];
};

_Static_assert(sizeof(struct AppDescriptor) == 256, "ESP-IDF application descriptor size");
_Static_assert(offsetof(struct AppDescriptor, min_efuse_revision) == 176, "eFuse revision offset");

__attribute__((section(".flash.appdesc"), used))
const struct AppDescriptor esp_app_desc = {
    .magic = 0xabcd5432u,
    .version = "0.1.0",
    .project = "NriOS",
    .max_efuse_revision = UINT16_MAX,
    .mmu_page_shift = 16,
};

// The ESP-IDF bootloader configures an IROM mapping before handing off to IRAM.
__attribute__((section(".flash.text"), used))
void nrios_irom_anchor(void) {}
