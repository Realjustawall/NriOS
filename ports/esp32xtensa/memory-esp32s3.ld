/* IRAM at 0x40378000 aliases DRAM at 0x3fc88000 on silicon.
   Use the nonoverlapping DRAM range at 0x3fca0000. */
MEMORY {
    IRAM (rx) : ORIGIN = 0x40378000, LENGTH = 32K
    APP (rx) : ORIGIN = 0x40380000, LENGTH = 4K
    DRAM (rw) : ORIGIN = 0x3fca0000, LENGTH = 128K
}
/* S3 shares MMU entries between the IROM and DROM address windows. */
__flash_descriptor = 0x3c000020;
__flash_text = 0x42010020;
