# UART management protocol v1

The ESP32-C3 adapter exposes UART0 at 115200 baud, 8-N-1, with no hardware flow control. The chip signals in this build are GPIO20 RX and GPIO21 TX. Use the board's documented wiring and 3.3 V logic. The CLI's emulator endpoint is loopback-only.

## Frame format

A frame starts and ends with `0x7e`. Within the frame, encode `0x7d` and `0x7e` as `0x7d` followed by the byte XOR `0x20`. The unescaped body is version (u8), operation (u8), request ID (u16), payload length (u16), payload, and IEEE CRC-32 (u32). The CRC covers the header and payload. Multibyte values use little-endian order.

Requests use protocol version 1 and payload lengths up to 2,096 bytes for unsigned apps or 2,164 bytes for signed envelopes, subject to the target code limit. The receiver discards invalid lengths, malformed escapes, bad CRCs, oversized frames, and incomplete frames after a 750 ms gap. Send one request at a time and wait for its response. A timed-out mutating request may have committed; query application state before retrying.

Response operation has bit 7 set. The request ID is echoed. The first payload byte is a status code. Status 0 permits the operation-specific data shown below.

| Operation | Code | Request | Successful response after status |
| --- | --- | --- | --- |
| Info | 1 | Empty | Architecture, ABI (u16 each), available slots (u8), max code and stack (u16 each), flash capacity, chip SRAM capacity, and usable app store capacity (u32 each) |
| List | 2 | Empty | Count (u8), then that many 30-byte metadata records |
| Install or update | 3 | Entire package | One metadata record |
| Remove | 4 | App ID (u32) | Empty |
| Run | 5 | App ID (u32) | Exit code (i32), event count (u8), then that many u32 events |

Info reports zero slots and zero usable app store capacity if the app partition cannot be opened. The metadata record comprises ID, version (u32 each), code size, entry offset, stack declaration (u16 each), and a 16-byte NUL-padded name.

| Status | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Unsupported protocol version |
| 2 | Unknown operation |
| 3 | Invalid request or package |
| 4 | Incompatible target or ABI |
| 5 | Package CRC failure |
| 6 | Flash, registry conflict, or layout error |
| 7 | All logical slots occupied |
| 8 | Application ID absent |
| 9 | Generation exhausted |
| 27 | AVR application flash writes locked by BLB01 |
| 28 | STM32 application flash is write-protected or its protection state is unknown |

## Package format

| Field | Bytes |
| --- | --- |
| Magic `NRA1` | 4 |
| Architecture (see target IDs below) | 2 |
| Application ABI | 2 |
| Nonzero application ID | 4 |
| Nonzero application version | 4 |
| Code length | 2 |
| Entry byte offset | 2 |
| Declared application stack use | 2 |
| Static data size (ABI 1 requires zero) | 2 |
| Name, printable ASCII and NUL padding | 16 |
| CRC-32 of code | 4 |
| CRC-32 of preceding header bytes | 4 |
| Native application code | Declared length |

Target IDs are 1 for ESP32-C3, 2 for ATmega328P, 3 for ATmega2560, 4 for STM32F100RB, 5 for ESP32-C6, 6 for Raspberry Pi Pico (RP2040), 7 for STM32F405, 8 for ESP32 LX6, 9 for ESP32-S3 LX7, 10 for Raspberry Pi Pico 2 (RP2350 ARM), and 11 for Raspberry Pi Pico 2 (RP2350 RISC-V). Match the package architecture to the value returned by Info. Code size, stack size, and entry constraints depend on the target. For ESP32-C3, ABI 1 requires 4–2,048 bytes of code in whole words, an aligned RV32IMC entry, a 16-byte aligned stack declaration of at most 2,048 bytes, and position-independent code. ID defines the update target. Version is an operator-supplied label. The SDK's linker rejects static data sections and the packaging tool accepts one RV32 executable section and no residual relocations. The tools expect a trusted toolchain and application author. Bytecode validation, instruction filtering, and signature verification are outside this development ABI.

