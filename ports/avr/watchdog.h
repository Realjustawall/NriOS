/* Keep a single dispatch record in SRAM across a watchdog reset. Cold or
 * external resets discard it. It is never written to flash or EEPROM. */
enum { WATCHDOG_TASK = 0x69, WATCHDOG_RUN = 0x96 };
enum { NATIVE_FAULT_TIMER = 2, NATIVE_FAULT_WATCHDOG = 3 };

typedef struct {
    uint32_t app_id;
    uint32_t app_id_inverse;
    uint16_t request_id;
    uint16_t request_id_inverse;
    uint8_t mode;
} WatchdogRecord;

static volatile WatchdogRecord watchdog_record __attribute__((section(".noinit")));
volatile uint8_t avr_reset_flags __attribute__((section(".noinit")));

static void watchdog_prepare(uint32_t app_id, uint16_t request_id, uint8_t mode) {
    watchdog_record.app_id = app_id;
    watchdog_record.app_id_inverse = ~app_id;
    watchdog_record.request_id = request_id;
    watchdog_record.request_id_inverse = (uint16_t)~request_id;
    watchdog_record.mode = mode;
}

static uint8_t watchdog_recover(uint32_t *app_id, uint16_t *request_id) {
    const uint8_t mode = watchdog_record.mode;
    watchdog_record.mode = 0;
    if (!(avr_reset_flags & _BV(WDRF)) || (mode != WATCHDOG_RUN && mode != WATCHDOG_TASK)) return 0;
    const uint32_t id = watchdog_record.app_id;
    const uint16_t request = watchdog_record.request_id;
    if (!id || (id ^ watchdog_record.app_id_inverse) != UINT32_MAX
        || (request ^ watchdog_record.request_id_inverse) != UINT16_MAX) return 0;
    *app_id = id;
    *request_id = request;
    return mode;
}
