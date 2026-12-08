# NriOS architecture and implementation plan

## ADR 001 · Native applications and portable storage

NriOS uses a heap-free Rust core for package validation, flash transactions, and the management protocol. The ESP32-C3 adapter supplies flash, UART, and native execution. A package targets one architecture and application ABI. It carries an ID, restricted ASCII name, version, architecture, ABI, executable length, entry offset, data and stack declarations, and integrity checks.

ESP32-C3 Phase 1 uses independently linked RV32IMC applications, each linked for the same exclusive 2 KiB execution region in instruction RAM. Firmware copies validated words into that region and executes a local `fence.i` before calling the entry point. The SDK links at zero and limits an app to self-contained position-independent code, stack locals, and one optional integer event callback. The device offers sequential, synchronous execution from a dedicated stack, with two independently persistent logical slots. Development apps are trusted native machine-mode code. CRC detects accidental corruption. ADR 003 records the subsequent scheduling and signed-release changes. Generalized hardware isolation, watchdog recovery, mutable global application data, and arbitrary ELF relocation remain open.

The flash registry gives each logical slot two independent 4 KiB sectors. Updates erase the inactive bank and write the new image before committing a header containing a monotonically increasing generation, header CRC, and content CRC. The previous bank stays intact. Deletion commits a tombstone; it releases the logical slot and retains stale bytes until overwritten. The boot scan considers only fully validated records. This design assumes sector-local erase, aligned flash writes, and a dedicated data partition. All addresses are checked against the selected image's partition layout. The application store at `0x110000` uses four sectors in the checked-in 4 MiB development layout.

Zephyr LLEXT uses ELF and relocation. This offers broader language and linkage support at a cost in loader complexity and per-architecture testing. Tock uses architecture-specific application images and memory isolation. NriOS uses neither loader directly. The initial Rust dependencies are Espressif HAL, its bootloader integration and flash storage under MIT or Apache-2.0 terms, plus embedded-storage traits under the same dual license. Zephyr reference code is Apache-2.0. Tock uses Apache-2.0 or MIT for its kernel with per-component terms.

References