The entry takes an event callback and its opaque context, as specified by [nrios_app.h](../sdk/nrios_app.h). Pass the original context back unchanged when emitting an event. The callback records at most eight values and returns -1 when full. The entry must return an i32 and preserve RV32 psABI callee-saved registers, including `s0`. Stack space is a shared 2 KiB execution area dedicated to applications and cleared before each call. The declared size is checked at installation. These stack and register details describe the RV32 ABI. On STM32F100RB, STM32F405, RP2040, and RP2350 ARM, the entry follows AAPCS32 for Thumb with a halfword-aligned code offset. The loader uses a dedicated PSP stack with space reserved for exception entry. The declared stack limit is checked at installation. The synchronous Thumb runner applies a nominal 100 ms execution budget.

The ESP32 LX6 and ESP32-S3 LX7 profiles accept the Xtensa call0 calling convention. The entry offset and code length are aligned to four bytes. Applications receive the existing event callback and opaque context. The kernel copies code to IRAM with aligned word stores and synchronizes instruction fetch before entering the app. The synchronous runner reports status 11 and records operation 20 on an exception or an 8,000,000-cycle timer budget expiry. Background tasks use CCOMPARE0 and resume every 80,000 cycles until they return, fault, or exhaust 1,000 slices. Snapshots expose the Xtensa exception cause and PC. Operation 20 uses kind 1 for an Xtensa exception and kind 2 for budget expiry. App installation and removal are blocked while that app is active.

Before dispatch, the Xtensa kernel checks that the CCOMPARE0 deadline is still ahead of CCOUNT and retries arming if the deadline passed during setup.


## Persistent GPIO modules

This extension keeps protocol version 1. Clients probe operation 6. Status 2 indicates firmware without the extension. Status 6 can indicate that the GPIO configuration partition was unavailable. The ESP32-C3 development adapter reserves GPIO3 and GPIO10 for these modules. Firmware owns both pins independently of trusted native app execution. Check the development board's wiring before assigning an output.

| Operation | Code | Request | Successful response after status |
| --- | --- | --- | --- |
| List GPIO | 6 | Empty | Count (u8) and that many GPIO records |
| Configure GPIO | 7 | GPIO, mode, boot level, pull (four u8) | Updated GPIO list |
| Write output | 8 | GPIO, level (two u8) | Updated GPIO list |

A GPIO record is five u8 values ordered as GPIO, mode, boot level, pull, and current level. Mode 0 is unassigned, 1 is digital input, and 2 is digital output. Levels are 0 low or 1 high. Pull 0 is floating, 1 is pull-up, and 2 is pull-down. Only input modes accept pulls and only outputs accept a high boot level. Status 10 indicates a pin or mode that cannot perform an operation.

The firmware commits changed configuration to the reserved 8 KiB `nrios-gpio` partition before applying it. Two CRC-checked sectors provide recovery from a torn write. Input level is sampled from GPIO. Output level reports the commanded driver state. The write-output operation changes only the running output. The configured boot level is restored after reboot.

## Task, security and bus extensions

