#include "codec.h"
#include "nrios_app.h"
#include "tasks.h"

enum {
    STACK_SIZE = 2048,
    MAX_EVENTS = 8,
    RUN_CYCLES = 8000000,
    SLICE_CYCLES = 80000,
    MAX_SLICES = 1000,
};

enum DispatchReason { RETURNED, EXCEPTION, TIMER };
enum TaskState { EMPTY, RUNNABLE, EXITED, FAULTED, STOPPED, BUDGET_EXCEEDED };

struct Context {
    uint32_t registers[16];
    uint32_t pc;
    uint32_t sar;
    uint32_t lbeg, lend, lcount;
    uint32_t br;
    uint32_t acclo, acchi;
    uint32_t m[4];
    uint32_t cause;
    uint32_t address;
};

_Static_assert(offsetof(struct Context, pc) == 64 &&
               offsetof(struct Context, sar) == 68 &&
               offsetof(struct Context, lbeg) == 72 &&
               offsetof(struct Context, lend) == 76 &&
               offsetof(struct Context, lcount) == 80 &&
               offsetof(struct Context, br) == 84 &&
               offsetof(struct Context, acclo) == 88 &&
               offsetof(struct Context, acchi) == 92 &&
               offsetof(struct Context, m) == 96 &&
               offsetof(struct Context, cause) == 112 &&
               offsetof(struct Context, address) == 116,
               "Xtensa context layout must match native.S");

struct Events {
    uint32_t values[MAX_EVENTS];
    size_t count;
};

struct Task {
    struct Context context;
    struct Events events;
    uint32_t id;
    uint32_t version;
    uint32_t code_crc;
    uint16_t code_len;
    uint16_t slices;
    enum TaskState state;
};

struct Fault {
    uint32_t id;
    uint32_t pc;
    uint32_t version;
    uint32_t code_crc;
    uint16_t offset;
    enum DispatchReason reason;
};

static struct Task tasks[NRIOS_SLOT_COUNT];
static struct Fault last_fault;
static unsigned next_task;
static uint8_t app_stacks[NRIOS_SLOT_COUNT][STACK_SIZE] __attribute__((aligned(16)));

extern uint32_t __app_code[];
extern enum DispatchReason nrios_xtensa_dispatch(struct Context *context, uint32_t cycles);
extern void nrios_xtensa_exit(void);

static uint32_t *app_code(unsigned arena)
{
    return __app_code + arena * (NRIOS_CODE_LIMIT / 4);
}

static int32_t emit(void *context, uint32_t value)
{
    struct Events *events = context;
    const size_t index = events->count;
    if (index >= MAX_EVENTS) {
        return -1;
    }
    events->values[index] = value;
    // A timer can suspend the callback here. Publish only completed values.
    __asm__ volatile ("memw" ::: "memory");
    events->count = index + 1;
    return 0;
}

static void prepare(struct Task *task, unsigned arena, const struct Slot *slot)
{
    const uint8_t *body = nrios_package_body(slot->bytes);
    const uint16_t code_len = le16(body + 16);
    const size_t words = code_len / 4;
    volatile uint32_t *code = app_code(arena);
    for (size_t index = 0; index < NRIOS_CODE_LIMIT / 4; ++index) {
        code[index] = index < words ? le32(body + NRIOS_PACKAGE_HEADER + index * 4) : 0;
    }
    for (size_t index = 0; index < STACK_SIZE; ++index) {
        app_stacks[arena][index] = 0;
    }
    __asm__ volatile ("memw; isync" ::: "memory");

    *task = (struct Task){0};
    task->id = le32(body + 8);
    task->version = le32(body + 12);
    task->code_crc = le32(body + 40);
    task->code_len = code_len;
    task->state = RUNNABLE;
    task->context.pc = (uintptr_t)code + le16(body + 18);
    task->context.registers[0] = (uintptr_t)nrios_xtensa_exit;
    task->context.registers[1] = (uintptr_t)app_stacks[arena] + STACK_SIZE;
    task->context.registers[2] = (uintptr_t)emit;
    task->context.registers[3] = (uintptr_t)&task->events;
}

static void record_fault(const struct Task *task, unsigned arena, enum DispatchReason reason)
{
    const uint32_t pc = task->context.pc;
    const uintptr_t base = (uintptr_t)app_code(arena);
    last_fault.id = task->id;
    last_fault.pc = pc;
    last_fault.version = task->version;
    last_fault.code_crc = task->code_crc;
    last_fault.offset = pc >= base && pc - base < task->code_len ? (uint16_t)(pc - base) : UINT16_MAX;
    last_fault.reason = reason;
}

bool nrios_task_active(uint32_t app_id)
{
    for (unsigned index = 0; index < NRIOS_SLOT_COUNT; ++index) {
        if (tasks[index].id == app_id && tasks[index].state == RUNNABLE) {
            return true;
        }
    }
    return false;
}

