#ifndef NRIOS_XTENSA_CLOCK_H
#define NRIOS_XTENSA_CLOCK_H

#include <stdint.h>

enum { NRIOS_CPU_MAX_HZ = 240000000 };

#if defined(__XTENSA__)
static inline uint32_t nrios_cycles(void)
{
    uint32_t value;
    __asm__ volatile ("rsr.ccount %0" : "=a"(value));
    return value;
}
#else
uint32_t nrios_cycles(void);
#endif

#endif