| Operation | Code | Request | Successful response after status |
| --- | --- | --- | --- |
| List tasks | 9 | Empty | Scheduler snapshot |
| Start task | 10 | App ID (u32) | Scheduler snapshot |
| Stop task | 11 | App ID (u32) | Scheduler snapshot |
| Security status | 12 | Empty | Signed policy enabled (u8) and hardware-backed unprivileged app mode enabled (u8) |
| I²C info | 13 | Empty | SDA pin, SCL pin, maximum write bytes, maximum read bytes, active flag (u8 each) |
| I²C transfer | 14 | 7-bit address, write length, read length (three u8), then write bytes | Read bytes |
| PWM status | 15 | Empty | Board pin number (u8), nominal frequency (u16), duty and active (u8 each) |
| PWM write | 16 | Duty (u8) | PWM status |
| ADC info | 17 | Empty | Board pin number (u8), precision bits (u8), reference (u8, 1 for AVCC or 2 for a dedicated analog reference, including the internal ESP ADC reference) |
| ADC read | 18 | Empty | Raw ADC count (u16) |
| Storage boot status | 19 | Empty | Partition status and GPIO partition available (u8 each) |
| Last native run fault | 20 | Empty | Empty if none, otherwise app ID (u32), kind (u8), stacked PC (u32) |
| SPI info | 21 | Empty | SCK, MOSI, MISO, active-low chip select, maximum transfer bytes (u8 each), clock in Hz (u32) |
| SPI transfer | 22 | Mode (u8, 0–3), then 1–32 transmit bytes | Equal-length receive bytes |
| BME280 info | 23 | Empty | Supported I²C addresses 0x76 and 0x77 (u8 each), without probing a sensor |
| BME280 sample | 24 | One supported I²C address (u8) | Temperature (i32 centidegrees Celsius), pressure (u32 Pa), relative humidity (u32 thousandths of a percent) |
| SSD1306 info | 25 | Empty | Supported addresses 0x3c and 0x3d, width, height, maximum characters per line (u8 each) |
| SSD1306 show | 26 | Address, first line length, second line length (u8 each), then both lines as printable ASCII | Empty |
| ECM hardware info | 27 | Empty | Report version, source (u8 each), known and set flag masks (u16 each), boot mode and chained state (u8 each) |
| Last application fault location | 28 | Empty | Empty or app ID, package version, code CRC32 (u32 each), code offset (u16) |

A scheduler snapshot is task count (u8), hardware-backed unprivileged app mode enabled (u8), followed by up to two 28-byte entries. Entry fields are App ID (u32), state (u8), exit code (i32), trap cause (u32), PC (u32), trap address (u32), completed time slices (u16), has last event (u8), last event (u32). States are 1 runnable, 2 exited, 3 faulted, 4 stopped, and 5 budget exceeded. Returned task records are retained until their slot is reused. Runs that fault return status 11. Status 12 indicates a busy application or task slot. On ESP32-C3/C6, applications can voluntarily yield via ecall number 3 in `a7`. The timer preempts code that keeps running. On STM32F100RB, STM32F405, RP2040, and RP2350 ARM, the scheduler uses nominal 1 ms SysTick slices, with a limit of 1,000 completed slices. The cause field is 1 for HardFault or 2 for budget expiry, and the fault address field is zero. Install, remove, and synchronous Run return status 12 for a currently active app. Synchronous Run also returns 12 when both task arenas are in use.

The RP2350 RISC-V development profile follows the RV32 psABI with the existing event and exit gateways. It reports two slots and machine-mode execution. The default profile and QEMU fixture report zero app-store bytes. The Hazard3 flash image reports 16 KiB of app journal capacity and has a separate 8 KiB GPIO journal. Its reserved flash area is separate from the ARM journal. Background dispatch uses the machine timer with nominal 1.5 ms slices and a limit of 64 slices or 512 traps per task. Task snapshots preserve the RISC-V machine trap cause, PC and trap value.

The signed RP2350 RISC-V board profile reports 16 KiB of app journal space in its own flash range. It denies application removal, GPIO changes, PWM writes, raw I²C/SPI transfers, BME280 sampling, and SSD1306 updates with status 13. Start and Run require U-mode PMP and return status 18 when it is unavailable. The PMP configuration maps the current app's code as read-only executable and its stack as read/write non-executable. A lower-priority deny rule covers the rest of the 32-bit address space, including the ROM and peripherals which Hazard3 otherwise permits in U-mode. Security and task flags report the detected isolation state. The signed QEMU virt fixture uses RAM for packages.

On STM32F100RB, STM32F405, RP2040, and RP2350 ARM, the synchronous Run request returns status 11 on a recoverable HardFault or execution budget expiry. Operation 20 reports the most recent failure since boot. Kind 1 is HardFault and kind 2 is SysTick budget expiry. Successful runs leave the last fault available. A device without this extension returns status 2.

Cortex-M, Xtensa and RISC-V firmware also report the corresponding location through operation 28 when the saved PC falls inside the loaded application image. The offset is measured from the first byte of that image and supports symbols linked at address zero. The code CRC32 covers the package's executable bytes. The report identifies the version that actually ran, even after an app is updated. A fault outside the loaded image leaves this response empty. Both synchronous and background faults use the same last-fault record.