- [ESP32-C3 memory types](https://docs.espressif.com/projects/esp-idf/en/stable/esp32c3/api-guides/memory-types.html)
- [ESP-IDF partition tables](https://docs.espressif.com/projects/esp-idf/en/stable/esp32c3/api-guides/partition-tables.html)
- [ESP32-C3 technical reference manual](https://www.espressif.com/sites/default/files/documentation/esp32-c3_technical_reference_manual_en.pdf)
- [RISC-V Zifencei](https://docs.riscv.org/reference/isa/unpriv/zifencei.html)
- [Zephyr LLEXT](https://docs.zephyrproject.org/latest/services/llext/index.html)
- [Tock](https://github.com/tock/tock)
- [Espressif Rust HAL](https://github.com/esp-rs/esp-hal)

## Hardware model and support matrix

| Targets | Candidate native model | Current support |
| --- | --- | --- |
| ESP32-C3 | RV32IMC code copied into aligned instruction RAM, with flash persistence and local instruction synchronization | Initial adapter. Verification status in the README |
| ESP32-C6 | RISC-V executable RAM, flash journal and round-robin scheduling | Native lifecycle and tasks verified in Espressif QEMU with a DOUT flash image. Physical board pending |
| ESP32-P4 | RISC-V with target-specific interrupt controller and multicore support | Planned |
| ATmega328P, ATmega2560 | Slot-relative AVR flash code, boot-section self-programming, EEPROM GPIO configuration | Native lifecycle and peripherals verified in simavr. Physical boards pending |
| ESP32 LX6 | Xtensa call0 app code copied into internal IRAM with a separately owned stack. Exception vectors and CCOMPARE0 return control to the UART kernel | Verified native lifecycle, resumable time slicing, and fault recovery in Espressif QEMU |
| ESP32-S3 LX7 | Xtensa call0 with separate executable and data SRAM ranges. Optional SPI journal with two erase banks per slot | Native lifecycle, resumable time slicing, fault recovery and SPI flash reboot persistence verified in QEMU |
| ESP8266, ESP32-S2 | Target-specific Xtensa ABI and interrupt, flash and executable RAM mappings | Planned |
| STM32F100RB | Thumb execution from SRAM, with a physical flash driver and a separate volatile QEMU profile | Native lifecycle verified in the volatile emulator profile. Physical flash pending |
| STM32F405RGT6 | Cortex-M4 Thumb with soft-float ABI. Four physical 128 KiB sectors provide distinct app banks | Lifecycle, MPU and signed updates verified in volatile Olimex STM32-H405 QEMU. Physical GPIO and flash pending |
| Other STM32 families | Thumb with device-specific peripheral and flash layout | Planned |
| Raspberry Pi Pico (RP2040) | Thumb from SRAM on core 0. ROM flash operations run with interrupts masked and core 1 parked | Native lifecycle verified on rp2040js with a volatile store. Physical flash path pending |
| RP2350 | Separate Arm and RISC-V profiles. Validate security attribution and executable mapping per profile | Planned |
| Additional microcontrollers | Add chip, board, architecture and storage definitions with build and hardware gates | Unclassified until reviewed |

Physical chip, board wiring, and available-to-app capabilities belong to different records. Probe identity must come from a verified protocol handshake or explicit operator selection. Board identity is optional. The first adapter records only capabilities needed for the implemented workflow. It has no automatic programmer, lock control, or authorization to flash a physical board.

- [ATmega328P data sheet](https://ww1.microchip.com/downloads/en/DeviceDoc/ATmega328P-Data-Sheet-DS40002061B.pdf)
- [Arm Cortex-M documentation](https://developer.arm.com/documentation/dui0553/latest/)
- [ESP32-S3 memory types](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/memory-types.html)
- [RP2040 data sheet](https://datasheets.raspberrypi.com/rp2040/rp2040-datasheet.pdf)

## Acceptance and sequence

1. Build an ESP32-C3 ELF and boot it through the Espressif image and bootloader path. Obtain an NriOS protocol response over UART.
2. Build two distinct app ELFs using the RV32IMC target. Install and execute each via serial. Check distinct emitted values and return codes.
3. Reboot with the same flash image. Confirm both remain installed and runnable. Update A, confirm B is unchanged, and remove A while B remains runnable across reboot.
4. Inject partial erases and writes into the physical flash contract on the host. For every interrupted update or deletion, confirm unrelated apps are readable and the replaced record is either the prior value or a complete committed value.
5. Boot and repeat on physical ESP32-C3 hardware before marking board support verified. Measure ELF sections and real hardware memory/timing independently.
6. Extend scheduling, configuration, resource ownership, module drivers, diagnostics and fault recovery. Build and measure AVR Nano next. Add the desktop manager after the device workflows are available. Expand target coverage before production security, release benchmarking and ECM.

## ADR 002 · Native desktop and capability-driven extensions

NriOS Studio uses Rust, egui/eframe with the OpenGL renderer, the shared NriOS binary framing code, and native serial transport. App builds invoke the selected toolchain off the UI thread, validate the executable and package it in Rust. This keeps compilation on the host. A device session holds its serial port open across requests and pins the device to the selected transport. QEMU access stays on loopback. The editor supports freestanding Rust, C, C++, and Assembly for the implemented ABI.

Studio reads hardware family, ABI, memory and storage limits from the device handshake. It separately probes GPIO support. The ESP32-C3 board-support layer owns GPIO3 and GPIO10 and prevents configuration of non-advertised pins. The GPIO module uses a separate two-sector partition so changes can coexist with the original application store. It restores boot configuration once at startup and reports live reads on request. The two pins are a development profile, and board owners must check what is actually wired to them. Future adapters can advertise other capabilities after implementing and verifying their hardware behavior.

The first Studio release retained one compiler target, ESP32-C3 RV32IMC. The current toolchains also cover ESP32-C6, both Nano AVR targets, STM32F100RB, STM32F405, and Raspberry Pi Pico (RP2040). New targets require their own loader, linker definition, board and flash geometry, and acceptance tests.

## ADR 003 · Native task dispatch and target-specific reservations

The ESP32-C3 scheduler preserves each task's full integer register context, PC, and independent code and stack regions. The SYSTIMER alarm bounds each dispatch to a nominal 1.5 ms quantum. Round-robin scheduling interleaves runnable tasks and UART requests. The total budget is 64 timer slices or 512 traps, whichever is reached first. Faults and budget exhaustion stop a task and are retained as task diagnostics. Compatibility RUN waits for completion using the same scheduler. The previous ABI callback is preserved as an ecall trampoline, with the context value now opaque.

The tested ESP bootloader has already reserved PMP entries. The running image reports that condition and uses trusted machine tasks. The optional PMP path requires unprivileged ISA support and initially free PMP entries before enabling per-task RX and RW regions. The path requires direct verification with the selected boot chain. Machine-mode task fault recovery handles controlled CPU traps and timer overruns. It cannot provide memory protection against an application that writes arbitrary memory, manipulates privileged state, or leaves hardware in an unsafe state.

For AVR, execution takes place directly from validated flash banks, with self-programming delegated to an SPM routine inside the smallest boot section. The image provides reset jumps at all four BOOTSZ boundaries for BOOTRST-configured devices. AVR5 and AVR6 expose two logical app slots and require slot-relative code. Flash and module EEPROM each use separate recovery banks. Timer1 time-slices two trusted background apps with separate stacks in the shared AVR address space. A watchdog reset recovers a hang that prevents timer interrupts and clears running task state.

STM32F100RB uses native Thumb code loaded into SRAM. A physical-board profile owns a 16 KiB flash store with four logical erase sectors, each spanning four physical STM32 pages. The QEMU board's flash is ROM, so a separate build uses real volatile SRAM slots. Both profiles have the same management protocol and report the persistence capacity of their selected storage. The production board flash path still needs physical bring-up.

The development and signed ESP32-C3 firmware are separate builds. Signature verification uses ed25519-dalek under its BSD-3-Clause license and a public key supplied by the release operator. Apps remain signed in the flash journal. A trusted installer and non-erased flash are assumptions behind the software rollback policy. Physical provisioning and protection mechanisms remain separate from this policy.

- [AVR self-programming and boot sections](https://www.microchip.com/en-us/product/ATmega328P)
- [STM32F100 reference manual](https://www.st.com/resource/en/reference_manual/cd00246267-stm32f100xx-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)
- [QEMU STM32F100 SoC flash model](https://github.com/qemu/qemu/blob/v10.0.0/hw/arm/stm32f100_soc.c)
- [Ed25519 implementation](https://github.com/dalek-cryptography/curve25519-dalek)

The Pico shares the trusted Thumb loader and scheduler with STM32F100RB. Its board profile programs flash from SRAM using RP2040 ROM routines. The store places the commit record and package on different 256-byte programming pages inside an erase sector. The simulator retains apps and GPIO configuration in RAM for the duration of a run.

The Thumb scheduler holds two separate code and PSP stack arenas. The SVC handler enters the application context and parks the kernel frame on MSP. SysTick saves the interrupted registers, then returns to the UART loop. Round robin dispatch uses nominal 1 ms slices with a limit of 1,000 completed slices per task. STM32 enables USART1 RX interrupts during background dispatch and preserves the remaining slice when a byte interrupts a task. Pico uses the UART receive FIFO. A synchronous Run reserves a free arena and arms a nominal 100 ms limit. The loader retains the last failure kind, app ID, and stacked PC. Default Thumb builds run trusted applications that leave timer, interrupt, and memory configuration under kernel control. The optional MPU profile enters unprivileged Thread mode. The protected scheduler switches the app code and stack regions at dispatch and leaves the kernel and peer arenas outside the app map. An explicit 32-byte SVC region mediates emit and exit. Physical STM32F100RB lacks an MPU. QEMU Cortex-M3 proves the protection design on its modeled MPU. Physical Pico MPU behavior and device-level threat boundaries remain to be verified.

The Xtensa scheduler parks the call0 kernel frame and returns through EPC1 into an app context. On a CCOMPARE0 interrupt it saves the general registers, SAR, hardware loop registers, boolean register, and MAC16 registers before restoring the kernel. Round-robin dispatch resumes each task in its own IRAM arena and stack. The current profiles use trusted integer apps on a single core. Floating-point context and hardware-backed app isolation remain separate verification gates.
