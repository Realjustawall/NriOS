MEMORY {
    IRAM (rx) : ORIGIN = 0x40080000, LENGTH = 32K
    APP (rx) : ORIGIN = 0x40088000, LENGTH = 4K
    DRAM (rw) : ORIGIN = 0x3ffb0000, LENGTH = 128K
}
__flash_descriptor = 0x3f400020;
__flash_text = 0x400d0020;
