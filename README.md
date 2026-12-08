# NriOS

NriOS is a Rust operating system project for independently installed native microcontroller applications, with the NriOS Studio desktop application.

The [original-spec coverage checklist](docs/spec-coverage.md) separates verified implementations from the remaining work.

## Verified targets

| Target | Simulator | Verified workflow |
| --- | --- | --- |
| ESP32-C3 | Espressif QEMU | RV32IMC apps, persistent flash installation, independent update/removal, task preemption and controlled trap recovery, GPIO, signed application acceptance |
| ESP32-C6 | Espressif QEMU | RV32IMC ABI on RV32IMAC, persistent native app lifecycle, time slicing and controlled fault recovery |
| ESP32 LX6 | Espressif Xtensa QEMU | Native call0 packages, two time-sliced tasks, fault recovery, ROM boot from emulated SPI flash, and opt-in persistent storage |
| ESP32-S3 LX7 | Espressif Xtensa QEMU | Native call0 packages, two time-sliced tasks, fault recovery, ROM boot from emulated SPI flash, and a two-slot persistent journal |
| ATmega328P and ATmega2560 | simavr | Two time-sliced AVR apps, persistent flash installation and update/removal, EEPROM-backed Arduino GPIO settings, PWM, ADC, SPI, I²C, BME280 and SSD1306 |
| STM32F100RB | QEMU STM32VLDISCOVERY | Cortex-M3 Thumb lifecycle, two time-sliced tasks, and HardFault recovery. Module fixture exercises SPI2, ADC and I²C timeout handling, and subsequent native scheduling. Host register tests cover PWM and ADC setup |
| STM32F205 Netduino2 | QEMU Netduino2 only | Two trusted native Thumb tasks in a volatile app store, fault recovery, and a separate read-only boot probe |
| STM32F405 on Olimex STM32-H405 | QEMU Cortex-M4 | Native lifecycle, two time-sliced tasks, fault recovery, Ed25519 and MPU together. A separate module fixture exercises SPI, PWM, ADC and I²C requests. A host line model exercises GPIO I²C and BME280 compensation |
| Raspberry Pi Pico (RP2040) | rp2040js 1.4.3 | Cortex-M0+ Thumb apps, two time-sliced tasks, GPIO, PWM commands, and ADC. Board UF2 builds |
| Raspberry Pi Pico 2 (RP2350 ARM) | QEMU MPS2 AN505 CPU fixture | Cortex-M33 native app lifecycle and scheduler verified. Board UF2 builds with UART0, GPIO, PWM, and ADC for hardware validation |
| Raspberry Pi Pico 2 (RP2350 RISC-V) | QEMU virt CPU fixture | RV32IMAC native lifecycle, two-task dispatch, trap recovery and signed PMP profile. Board UF2 builds for hardware validation |

The STM32 physical-board flash profile builds separately. The [implementation status](docs/implementation-status.md) records board-level acceptance gates, target-specific limits, peripherals and remaining work. See the [architecture decisions](docs/architecture.md) and [protocol and ABI](docs/protocol.md) for implementation details.

## Run NriOS Studio

Studio uses egui and a native OpenGL window. Start it from a graphical session with the NriOS toolchain on your path.

```sh
source /workspace/toolchains/env.sh
cd /workspace/NriOS
tools/run-studio.sh
```

From a normal checkout with the Rust toolchain installed, run `cargo run --locked --release -p nrios-studio -- .` in the repository root to launch Studio without relying on the workspace-specific path above.

Open an existing source file or start from a Rust, C, C++, or Assembly template. Build validates and packages the target-native ELF into a `.nra` file under `build/studio/packages/`. Save and Build are available with Ctrl/Cmd+S and Ctrl/Cmd+B. With **Auto target** enabled (the default), **Build app** uses the processor reported by the connected firmware. Without a connection or bootloader detection result, it uses the target selected in the editor. Turn off Auto target to cross-compile for a different processor while connected. ESP32-C3, ESP32-C6, STM32F100RB, STM32F405, RP2040, and RP2350 ARM support the demonstrated Rust, C, C++, and Assembly templates. The AVR targets use AVR-GCC for the C, C++, and Assembly templates. Configure compiler executable paths, theme, accent, interface scale, and editor font in Preferences.

For an ESP32, ESP32-C3, ESP32-C6 or ESP32-S3 without running NriOS firmware, put the board in serial download mode, select its serial interface on the Device page, and choose **Detect ESP bootloader**. Use espflash 4.7 on PATH (or set `ESPFLASH` to its executable). The probe reads the chip type without flashing. Auto target uses the result for that interface until a live NriOS handshake supplies the target instead. Select the target manually on boards with no supported probe.

