#ifndef NRIOS_XTENSA_POLICY_H
#define NRIOS_XTENSA_POLICY_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(NRIOS_SIGNED_APPS)
enum { NRIOS_SIGNED = 1, NRIOS_ENVELOPE_HEADER = 68 };

void nrios_policy_init(void);
bool nrios_policy_verify(const uint8_t *wire, size_t count);
#else
enum { NRIOS_SIGNED = 0, NRIOS_ENVELOPE_HEADER = 0 };

static inline void nrios_policy_init(void) {}
static inline bool nrios_policy_verify(const uint8_t *wire, size_t count)
{
    (void)wire;
    (void)count;
    return true;
}
#endif

static inline const uint8_t *nrios_package_body(const uint8_t *wire)
{
    return wire + NRIOS_ENVELOPE_HEADER;
}

#endif
