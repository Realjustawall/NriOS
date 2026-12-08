#include "nrios_app.h"
#include "nrios_riscv.h"

#ifndef INITIAL
#define INITIAL 123
#endif

int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {
    uint32_t word = 0;
    uint32_t status = nrios_data_get(0, &word);
#ifdef EXPECT_UNAVAILABLE
    return status == NRIOS_DATA_UNAVAILABLE ? emit(ctx, 600) : -1;
#elif defined(READ_ONLY)
    return status == NRIOS_DATA_MISSING ? emit(ctx, 601) : -2;
#elif defined(TEST_QUOTA)
    if (nrios_data_get(NRIOS_DATA_KEYS, &word) != NRIOS_DATA_INVALID ||
        nrios_data_remove(0) != NRIOS_DATA_OK) return -3;
    if (nrios_data_set(0, 0) != NRIOS_DATA_OK ||
        nrios_data_set(0, 0) != NRIOS_DATA_OK ||
        nrios_data_set(0, 1) != NRIOS_DATA_OK ||
        nrios_data_set(0, 2) != NRIOS_DATA_OK ||
        nrios_data_set(0, 3) != NRIOS_DATA_OK ||
        nrios_data_set(0, 4) != NRIOS_DATA_QUOTA ||
        nrios_data_set(0, 3) != NRIOS_DATA_OK ||
        nrios_data_get(0, &word) != NRIOS_DATA_OK || word != 3) return -4;
    return emit(ctx, 602);
#else
    if (status == NRIOS_DATA_MISSING) {
        if (nrios_data_set(0, INITIAL) != NRIOS_DATA_OK) return -5;
        word = INITIAL;
    } else if (status != NRIOS_DATA_OK) {
        return -6;
    }
    return emit(ctx, word);
#endif
}
