/* Internal padding is counted by ESP-HAL's mirrored DRAM reservation. */
. = ALIGN(4096);
KEEP(*(.nrios_code))