uint8_t nrios_task_start(const struct Slot *slot)
{
    const uint32_t id = le32(nrios_package_body(slot->bytes) + 8);
    if (nrios_task_active(id)) {
        return 12;
    }
    int alternate = -1;
    for (unsigned index = 0; index < NRIOS_SLOT_COUNT; ++index) {
        if (tasks[index].state == RUNNABLE) {
            continue;
        }
        if (tasks[index].id == id) {
            prepare(&tasks[index], index, slot);
            return 0;
        }
        if (alternate < 0 || (tasks[alternate].state != EMPTY && tasks[index].state == EMPTY)) {
            alternate = (int)index;
        }
    }
    if (alternate < 0) {
        return 12;
    }
    prepare(&tasks[alternate], (unsigned)alternate, slot);
    return 0;
}

uint8_t nrios_task_stop(uint32_t app_id)
{
    for (unsigned index = 0; index < NRIOS_SLOT_COUNT; ++index) {
        if (tasks[index].state == RUNNABLE && tasks[index].id == app_id) {
            tasks[index].state = STOPPED;
            return 0;
        }
    }
    return 8;
}

void nrios_task_step(void)
{
    for (unsigned offset = 0; offset < NRIOS_SLOT_COUNT; ++offset) {
        const unsigned index = (next_task + offset) % NRIOS_SLOT_COUNT;
        struct Task *task = &tasks[index];
        if (task->state != RUNNABLE) {
            continue;
        }
        next_task = (index + 1) % NRIOS_SLOT_COUNT;
        const enum DispatchReason reason = nrios_xtensa_dispatch(&task->context, SLICE_CYCLES);
        if (reason == RETURNED) {
            task->state = EXITED;
            task->context.pc = 0;
        } else if (reason == EXCEPTION) {
            task->state = FAULTED;
            record_fault(task, index, reason);
        } else if (++task->slices == MAX_SLICES) {
            task->state = BUDGET_EXCEEDED;
            record_fault(task, index, reason);
        }
        return;
    }
}

uint8_t nrios_task_run(const struct Slot *slot, uint8_t *out, size_t *written)
{
    if (nrios_task_active(le32(nrios_package_body(slot->bytes) + 8))) {
        return 12;
    }
    unsigned arena = 0;
    while (arena < NRIOS_SLOT_COUNT && tasks[arena].state == RUNNABLE) {
        ++arena;
    }
    if (arena == NRIOS_SLOT_COUNT) {
        return 12;
    }

    struct Task direct;
    prepare(&direct, arena, slot);
    const enum DispatchReason reason = nrios_xtensa_dispatch(&direct.context, RUN_CYCLES);
    if (reason != RETURNED) {
        record_fault(&direct, arena, reason);
        return 11;
    }
    put32(out, direct.context.registers[2]);
    out[4] = (uint8_t)direct.events.count;
    for (size_t index = 0; index < direct.events.count; ++index) {
        put32(out + 5 + index * 4, direct.events.values[index]);
    }
    *written = 5 + direct.events.count * 4;
    return 0;
}

size_t nrios_tasks_snapshot(uint8_t *out)
{
    uint8_t count = 0;
    out[1] = 0; // Privileged Xtensa development tasks.
    for (unsigned index = 0; index < NRIOS_SLOT_COUNT; ++index) {
        const struct Task *task = &tasks[index];
        if (task->state == EMPTY) {
            continue;
        }
        uint8_t *row = out + 2 + count++ * 28;
        const bool ended = task->state == FAULTED || task->state == BUDGET_EXCEEDED;
        put32(row, task->id);
        row[4] = (uint8_t)task->state;
        put32(row + 5, task->state == EXITED ? task->context.registers[2] : 0);
        put32(row + 9, ended ? task->context.cause : 0);
        put32(row + 13, task->context.pc);
        put32(row + 17, task->state == FAULTED ? task->context.address : 0);
        put16(row + 21, task->slices);
        row[23] = task->events.count != 0;
        put32(row + 24, task->events.count ? task->events.values[task->events.count - 1] : 0);
    }
    out[0] = count;
    return 2 + count * 28;
}

size_t nrios_task_last_fault(uint8_t *out)
{
    if (!last_fault.reason) {
        return 0;
    }
    put32(out, last_fault.id);
    out[4] = (uint8_t)last_fault.reason;
    put32(out + 5, last_fault.pc);
    return 9;
}

size_t nrios_task_last_fault_location(uint8_t *out)
{
    if (!last_fault.reason || last_fault.offset == UINT16_MAX) {
        return 0;
    }
    put32(out, last_fault.id);
    put32(out + 4, last_fault.version);
    put32(out + 8, last_fault.code_crc);
    put16(out + 12, last_fault.offset);
    return 14;
}
