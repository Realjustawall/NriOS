#include "serial_probe.h"
#ifdef NRIOS_LX106_TRIAL
#include "lifecycle.h"
#endif

/* UART0 in the ESP8266 RTOS SDK; unlike the ESP32-S2 this uses one FIFO address. */
#define UART0_STATUS (*(volatile uint32_t *)UINT32_C(0x6000001c))
#define UART0_FIFO (*(volatile uint32_t *)UINT32_C(0x60000000))
#define UART_COUNT UINT32_C(0xff)

static struct ProbeDecoder decoder;
#ifdef NRIOS_LX106_TRIAL
static uint8_t wire[PROBE_TRIAL_WIRE];
static uint8_t payload[LX106_PACKAGE_BYTES];
#else
static uint8_t wire[PROBE_WIRE];
#endif

void nrios_lx106_main(void)
{
#ifdef NRIOS_LX106_TRIAL
    nrios_lx106_mount();
#endif
    // Use the ROM's UART0 settings. Crystal-dependent baud and watchdog
    // duration need actual board qualification, not an ISA fixture.
    for (;;) {
        if ((UART0_STATUS & UART_COUNT) == 0) continue;
        const uint8_t byte = (uint8_t)UART0_FIFO;
#ifdef NRIOS_LX106_TRIAL
        const size_t count = nrios_trial_feed(&decoder, 14, byte, payload, sizeof(payload),
                                              nrios_lx106_operation, wire);
#else
        const size_t count = nrios_probe_feed(&decoder, 14, byte, wire);
#endif
        for (size_t i = 0; i < count; ++i) {
            while (((UART0_STATUS >> 16) & UART_COUNT) != 0) {}
            UART0_FIFO = wire[i];
        }
    }
}
