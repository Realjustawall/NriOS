#include "nrios_app.h"
#include <stddef.h>

enum { HEADER = 32, CODE = 2048, STACK = 256, TAG_ARCH = 13, TAG_ABI = 0x8001 };
enum { PASS = 0x53324650, FAIL = 0x53324646 };

extern const uint8_t fixture_a[], fixture_a_end[], fixture_b[], fixture_b_end[];
extern const uint8_t fixture_corrupted[], fixture_corrupted_end[];
int32_t s2_fixture_call(uintptr_t entry, uintptr_t top, nrios_emit_fn emit, void *context);

static uint32_t code[2][CODE / 4] __attribute__((section(".test_exec"), aligned(16)));
static uint32_t stack[2][STACK / 4] __attribute__((aligned(16)));
static volatile uint32_t *const result = (volatile uint32_t *)UINT32_C(0x3ffec100);

struct Record {
    uint32_t value, count, sp;
};

static uint32_t le(const uint8_t *p, unsigned bytes)
{
    uint32_t out = 0;
    for (unsigned i = 0; i < bytes; ++i) {
        out |= (uint32_t)p[i] << (8 * i);
    }
    return out;
}

static uint32_t crc32(const uint8_t *bytes, size_t count)
{
    uint32_t crc = UINT32_MAX;
    for (size_t i = 0; i < count; ++i) {
        crc ^= bytes[i];
        for (unsigned bit = 0; bit < 8; ++bit) {
            crc = (crc >> 1) ^ (UINT32_C(0xedb88320) & (0u - (crc & 1u)));
        }
    }
    return ~crc;
}

static int32_t emit(void *context, uint32_t value)
{
    struct Record *r = context;
    __asm__ volatile ("mov %0, a1" : "=a" (r->sp));
    r->value = value;
    r->count++;
    return 0;
}

/* Receives only known test packages compiled into the fixture; not a deployment parser. */
static uintptr_t load(unsigned slot, const uint8_t *bytes, size_t size, uint32_t expect_id, uint32_t version)
{
    if (slot >= 2 || size < HEADER || size > HEADER + CODE ||
        le(bytes, 4) != UINT32_C(0x31463253) || /* S2F1 */
        le(bytes+4, 2) != TAG_ARCH || le(bytes+6, 2) != TAG_ABI ||
        le(bytes+8, 4) != expect_id || le(bytes+12, 4) != version ||
        le(bytes+20, 2) != STACK || le(bytes+22, 2) != 0 ||
        crc32(bytes, HEADER - 4) != le(bytes+28, 4)) {
        return 0;
    }
    const uint32_t len = le(bytes+16, 2), entry = le(bytes+18, 2);
    if (len < 4 || (len & 3u) || len != size - HEADER || (entry & 3u) || entry >= len ||
        crc32(bytes+HEADER, len) != le(bytes+24, 4)) {
        return 0;
    }
    volatile uint32_t *out = code[slot];
    for (size_t i = 0; i < len / 4; ++i) {
        out[i] = le(bytes+HEADER+i*4, 4);
    }
    __asm__ volatile ("memw\n\tisync" ::: "memory");
    return (uintptr_t)out + entry;
}

static int call(unsigned slot, uintptr_t entry, uint32_t expected)
{
    const uintptr_t start = (uintptr_t)stack[slot];
    struct Record record = {0, 0, 0};
    uint32_t before, after;
    stack[slot][0] = 0x532ab0f0u + slot;
    __asm__ volatile ("mov %0,a1" : "=a" (before));
    const int32_t exit_code = s2_fixture_call(entry, start + STACK, emit, &record);
    __asm__ volatile ("mov %0,a1" : "=a" (after));
    return before == after && record.sp > start && record.sp < start + STACK &&
        stack[slot][0] == 0x532ab0f0u + slot && record.count == 1 &&
        record.value == expected && exit_code == (int32_t)(expected + 1);
}

static void complete(uint32_t state, uint32_t phase)
{
    result[1] = phase;
    __asm__ volatile ("memw" ::: "memory");
    result[0] = state;
    for (;;) {}
}

void s2_fixture_main(void)
{
    const size_t a_bytes = (uintptr_t)fixture_a_end - (uintptr_t)fixture_a;
    const size_t b_bytes = (uintptr_t)fixture_b_end - (uintptr_t)fixture_b;
    const uintptr_t a0 = load(0, fixture_a, a_bytes, 31, 1);
    const uintptr_t b1 = load(1, fixture_b, b_bytes, 42, 3);
    if (!a0 || !b1 || a0 == b1) complete(FAIL, 1);
    if (!call(0, a0, 241) || !call(1, b1, 522)) complete(FAIL, 2);
    // Rejection must not displace a valid resident app in the other slot.
    const size_t corrupted_bytes = (uintptr_t)fixture_corrupted_end - (uintptr_t)fixture_corrupted;
    if (load(1, fixture_a, a_bytes, 42, 3) ||
        load(1, fixture_corrupted, corrupted_bytes, 42, 3) ||
        !call(1, b1, 522)) complete(FAIL, 3);
    // Execute the same exact A bytes at a different address and on another stack.
    const uintptr_t a1 = load(1, fixture_a, a_bytes, 31, 1);
    if (!a1 || a1 - a0 != CODE || !call(1, a1, 241) || !call(0, a0, 241)) complete(FAIL, 4);
    result[2] = (uint32_t)a0;
    result[3] = (uint32_t)a1;
    complete(PASS, 4);
}
