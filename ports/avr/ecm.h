/* ECM report v1. The selected bits are active-low in AVR hardware. */
#if defined(__AVR_ATmega328P__)
#define ECM_SOURCE_HARDWARE 3
#else
#define ECM_SOURCE_HARDWARE 4
#endif

#ifdef NRIOS_AVR_ECM_FIXTURE
#define ECM_SOURCE (ECM_SOURCE_HARDWARE + 2)
#else
#define ECM_SOURCE ECM_SOURCE_HARDWARE
#endif

#define ECM_AVR_FLAGS 0xff80u
#define AVR_FLASH_WRITE_LOCKED 27u

/* LPM in the boot section reads fixed fuse/lock locations. No SPM
 * instruction is executed by this routine. Management keeps IRQs off. */
__attribute__((section(".bootloader"), noinline))
static uint16_t ecm_read_fuses(void) {
    uint8_t high = boot_lock_fuse_bits_get(GET_HIGH_FUSE_BITS);
    uint8_t locks = boot_lock_fuse_bits_get(GET_LOCK_BITS);
    return (uint16_t)high << 8 | locks;
}

static uint8_t avr_app_flash_locked(void) {
    // BLB01 is active low and blocks SPM writes to the application section.
    return !(ecm_read_fuses() & _BV(2));
}

static uint16_t ecm_command(uint8_t *data, uint16_t length) {
    if (length) {
        data[0] = 3;
        return 1;
    }

    uint16_t active = (uint16_t)~ecm_read_fuses();
    uint8_t high = active >> 8;
    // Bits 7–9 cover BOOTRST, SPIEN and DWEN (Nano) or JTAGEN (Mega).
    // Bits 10–15 mirror LB1/LB2, BLB01/02 and BLB11/12.
    uint16_t enabled = (uint16_t)(high & 1u) << 7
        | (uint16_t)(high & 0x60u) << 3
        | (active & 0x3fu) << 10;
    data[0] = 0;
    data[1] = 1;
    data[2] = ECM_SOURCE;
    put16(data + 3, ECM_AVR_FLAGS);
    put16(data + 5, enabled);
    data[7] = 0; // BOOTRST describes a fuse, not a measured boot mode.
    data[8] = 0;
    return 9;
}
