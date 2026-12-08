/* The main loop and management handlers run with interrupts disabled. Only
 * native dispatch enables interrupts, and Timer1 returns to the main loop. */
typedef struct {
    uint32_t values[8];
    uint8_t count;
} Events;

typedef int32_t (*Emit)(void *, uint32_t);
typedef int32_t (*NativeEntry)(Emit, void *);

enum { TASK_RUNNABLE = 1, TASK_EXITED = 2, TASK_STOPPED = 4, TASK_EXPIRED = 5 };
enum { DISPATCH_TIMER = 1, DISPATCH_EXIT = 2 };
#define APP_STACK_BYTES (STACK_MAX + 64u)
#define RUN_COMPARE 24999u // 100 ms at 16 MHz, divided by 64.
#define SLICE_COMPARE 15u // 64 us, under one 115200 baud UART character.
#define TASK_SLICE_LIMIT 15625u // One second of nominal scheduled CPU time.

typedef struct {
    uint32_t id;
    NativeEntry entry;
    uint16_t sp;
    uint16_t slices;
    uint8_t state;
    uint8_t has_event;
    uint32_t last_event;
    uint32_t pc;
    int32_t exit_code;
} Task;

extern _Noreturn void avr_enter(NativeEntry entry, Emit emit, void *context, uint8_t *stack_top);
extern _Noreturn void avr_resume(uint16_t sp);
jmp_buf avr_run_context;
volatile uint32_t avr_interrupted_word_pc;
volatile uint16_t avr_suspended_sp;
volatile int32_t avr_exit_code;
static uint32_t last_fault_id;
static uint32_t last_fault_pc;
static uint8_t last_fault_kind;
static uint8_t app_stacks[SLOTS][APP_STACK_BYTES];
static Task tasks[SLOTS];
static uint8_t next_task;

static int32_t emit(void *context, uint32_t event) {
    Events *events = context;
    if (events->count == 8) return -1;
    events->values[events->count++] = event;
    return 0;
}

static int32_t task_emit(void *context, uint32_t event) {
    Task *task = context;
    task->last_event = event;
    task->has_event = 1;
    return 0;
}

static NativeEntry native_entry(Record app) {
    uint16_t address = app.address + SPM_PAGESIZE
        + pgm_read_word_near(app.address + REG_HEADER + 18);
    return (NativeEntry)(uintptr_t)(address / 2);
}

static uint8_t dispatch(uint8_t slot, volatile uint16_t sp, NativeEntry entry, Emit callback,
                        void *context, volatile uint16_t compare) {
#ifdef RAMPZ
    const uint8_t saved_rampz = RAMPZ;
#endif
#ifdef EIND
    const uint8_t saved_eind = EIND;
#endif
    uint8_t reason;
    switch (setjmp(avr_run_context)) {
    case 0:
        wdt_enable(WDTO_250MS);
        TCCR1A = 0;
        TCCR1B = 0;
        TCNT1 = 0;
        OCR1A = compare;
        TIFR1 = _BV(OCF1A);
        TIMSK1 = _BV(OCIE1A);
        TCCR1B = _BV(WGM12) | _BV(CS11) | _BV(CS10);
        if (sp) avr_resume(sp);
        avr_enter(entry, callback, context, app_stacks[slot] + APP_STACK_BYTES - 1);
    case DISPATCH_EXIT:
        reason = DISPATCH_EXIT;
        break;
    default:
        reason = DISPATCH_TIMER;
        break;
    }
    wdt_disable();
    watchdog_record.mode = 0;
    TCCR1B = 0;
    TIMSK1 = 0;
    TIFR1 = _BV(OCF1A);
#ifdef EIND
    EIND = saved_eind;
#endif
#ifdef RAMPZ
    RAMPZ = saved_rampz;
#endif
    return reason;
}

static void schedule(void) {
    for (uint8_t i = 0; i < SLOTS; ++i) {
        uint8_t slot = (next_task + i) % SLOTS;
        Task *task = &tasks[slot];
        if (task->state != TASK_RUNNABLE) continue;
        next_task = (slot + 1) % SLOTS;
        watchdog_prepare(task->id, 0, WATCHDOG_TASK);
        if (dispatch(slot, task->sp, task->entry, task_emit, task, SLICE_COMPARE) == DISPATCH_EXIT) {
            task->exit_code = avr_exit_code;
            task->state = TASK_EXITED;
        } else {
            task->sp = avr_suspended_sp;
            task->pc = 2u * avr_interrupted_word_pc;
            if (++task->slices == TASK_SLICE_LIMIT) task->state = TASK_EXPIRED;
        }
        return;
    }
}

static uint8_t task_active(uint32_t id) {
    for (uint8_t i = 0; i < SLOTS; ++i) {
        if (tasks[i].state == TASK_RUNNABLE && tasks[i].id == id) return 1;
    }
    return 0;
}

static uint16_t task_snapshot(uint8_t *data) {
    uint8_t count = 0;
    for (uint8_t i = 0; i < SLOTS; ++i) {
        const Task *task = &tasks[i];
        if (!task->state) continue;
        uint8_t *out = data + 3 + 28u * count++;
        put32(out, task->id);
        out[4] = task->state;
        put32(out + 5, (uint32_t)task->exit_code);
        put32(out + 9, task->state == TASK_EXPIRED ? NATIVE_FAULT_TIMER : 0);
        put32(out + 13, task->pc);
        put32(out + 17, 0); // No trap address for a timer interrupt.
        put16(out + 21, task->slices);
        out[23] = task->has_event;
        put32(out + 24, task->last_event);
    }
    data[0] = 0;
    data[1] = count;
    data[2] = 0; // AVR tasks share the kernel's address space.
    return 3u + 28u * count;
}

static uint16_t task_command(uint8_t op, uint8_t *data, uint16_t length) {
    if (op == 9 && !length) return task_snapshot(data);
    if (op == 12 && !length) {
        memset(data, 0, 3); // Unsigned, privileged development profile.
        return 3;
    }
    if ((op != 10 && op != 11) || length != 4) {
        data[0] = 3;
        return 1;
    }
    uint32_t id = le32(data);
    if (id) {
        for (uint8_t i = 0; i < SLOTS; ++i) {
            Task *task = &tasks[i];
            if (op == 11) {
                if (task->state != TASK_RUNNABLE || task->id != id) continue;
                task->state = TASK_STOPPED;
                return task_snapshot(data);
            }
            Record app = current(i);
            if (app.id != id) continue;
            if (task->state == TASK_RUNNABLE) {
                data[0] = 12;
                return 1;
            }
            *task = (Task){ .id = id, .state = TASK_RUNNABLE, .entry = native_entry(app) };
            memset(app_stacks[i], 0, APP_STACK_BYTES);
            return task_snapshot(data);
        }
    }
    data[0] = 8;
    return 1;
}
