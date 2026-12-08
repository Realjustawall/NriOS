/* ESP8266 emulator-only persistent fixture. No general native execution. */
#include "codec.h"
#include "lifecycle.h"

enum {
    BASE = 0x80000, SECTOR = 0x1000, MARKER = BASE - SECTOR,
    END = BASE + 4 * SECTOR, HEADER = 20, SLOTS = 2,
    NRA1 = 0x3141524e, NRS1 = 0x3153524e
};

struct Record {
    uint32_t generation;
    unsigned bank;
    bool installed;
    uint8_t bytes[LX106_PACKAGE_BYTES];
};
static struct Record slots[SLOTS];
static bool mounted;

static const uint32_t marker[] = {
    0x46584c4e, 0x314a3630, 0x100000, MARKER, BASE, END, SECTOR, SLOTS
};

static int (*const spi_read)(uint32_t, uint32_t *, uint32_t) = (void *)0x40004b1c;
static int (*const spi_write)(uint32_t, const uint32_t *, uint32_t) = (void *)0x40004a4c;
static int (*const spi_erase)(uint16_t) = (void *)0x40004a00;
static uint32_t code_page __attribute__((section(".exec_fixture")));
static uint32_t task_stack[64] __attribute__((aligned(16)));

typedef uint32_t (*Entry)(uint32_t, uint32_t *);
uint32_t nrios_lx106_call(Entry entry, uintptr_t top, uint32_t argument, uint32_t *seen);

static bool read_aligned(uint32_t address, uint32_t *buffer, uint32_t count)
{
    if (address < MARKER || address > END || count > END - address ||
        ((address | count | (uintptr_t)buffer) & 3u)) return false;
    return spi_read(address, buffer, count) == 0;
}

static bool write_aligned(uint32_t address, const uint32_t *buffer, uint32_t count)
{
    if (!mounted || address < BASE || address >= END || count > END - address ||
        ((address | count | (uintptr_t)buffer) & 3u)) return false;
    return spi_write(address, buffer, count) == 0;
}

static uint8_t validate(const uint8_t *data, size_t size)
{
    if (size != LX106_PACKAGE_BYTES || le32(data) != NRA1 || !le32(data + 8) ||
        !le32(data + 12) || le16(data + 16) != 4 || le16(data + 18) != 0 ||
        le16(data + 20) != 64 || !data[24]) return 3;
    if (le16(data + 4) != 14 || le16(data + 6) != 1 || le16(data + 22) != 0) return 4;
    if (crc32(data, 44) != le32(data + 44) ||
        crc32(data + 48, 4) != le32(data + 40)) return 5;
    bool ended = false;
    for (unsigned i = 24; i < 40; ++i) {
        if (!data[i]) ended = true;
        else if (ended || data[i] < ' ' || data[i] > '~') return 3;
    }
    return 0;
}

static uint32_t address_of(unsigned slot, unsigned bank)
{
    return BASE + (slot * 2 + bank) * SECTOR;
}

static bool scan(unsigned slot, unsigned bank)
{
    uint32_t header[HEADER / 4];
    uint32_t package[LX106_PACKAGE_BYTES / 4];
    const uint32_t address = address_of(slot, bank);
    if (!read_aligned(address, header, sizeof(header))) return false;
    if (header[0] != NRS1 || !header[1] ||
        (header[2] && header[2] != LX106_PACKAGE_BYTES) ||
        crc32((const uint8_t *)header, 16) != header[4]) return true;
    if (header[2]) {
        if (!read_aligned(address + HEADER, package, sizeof(package))) return false;
        if (crc32((const uint8_t *)package, sizeof(package)) != header[3] ||
            validate((const uint8_t *)package, sizeof(package))) return true;
    } else if (header[3]) {
        return true;
    }
    struct Record *current = &slots[slot];
    if (current->generation == header[1]) return false;
    if (current->generation > header[1]) return true;
    current->generation = header[1];
    current->bank = bank;
    current->installed = header[2] != 0;
    if (current->installed) bytes_copy(current->bytes, (const uint8_t *)package, sizeof(package));
    return true;
}

void nrios_lx106_mount(void)
{
    uint32_t actual[sizeof(marker) / 4];
    if (!read_aligned(MARKER, actual, sizeof(actual)) ||
        !equal_bytes((const uint8_t *)actual, (const uint8_t *)marker, sizeof(marker))) return;

    for (unsigned i = 0; i < SLOTS; ++i)
        if (!scan(i, 0) || !scan(i, 1)) return;

    if (slots[0].installed && slots[1].installed &&
        le32(slots[0].bytes + 8) == le32(slots[1].bytes + 8)) return;
    mounted = true;
}

static uint8_t suspend_after_io_error(void)
{
    // Do not continue from stale RAM state after an uncertain on-flash commit.
    mounted = false;
    return 6;
}

