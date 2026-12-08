#ifndef NRIOS_ESP8266_LIFECYCLE_H
#define NRIOS_ESP8266_LIFECYCLE_H
#include <stddef.h>
#include <stdint.h>

enum { LX106_PACKAGE_BYTES = 52 };
void nrios_lx106_mount(void);
uint8_t nrios_lx106_operation(uint8_t op, const uint8_t *, size_t, uint8_t *, size_t *);
#endif
