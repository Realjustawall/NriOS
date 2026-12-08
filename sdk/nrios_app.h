#ifndef NRIOS_APP_H
#define NRIOS_APP_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef int32_t (*nrios_emit_fn)(void *context, uint32_t value);
int32_t nrios_app_main(nrios_emit_fn emit, void *context);

#ifdef __cplusplus
}
#endif

#endif
