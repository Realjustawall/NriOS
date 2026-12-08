#ifndef NRIOS_XTENSA_TASKS_H
#define NRIOS_XTENSA_TASKS_H

#include "journal.h"

bool nrios_task_active(uint32_t app_id);
uint8_t nrios_task_start(const struct Slot *slot);
uint8_t nrios_task_stop(uint32_t app_id);
uint8_t nrios_task_run(const struct Slot *slot, uint8_t *out, size_t *written);
size_t nrios_tasks_snapshot(uint8_t *out);
size_t nrios_task_last_fault(uint8_t *out);
size_t nrios_task_last_fault_location(uint8_t *out);
void nrios_task_step(void);

#endif
