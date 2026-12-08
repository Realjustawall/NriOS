#include "serial_probe.h"
#include <stdint.h>

typedef uint32_t (*Entry)(uint32_t, uint32_t *);
uint32_t nrios_lx106_call(Entry entry, uintptr_t top, uint32_t argument, uint32_t *seen);
uint32_t lx106_app_a(uint32_t value, uint32_t *seen);
uint32_t lx106_app_b(uint32_t value, uint32_t *seen);

struct TaskStack {
    uint32_t words[32];
} __attribute__((aligned(16)));

static struct TaskStack a;
static struct TaskStack b;
static struct ProbeDecoder decoder;
static const uint8_t query[] = {126, 1, 1, 125, 93, 125, 94, 0, 0, 173, 102, 196, 128, 126};
static volatile uint32_t *const result = (volatile uint32_t *)UINT32_C(0x3ffec100);

static int in_stack(const struct TaskStack *stack, uint32_t sp)
{
    return sp > (uintptr_t)stack && sp < (uintptr_t)(stack + 1);
}

void nrios_lx106_main(void)
{
    uint32_t kernel_before, kernel_after, seen_a, seen_b, seen_again;
    uint8_t wire[PROBE_WIRE];
    a.words[0] = 0x1234abcd;
    b.words[0] = 0x5678efab;
    __asm__ volatile ("mov %0, a1" : "=a" (kernel_before));
    const uint32_t first = nrios_lx106_call(lx106_app_a, (uintptr_t)(&a + 1), 42, &seen_a);
    const uint32_t second = nrios_lx106_call(lx106_app_b, (uintptr_t)(&b + 1), 27, &seen_b);
    const uint32_t again = nrios_lx106_call(lx106_app_a, (uintptr_t)(&a + 1), 52, &seen_again);
    __asm__ volatile ("mov %0, a1" : "=a" (kernel_after));
    size_t count = 0;
    for (size_t i = 0; i < sizeof(query); ++i) {
        count = nrios_probe_feed(&decoder, 14, query[i], wire);
    }
    for (size_t i = 0; i < count; ++i) {
        ((volatile uint8_t *)(result + 5))[i] = wire[i];
    }
    result[1] = first;
    result[2] = second;
    result[3] = again;
    result[4] = (uint32_t)count;
    __asm__ volatile ("memw" ::: "memory");
    result[0] = kernel_before == kernel_after &&
        in_stack(&a, seen_a) && in_stack(&b, seen_b) && in_stack(&a, seen_again) &&
        a.words[0] == 0x1234abcd && b.words[0] == 0x5678efab
        ? 0x4e524c58 : 0x4e524c46;
    for (;;) {}
}