ESP32-C3, ESP32-C6 and Pico 2 Hazard3 use kind 4 for RISC-V traps and kind 2 for exhausted execution budgets in operation 20. Task snapshots continue to report the native trap cause and fault address. A failure to configure required isolation before entering a task produces no app-relative source location.

On the AVR Nano and Mega profiles, synchronous Run follows the AVR-GCC calling convention and uses a dedicated stack. Timer1 is reserved for a nominal 100 ms budget at 16 MHz. AVR reports status 11 on budget expiry. Operation 20 uses kind 2 and a byte-addressed interrupted PC on these profiles. The record persists through successful runs and clears on reboot.

AVR operations 9–11 manage two background tasks with separate stacks and round-robin scheduling. One Timer1 slice is nominally 64 µs. A task reaches state 5 with cause 2 after 15,625 preemptions. Management requests take priority and can extend elapsed wall time. The snapshot reports a byte PC for the most recent preemption, with zero before the first preemption. The callback records the last event. A background expiry stays in the task snapshot. Install, remove, Run and Start return status 12 for an active app. AVR operation 12 reports zero for both signature enforcement and hardware isolation. AVR apps share the kernel's address space, and timer preemption requires that apps leave Timer1 and interrupts available.

The AVR watchdog runs in reset mode during native dispatch with a nominal 250 ms timeout. A watchdog reset with a valid saved dispatch records kind 3 in operation 20 and a zero PC because no precise interrupted address is available. The next boot replies with status 11 using the saved request ID for an interrupted synchronous Run. A background watchdog reset clears the volatile task list and makes the failure available through operation 20. Both cases retain installed flash packages and EEPROM GPIO configuration. A request in flight during a background reset can be lost. The watchdog path depends on the trusted app leaving the watchdog active and the reset vector reaching NriOS.

On the Cortex-M MPU profile, operation 12 reports MPU capability using the existing isolation byte. Applications access the event callback and normal exit through a fixed SVC gateway. If MPU detection or enablement fails at boot, Start and Run return status 18. Management reads and package storage remain available.

ESP32-C3 I²C0 uses GPIO4 SDA and GPIO5 SCL. ESP32-C6 I²C0 uses GPIO6 SDA and GPIO7 SCL. The firmware initializes the controller on the first accepted I²C transaction, including one issued by a sensor or display request. Both targets use 100 kHz, allow up to 16 write and 16 read bytes per command, and apply a 12 ms software timeout to each bus transaction. They report status 15 for bus errors, 16 for a missing acknowledgement, and 17 for timeout. Combined transfers use repeated START. Signed ESP32-C3/C6 profiles return status 13 for I²C transfers, BME280 sampling, and SSD1306 updates and leave capability queries available. In development mode a scheduler step may run between successful sensor or display transactions. Raw I²C requests retain their existing dispatch behavior.

ESP32 LX6 uses SDA GPIO21 and SCL GPIO22. ESP32-S3 LX7 uses SDA GPIO8 and SCL GPIO9. Operations 13 and 14 expose software I²C with up to 16 bytes in each direction and a repeated START for a combined request. The half-period delay is at least 1,440 CPU cycles. A transaction, including clock stretching and STOP, has one 2,000,000-cycle budget. Status 10 indicates that the GPIO latch probe failed. Status 15 reports a bus-level error, 16 a missing ACK and 17 a deadline expiry. The driver releases both pins on errors. Operation 13 reports the bus as active after pin initialization. Signed profiles return status 13 for operation 14 and report capability without initializing GPIO.

The Xtensa module operations use the same GPIO I²C pins. Operation 24 waits at least 2,400,000 CPU cycles after triggering a forced BME280 conversion and bounds each readiness poll phase to 4,800,000 cycles, with each bus transfer subject to its own deadline. Operation 26 streams SSD1306 pages in packets of at most 16 bytes, including the control byte, and starts each transfer within a 72,000,000-cycle display budget. Both module operations allow a scheduler step between successful bus transfers. Signed profiles report the capabilities through operations 23 and 25 and return status 13 for operations 24 and 26.