**Build firmware** generates the development system image for the same selected processor; it never uploads to a physical device. The ESP32 LX6 and ESP32-S3 presets generate direct-boot QEMU ELF files; use the separate boot-image instructions below for those chips. The other recipes generate their board images under `build/`. Firmware recipes need the board toolchain and a POSIX shell; set `NRIOS_SHELL` to a shell executable if `sh` is not on PATH (for example Git for Windows' `sh.exe`). A build can also be run without opening the GUI:

```sh
cargo run --locked -p nrios-studio -- --build-firmware 6
```

Architecture ID 6 builds the RP2040 image; the full ID table is in [the protocol documentation](docs/protocol.md). Installation validates the package using fresh device information before sending an install command. For signed-only firmware, sign the built package and import it on the Device page; signature verification stays on the device.

Use Device & applications to scan or enter a serial interface, or connect to a local QEMU UART. The device handshake supplies hardware and ABI information. Install a package produced by the editor or load an existing `.nra` package. Each device application can be run to completion or removed individually. The ESP32-C3 task panel also starts and stops scheduled apps and displays trap information. The activity pane shows diagnostics and native execution events and can export a text log. The GPIO page shows only pins the connected firmware advertises. Applying configuration writes the device registry; toggling an active output affects only the running level.

On current RV32 firmware, **Fault retries for next start** enables at most
three retries after native faults. It defaults to zero. Read the resulting
counts from Task diagnostics. **Export .nra** copies the exact installed
binary to `build/exports/` on development firmware; it does not recover
source code. Signed deployment policies deny this operation.

```sh
python3 tools/nrios.py start --emulator-port 5555 1 --restarts 2
python3 tools/nrios.py recovery --emulator-port 5555
python3 tools/nrios.py export --emulator-port 5555 1 copy.nra
```

ESP32-C3/C6 development builds with a `nrios-boot` partition support
**Enable autostart** in Studio. The selection binds to the exact installed
revision. It does not carry forward to an update or reinstall. Use
`autostart-skip` within the 3-second pending window to skip one boot without
changing future selections. Older partition tables continue to work without
this optional feature. Do not write a merged factory image over an existing
device as a way to add the partition; preserving installed apps requires a
reviewed migration and backup. This feature has no signed-production or
physical-board certification.

```sh
python3 tools/nrios.py autostart --emulator-port 5555
python3 tools/nrios.py autostart-set --emulator-port 5555 1 on
python3 tools/nrios.py autostart-skip --emulator-port 5555
```

On ESP32-C3/C6 development firmware, an already-selected autostart app can
also opt into 0–3 fault retries per boot. In Studio choose **Boot retries**
beside that app, or use `nrios.py boot-retries` and
`nrios.py boot-retries-set <id> <limit>` with the usual connection options.
The count belongs to that exact installed revision. It never follows an
update or reinstall, does not alter ordinary manual starts, and does not
retry runtime budget expiry. Skip still cancels the current boot without
erasing the selection. Older selections load with a retry limit of zero.

On ESP32-C3/C6 development firmware, native apps can use the SDK to
claim an exclusive output on GPIO3 or GPIO10. A pin already used by the
management GPIO configuration, PWM, or another task is not granted.
Studio's **GPIO & modules → Refresh pin owners** and
`python3 tools/nrios.py pin-owners --emulator-port 5555` show the current owner.
Pin leases are volatile and are cleaned up when an app ends or is stopped.
See the [protocol reference](docs/protocol.md) for mode limits and the
trusted-code caveat.

ESP32-C3/C6 native tasks can also lease individual I²C addresses and the
board's single fixed SPI chip select in development firmware. A leased
endpoint rejects other tasks and management-module transactions until
released. Different I²C addresses can be used by separate tasks, with
transactions serialized by the kernel. See **GPIO & modules → Refresh owners**
and `python3 tools/nrios.py bus-owners --emulator-port 5555`. These operations
are capped and disabled in signed firmware.

For ESP32-C3/C6 development firmware with a `nrios-module` partition,
**GPIO & modules → Save module settings** keeps the selected BME280 and
SSD1306 addresses and enabled state across a restart. **Read saved sensor**
and **Update saved display** use those on-device preferences. Saving does not
probe hardware, write to either peripheral, or transmit sensor data. The
existing explicit-address controls still work. Do not write a merged factory
image over an existing board just to add the partition; preserving installed
apps requires a reviewed migration and backup.

```sh
python3 tools/nrios.py module-settings --emulator-port 5555
python3 tools/nrios.py module-set --emulator-port 5555 --bme280 0x77 --ssd1306 0x3d
python3 tools/nrios.py bme280-saved --emulator-port 5555
python3 tools/nrios.py ssd1306-saved --emulator-port 5555 Ready
```

### Multi-file native applications in Studio

For a supported target in the table above, enter a manifest path such as
`apps/my-app/nrios-project.json` in the Code editor. **New C/C++ project**
creates a template in a new directory without replacing existing files.
**Open project** loads an existing manifest. Select its sources and headers
on the **Project files** row. Save application name, ID, version, or stack
changes with **Save project metadata** before building.

```json
{
  "schema": 1,
  "name": "MyApp",
  "id": 61,
  "version": 1,
  "stack": 512,
  "sources": ["main.c", "value.cpp"],
  "headers": ["value.h"]
}
```

Studio compiles translations separately, links them into one native app, and
validates the target and ABI. Files must be inside the project, with at most
16 sources and headers total. No arbitrary compiler flags, build commands,
dependencies, or firmware image are included in the manifest. Existing
single-file workflows still work. **Build & install** deploys the app to a
matching development device without rewriting its firmware. An installed app
with the same ID and name is updated; a different name using that ID is rejected.
Use a distinct ID for each app.

On ESP32-C3/C6 with scheduler support, the Editor can start, pause, resume
or stop the exact installed project without uploading edits. Refresh device
status to check the latest state. STM32 and RP-series build and install do
not imply support for these four Editor task controls.

For automated builds:

```sh
cargo run --locked -p nrios-studio -- --build-project 1 apps/my-app/nrios-project.json
```

Architecture IDs: ESP32-C3 1, ATmega328P 2, ATmega2560 3, STM32F100RB 4,
ESP32-C6 5, RP2040 6, STM32F405 7, ESP32 Xtensa 8, ESP32-S3 9,
RP2350 ARM 10, RP2350 RISC-V 11, and STM32F205 Netduino2 QEMU 15. Studio uses Clang/LLD for ARM and
RISC-V, AVR-GCC for ATmega, and the matching Espressif GCC for Xtensa.
AVR app calls must remain relocatable between flash slots. Xtensa projects
use direct call0 for helpers; taking the absolute address of an app helper
is not supported. The compiler, target and package checks remain in effect.

A project can declare up to eight direct native-app dependencies via the
**Direct app dependencies** editor or the optional manifest field below.
Versions are app version integers, with inclusive bounds; omit
`max_version` for no upper bound. Save project metadata after editing.

```json
"dependencies": [
  {"id": 62, "min_version": 1, "max_version": 2}
]
```

Studio checks the connected device again immediately before installing a
project, and refuses a missing or incompatible dependency. It neither
downloads nor changes peer applications. This is a Studio deployment check,
not firmware runtime enforcement: raw `.nra` files do not carry the
declarations, and changes made later to other apps are not blocked.

Use **Transitive dependency preflight** to check a dependency tree against
an explicit local catalog, optionally comparing installed revisions on a
connected device. This is separate from deployment and makes no device
changes. See the [catalog format and CLI examples](docs/spec-coverage.md#transitive-studio-dependency-preflight).

To move editable sources to another computer, open **Transfer project
sources** and export a new `.nrproj` file. Import it into a new directory and
review the sources before building. Import does not run code, build, install
or store source on a board. Existing files are not replaced. The versioned
bundle contains app metadata and declared UTF-8 C/C++ sources and headers
only, not native binaries or undeclared project files. Review declared
files for secrets before sharing. File
names must be portable across Windows and Linux.

```sh
nrios-studio --export-project apps/my-app/nrios-project.json my-app.nrproj
nrios-studio --import-project my-app.nrproj apps/restored-app
```

ESP32-C3/C6 development firmware with the `nrios-data` partition offers
four optional 32-bit words per installed app. Native C apps use
`nrios_data_get`, `nrios_data_set`, and `nrios_data_remove` from
`sdk/nrios_riscv.h`. Writes are journaled and each slot has four write
attempts per boot; unchanged values do not consume quota. Data persists
across a reboot for the same installed revision and does not transfer on
update, rename, or reinstall. This is a small settings store, not a
filesystem, not a secure-erasure feature, and not for time-sensitive or
frequent writes. Older flash layouts and signed profiles do not expose it.

On ESP32-C3/C6 development firmware, use **Rename** on a stopped app to
change its installed label without recompiling it. This keeps the app ID,
version and executable bytes but changes its exact package identity.
Autostart and boot retries will not follow the renamed revision, and the
local Studio project manifest is not changed. Update the manifest explicitly
if you want the source project to refer to the renamed installation.
Signed firmware does not offer this action.

```sh
python3 tools/nrios.py rename --emulator-port 5555 1 "New label"
```

In **Device & applications → Native app backup**, save the exact installed
development app set to a new `.nrbk` file on supported ESP32-C3/C6 devices.
Inspect or extract the native `.nra` files offline. The restore preview reads
a destination inventory and reports incompatible targets, occupied IDs and
slot limits; it does not install or remove anything. The backup excludes
source, settings and full-device flash. Device export must be available;
signed firmware does not allow this backup. Keep the device unchanged during
capture; the double export detects changes but does not lock other clients.

```sh
nrios-studio --backup-apps qemu:5555 device.nrbk
nrios-studio --inspect-backup device.nrbk
nrios-studio --extract-backup device.nrbk restored-packages
nrios-studio --plan-restore device.nrbk qemu:5555
```

In **Device & applications → First-install preview**, inspect a merged
ESP32-C3/C6 image after selecting the processor. Studio checks the image
headers, ESP segment checksums and SHA-256 digests, the exact 4 MiB size, and
the canonical partition-table sector from `firmware/partitions.csv`. The
preview gives the affected regions and marks any target evidence as manual,
a prior ESP ROM probe, or a connected NriOS report. It does not read existing
flash contents, authenticate the image, verify eFuses, reset, erase, or
write a board. A whole-image write would overwrite existing application and
configuration storage. Back up authorized data and verify the exact board
and boot compatibility before any deployment.

```sh
nrios-studio --plan-install 1 build/nrios-esp32c3.bin
nrios-studio --plan-install 5 build/nrios-esp32c6.bin
```

Format references: [ESP image headers and integrity fields](https://docs.espressif.com/projects/esptool/en/latest/esp32c3/advanced-topics/firmware-image-format.html)
and [ESP32-C6 partition tables](https://docs.espressif.com/projects/esp-idf/en/stable/esp32c6/api-guides/partition-tables.html).

In **Board pin map**, choose an exact non-wireless Raspberry Pi Pico or
Pico 2 variant. The top view shows physical header numbers on the left and
right, separately from GPIO identifiers. Select a pin for a documented
subset of alternate functions or its power/control/reference classification.
A matching firmware report overlays only actual reported roles; the board
model is never inferred from the processor. This page is read-only and does
not configure any pins. See Raspberry Pi’s [official pinout](https://pip-assets.raspberrypi.com/categories/1005-raspberry-pi-pico-2/documents/RP-008301-DS-1-Pico-2-Pinout.pdf)
and [Pico board specifications](https://www.raspberrypi.com/documentation/microcontrollers/pico-series.html).

The **Resources & storage** page shows the last device report. Refresh to
read occupied/free native-app slots, each installed app’s executable bytes
and declared stack budget, and the reported owners of managed GPIO and bus
endpoints. Chip flash/SRAM totals and the firmware registry region are
listed separately. These values are not free-flash or actual stack-use
measurements; a port that does not report ownership is labeled accordingly.

Select **Record activity** in the activity pane to write new Studio messages as timestamped JSON lines under `build/studio/logs/`. Each recording has its own file. On a connected target that exposes task status, Studio also samples the scheduler once per second while recording and captures changes in state, exit code, fault details, and the most recent event. Device commands take priority, and short-lived transitions between samples may be missed. If sampling fails, **Refresh** or a new recording resumes it. **Stop recording** closes the file.

For a local QEMU connection, build the ESP32-C3 image as shown below, copy it to a writable test file, and expose its UART only on loopback.

```sh
cp build/nrios-esp32c3.bin build/studio-test-flash.bin
qemu-system-esp-riscv32 -M esp32c3 -display none -monitor none \
  -drive file=build/studio-test-flash.bin,if=mtd,format=raw \
  -serial tcp:127.0.0.1:5555,server=on,wait=off
```

Select **Local QEMU** in Studio and use port 5555. Development firmware requires trusted applications and operators. The Firmware debugger panel attaches to a local GDB stub using the matching ELF and supports registers, a backtrace, instruction and source-line stepping, hardware file-and-line breakpoints, halt, and continue. Source navigation needs the matching ELF with DWARF; see [local source debugging](docs/spec-coverage.md#local-emulator-source-debugger). Start the emulator with the extra options `-S -gdb tcp:127.0.0.1:3333` to hold it for the debugger. Continue execution before connecting the UART management panel.

For a Cortex-M, Xtensa or RISC-V application built in Studio, keep the matching build selected and use **Run**. If upgraded firmware reports a fault within that application's code image, Studio uses the retained debug ELF and `llvm-addr2line` to show the source file, line, and function alongside the raw PC in Activity. **Locate last fault** in Task diagnostics can resolve a previously recorded background fault. Studio checks the app ID, version, and code CRC32 before using the symbols. Configure the addr2line executable in Preferences when it is outside PATH.

## Build and validate

The builds use Rust stable with the `riscv32imc-unknown-none-elf` target, Clang and LLD, Python 3, espflash, and Espressif's RISC-V QEMU. The versions used for verification are Rust 1.100.1, Clang/LLD 19.1.7, espflash 4.7.0, and QEMU 9.2.2 (Espressif 2026-11-09). The development environment in this workspace exposes the tooling through `/workspace/toolchains/env.sh`.

```sh
rustup target add riscv32imc-unknown-none-elf
cargo test --locked --release -p nrios-core
tools/build-firmware.sh
tools/build-examples.sh
python3 tests/qemu_lifecycle.py --qemu qemu-system-esp-riscv32
python3 tests/studio_qemu.py
python3 tests/qemu_scheduler.py
python3 tests/qemu_security.py
```

Outside this workspace, pass the path to the Espressif build of `qemu-system-riscv32` to `--qemu`. The script makes its own copy of the merged flash image for every test and reboots three times against that copy.

To manage an already booted NriOS device over a POSIX serial port, substitute the actual port. The demonstration uses IDs 1 and 2. Installing another package for an existing ID updates that app. UART parameters, package layout, and status codes are in the [protocol and ABI reference](docs/protocol.md).

```sh
python3 tools/nrios.py info --port /dev/ttyUSB0
python3 tools/nrios.py install --port /dev/ttyUSB0 build/apps/counter.nra
python3 tools/nrios.py install --port /dev/ttyUSB0 build/apps/signal.nra
python3 tools/nrios.py list --port /dev/ttyUSB0
python3 tools/nrios.py run --port /dev/ttyUSB0 1
python3 tools/nrios.py run --port /dev/ttyUSB0 2
python3 tools/nrios.py remove --port /dev/ttyUSB0 1
```

The merged 4 MiB image contains a complete development layout. Programming it onto a physical board requires checking the exact board and flash geometry, backing up existing data, and explicit operator approval. Development apps run as trusted machine-mode code. Keep the UART connection local to a trusted operator.

## ESP32-C6

```sh
rustup target add riscv32imac-unknown-none-elf
tools/build-c6.sh
NRIOS_EXAMPLE_TARGET=esp32c6 tools/build-examples.sh
python3 tests/qemu_lifecycle.py --qemu qemu-system-esp-riscv32 --model esp32c6 \
  --apps build/apps-c6 --image build/nrios-esp32c6.bin
python3 tests/qemu_scheduler.py --model esp32c6 --image build/nrios-esp32c6.bin
```

The C6 image uses DOUT SPI flash mode for the verified QEMU run. Confirm flash mode, GPIO wiring and boot configuration on each physical board.

### ESP32-C3 and ESP32-C6 I²C modules

| Target | SDA | SCL |
| --- | --- | --- |
| ESP32-C3 | GPIO4 | GPIO5 |
| ESP32-C6 | GPIO6 | GPIO7 |

Both targets use I²C0 at 100 kHz with external pull-ups to 3.3 V. On ESP32-C6, leave the external GPIO JTAG functions on GPIO6 and GPIO7 free while using I²C. Studio exposes raw transfers, BME280 readings at `0x76`/`0x77`, and SSD1306 status text at `0x3c`/`0x3d`. The development firmware can dispatch a native task between successful module transactions. Signed builds report the capabilities and reject transactions before initializing the bus. The QEMU tests cover discovery, failure recovery, and app execution afterward. Connect real sensors and displays to verify measurements, rendering, and electrical timing on the board. [ESP32-C6-DevKitC-1 pin reference](https://docs.espressif.com/projects/esp-dev-kits/en/latest/esp32c6/esp32-c6-devkitc-1/user_guide.html)

### ESP32-C3 and ESP32-C6 SPI

| Target | SCK | MOSI | MISO | Active-low CS |
| --- | --- | --- | --- | --- |
| ESP32-C3 | GPIO6 | GPIO7 | GPIO0 | GPIO1 |
| ESP32-C6 | GPIO18 | GPIO19 | GPIO20 | GPIO21 |

Studio exposes full-duplex GPIO SPI in modes 0–3. Each request exchanges up to 32 bytes and has a 25 ms deadline. The SPI clock ceiling is 500 kHz. GPIO and timer overhead affect the measured rate. The C3 SPI pins overlap external GPIO JTAG on GPIO6/7, and the C6 SPI pins overlap external SDIO functions. Signed firmware denies transfers before configuring the pins. Host line tests verify bit ordering, clock phases, received bytes and CS release after timeout. QEMU exercises discovery and transfers with no attached target. Verify signal timing and connected devices on the physical board.

### ESP32-C3 and ESP32-C6 PWM and ADC

| Target | PWM output | ADC1 input |
| --- | --- | --- |
| ESP32-C3 | GPIO10 | GPIO3 |
| ESP32-C6 | GPIO22 | GPIO0 |

Studio sets PWM duty from 0 to 255. The LEDC controller uses a 1 kHz carrier with 10-bit timer resolution. PWM starts on the first accepted write and clears on reboot. ADC1 reports a raw 12-bit count with a 2 ms conversion polling budget. Input voltage range depends on the chip and attenuation. The firmware returns raw counts only.

On ESP32-C3, GPIO3 and GPIO10 must each be configured as Free before their ADC and PWM functions can claim them. Saving a digital configuration for GPIO10 releases its PWM output. Signed builds deny PWM writes and allow ADC reads. QEMU exercises PWM commands and ADC timeout recovery. PWM frequency and duty and successful analog conversions require physical measurement.

## ESP32 LX6

Use the Espressif Xtensa compiler and QEMU distribution. The tested versions are Espressif GCC 14.2.0 (20241119) and Espressif QEMU 9.2.2 (20261109). Keep `xtensa-esp32-elf-gcc` and `qemu-system-xtensa` on PATH, or set the compiler in Studio Preferences.

```sh
ports/esp32xtensa/build.sh
python3 tests/xtensa_lifecycle.py --studio
```

The build produces `build/esp32xtensa/nrios-qemu.elf` for direct boot in the QEMU `esp32` machine. Studio compiles C, C++, and Assembly for the word-aligned Xtensa call0 ABI. The kernel installs two packages in RAM and gives each running app its own 2 KiB code arena and stack. Background tasks share a core in 80,000-cycle slices and stop after 1,000 slices. Synchronous Run keeps its 8,000,000-cycle limit. UART0 and the peer task remain usable after a native exception or exhausted budget. GPIO18 and GPIO19 are prepared by the board adapter. The driver reports GPIO unavailable when its latch probe fails on the model. Physical boot, persistent app storage, GPIO signals, Xtensa Rust builds and app isolation still require separate validation. [Espressif QEMU release](https://github.com/espressif/qemu/releases/tag/esp-develop-9.2.2-20261109) · [Espressif GCC release](https://github.com/espressif/crosstool-NG/releases/tag/esp-14.2.0_20241119)

With `espflash` (tested with 4.7.0), build a 4 MiB DOUT image for the emulated ROM boot path.

```sh
python3 ports/esp32xtensa/flash_image.py --chip esp32 nrios-lx6-qemu.bin
qemu-system-xtensa -M esp32 -display none -monitor none \
  -drive file=nrios-lx6-qemu.bin,if=mtd,format=raw \
  -serial tcp:127.0.0.1:7777,server=on,wait=off,nodelay=on
python3 tests/xtensa_lifecycle.py --rom-boot
python3 tests/xtensa_security.py --model esp32 --rom-boot
```

The image includes the ESP-IDF second stage and the NriOS factory firmware at `0x10000`. Add `--signed-public-key /path/to/ed25519-public.pem` to enable package signature verification. By default, a reboot clears installed packages and their version state.

Use `--lx6-journal` to build a fresh image with a persistent application store. The image reserves `0x300000–0x304fff` for an LX6-specific marker and the two-slot journal. The kernel checks the marker and GD25Q32 JEDEC ID before using the journal. A read-only check disables the raw journal when the flash-encryption or secure-boot fuse is set. Both development and signed journals are tested on the emulated SPI flash. Physical programming and an authenticated production boot chain require board validation.

```sh
python3 ports/esp32xtensa/flash_image.py --chip esp32 --lx6-journal nrios-lx6-journal-qemu.bin
python3 tests/xtensa_persistence.py --model esp32 --rom-boot
python3 tests/xtensa_security.py --model esp32 --rom-boot --lx6-journal
```


## ESP32-S3 LX7

```sh
ports/esp32xtensa/build.sh esp32s3
python3 tests/xtensa_lifecycle.py --model esp32s3 --studio
python3 tests/xtensa_persistence.py
```

Studio uses `xtensa-esp32s3-elf-gcc` for C, C++, and Assembly. The default `nrios-qemu.elf` boots directly on QEMU's `esp32s3` machine. An unmarked or absent SPI image keeps application storage volatile. For persistent storage, create a fresh marked image and attach it to the emulated SPI controller.

```sh
python3 ports/esp32xtensa/create-s3-flash.py build/esp32s3xtensa/nrios-flash.bin
qemu-system-xtensa -M esp32s3 -display none -monitor none \
  -kernel build/esp32s3xtensa/nrios-qemu.elf \
  -drive file=build/esp32s3xtensa/nrios-flash.bin,if=mtd,format=raw \
  -serial tcp:127.0.0.1:7777,server=on,wait=off,nodelay=on
```

Connect Studio to local emulator port `7777`. The formatter creates a new 4 MiB file and refuses to replace an existing one. The firmware checks the GD25Q32 ID and the marker at `0x300000` before using sectors `0x301000–0x304fff` for the journal. It skips the raw journal when secure boot or flash encryption is indicated by eFuse. Tests cover reboot, independent slot updates and deletion, interrupted commits, and preservation of unmarked or protected images. GPIO still reports unavailable on the tested QEMU model. Both Xtensa profiles use the same time-sliced scheduler. Physical boot and flash, Xtensa Rust apps, and a production security profile remain open.

### Boot ESP32-S3 from emulated flash

With `espflash` (tested with 4.7.0) and the Espressif compiler on PATH, build a merged image containing the ESP-IDF second-stage bootloader, partition table, and NriOS at factory offset `0x10000`. The separate data partition reserves `0x300000–0x304fff` for the marker and journal.

```sh
python3 ports/esp32xtensa/create-s3-flash.py --bootable nrios-s3-qemu.bin
qemu-system-xtensa -M esp32s3 -display none -monitor none \
  -drive file=nrios-s3-qemu.bin,if=mtd,format=raw \
  -serial tcp:127.0.0.1:7777,server=on,wait=off,nodelay=on
python3 tests/xtensa_persistence.py --rom-boot
python3 tests/xtensa_security.py --rom-boot
```

For the signed-application profile, pass `--signed-public-key /path/to/ed25519-public.pem` together with `--bootable` and use a fresh output filename. The equivalent shared command is `python3 ports/esp32xtensa/flash_image.py --chip esp32s3` followed by any signing option and the output filename. Both profiles use the ESP-IDF bootloader supplied by `espflash` and a plaintext flash image for unfused QEMU. The signed profile authenticates application packages in NriOS. Hardware secure boot and encrypted flash require their own provisioning and verification. Both bootable profiles have passed UART and native application tests through QEMU's flash boot path.

### Xtensa GPIO I²C

| Target | SDA | SCL |
| --- | --- | --- |
| ESP32 LX6 | GPIO21 | GPIO22 |
| ESP32-S3 LX7 | GPIO8 | GPIO9 |

Studio exposes raw 7-bit I²C transfers of up to 16 write and 16 read bytes. Combined requests use a repeated START. Connect external pull-ups to 3.3 V. The software bus uses open-drain signaling and allows clock stretching within a cycle-count deadline. Bus speed depends on the CPU clock and GPIO overhead. Signed images report the capability and deny transfers before configuring the pins.

Studio reads BME280 temperature, pressure and relative humidity at `0x76` or `0x77`. It sends two lines of up to 16 printable ASCII characters to a 128×64 SSD1306 at `0x3c` or `0x3d`. The display switches on once the eight pages have been sent. Module operations allow a native scheduler step between successful transfers. Signed builds expose module discovery and deny sensor reads and display writes before initializing GPIO.

The tested QEMU models fail the GPIO latch probe, so they report pin assignments and module capabilities and return status 10 on transfers. The host line model covers transactions, clock stretching, missing acknowledgements, bus contention and recovery after a stalled clock. A separate host fixture verifies a calibrated sensor reading, display page updates, device validation and recovery after a timeout. Electrical timing, real readings and panel output remain board tests.

```sh
cc -std=c11 -O2 -Wall -Wextra -Werror -DNRIOS_ESP32 -Iports/esp32xtensa \
  tests/xtensa_i2c.c ports/esp32xtensa/i2c.c -o /tmp/nrios-xtensa-i2c
/tmp/nrios-xtensa-i2c
```

Use `-DNRIOS_ESP32S3` to check the ESP32-S3 mapping with the same host model.

```sh
cc -std=c11 -O2 -Wall -Wextra -Werror -Iports/esp32xtensa -Ibuild/esp32xtensa \
  tests/xtensa_i2c_modules.c ports/esp32xtensa/i2c_modules.c ports/esp32xtensa/compiler_rt.c \
  -o /tmp/nrios-xtensa-modules
/tmp/nrios-xtensa-modules
```

### Xtensa GPIO SPI

| Target | SCK | MOSI | MISO | Active-low CS |
| --- | --- | --- | --- | --- |
| ESP32 LX6 | GPIO25 | GPIO23 | GPIO26 | GPIO27 |
| ESP32-S3 LX7 | GPIO12 | GPIO11 | GPIO13 | GPIO10 |

Studio exposes full-duplex SPI modes 0–3 and up to 32 bytes per request. The software clock ceiling is 500 kHz. Actual rate depends on CPU frequency and GPIO overhead. CS stays low for the whole request and is released on timeout. The ESP32-S3 pin assignment is separate from the SPI flash journal. Signed images expose pin discovery and deny transfers before configuring GPIO.

The host line tests cover all four modes, maximum-length exchanges, cycle-counter rollover, and cleanup and retry after timeout. QEMU verifies discovery and reports unavailable GPIO on transfers. Measure signal timing with a connected SPI device on a physical board.

```sh
cc -std=c11 -O2 -Wall -Wextra -Werror -DNRIOS_ESP32 -Iports/esp32xtensa \
  tests/xtensa_spi.c ports/esp32xtensa/spi.c -o /tmp/nrios-xtensa-spi
/tmp/nrios-xtensa-spi
```

Use `-DNRIOS_ESP32S3` for the ESP32-S3 mapping.

### Xtensa PWM

Studio sets nominal 1 kHz PWM on GPIO4 for ESP32 LX6 and GPIO14 for ESP32-S3. The driver reserves LEDC low-speed timer 0 and channel 0 at eight-bit resolution. The duty control runs from 0 to 255, with constant low and constant high at the endpoints. PWM starts after the first successful write and is volatile across reboot. Signed images expose channel discovery and reject writes before configuring LEDC or its pin.

The host register fixture checks clock and pin-route setup and all 256 duty values. QEMU reports the channel and verifies the unavailable-GPIO and signed denial paths. The physical waveform remains a board test. [ESP32 LEDC documentation](https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/peripherals/ledc.html) · [ESP32-S3 LEDC documentation](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/peripherals/ledc.html)

```sh
for model in ESP32 ESP32S3; do
  cc -std=c11 -O2 -Wall -Wextra -Werror -D"NRIOS_$model" -Iports/esp32xtensa \
    tests/xtensa_pwm.c -o /tmp/nrios-xtensa-pwm
  /tmp/nrios-xtensa-pwm
done
```

### Xtensa ADC

Studio reads ADC1 on GPIO34 for ESP32 LX6 and GPIO6 for ESP32-S3. The firmware reports a 12-bit raw count using the internal analog reference and high attenuation. The reading is uncalibrated. The ADC is powered down after a sample or a timeout. ADC capability discovery and sampling are available in development and signed profiles.

The host register fixture covers channel setup, raw counts, timeout cleanup and retry. The QEMU profiles verify discovery and return the conversion timeout because their models omit ADC1 completion. Board acceptance requires readings at known voltages within the range specified for the chip and attenuation.

```sh
for model in ESP32 ESP32S3; do
  cc -std=c11 -O2 -Wall -Wextra -Werror -D"NRIOS_$model" -Iports/esp32xtensa \
    tests/xtensa_adc.c -o /tmp/nrios-xtensa-adc
  /tmp/nrios-xtensa-adc
done
```


## Arduino Nano and Mega

Install a recent AVR-GCC, AVR binutils, AVR libc and libsimavr development package. In this workspace, the AVR toolchain is available after sourcing the normal environment. The local simavr headers and shared library can be supplied with `SIMAVR_PREFIX`.

```sh
ports/avr/build.sh
SIMAVR_PREFIX=/workspace/toolchains/avr/usr ports/avr/build-sim.sh
python3 tests/avr_lifecycle.py
```

The build produces `nrios.elf` and `nrios.hex` for the boards and `nrios-sim.elf` and `nrios-sim.hex` for simavr under `build/avr/atmega328p` and `build/avr/atmega2560`. The app banks share application metadata and use dedicated boot-region SPM routines. Physical boards require a compatible boot section and programmer configuration. See the physical acceptance gates before modifying fuses, lock bits or an existing Arduino bootloader.

When BOOTRST is programmed, a small reset entry at each of the four BOOTSZ boundaries jumps to the NriOS reset vector. The image also supports direct reset at address zero when BOOTRST is unprogrammed. The HEX includes the boot-region entry points and SPM code and can replace pages used by the Arduino bootloader. Before physical provisioning, back up the existing bootloader and record the original fuse and lock settings.

The CLI command `ecm-report` and the Studio diagnostics show the selected AVR high-fuse and lock bits. simavr reports a separate source for its synthetic observations. [ECM deployment procedure](docs/ecm.md)

When BLB01 locks application flash, installation, update and removal report the hardware lock before an erase. Existing packages can still be listed and run.

Synchronous Run executes a native AVR app on a dedicated stack. Timer1 stops a run after a nominal 100 ms and reports the interrupted byte address to Studio and the CLI. **Start task** in Studio runs the selected app in the background. Two background apps take turns on one core, each with its own stack. Timer1 returns control to the firmware about every 64 µs so it can service the UART. Each task receives up to 15,625 slices. The Studio task panel shows state, the latest event, and the interrupted address. Both modes are for trusted apps that leave Timer1 and interrupts available and share the kernel's address space.

If an app stalls with interrupts disabled while the watchdog is active, the watchdog resets the MCU after a nominal 250 ms. The firmware keeps the last dispatched app ID across that reset. Studio displays the watchdog event after a device refresh, and the CLI reports it with the fault command. A watchdog reset clears running task state. Installed packages and GPIO boot configuration survive, so apps can be started again.

```sh
python3 tools/nrios.py fault --port /dev/ttyUSB0
```

### Arduino Nano and Mega SPI

| Profile | SCK | MOSI | MISO | Active-low CS |
| --- | --- | --- | --- | --- |
| ATmega328P Nano | D13 | D11 | D12 | D10 |
| ATmega2560 Mega | D52 | D51 | D50 | D53 |

The 16 MHz AVR profiles expose 1 MHz SPI, modes 0–3, with 1–32 bytes per full-duplex transaction. Studio labels the pins with their Arduino digital aliases. On the Nano, D13 must be **Free** in the GPIO registry before a transfer. The hardware controller and its pins must also be idle. After a response, the pins return to their previous inputs and pulls. Use an external pull-up on CS to keep the target deselected between requests and at reset.

```sh
python3 tools/nrios.py spi-info --port /dev/ttyUSB0
python3 tools/nrios.py spi-transfer --port /dev/ttyUSB0 --mode 0 "9f 00 00 00"
```

simavr exercises both Arduino profiles with a modeled SPI target and checks all modes, the Nano's D13 conflict, injected collision and timeout recovery, and pin release. Confirm voltage compatibility and signal timing on the physical board before attaching a module.

### Arduino Nano and Mega I²C

| Profile | SDA | SCL |
| --- | --- | --- |
| ATmega328P Nano | A4 (D18) | A5 (D19) |
| ATmega2560 Mega | D20 | D21 |

Studio and the CLI expose the hardware TWI controller at a nominal 100 kHz. Each request accepts up to 16 write bytes and 16 read bytes with a single polling budget and a separately bounded STOP. Combined transfers use a repeated START. The controller and pins are released before the reply. Use external pull-ups and voltage conversion as required by the board and module.

```sh
python3 tools/nrios.py i2c-info --port /dev/ttyUSB0
python3 tools/nrios.py i2c-transfer --port /dev/ttyUSB0 0x50 --write "10" --read 2
```

The simavr fixture covers read, write, repeated START, final-byte NACK, missing acknowledgements, and recovery after an injected timeout or arbitration loss. Electrical behavior and timing on a physical board remain unverified. The BME280 and SSD1306 modules use the same Arduino I²C pins. [BME280 setup](#bme280-environmental-module) · [SSD1306 setup](#ssd1306-status-display)

## STM32F205 Netduino2 (QEMU only)

```sh
ports/stm32f205/build.sh
python3 tests/stm32f205_qemu.py --qemu qemu-system-arm --studio
```

The build produces `nrios-probe-qemu.elf` (read-only INFO) and
`nrios-qemu.elf` (two trusted native slots in RAM) under `build/stm32f205/`.
Use the `netduino2` QEMU model, not an actual board. Its flash capacity
differs from the physical part and the port does not implement physical
bring-up or persistence. See [the verified coverage](docs/spec-coverage.md#stm32f205-netduino2-simulator-coverage).

## STM32F100RB

On both STM32 targets, Studio's **ECM diagnostics** panel and the `ecm-report` CLI command display the board's flash readout and app journal write protection. The board firmware blocks journal writes if any journal area is protected or its protection state is unknown. Standard QEMU builds report unknown hardware values. [ECM deployment procedure](docs/ecm.md)

```sh
rustup target add thumbv7m-none-eabi
ports/stm32f100/build.sh
python3 tests/stm32_lifecycle.py --qemu qemu-system-arm
python3 tests/stm32_lifecycle.py --qemu qemu-system-arm --f100-modules build/stm32f100/nrios-modules-qemu.elf
python3 tests/studio_secondary.py --f100-modules
```

`build/stm32f100/nrios-board.elf` uses internal flash storage. `nrios-qemu.elf` uses a volatile app store because the emulator maps STM32 flash as ROM. With a simulator GDB stub running on loopback, use either firmware ELF in Studio's debugger to match the image actually booted.

| Board function | STM32 pin | STM32VLDiscovery header |
| --- | --- | --- |
| I²C SCL | PB6 | P2-21 |
| I²C SDA | PB7 | P2-22 |
| SPI2 CS, active low | PB12 | P3-3 |
| SPI2 SCK | PB13 | P3-4 |
| SPI2 MISO | PB14 | P3-5 |
| SPI2 MOSI | PB15 | P3-6 |
| TIM3 1 kHz PWM | PB0 | P1-25 |
| ADC1 12-bit input | PC0 | P1-11 |

Studio exposes these controls in **GPIO & modules**. Standard-mode software I²C uses open-drain pins and external 3.3 V pull-ups and supports BME280 (`0x76`/`0x77`) and SSD1306 (`0x3c`/`0x3d`). SPI2 sends up to 32 bytes per transaction at 1 MHz in modes 0–3. ADC readings are raw counts referenced to VDDA on this board. The volatile QEMU module image exercises SPI2, ADC and I²C timeouts and native scheduling. The physical board image also exposes PWM. Host register tests cover PWM duty and ADC calibration and readings. QEMU 10 advances its SPI slave on data register reads as well as writes, so the simulated flash response omits alternating bytes. Actual chip-select behavior, electrical timing, analog accuracy, and PWM waveform measurements require board testing. [STM32VLDiscovery user manual](https://www.st.com/resource/en/user_manual/cd00267113-stm32vldiscovery-stm32-value-line-discovery-stmicroelectronics.pdf)

## STM32F405 on Olimex STM32-H405

```sh
rustup target add thumbv7em-none-eabi
ports/stm32f405/build.sh
python3 tests/stm32_lifecycle.py --model olimex-stm32-h405 --qemu qemu-system-arm
python3 tests/stm32_lifecycle.py --qemu qemu-system-arm --f405-modules build/stm32f405/nrios-modules-qemu.elf
python3 tests/thumb_mpu.py --model olimex-stm32-h405 --signed-f405 --qemu qemu-system-arm
python3 tests/studio_secondary.py --f405-modules
```

The board image under `build/stm32f405` targets the ST STM32F405RGT6. The reset-clock profile exposes 3.3 V USART1 at 115200 baud on PA9 TX (EXT1-4) and PA10 RX (EXT1-7). Its board GPIO extension controls PA1 (EXT2-8) and PA2 (EXT2-7) with volatile configuration. Confirm the MCU marking before choosing an image. Olimex also lists a GD32 variant with a separate target requirement. [Olimex board and variant details](https://www.olimex.com/Products/ARM/ST/STM32-H405/) · [Olimex schematic](https://www.olimex.com/Products/ARM/ST/STM32-H405/resources/STM32-H405_sch.pdf)

| Board function | STM32 pin | Olimex header |
| --- | --- | --- |
| SPI1 SCK | PA5 | EXT1-18 |
| SPI1 MOSI | PA7 | EXT1-22 |
| SPI1 MISO | PA6 | EXT1-14 |
| SPI1 CS, active low | PA4 | EXT2-11 |
| TIM4 1 kHz PWM | PB6 | EXT1-13 |
| ADC1 12-bit input | PB0 | EXT1-21 |
| I²C SCL | PB8 | EXT1-16 |
| I²C SDA | PB9 | EXT1-17 |

Studio exposes these controls on **GPIO & modules**. SPI1 runs at 1 MHz in modes 0–3 and keeps CS asserted for up to 32 bytes. ADC results are raw counts referenced to VREF+. I²C uses open-drain GPIO in Standard-mode with external 3.3 V pull-ups, and supports BME280 sampling at `0x76`/`0x77` and SSD1306 status text at `0x3c`/`0x3d`. The signed image permits capability queries and ADC reads and rejects I²C transfers, BME280 requests, SSD1306 updates, SPI transfers, and PWM writes. The QEMU module fixture verifies SPI and PWM commands and timeout recovery for ADC and I²C. A host line model verifies successful I²C reads, clock stretching, response to bus errors, and a compensated BME280 sample. Electrical timing, analog sampling, and connected modules require board testing. [Olimex schematic](https://www.olimex.com/Products/ARM/ST/STM32-H405/resources/STM32-H405_sch.pdf)

For a signed board image, run `ports/stm32f405/build.sh --signed /path/to/ed25519-public.pem`. It enables MPU and reports the path to the keyed firmware image. Package application code for STM32F405 before signing it with the matching private key.


The app journal uses physical sectors 8–11 (`0x08080000` through `0x080FFFFF`). Each of the two app slots has two independent 128 KiB erase banks. The firmware and journal occupy separate flash regions. The driver checks the device ID and factory flash size before accessing the journal. With the optional MPU image, apps run in unprivileged mode using the soft-float Thumb ABI. The QEMU profiles use volatile app storage and expose the model's USART. QEMU leaves GPIO and flash programming to physical verification.


## Raspberry Pi Pico (RP2040)

The Pico profile uses UART0 at 115200 baud, 8-N-1, with GP0 as TX and GP1 as RX. Connect a 3.3 V UART adapter and a common ground. The build produces a BOOTSEL image at `build/rp2040/nrios-pico.uf2` and a matching board ELF. Verify the board and back up any data in its flash before provisioning. The app journal uses 16 KiB starting at flash offset `0x1f0000`, followed by an 8 KiB GPIO journal. GP15 and GP25 are configurable digital pins. GP16 supports 1 kHz PWM and GP26 accepts a 12-bit ADC sample.

```sh
rustup target add thumbv6m-none-eabi
ports/rp2040/build.sh
npm install --prefix work/rp2040-test rp2040js@1.4.3
curl -fsSLo work/rp2040-test/bootrom.ts https://raw.githubusercontent.com/wokwi/rp2040js/v1.4.3/demo/bootrom.ts
python3 tests/rp2040_lifecycle.py \
  --emulator work/rp2040-test/node_modules/rp2040js/dist/esm/index.js \
  --bootrom work/rp2040-test/bootrom.ts --studio
```

The simulator bridge loads the RP2040 B1 Boot ROM for firmware calls and starts the volatile firmware at the Cortex-M vector table. Its flash model does not exercise BOOTSEL, boot2, erase, or program. The test verifies two installed apps running in sequence and samples the modeled peripheral registers. The UF2 boot path, physical flash persistence, and electrical measurements still require a Pico.

The STM32 and Pico ports report a failed native run through Studio's logs. The CLI command `python3 tools/nrios.py fault --port /dev/ttyUSB0` reads the most recent HardFault or SysTick budget expiry, its app ID, and the saved program counter. The Studio Apps page supports starting and stopping two trusted tasks with independent stacks. Background scheduling uses nominal 1 ms SysTick slices and stops a task after 1,000 slices. The synchronous Run command keeps its nominal 100 ms limit. On rp2040js, the bridge routes UDF through the emulator's HardFault entry because the simulator exposes UDF as a debugger break. The SysTick test uses the modeled timer.

## Raspberry Pi Pico 2 (RP2350 ARM)

```sh
rustup target add thumbv8m.main-none-eabi thumbv8m.main-none-eabihf
ports/rp2350/build.sh
python3 tests/stm32_lifecycle.py --model mps2-an505
python3 tests/studio_secondary.py --an505-only
```

The build produces `build/rp2350/nrios-pico2.uf2` for standard Pico 2 BOOTSEL and `build/rp2350/nrios-an505.elf` for QEMU. The ARM Secure-state boot image uses RP2350 image metadata and the RP2350-E10 UF2 workaround used by picotool. It is an unsigned development image for trusted applications. Application packages use the soft-float Cortex-M33 ABI and architecture ID 10.

The board management port is 115200 baud UART0 on GP0 TX and GP1 RX. The board profile exposes GP15 and the GP25 LED for GPIO, GP16 for 1 kHz PWM, and GP26 for 12-bit ADC. The default board and AN505 builds keep app slots in RAM. QEMU uses the AN505 Cortex-M33 and its own UART. It verifies native execution, two-task time slicing, HardFault recovery, CPU budgets and Studio deployment. Pico 2 BOOTSEL, GPIO, PWM and ADC still require the physical board. Physical hardware isolation and a production boot policy remain open.

`ports/rp2350/build.sh --flash` builds the separate `build/rp2350/nrios-pico2-flash.uf2` development image for the standard 4 MiB Pico 2. Its journals occupy 24 KiB starting at flash offset `0x3fa000`, with 16 KiB for apps followed by 8 KiB for GPIO. The linker and UF2 builder keep both Pico 2 architectures below `0x3f0000`, reserving the final 64 KiB for their separate journals. Each record update writes to an inactive bank. The ROM driver bounds-checks requests, uses the flash operation lock, and verifies erased or programmed pages. Boot ROM erase, program, reboot persistence, and power-interruption recovery still need a physical board. The persistent image assumes ownership of its journal range and a straight-through flash mapping.

### Pico and Pico 2 I²C

Pico and both Pico 2 architecture profiles reserve GP4 for SDA and GP5 for SCL. The bus uses I²C0 at a nominal 100 kHz and external pull-ups to 3.3 V. Studio exposes it under GPIO & modules. The CLI reports pins and transfer limits:

```sh
python3 tools/nrios.py i2c-info --port /dev/ttyUSB0
python3 tools/nrios.py i2c-transfer --port /dev/ttyUSB0 0x50 --write "10" --read 2
```

The example targets a device at address `0x50` that accepts a one-byte register index. Combined transfers use a repeated START. Read-only and write-only transfers are supported. Each request allows up to 16 bytes in either direction and has one 25 ms deadline. Bus errors reset the controller before it accepts the next transfer. A peripheral that continues holding SDA or SCL can still prevent communication. The signed Pico profile denies transfers. RP2040 transactions are tested in rp2040js. The Pico 2 ARM and Hazard3 builds share the same driver, and electrical timing and recovery still require a physical board.

#### BME280 environmental module

Connect a 3.3 V BME280 in I²C mode to the SDA/SCL pins listed for the target. Use pull-ups and logic levels compatible with the module. Select address `0x76` or `0x77` in Studio's GPIO & modules panel, or sample it from the CLI.

```sh
python3 tools/nrios.py bme280-info --port /dev/ttyUSB0
python3 tools/nrios.py bme280-sample --port /dev/ttyUSB0 0x76
```

The driver verifies chip ID `0x60`, reads factory calibration, sets single-sample forced mode and returns compensated temperature, pressure and relative humidity. Sampling takes control of the selected sensor's configuration. The driver reports a mismatched chip, invalid data and readiness timeout separately. Signed Pico images deny sampling because it writes the sensor's control registers. RP2040 and AVR simulations use modeled sensors and the same numerical reference vector. The sensor and both addresses still require verification on real hardware. [Bosch BME280 datasheet](https://www.bosch-sensortec.com/media/boschsensortec/downloads/datasheets/bst-bme280-ds002.pdf)

#### SSD1306 status display

Connect a 128 × 64 SSD1306 I²C display to the SDA/SCL pins listed for the target. Use pull-ups and logic levels compatible with the module. Studio's GPIO & modules panel lets you select address `0x3c` or `0x3d` and set two status lines. Each line accepts up to 16 printable ASCII characters. Empty lines clear their positions. The firmware draws a fixed NriOS title and the two centered lines.

```sh
python3 tools/nrios.py ssd1306-info --port /dev/ttyUSB0
python3 tools/nrios.py ssd1306-show --port /dev/ttyUSB0 0x3c "Device ready" "NriOS online"
```

Updates are explicit and use the panel's internal charge pump. The firmware holds the display off while writing the frame and turns it on after the full update. A 300 ms budget is checked between I²C packets. On ESP32-C3 and ESP32-C6, the scheduler can dispatch one native slice after each successful packet. The firmware retains no panel contents across reboot. Signed Pico, STM32F405, and ESP32-C3/C6 images deny display updates. The AVR port streams updates with a 16-byte transmit buffer and uses the same flash-resident glyphs as the Pico driver. Tests validate the bytes sent to modeled panels on AVR and RP2040. Physical validation of the panel and wiring remains open.

### Pico and Pico 2 SPI

Studio and the CLI expose SPI1 on GP10 SCK, GP11 MOSI, GP8 MISO and GP9 active-low chip select. Use a common ground and 3.3 V logic. Each full-duplex transfer clocks 1–32 bytes, using the selected SPI mode (0–3), eight-bit words and MSB first. Chip select stays low through the complete transfer. The controller runs at up to 1 MHz and has a 10 ms request deadline. On timeout, the firmware deasserts chip select and resets SPI1. Signed Pico images deny transfers.

```sh
python3 tools/nrios.py spi-info --port /dev/ttyUSB0
python3 tools/nrios.py spi-transfer --port /dev/ttyUSB0 --mode 0 "9f 00 00 00"
```

The example sends an identification command to a compatible SPI NOR device on the external header. RP2040 tests use a modeled SPI device and check all four modes, chip-select handling, full-length transfers, timeout and recovery. Both Pico 2 images build with this driver. Electrical timing and external devices require board validation.


## Cortex-M MPU profile

`ports/thumb/build-mpu.sh` builds an experimental Pico UF2 at `build/rp2040/nrios-pico-mpu.uf2` and a Cortex-M3 validation ELF at `build/stm32f100/nrios-mpu-qemu.elf`. The latter uses QEMU's Cortex-M3 MPU. ST's device header declares zero MPU capability for physical STM32F100RB boards, so the STM32 build restricts this profile to QEMU.

For Pico 2, `ports/rp2350/build.sh --mpu` builds `build/rp2350/nrios-pico2-mpu.uf2` and the separate AN505 `nrios-mpu-qemu.elf` fixture. The board build uses the app flash journal. The Armv8-M profile programs both MPU banks, configures PSPLIM for each task, and discards invalid hardware stack frames without reading app-controlled pointers.

```sh
python3 tests/thumb_mpu.py --model mps2-an505
ports/rp2350/build.sh --signed /path/to/ed25519-public.pem
```

The Pico 2 firmware exposes read-only ECM diagnostics in Studio and via `python3 tools/nrios.py ecm-report --port /dev/ttyUSB0`. Use the hardware observations alongside the firmware policy and vendor diagnostics. See [ECM deployment procedure](docs/ecm.md).

The signed Pico 2 variant requires the MPU and the persistent app journal. The image goes under `build/rp2350/signed/<public-key-hex>/`. The AN505 tests exercise the protected scheduler, invalid stacks, Non-secure branch denial, and refusal to start apps when the MPU is disabled. The signed AN505 profile verifies package signatures and software rollback limits. The [offline boot signing workflow](docs/ecm.md#offline-pico-2-boot-signing) seals that image with a separate secp256k1 boot key and independently verifies the resulting UF2. Pico 2 hardware MPU enforcement, journal persistence, secure boot, and provisioning recovery remain separate hardware acceptance gates.

With the MPU active, each native app runs unprivileged with an executable read-only code arena and a writable, non-executable stack arena. The only other app mapping is a small, read-only SVC gateway for event delivery and exit. If the required MPU is unavailable, the profile reports status 18 for Run and Start and leaves management available.

QEMU exercises access denial to kernel flash, peripherals, another task's code, app code writes, stack execution, and an SVC outside the gateway. The rp2040js test verifies the fail-closed path because it lacks MPU enforcement. Pico board validation and hardware debug and boot controls remain open. [STM32F100xB CMSIS header](https://github.com/STMicroelectronics/cmsis-device-f1/blob/master/Include/stm32f100xb.h) · [RP2040 data sheet](https://datasheets.raspberrypi.com/rp2040/rp2040-datasheet.pdf)


## Pico 2 Hazard3 RISC-V

The Pico 2 RISC-V development build accepts native RV32IMAC packages for architecture 11. It uses two volatile application slots, machine-mode tasks with separate stacks, and 1.5 ms timer slices. The scheduler can continue dispatching the peer task after an illegal-instruction trap or a task's budget expiry. Studio supports the Rust, C, C++, and Assembly templates for this ABI.

```sh
rustup target add riscv32imac-unknown-none-elf
ports/rp2350/build.sh --riscv
python3 tests/rp2350_riscv.py --qemu qemu-system-esp-riscv32
NRIOS_QEMU_RISCV=qemu-system-esp-riscv32 python3 tests/studio_secondary.py --riscv-only
```

`build/rp2350/nrios-hazard3.uf2` targets Pico 2 BOOTSEL and uses UART0 on GP0/GP1. The Hazard3 and ARM board builds share GPIO on GP15 and GP25, PWM on GP16, ADC on GP26, I²C0 on GP4/GP5, SPI1 on GP8–GP11, the BME280 and SSD1306 drivers, and read-only Boot ROM and debug status. The default Hazard3 build and the separate QEMU fixture keep apps and GPIO configuration in RAM.

`ports/rp2350/build.sh --riscv-flash` produces `build/rp2350/nrios-hazard3-flash.uf2` with a 16 KiB app journal starting at Pico 2 flash offset `0x3f4000` and an 8 KiB GPIO journal starting at `0x3f8000`. The ARM journal starts at `0x3fa000`. The simulated NOR test checks interrupted Hazard3 app and GPIO writes and verifies that the other journal regions are preserved byte for byte. Physical BOOTSEL, peripheral timing, and power-interruption recovery remain open.

```sh
ports/rp2350/build.sh --riscv-signed /path/to/ed25519-public.pem
python3 tests/rp2350_riscv.py --qemu qemu-system-esp-riscv32 --verify-signed
```

The signed board build produces a key-specific `nrios-hazard3-signed.uf2` and puts app records in a separate 16 KiB journal at `0x3f0000`. The signed profile restricts management writes, checks package signatures and release versions, and requires U-mode PMP with read-only executable code and a writable non-executable stack. The QEMU virt fixture tests the CPU path with a temporary key and a volatile repository. Physical PMP, signed flash recovery, and firmware boot protection are separate acceptance gates. The RP2350 Boot ROM's built-in secure boot requires ARM mode. [ECM deployment procedure](docs/ecm.md)

## Signed deployment

The protected ESP32-C3 and ESP32-C6 software profiles use an operator-supplied Ed25519 public key. Keep the signing private key on the release-signing host. The profile enforces signed packages and version checks and restricts management writes. Hardware secure boot, flash encryption, and debug locks require a separate physical provisioning process.

```sh
tools/build-protected.sh /path/to/ed25519-public.pem esp32c3
python3 tools/signed-app.py sign build/apps/counter.nra /path/to/ed25519-private.pem build/counter.nrs
```

Use Studio's package import or the UART CLI to install `build/counter.nrs`. The generated protected image is `build/nrios-esp32c3-protected.bin`. Pass `esp32c6` and use the matching target package to build the C6 image. Both ESP32 security tests use ephemeral keys.

For Pico, use the same release-signing command and build the signed MPU firmware with the corresponding public key.

```sh
ports/rp2040/build-signed.sh /path/to/ed25519-public.pem
```

The builder prints the path to `nrios-pico-signed.uf2` under `build/rp2040/signed/`. The board profile requires both valid package signatures and MPU availability before application execution. It rejects older releases and same-version replacements with different bytes. Management remains available for diagnostics and signed updates. The read-only status command is `python3 tools/nrios.py security --port <device>`. See the [ECM deployment procedure](docs/ecm.md) for key handling, physical controls and recovery gates.

The ESP32 LX6 and ESP32-S3 QEMU images also support the optional signed-app release policy.

```sh
ports/esp32xtensa/build.sh esp32s3 --signed /path/to/ed25519-public.pem
python3 ports/esp32xtensa/create-s3-flash.py build/esp32s3xtensa/signed-flash.bin --signed
python3 tests/xtensa_security.py --model esp32s3
```

The builder prints the path to the keyed ELF. Attach the marked signed flash file to the signed S3 image using the same QEMU arguments as the development profile. For a persistent LX6 profile, use `flash_image.py --chip esp32 --lx6-journal --signed-public-key` with the public key and a fresh output filename. Signed and development images use different flash markers. An invalid signature in a committed, CRC-valid signed journal record blocks new installs and starts until recovery. With an absent or differently marked flash image, the signed build can run validated packages from RAM. Hardware boot authentication and memory isolation remain physical acceptance gates.


## Measured builds

With GPIO SPI, BME280, SSD1306, PWM, ADC and read-only ECM included, espflash reports development application sizes of **112,288 bytes for ESP32-C3** and **113,440 bytes for ESP32-C6**. Each ELF reserves two 2,048-byte native stacks in `.bss` and two 4,096-byte executable app regions in `.rwtext`.

| Target | Flash `.text` | SRAM `.trap` + `.rwtext` | SRAM `.data` + `.bss` | Kernel stack touched in QEMU | Linker stack span |
| --- | ---: | ---: | ---: | ---: | ---: |
| ESP32-C3 | 46,450 B | 12,288 B | 5,200 B | 13,556 B | 301,584 B |
| ESP32-C6 | 47,608 B | 12,284 B | 5,276 B | 13,572 B | 433,032 B |

```sh
python3 tests/qemu_memory.py --model esp32c3 \
  --elf target/riscv32imc-unknown-none-elf/release/nrios-esp32c3 \
  --image build/nrios-esp32c3.bin
```

Use the unstripped ELF that produced the merged image. For C6, use `--model esp32c6`, the `riscv32imac-unknown-none-elf` target directory and the C6 image. The probe uses `gdb-multiarch`, `llvm-nm` and Espressif QEMU. It fills unused kernel stack memory at Rust entry, leaving the HAL guard intact. It checks the deepest observed write after lifecycle, module and scheduler workloads. Both targets report 164 and 100 bytes in the two native slots during the scheduler fixture. The fixtures write 160- and 96-byte arrays respectively. Slot readouts reflect the current invocation because dispatch zeros each stack when it starts an app. These observations are lower bounds on stack use for the tested emulator workloads. Measure physical timing and stack use during successful hardware transactions separately.

The signed builds measured 155,696 bytes of application flash on C3 and 157,520 bytes on C6. On both targets, the signed install, verification, rollback rejection and reboot workload touched 17,012 bytes of kernel stack. To repeat, build a signed image with an ephemeral test key using `tools/build-protected.sh`, pass its matching ELF and image to the memory test, and add `--key` with that test private key.

The AVR firmware main text and boot-region routines measure 13,146 + 106 bytes for ATmega328P and 13,420 + 164 bytes for ATmega2560. Both images add 16 bytes for four boot reset entries and 26 bytes of initialized data in flash. Static RAM measures 1,402 and 1,531 bytes respectively, including two 320-byte app stacks and the 14 bytes retained for watchdog recovery. Kernel stack use is additional. Each reserves 32 bytes across two EEPROM banks for GPIO configuration.

```sh
python3 tests/avr_lifecycle.py --measure-stack
```

The simavr stack-pointer trace covers boot, app installation and removal, synchronous runs, Timer1 and watchdog recovery, two background tasks, GPIO, SPI, I²C, BME280, and SSD1306. The second slot runs a probe with a 224-byte local array. The reported maxima apply to this workload. App stack peaks are already covered by the static reservations.

| Target | Kernel stack peak | App slot 1 peak | App slot 2 peak | Static RAM plus observed kernel stack peak | Unused SRAM at that peak |
| --- | ---: | ---: | ---: | ---: | ---: |
| ATmega328P Nano | 208 B | 39 B | 277 B | 1,610 B | 438 B |
| ATmega2560 Mega | 213 B | 44 B | 283 B | 1,744 B | 6,448 B |

The STM32F100RB board ELF with I²C, SPI, PWM, ADC and ECM contains 15,560 bytes of kernel text, 820 bytes of read-only data, and a 304-byte vector table. Its 2,736-byte BSS includes both application code and stack arenas. An earlier QEMU board-ELF workload with SPI transfers, ADC and I²C timeouts, PWM status and registry-list requests touched 4,424 bytes of the main stack and left 1,032 bytes of the fill pattern above BSS intact. Successful module transactions and physical flash operations require separate stack measurements.

The Pico board binary is 19,996 bytes including boot2 and initialized data. The ELF reserves 8,372 bytes of BSS and 80 bytes of initialized SRAM before kernel stack use. The 24 KiB of app and GPIO journals are separate from the firmware binary. The experimental Pico MPU binary is 20,612 bytes and reserves 20,484 bytes of static RAM including MPU alignment gaps, before kernel stack use. The combined signed MPU image measured 66,096 bytes with the same static RAM span. Signature verification adds runtime stack use that still needs board measurement.

The Pico 2 Hazard3 development BIN with the shared board drivers is 32,768 bytes. It reserves 8,192 bytes of native executable RAM and 10,244 bytes of BSS, including the two app stacks. Kernel stack use is additional.

The Hazard3 flash-journal BIN measures 36,864 bytes. It reserves 8,192 bytes of native executable RAM and 4,100 bytes of BSS. Kernel stack use includes a journal work buffer. The app and GPIO journals use 24 KiB of separate flash.

The signed Hazard3 board BIN measures 98,304 bytes with 8,192 bytes of native executable SRAM and 4,100 bytes of BSS before kernel stack use. Its signed app journal reserves a separate 16 KiB of flash. The signed QEMU virt fixture touched 11,124 bytes of kernel stack in the tested workflow, measured with a debugger-filled stack pattern. The signed build sets a 24 KiB per-hart stack allocation. Physical peak stack use, including Boot ROM flash calls, remains unmeasured.

Before the volatile app store moved to static RAM, the scheduler test in QEMU showed writes within 4,396 bytes of the STM32 main-stack top and left 1,060 bytes of the fill pattern above BSS intact. In rp2040js, the lowest observed main stack pointer was 9,828 bytes below the startup top. These measurements cover the emulator workloads. Board-profile flash paths and worst-case physical stack usage still require measurement.

The Pico 2 ARM development image is 17,072 bytes in flash, including vectors and boot metadata. Static SRAM use is 12,644 bytes, including both app arenas and their stacks. Peak kernel stack use still needs measurement on the board. The UF2 transfer file is 34,816 bytes. The opt-in flash-journal image uses 21,692 bytes of firmware flash and 8,372 bytes of static SRAM, excluding working buffers on the kernel stack. Its two journals reserve an additional 24 KiB of flash. The protected flash-journal image uses 22,276 bytes of firmware flash and 8,420 bytes of static SRAM before kernel stack use.

The Xtensa QEMU ELFs include GPIO SPI, I²C, BME280, SSD1306, PWM, ADC and read-only ECM. The static DRAM figures include both 2 KiB app stacks. Two additional 2 KiB IRAM arenas hold native code, and the S3 app journal uses 16 KiB on the emulated SPI device.

| Target and profile | Vectors and code in IRAM | Static DRAM | Peak kernel stack writes in QEMU |
| --- | ---: | ---: | ---: |
| ESP32 LX6 development | 10,822 B | 11,787 B | 352 B |
| ESP32 LX6 signed | 24,941 B | 13,992 B | 1,820 B |
| ESP32-S3 development | 12,808 B | 13,916 B | 352 B |
| ESP32-S3 signed | 26,921 B | 16,188 B | 1,964 B |

The default LX6 and S3 ROM-boot builds retain the IRAM and static DRAM sizes in the table. The optional LX6 journal build uses 12,764 bytes of IRAM and 13,916 bytes of static DRAM in development, and 26,897 bytes of IRAM and 16,188 bytes of static DRAM with the signed policy. The ROM-boot ELF files add 258 bytes of mapped flash sections for the app descriptor and IROM mapping. On both targets, `espflash` 4.7.0 reports a 65,616-byte factory image with segment alignment and a 4 MiB merged flash file. The stack column covers the direct-ELF QEMU workloads.

Build the development ELFs and run the probes with `llvm-nm` and Espressif GDB with Python support on PATH. Verification used Espressif GDB 17.1_20260402 for both processors. [Espressif GDB release](https://github.com/espressif/binutils-gdb/releases/tag/esp-gdb-v17.1_20260402)

```sh
for model in esp32 esp32s3; do
  ports/esp32xtensa/build.sh "$model"
  python3 tests/xtensa_lifecycle.py --model "$model" --measure-stack
  python3 tests/xtensa_security.py --model "$model" --measure-stack
done
python3 tests/xtensa_persistence.py --measure-stack
```

The probe fills unused kernel stack memory at `nrios_main` and reads the deepest changed byte. Both targets record at least 160 and 96 bytes in two concurrently running app stacks. The S3 development journal also reaches 352 bytes of kernel stack during updates, deletion and interrupted-commit recovery in QEMU. The signed measurements cover install, signature verification and version rejection. On S3 they also cover journal recovery and reboot. These are lower bounds for the specified emulator workloads. Successful GPIO module transactions, physical timing and stack use, and physical flash footprint remain board measurements.

The STM32F405 development board binary with SPI, PWM, ADC, I²C, BME280, SSD1306 and ECM measures 17,896 bytes and its BSS measures 8,368 bytes. A separate volatile QEMU scheduler workload wrote within 3,044 bytes of the main-stack top. The physical arena uses contiguous SRAM. The chip also has 64 KiB CCM outside the firmware RAM region.
