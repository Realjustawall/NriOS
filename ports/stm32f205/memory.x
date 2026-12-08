/* QEMU netduino2 model, not an instruction to flash hardware. Reserve
 * no application flash; the optional development registry is volatile. */
MEMORY {
    FLASH : ORIGIN = 0x08000000, LENGTH = 64K
    RAM : ORIGIN = 0x20000000, LENGTH = 128K
}
