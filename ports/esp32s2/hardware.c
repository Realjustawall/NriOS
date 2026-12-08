#include "serial_probe.h"

#define UART0_STATUS (*(volatile uint32_t *)UINT32_C(0x3f40001c))
#define UART0_TXFIFO (*(volatile uint32_t *)UINT32_C(0x3f400000))
/* ESP32-S2 RX FIFO is read through the documented PeriBus2 alias.
 * The ESP HAL uses UART0 FIFO + 0x20c00000 for this exact SoC. */
#define UART0_RXFIFO (*(volatile const uint32_t *)UINT32_C(0x60000000))
#define UART_COUNT UINT32_C(0x03ff)

static struct ProbeDecoder decoder;
static uint8_t wire[PROBE_WIRE];

void nrios_s2_main(void)
{
    // Use the startup console configured by the bundled Espressif bootloader.
    // No flash operations, pin reconfiguration, eFuse or other writes.
    for (;;) {
        if ((UART0_STATUS & UART_COUNT) == 0) continue;
        const size_t count = nrios_probe_feed(&decoder, 13, (uint8_t)UART0_RXFIFO, wire);
        for (size_t i = 0; i < count; ++i) {
            while (((UART0_STATUS >> 16) & UART_COUNT) != 0) {}
            UART0_TXFIFO = wire[i];
        }
    }
}
