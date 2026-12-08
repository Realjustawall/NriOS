#ifndef NRIOS_RISCV_H
#define NRIOS_RISCV_H

#include <stdint.h>

#if !defined(__riscv) || __riscv_xlen != 32
#error "The NriOS mailbox ABI is currently available only on supported RV32 firmware."
#endif

enum {
    NRIOS_IPC_OK = 0,
    NRIOS_IPC_UNAVAILABLE = 1, /* Peer is not live, self-send, or local queue empty. */
    NRIOS_IPC_FULL = 2,
};

/* Pass payload by value; the kernel never dereferences an application pointer. */
static inline uint32_t nrios_ipc_send(uint32_t peer, uint32_t value) {
    register uint32_t a0 __asm__("a0") = peer;
    register uint32_t a1 __asm__("a1") = value;
    register uint32_t a7 __asm__("a7") = 4;
    __asm__ volatile ("ecall" : "+r"(a0), "+r"(a1) : "r"(a7) : "memory");
    return a0;
}

static inline uint32_t nrios_ipc_receive(uint32_t *sender, uint32_t *value) {
    register uint32_t a0 __asm__("a0");
    register uint32_t a1 __asm__("a1");
    register uint32_t a2 __asm__("a2");
    register uint32_t a7 __asm__("a7") = 5;
    __asm__ volatile ("ecall" : "=r"(a0), "=r"(a1), "=r"(a2) : "r"(a7) : "memory");
    if (a0 == NRIOS_IPC_OK) {
        *sender = a1;
        *value = a2;
    }
    return a0;
}

/* ESP32-C3/C6 development profiles with runtime GPIO ownership. */
enum {
    NRIOS_PIN_OK = 0,
    NRIOS_PIN_INVALID = 1,
    NRIOS_PIN_BUSY = 2,
    NRIOS_PIN_UNAVAILABLE = 3,
};

static inline uint32_t nrios_pin_claim(uint32_t pin, uint32_t initial_high) {
    register uint32_t a0 __asm__("a0") = pin;
    register uint32_t a1 __asm__("a1") = initial_high;
    register uint32_t a7 __asm__("a7") = 6;
    __asm__ volatile ("ecall" : "+r"(a0), "+r"(a1) : "r"(a7) : "memory");
    return a0;
}

static inline uint32_t nrios_pin_write(uint32_t pin, uint32_t high) {
    register uint32_t a0 __asm__("a0") = pin;
    register uint32_t a1 __asm__("a1") = high;
    register uint32_t a7 __asm__("a7") = 7;
    __asm__ volatile ("ecall" : "+r"(a0), "+r"(a1) : "r"(a7) : "memory");
    return a0;
}

static inline uint32_t nrios_pin_release(uint32_t pin) {
    register uint32_t a0 __asm__("a0") = pin;
    register uint32_t a1 __asm__("a1") = 0;
    register uint32_t a7 __asm__("a7") = 8;
    __asm__ volatile ("ecall" : "+r"(a0), "+r"(a1) : "r"(a7) : "memory");
    return a0;
}

/* ESP32-C3/C6 development bus leases. I²C targets a 7-bit address;
 * SPI endpoint zero is the board's fixed chip-select. */
enum {
    NRIOS_BUS_I2C = 1, NRIOS_BUS_SPI = 2,
    NRIOS_BUS_OK = 0, NRIOS_BUS_INVALID = 1, NRIOS_BUS_BUSY = 2,
    NRIOS_BUS_UNAVAILABLE = 3, NRIOS_BUS_NACK = 4,
    NRIOS_BUS_TIMEOUT = 5, NRIOS_BUS_IO = 6,
};

static inline uint32_t nrios_bus_call(uint32_t operation, uint32_t first, uint32_t second,
                                      uint32_t word, uint32_t *read_value) {
    register uint32_t a0 __asm__("a0") = first;
    register uint32_t a1 __asm__("a1") = second;
    register uint32_t a2 __asm__("a2") = word;
    register uint32_t a7 __asm__("a7") = operation;
    __asm__ volatile ("ecall" : "+r"(a0), "+r"(a1) : "r"(a2), "r"(a7) : "memory");
    if (read_value && a0 == NRIOS_BUS_OK) {
        *read_value = a1;
    }
    return a0;
}

static inline uint32_t nrios_bus_claim(uint32_t bus, uint32_t endpoint) {
    return nrios_bus_call(9, bus, endpoint, 0, 0);
}

static inline uint32_t nrios_bus_release(uint32_t bus, uint32_t endpoint) {
    return nrios_bus_call(10, bus, endpoint, 0, 0);
}

static inline uint32_t nrios_i2c_exchange(uint32_t address, uint32_t tx_len, uint32_t rx_len,
                                          uint32_t tx_le, uint32_t *rx_le) {
    if (tx_len > 4 || rx_len > 4) return NRIOS_BUS_INVALID;
    return nrios_bus_call(11, address, tx_len | rx_len << 8, tx_le, rx_le);
}

static inline uint32_t nrios_spi_exchange(uint32_t mode, uint32_t len, uint32_t tx_le,
                                          uint32_t *rx_le) {
    return nrios_bus_call(12, mode, len, tx_le, rx_le);
}

/* ESP32-C3/C6 development profiles with the optional nrios-data partition.
 * These calls pass values only. The kernel selects the caller's namespace. */
enum {
    NRIOS_DATA_OK = 0, NRIOS_DATA_INVALID = 1, NRIOS_DATA_MISSING = 2,
    NRIOS_DATA_UNAVAILABLE = 3, NRIOS_DATA_QUOTA = 4, NRIOS_DATA_IO = 5,
    NRIOS_DATA_KEYS = 4,
};

static inline uint32_t nrios_data_call(uint32_t operation, uint32_t key, uint32_t value,
                                       uint32_t *read_value) {
    register uint32_t a0 __asm__("a0") = key;
    register uint32_t a1 __asm__("a1") = value;
    register uint32_t a7 __asm__("a7") = operation;
    __asm__ volatile ("ecall" : "+r"(a0), "+r"(a1) : "r"(a7) : "memory");
    if (read_value && a0 == NRIOS_DATA_OK) *read_value = a1;
    return a0;
}

static inline uint32_t nrios_data_get(uint32_t key, uint32_t *value) {
    return nrios_data_call(13, key, 0, value);
}

static inline uint32_t nrios_data_set(uint32_t key, uint32_t value) {
    return nrios_data_call(14, key, value, 0);
}

static inline uint32_t nrios_data_remove(uint32_t key) {
    return nrios_data_call(15, key, 0, 0);
}

#endif