The Pico and Pico 2 I²C0 drivers use GP4 SDA and GP5 SCL, with the same transfer limits and status values. They support repeated START and have a 25 ms request deadline, including clock stretching. An unsuccessful transfer resets the I²C0 controller. ADC timeout also uses status 17. AVR pins in the GPIO and analog extension use Arduino digital aliases. The ATmega328P A0 alias is D14, and the ATmega2560 A0 alias is D54. AVR inputs offer floating and pull-up modes. RP2040 and RP2350 ARM use native GP numbers. GP15 and GP25 are available through the digital GPIO extension, GP16 provides PWM, and GP26 provides ADC referenced to ADC_AVDD. The volatile STM32, RP2040, and RP2350 ARM profiles advertise zero persistent storage bytes. The RP2350 ARM ADC reports status 19 on conversion failure. PWM is runtime state. Boot levels are available through the independent digital GPIO configuration.

Storage status is 0 for a valid app partition, 1 for an encrypted layout this adapter cannot open, 2 for a partition table read or validation failure, and 3 for missing or incompatible app geometry. The GPIO flag reports whether the partition was found.

Pico and Pico 2 expose SPI1 on GP10 SCK, GP11 MOSI, GP8 MISO and GP9 chip select. Each request asserts chip select across the entire full-duplex transfer. The firmware clocks eight-bit MSB-first words at up to 1 MHz. Status 20 reports a 10 ms SPI timeout. The firmware then releases chip select and resets SPI1. The signed Pico profile reports status 13 for a transfer request.

ESP32-C3 uses GPIO6 SCK, GPIO7 MOSI, GPIO0 MISO and GPIO1 active-low CS. ESP32-C6 uses GPIO18 SCK, GPIO19 MOSI, GPIO20 MISO and GPIO21 active-low CS. These profiles use software SPI over GPIO with a 500 kHz clock ceiling, up to 32 full-duplex MSB-first bytes per request and modes 0–3. CS stays low across all bytes. Status 20 reports a 25 ms request timeout. The driver raises CS before restoring the selected mode's idle clock level. Signed firmware responds to capability queries and denies transfers with status 13 without configuring the GPIOs.

ESP32 LX6 uses GPIO25 SCK, GPIO23 MOSI, GPIO26 MISO and GPIO27 active-low CS. ESP32-S3 LX7 uses GPIO12 SCK, GPIO11 MOSI, GPIO13 MISO and GPIO10 active-low CS. Operations 21 and 22 expose GPIO SPI in modes 0–3 with a 500 kHz clock ceiling and 1–32 full-duplex MSB-first bytes per request. The transfer has a 2,000,000 CPU-cycle budget and returns status 20 on expiration. The driver deasserts CS before restoring SCK to the selected mode's idle level. A failed GPIO latch probe returns status 10. Signed firmware allows operation 21 and returns status 13 on operation 22 before pin initialization.

The Xtensa PWM profiles expose GPIO4 on LX6 and GPIO14 on S3. Operations 15 and 16 report nominal 1 kHz and accept the full duty range from 0 through 255. LEDC maps it to 0–256 high ticks of an eight-bit timer period. The LX6 timer uses the 1 MHz reference tick and the S3 timer uses the 40 MHz crystal. The status remains inactive until the first successful write and returns to inactive at reboot. Status 10 on a write indicates GPIO or timer configuration is unavailable. Signed firmware returns status 13 for writes and still responds to operation 15.

Xtensa ADC1 uses GPIO34 (channel 6) on LX6 and GPIO6 (channel 5) on S3. Operations 17 and 18 are available in both signed and development builds. Operation 18 reports an uncalibrated 12-bit count at high attenuation. The idle wait and conversion share a 480,000 CPU-cycle budget. Status 19 reports expiry of this budget. The driver clears the conversion trigger and channel selection and powers down the SAR after the request.