static uint8_t commit(unsigned slot, const uint8_t *data)
{
    struct Record *current = &slots[slot];
    if (current->generation == UINT32_MAX) return 9;
    const unsigned bank = current->generation ? current->bank ^ 1u : 0;
    const uint32_t address = address_of(slot, bank);
    if (!mounted || address < BASE || address >= END) return 6;
    if (spi_erase(address / SECTOR)) return suspend_after_io_error();
    uint32_t buffered[LX106_PACKAGE_BYTES / 4];
    uint32_t verified[LX106_PACKAGE_BYTES / 4];
    uint32_t header[] = {
        NRS1, current->generation + 1, data ? LX106_PACKAGE_BYTES : 0,
        data ? crc32(data, LX106_PACKAGE_BYTES) : 0, 0
    };
    if (data) {
        bytes_copy((uint8_t *)buffered, data, sizeof(buffered));
        if (!write_aligned(address + HEADER, buffered, sizeof(buffered)) ||
            !read_aligned(address + HEADER, verified, sizeof(verified)) ||
            !equal_bytes((const uint8_t *)buffered, (const uint8_t *)verified, sizeof(buffered))) return suspend_after_io_error();
    }
    // Publish the commit checksum only after the metadata and payload persist.
    header[4] = crc32((const uint8_t *)header, 16);
    if (!write_aligned(address, header, 16) ||
        !write_aligned(address + 16, header + 4, 4) ||
        !read_aligned(address, verified, sizeof(header)) ||
        !equal_bytes((const uint8_t *)header, (const uint8_t *)verified, sizeof(header))) return suspend_after_io_error();
    current->generation = header[1];
    current->bank = bank;
    current->installed = data != NULL;
    if (data) bytes_copy(current->bytes, data, LX106_PACKAGE_BYTES);
    return 0;
}

static void metadata(const uint8_t *bytes, uint8_t *out)
{
    bytes_copy(out, bytes + 8, 14);
    bytes_copy(out + 14, bytes + 24, 16);
}

static unsigned find(uint32_t id)
{
    for (unsigned i = 0; i < SLOTS; ++i)
        if (slots[i].installed && le32(slots[i].bytes + 8) == id) return i;
    return SLOTS;
}

static uint8_t execute(const uint8_t *bytes, uint8_t *out, size_t *written)
{
    // Exact 4-byte LX106 functions: movi.n a2, N; ret.n. No other code runs.
    const uint32_t id = le32(bytes + 8), version = le32(bytes + 12);
    static const uint8_t name_a[16] = "First", name_b[16] = "Peer";
    uint32_t value, word;
    if (id == 10 && version == 1) { value = 42; word = 0xf00da22c; }
    else if (id == 10 && version == 2) { value = 43; word = 0xf00db22c; }
    else if (id == 20 && version == 1) { value = 67; word = 0xf00d324c; }
    else return 18;
    if (validate(bytes, LX106_PACKAGE_BYTES) ||
        !equal_bytes(bytes + 24, id == 10 ? name_a : name_b, 16) ||
        le32(bytes + 48) != word) return 18;
    *(volatile uint32_t *)&code_page = le32(bytes + 48);
    __asm__ volatile ("memw; isync" ::: "memory");
    const uint32_t result = nrios_lx106_call((Entry)&code_page, (uintptr_t)(task_stack + 64), 0, NULL);
    *(volatile uint32_t *)&code_page = 0;
    __asm__ volatile ("memw; isync" ::: "memory");
    if (value != result) return 11;
    put32(out, result);
    out[4] = 0;
    *written = 5;
    return 0;
}

uint8_t nrios_lx106_operation(uint8_t op, const uint8_t *data, size_t count,
                             uint8_t *out, size_t *written)
{
    if (op < 2 || op > 5) return 3;
    if (!mounted) return 6;
    if (op == 2 && count == 0) {
        unsigned items = 0;
        for (unsigned i = 0; i < SLOTS; ++i)
            if (slots[i].installed) metadata(slots[i].bytes, out + 1 + items++ * 30);
        out[0] = (uint8_t)items;
        *written = 1 + items * 30;
        return 0;
    }
    if (op == 3) {
        uint8_t status = validate(data, count);
        if (status) return status;
        unsigned index = find(le32(data + 8));
        if (index < SLOTS) {
            const uint8_t *old = slots[index].bytes;
            const uint32_t ver = le32(data + 12), prev = le32(old + 12);
            if (ver < prev || (ver == prev && !equal_bytes(data, old, count))) return 14;
            if (ver == prev) goto installed;
        } else {
            for (index = 0; index < SLOTS && slots[index].installed; ++index) {}
            if (index == SLOTS) return 7;
        }
        status = commit(index, data);
        if (status) return status;
installed:
        metadata(data, out);
        *written = 30;
        return 0;
    }
    if ((op == 4 || op == 5) && count == 4) {
        const unsigned index = find(le32(data));
        if (index == SLOTS) return 8;
        if (op == 4) return commit(index, NULL);
        return execute(slots[index].bytes, out, written);
    }
    return 3;
}
