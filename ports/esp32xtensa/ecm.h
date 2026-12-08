#ifndef NRIOS_XTENSA_ECM_H
#define NRIOS_XTENSA_ECM_H

#include <stdbool.h>
#include <stdint.h>

enum { NRIOS_ECM_REPORT_SIZE = 8 };

void nrios_ecm_report(uint8_t output[NRIOS_ECM_REPORT_SIZE]);
#if defined(NRIOS_ESP32S3) || defined(NRIOS_LX6_JOURNAL)
bool nrios_ecm_plain_flash(void);
#endif

#endif