ESP32-C3 routes LEDC PWM to GPIO10 and ADC1 to GPIO3. ESP32-C6 routes LEDC PWM to GPIO22 and ADC1 to GPIO0. PWM uses 1 kHz, 10-bit hardware resolution and an operation 16 duty range of 0–255. ADC1 operation 18 returns a raw 12-bit count with internal reference and high attenuation. A conversion timeout after a 2 ms polling budget resets ADC1 and reports status 19. ESP32-C3 operations 16 and 18 return status 10 when the corresponding pin has a saved digital mode other than Free. Saving a GPIO10 configuration clears its PWM state. Signed profiles report status 13 on operation 16 and allow ADC reads and both capability queries.

The STM32 profiles encode a GPIO port in the high nibble of a pin ID (`0` for A, `1` for B, `2` for C) and the pin index in the low nibble. SPI clocks up to 32 full-duplex eight-bit MSB-first words per request at 1 MHz in modes 0–3. Status 20 reports a 10 ms timeout and status 26 a controller error. Both failures release CS and reset the SPI controller. PWM starts on the first write and accepts the full 0–255 duty range.

STM32F100RB uses SPI2 on PB13 SCK, PB15 MOSI, PB14 MISO and PB12 active-low CS. TIM3 channel 3 supplies 1 kHz PWM on PB0. ADC1 calibrates after power-up and samples PC0 as a 12-bit raw count relative to VDDA. Calibration and conversion share a 5 ms deadline and return status 19 on failure. The firmware powers the ADC down after a sample or a timeout. The QEMU module fixture omits PWM because its TIM3 is unmodeled.

STM32F405 uses SPI1 on PA5 SCK, PA7 MOSI, PA6 MISO and PA4 active-low CS. TIM4 channel 1 supplies 1 kHz PWM on PB6. ADC1 samples PB0 as a 12-bit raw count relative to VREF+. Status 19 reports overrun or timeout. Signed profiles return status 13 for SPI transfers and PWM writes.

STM32F100RB and STM32F405 use Standard-mode software I²C with open-drain outputs and external 3.3 V pull-ups. F100 uses PB7 SDA and PB6 SCL. F405 uses PB9 SDA and PB8 SCL. Both use the STM32 port and pin encoding described above. The I²C status active byte indicates that the GPIOs have been configured. Transactions allow up to 16 bytes in either direction and use repeated START for a combined transfer. F405 derives its 25 ms transfer deadline from TIM5. F100 temporarily uses SysTick with its interrupt disabled during a module command and releases it before dispatching native apps. The transfer deadline includes clock stretching. A missing ACK returns 16 and issues STOP. A busy bus or unexpected low SDA returns 15. A deadline expiry returns 17. These last two cases release both outputs and leave the external device in control of any line it continues to hold low. Both boards support the common BME280 and SSD1306 operations. Signed F405 firmware reports their capabilities and denies operations 14, 24 and 26 with status 13 without configuring the I²C pins.

The 16 MHz AVR profiles implement I²C operations 13 and 14 using the hardware TWI controller at 100 kHz. SDA/SCL use A4/A5 (D18/D19) on the Nano and D20/D21 on the Mega. Both profiles accept 16 bytes in each direction and use repeated START for combined transfers. An occupied controller, occupied pin or arbitration loss returns status 15. A missing address or data acknowledgement returns status 16, and an exhausted polling budget returns status 17. On arbitration loss the controller releases the bus without issuing STOP. The active flag is zero between requests because the firmware disables TWI and restores its pin settings before sending the reply.

The 16 MHz AVR profiles implement the same SPI operations with a 1 MHz clock. SCK/MOSI/MISO/CS use Arduino D13/D11/D12/D10 on the Nano and D52/D51/D50/D53 on the Mega. A Nano D13 GPIO assignment or an occupied SPI controller or pin returns status 25. SPI status 26 reports a write collision or loss of controller mode. If polling exceeds its bounded budget, the AVR returns status 20. The controller releases chip select and restores the original pin directions and pulls before returning.

The BME280 driver takes a forced sample only on request. Status 21 denotes an unexpected sensor chip ID, 22 invalid calibration or measurement data, and 23 a sensor readiness timeout. I²C transport errors retain their bus status values. An AVR sample temporarily takes priority over background app dispatch while waiting for the sensor and calculating the result. Signed Pico, STM32F405, and ESP32-C3/C6 builds refuse sampling with status 13.

