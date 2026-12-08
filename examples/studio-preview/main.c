#include "nrios_app.h"
#include "value.h"

int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {
    return emit(ctx, preview_value());
}
