/* Paired scheduler fixture; IDs 41/42 are installed independently. */
#include "nrios_app.h"
#include "nrios_riscv.h"

#define SENDER 41u
#define RECEIVER 42u
#define READY 0x5au

static void wait_a_little(void) {
    for (volatile uint32_t i = 0; i < 1200u; i++) {}
}

static void yield(void) {
    register uint32_t a7 __asm__("a7") = 3;
    __asm__ volatile ("ecall" : : "r"(a7) : "memory");
}

int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {
    uint32_t sender, value;
#ifdef IPC_SENDER
    (void)yield;
    if (nrios_ipc_send(SENDER, 99) != NRIOS_IPC_UNAVAILABLE ||
        nrios_ipc_send(999, 99) != NRIOS_IPC_UNAVAILABLE)
        return 10;
    while (nrios_ipc_receive(&sender, &value) == NRIOS_IPC_UNAVAILABLE)
        wait_a_little();
    if (sender != RECEIVER || value != READY)
        return 11;
    for (uint32_t item = 1; item <= 4; item++)
        if (nrios_ipc_send(RECEIVER, item) != NRIOS_IPC_OK)
            return 12;
    if (nrios_ipc_send(RECEIVER, 99) != NRIOS_IPC_FULL)
        return 13;
    emit(ctx, 4104);
#else
    while (nrios_ipc_send(SENDER, READY) == NRIOS_IPC_UNAVAILABLE)
        wait_a_little();
    for (uint32_t i = 0; i < 12; i++)
        yield();
    uint32_t sum = 0;
    for (uint32_t item = 1; item <= 4; item++) {
        if (nrios_ipc_receive(&sender, &value) != NRIOS_IPC_OK ||
            sender != SENDER || value != item)
            return 21;
        sum += value;
    }
    if (nrios_ipc_receive(&sender, &value) != NRIOS_IPC_UNAVAILABLE)
        return 22;
    emit(ctx, 4200 + sum);
#endif
    return 0;
}