SSD1306 show updates a 128 × 64 status screen with two lines of up to 16 characters and a fixed NriOS heading. Each accepted update rewrites all display pages. The driver holds the panel off during the update. Status 24 denotes an exceeded 300 ms update budget between transfers. Existing I²C errors are returned unchanged. The AVR driver checks the budget with Timer1 while app dispatch is paused. Signed Pico, STM32F405, and ESP32-C3/C6 images return status 13 for show requests.

ECM report version 1 uses source 1 for RP2350 hardware, 2 for the AN505 fixture, 3 for ATmega328P hardware, 4 for ATmega2560 hardware, 5 for the ATmega328P simulator fixture, and 6 for the ATmega2560 simulator fixture. Sources 7–10 report eFuse registers for ESP32 LX6, ESP32-S3 LX7, ESP32-C3 and ESP32-C6, respectively. Sources 11 and 12 report STM32F100RB and STM32F405 flash option registers. Sources 13 and 14 identify their QEMU fixtures. A cleared known bit means the corresponding observation is unavailable. The set mask is a subset of the known mask. An unsupported target returns status 2. This operation is read-only and stays available in signed profiles.

For Espressif sources, mask bit 0 reports the secure-boot enable fuse, bit 2 the pad JTAG disable fuse, and bit 7 odd parity of the flash-encryption fuse count. ESP32 LX6 reports either secure-boot enable bit and the JTAG disable fuse. ESP32-S3, ESP32-C3 and ESP32-C6 additionally use bit 8 for the USB JTAG disable fuse and bit 9 for odd parity of the soft JTAG disable fuse count. These sources leave boot mode and chained state unknown. They describe eFuse register values, including emulated register values when running in QEMU.

For STM32 hardware sources, bit 7 reports readout protection and bit 9 reports whether any part of the application journal has write protection. Source 12 additionally uses bit 8 for readout protection level 2. An STM32F100RB option-byte error leaves the flags unknown. Standard STM32 QEMU builds report empty masks. The flash-protection fixtures report synthetic values under sources 13 and 14. All four sources leave boot mode and chained state unknown.

The STM32 board firmware blocks application installs, updates and removals if any journal area is protected or the write-protection state is unknown. It returns status 28 before invoking the app store. List, Run and task operations remain available. A signed profile continues to return status 13 for removals under its application policy.

RP2350 flag bits 0–6 describe the secure-boot fuse, secure debug-disable fuse, all-debug-disable fuse, any runtime debug override set, all runtime debug overrides locked, RISC-V disable fuse, and glitch detector fuse. Boot mode is 0 unknown, 1 normal, 2 BOOTSEL, 3 RAM image, 4 Flash update, or 5 PC/SP reboot. Chained state is 0 unknown, 1 direct, or 2 chained. AN505 reports zero flags and unknown boot observations.

AVR sources use bits 7–15 for BOOTRST, SPIEN, DWEN on ATmega328P or JTAGEN on ATmega2560, LB1, LB2, BLB01, BLB02, BLB11, and BLB12. A set report bit indicates a programmed active-low fuse or lock bit. AVR reports zero for both boot mode and chained state. BOOTRST describes the configured reset-vector fuse. The operation reads fixed fuse and lock locations and takes an empty request. If BLB01 is programmed, AVR firmware returns status 27 for an app-store commit before the first erase or write. List, Run and GPIO operations remain available.

In the signed profile, install takes an envelope consisting of ASCII `NRS2`, a 64-byte Ed25519 signature, and the existing app package. The signature covers every package byte. The device verifies against the embedded public key; the CLI and Studio accept this envelope as-is. Signed profiles deny unsigned packages, application removal, GPIO configuration changes, and GPIO writes. On ESP32-C3, Xtensa, and Pico, additional management writes are denied according to the active profile. Xtensa and Pico deny I²C transfers and PWM writes. Status 13 means a denied operation or unsuccessful signature validation. Status 14 means a version would roll back or conflict. Repeating an identical signed, already-installed package is idempotent.
