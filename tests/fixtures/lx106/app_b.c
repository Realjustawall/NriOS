#include <stdint.h>

uint32_t lx106_app_b(uint32_t value, uint32_t *observed)
{
    volatile uint32_t local[4] = {value, 3, 5, 7};
    __asm__ volatile ("mov %0, a1" : "=a" (*observed));
    return (local[0] ^ local[3]) + local[1] + local[2];
}
