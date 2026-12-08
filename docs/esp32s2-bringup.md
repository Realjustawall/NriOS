# ESP32-S2: compile-verified UART probe

The separate S2 probe builds with Espressif's ESP32-S2 Xtensa GCC wrapper
and packages with the actual S2 chip ID. It is not a deployable app target
in Studio and it is not counted among the simulated native profiles.
No ESP32-S2 virtual machine or physical board has run this image.

```sh
tools/build-s2-probe.sh
python3 tests/s2_probe.py
```

Set `NRIOS_XTENSA_S2_GCC` and `ESPFLASH` if the S2 compiler and espflash
are not on PATH. The build was verified with Espressif GCC 14.2.0
(esp-14.2.0_20241119) and espflash 4.7.0. Output stays under
`build/esp32s2-probe`; the build script never opens a serial port.

- The linker puts the vector table and startup in S2 IRAM, reserves a
  disjoint physical SRAM window for data/stack, and uses the S2 DROM and
  IROM windows. It checks the alias offset and minimum stack headroom.
- The test verifies an executable, relocation-free Xtensa ELF, the linked
  entry point and segments, the S2 chip ID, the ESP-IDF app descriptor, MMU
  page alignment, boot/app image checksums and SHA-256, and the factory-only
  partition table. Firmware layout uses the documented
  [S2 flash offsets](https://docs.espressif.com/projects/esptool/en/latest/esp32s2/esptool/flashing-firmware.html)
  0x1000, 0x8000, and 0x10000.
- The startup code masks interrupts and inherits the bundled bootloader's
  [UART0 console](https://docs.espressif.com/projects/esp-techpedia/en/latest/esp-friends/get-started/try-firmware/try-firmware-hardware/esp32s2.html).
  The S2 UART0 receiver uses the PeriBus2 FIFO alias used by
  [ESP-HAL's S2 path](https://github.com/esp-rs/esp-hal/blob/esp-hal-v1.2.3/esp-hal/src/uart/low_level/v1.rs);
  it does not reuse an S3 peripheral base address.
- The host test executes the exact C framing implementation, independently
  verifying round-trip INFO with escaped bytes, CRC rejection, malformed
  frame recovery, bounds and denied install/run operations. It does not
  simulate the UART, boot ROM or flash controller. INFO identifies the
  reserved S2 probe (13) and advertises no app ABI, slots, or memory size.

The available Espressif QEMU binary has ESP32 and ESP32-S3 Xtensa machine
models, not ESP32-S2. The
[official emulator device list](https://github.com/espressif/esp-emulator)
also does not list S2. A verified S2 hardware or full-machine test remains
necessary before enabling even probe discovery as a supported device.
