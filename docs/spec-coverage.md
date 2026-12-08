# Original specification: implementation and acceptance coverage

This is an engineering checklist, not a release certification. **Partial** means
there is an implementation for some requirements or targets, not that the whole
section passes. Read [implementation status](implementation-status.md) for per-board
details. Host tests and emulators are not physical-board validation.

| Spec section | State and evidence | Still open |
|---|---|---|
| 1. Objective | Native independently installed apps are demonstrated; see the lifecycle suites in `tests/`. | Production qualification and remaining features below. |
| 2. Principles | Rust-first core and desktop, bounded data structures, offline build and management, architecture ports. | Broader isolation and authenticated production boot qualification. |
| 3. Architectures | Twelve board/architecture profiles build, including the Netduino2 STM32F205 emulator-only profile. Studio has sourced Pico/Pico 2 hardware descriptions. Tests are target-specific. ESP32-P4 boots into a read-only UART diagnostic and has an allowlisted two-app lifecycle under stock QEMU boot, plus a separate reset-state PMP fixture; it is not one of the general native-application profiles. The ESP32-S2 probe has a cross-compiled verified image and a host-tested decoder. An S2-toolchain CALL0 application fixture also passed on QEMU’s S3-LX7 CPU-only model; this does not establish S2 SoC support. The ESP8266 probe has a verified V1 image, LX106 CALL0 fixture, and direct-entry ESP8266 model tests for UART plus an allowlisted two-app flash lifecycle. | ESP8266 boot-ROM/physical validation and general native application management, ESP32-S2 device boot and native application support, ESP32-P4 general native application support, additional STM32 families; complete hardware-resource descriptions and new-target acceptance. |
| 4. Detection and installation | NriOS serial handshake; read-only ESP bootloader detection in Studio; firmware presets, manual target, and read-only merged ESP32-C3/C6 installation preview. | Physical detection tests, programmer/SWD/ISP/JTAG enumeration, operator-reviewed first install, firmware readback, full-device backups and recovery. No automatic board flashing. |
| 5. Adaptive profiles | Different fixed footprints and feature sets for AVR, Thumb, Xtensa, RV32; separate signed and development images on supported targets. | General profile composition, networking, measurable CPU/RAM telemetry, background services, desktop profile management. |
| 6. Native execution | Per-target native ELF packaging; separate app arenas; run/update/remove; emulator boot tests. | Complete runtime interface and broader protected, portable deployment. |
| 7. App management | List, metadata, install/import/update, start/stop/run/remove; RV32 per-start weights, pause/resume, opt-in bounded restart, development binary export and read-only app-set backups and transactional development rename on C3/C6; ESP32-C3/C6 development autostart and persistent per-revision boot retries. | Autostart and persistent recovery policy on other targets, firmware-wide dependency enforcement and automated solving, rename on additional targets, and complete resource and source views. |
| 8. Source management | Local IDE file and header editing, bounded project manifests, saved app metadata, portable source-bundle import/export with direct dependency declarations, build artifacts with ELF debug symbols, verified local application disassembly, and read-only transitive dependency preflight from an explicit local catalog. | Automatic version selection and resolution, source synchronization and optional on-device source storage. |
| 9. Compilation | Rust/C/C++/assembly where toolchains are supported, architecture-aware build/package validation, and mixed C/C++ project builds across existing simulator-tested target profiles; AVR and Xtensa use their target GCC toolchains. Studio links supported compiler diagnostics to verified local files and lines. | Verified compiler distribution and dependency package resolution, more multi-file target/language combinations. |
| 10. Modules | GPIO/PWM/ADC and I²C/SPI where implemented; BME280, SSD1306 and TMP102; reusable typed I²C module descriptions; persistent BME280/SSD1306/TMP102 address and enable settings on ESP32-C3/C6 development firmware. | Dynamic driver catalogs, additional sensor/display/radio classes and driver registration; physical timings and peripherals. |
| 11. Peripheral management | Target pin allowlists, ESP32-C3/C6 exclusive native leases on GPIO3/10, bounded per-address I²C and fixed-CS SPI leases, management conflict checks, owner reporting and task cleanup. | Additional chip selects and platforms, DMA and interrupt allocation, physical electrical validation. |
| 12. Kernel | Loader, preemption, yielding, bounded dispatch, and fault recovery per supported port. RV32 adds non-starving weighted dispatch and a four-message per-task FIFO. | Port the same scheduler features where suitable; multicore, interrupt/driver resource arbitration, generalized IPC, low-power and tickless scheduling. |
| 13. Isolation and recovery | Per-task stacks, target MPU/PMP profiles, controlled faults and time limits; AVR watchdog fixtures; RV32 crash records and bounded fault retries; ESP32 development boot retries and skip. | Physical protection, stack overflow checks, persistent recovery policies and safe startup across other targets. Trusted mode is not hardware isolation. |
| 14. Diagnostics | Studio recording, fault location resolution and activity export; RV32 newest-three crash history; opt-in reboot-persistent fault metadata and bounded live application events on ESP32-C3/C6 development images. | Persistent and streaming multi-component logs, richer context and per-app retention. The default volatile RV32 history clears at reboot. |
| 15. ECM | Signed app policy and capability reporting on selected targets; documented physical gates. | Authenticated production boot and physical fuse/readout protection verification with backups and explicit authorization. |
| 16. Storage | Journaled packages, selected persistent pin configuration, bounded ESP32 development app-owned words and interrupted-write host tests. | General filesystem/data APIs and optional source/log storage; real erase/endurance and interruption verification. |
| 17. On-device GUI | Headless management and basic SSD1306 output. | On-device graphical shell, touch, launcher, settings, file manager and monitoring. |
| 18. Studio | Editor, recent C/C++ projects and file switching, builds and safe project deploy, installed version/task comparison and exact-project runtime controls, serial/local QEMU, modules, task controls, resource and app storage dashboard with sampled active C3/C6 stack depth, read-only Pico/Pico 2 header map, diagnostics, local-emulator firmware source controls and linked application assembly; weighted starts and recent faults on current RV32 firmware. | Device fleet views, broader memory/CPU telemetry, more exact board maps, integrated provisioning, continuous relocated native-app stepping and recovery. |
| 19. UX | Themes, core workflows and searchable activity. | Full keyboard/accessibility, visual regression and native Windows/macOS runtime/distribution testing. |
| 20. Protocol | Framed UART management and capability probes; loopback QEMU UART. | Native USB, Bluetooth, and production network transport; streaming telemetry and firmware provisioning. |
| 21. Memory/performance | Static arenas, fixed task/message/log bounds, host and simulator tests; stack measurements in target status. | Normalize per-profile maps and resource limits; cycle/interrupt/energy measurements on real boards. |
| 22. SDK | C entry points, Rust examples, ABI docs; RV32 C mailbox API and working paired native example. | Uniform application/driver SDK, portable resource requests, app data and persistent logging SDK. |
| 23. Verification | Host suite, native lifecycle, reboot persistence where modeled, scheduler and module fixtures; RV32 weighted/IPC/crash tests. | Complete hardware-in-loop, remaining board-specific gates and unimplemented feature tests. |
| 24. Benchmarks | Reproducible ESP32-C3/C6 emulator UART benchmark; see commands and measurements below. | Physical latency, context switch, memory, energy and equivalent baselines against other runtimes. |
| 25. Structure | `core`, board `ports`, `firmware`, `sdk`, `desktop`, `tests` and `tools`. | Expand shared interfaces and deployable packages as missing subsystems are implemented. |
| 26. Priorities | Foundation and emulator native lifecycle implemented; later phases are checked item by item above. | Expansion, networking/UI, production provisioning and benchmarking. |
| 27. Engineering rules | No claims of physical support from emulator-only runs; no automatic destructive provisioning. | Verify same conditions on actual release hardware. |
| 28. Initial execution | Development and boot acceptance tests exist for ESP32-C3 and additional ports. | Production-level acceptance of complete specification. |

## Cross-target regression baseline

| Emulator or fixture | Target profiles | Verified existing path |
|---|---|---|
| Espressif QEMU RV32 | ESP32-C3, ESP32-C6 | UART lifecycle, persistent app/GPIO state, bounded scheduling, Studio compiler/install/run |
| QEMU virt | RP2350 RISC-V CPU profile | Native ABI, lifecycle, time slicing, trap and timer recovery |
| rp2040js | RP2040 | Native lifecycle, HardFault, budget recovery, module commands, Studio builds |
| QEMU ARM | STM32F100RB, STM32F405, STM32F205 Netduino2, Cortex-M33 AN505 fixture for RP2350 ARM | Native lifecycle, HardFault, scheduler budget and two-task dispatch |
| Espressif QEMU Xtensa | ESP32 LX6, ESP32-S3 LX7 | Native lifecycle, task and budget recovery, read-only eFuse fixture |
| simavr | ATmega328P, ATmega2560 | Reset entries, flash/GPIO persistence, native lifecycle, watchdog recovery and modeled module transactions |

This table records the preceding RV32 milestone's development-profile regression, not every optional production
configuration. On-device features and timing outside each model remain unverified.

## Native multi-file project acceptance

```sh
python3 tests/studio_project_qemu.py
python3 tests/studio_project_qemu.py --model esp32c6 --image build/nrios-esp32c6.bin
```

The two-boot fixture builds C code that calls a C++ translation unit in a
directory with spaces, round-trips editable source into a different directory before building, deploys two separate apps, rejects an extra app when slots are full, refuses a conflicting
project name at an occupied ID, updates one app, and verifies that both
remain runnable after simulator reboot. It also checks that a compile error
in the second translation unit leaves the installed app intact. The status
checks compare saved project metadata to the device’s reported ID, name,
installed version, and tracked task state. The Editor can start, pause,
resume and stop the installed app on verified ESP32-C3/C6 firmware without
uploading edits or changing other apps. Each action rereads target/ABI,
capability, installed app ID/name/version and task state; a mismatch is
rejected before dispatch. The existing serial protocol is not an atomic
compare-and-act protocol, so a second management client must not make
concurrent changes. Matching version numbers are not a binary identity check.
The QEMU test runs two tasks together and verifies that pausing, resuming and
stopping one leaves the second runnable. Studio stores the last 12 opened project manifests
locally under `build/studio/recent-projects.json`; choosing a recent entry
requires saving pending source and metadata changes first. Host tests exercise
the editor in headless egui and verify that the list survives a restart. No
physical boards or visual desktop interaction are implied by these tests.

The ESP32 fixture also starts two tasks, reads a real GPIO and I²C lease
from the holder, verifies the peer does not own those resources, and confirms
that stopping the holder releases the leases and removal frees an app slot.
The resources page is rendered headlessly using the captured device data.

The STM32 QEMU fixtures likewise compile and deploy two mixed C/C++
projects, update one without changing the other, and run the surviving
app after removing its peer:

```sh
python3 tests/studio_secondary.py --f100-modules
python3 tests/studio_secondary.py --f405-only
```

The same two-project regression also runs on RP2040 (rp2040js), the RP2350
ARM ABI (QEMU Cortex-M33 AN505 fixture), and the RP2350 RV32IMAC ABI (QEMU
RISC-V virt fixture). The last two test native instruction and application
behavior, not Pico 2 board peripherals or physical flash:

```sh
python3 tests/rp2040_lifecycle.py --emulator <rp2040js-entry> --bootrom <bootrom.ts> --studio
python3 tests/studio_secondary.py --an505-only
NRIOS_QEMU_RISCV=<qemu-system-riscv32> python3 tests/studio_secondary.py --riscv-only
```

On AVR the test runs native C/C++ calls from independently placed flash
slots; the locked AVR fixture still rejects writes. On Xtensa the compiler
uses direct call0 within the executable image and rejects unsupported
absolute relocations before linking. The fixture checks that a failed build
does not replace the installed app.

```sh
python3 tests/studio_secondary.py
python3 tests/xtensa_lifecycle.py --studio
python3 tests/xtensa_lifecycle.py --model esp32s3 --studio
```

## Persistent boot recovery acceptance

`tests/qemu_autostart.py` checks opt-in retries, the boot skip,
independent peer execution, rejection of stale identity after an upgrade,
and removal, on C3/C6. Host flash tests cover legacy migration and every
interrupted write boundary. The signed QEMU suite checks explicit denial.

## Persistent module settings acceptance

```sh
python3 tests/qemu_module_settings.py --check-legacy
python3 tests/qemu_module_settings.py --model esp32c6 --image build/nrios-esp32c6.bin --check-legacy
```

Fixtures check cold simulator boot, idempotent writing, address validation,
enable/disable behavior, routing both saved targets through endpoint leases,
and compatibility with corrupt/missing preference storage. Host tests test
interrupted journal writes. ESP QEMU has no responsive BME280 or SSD1306 here:
the fixtures verify routing and failures, not measurements or physical displays.

## Native bus lease acceptance

```sh
python3 tests/qemu_bus_leases.py
python3 tests/qemu_bus_leases.py --model esp32c6 --image build/nrios-esp32c6.bin
```

QEMU checks competing native tasks, host access to leased vs unleased I²C
addresses, SPI chip-select exclusivity, native SPI transfers, I²C no-ACK or
timeout behavior, pause retention, cleanup, and the I/O budget. The QEMU
SPI fixture has no external chip and the I²C test has no responsive slave.
Use a physical device to check electrical characteristics and real responses.

## Native GPIO lease acceptance

```sh
python3 tests/qemu_pin_leases.py
python3 tests/qemu_pin_leases.py --model esp32c6 --image build/nrios-esp32c6.bin
```

These fixtures confirm invalid-pin rejection, peer and host-management
conflicts, PWM and ADC contention on the overlapping C3 pins, pause retention, and
lease cleanup after stop, exit, fault, and time-budget exhaustion. Signed
profile tests check that unavailability is returned to the native app.
This validates the kernel-mediated path, not physical pin voltage or
protection against direct register access by trusted machine-mode code.

## Development autostart acceptance

```sh
python3 tests/qemu_autostart.py --check-legacy
python3 tests/qemu_autostart.py --model esp32c6 --image build/nrios-esp32c6.bin --apps build/apps-c6 --check-legacy
```

Both tests boot from a disposable flash copy. They cover opt-in execution,
skipping one boot, reopening the journal, revision changes, reinstallation,
persistent disable, and failing closed after simulated boot-registry corruption.
Host tests exercise interrupted boot-config commits. These checks do not prove
physical flash timing, secure hardware provisioning, or partition migration.

## Recovery and export acceptance

```sh
python3 tests/riscv_recovery.py --model esp32c3 --image build/nrios-esp32c3.bin
python3 tests/riscv_recovery.py --model esp32c6 --image build/nrios-esp32c6.bin
python3 tests/riscv_recovery.py --model virt --image build/rp2350/nrios-rv-virt.elf
```

These tests verify fault retries, clean restart stack, unaffected healthy peer,
no restart on budget exhaustion, exact package reconstruction, revision changes
during export and out-of-range rejection. No physical RAM, storage, peripheral
side-effect, or watchdog behavior is inferred. Development export is not
source-code recovery. Studio stores exports in `build/exports/` and refuses
to overwrite an existing file. Both host exporters require a filesystem that
supports hard links for atomic publication.

## RV32 kernel acceptance

Build compatible development images first (see the README). Then run:

```sh
cargo test --locked -p nrios-core -p nrios-studio
python3 tests/riscv_kernel_features.py --model esp32c3 --image build/nrios-esp32c3.bin
python3 tests/riscv_kernel_features.py --model esp32c6 --image build/nrios-esp32c6.bin
python3 tests/riscv_kernel_features.py --model virt --image build/rp2350/nrios-rv-virt.elf
python3 tests/qemu_benchmark.py --samples 20
python3 tests/qemu_benchmark.py --model esp32c6 --image build/nrios-esp32c6.bin --package build/apps-c6/counter.nra --samples 20
```

QEMU `virt` exercises the RV32 code, UART and timer fixture, not the Pico 2 board
peripherals, boot ROM or flash. The kernel acceptance script runs two independent
native apps and checks FIFO ordering, sender identity, empty/full responses,
invalid weights, pause/resume with context retention, bounded execution, crash classification and history eviction.
The exact weight ratio and blocked-slot behavior are asserted in deterministic
host tests; virtual-time and host UART timings are not physical benchmarks.

For these 20-sample runs, QEMU 9.2.2 host-to-UART median round trips were:

| Target | Info | Install | Execute | Remove |
|---|---:|---:|---:|---:|
| [ESP32-C3](benchmarks/qemu-esp32c3.json) | 0.376 ms | 1.933 ms | 1.049 ms | 0.749 ms |
| [ESP32-C6](benchmarks/qemu-esp32c6.json) | 0.427 ms | 3.949 ms | 1.408 ms | 1.534 ms |

These numbers were measured on the development images with the same 84-byte
counter package. They include host and emulator overhead and cannot rank the
performance of the physical chips. The benchmark script emits the raw summary
and bounds as JSON; it never touches a real board.

## Read-only first-install acceptance

Build both ESP32 merged images with the repository firmware scripts, build
Studio in release mode, and run `python3 tests/qemu_install_plan.py`.
The fixture rejects a wrong chip, corrupted table or application, populated
data area and truncated image, and boots copies of the unchanged originals
in QEMU. This validates only the existing 4 MiB merged NriOS format and
simulation behavior, not an actual board or an installation operation.

## Exact native-app backup acceptance

`tests/qemu_app_backup.py` exercises the compiled Studio CLI against ESP32-C3
and ESP32-C6. It verifies byte-identical extraction of two installed apps,
refusal to overwrite existing files, checksum rejection, and non-mutating
restore plans with full and partial destination inventories. Use
`--signed --image <protected-image>` to verify that backup is denied on
protected firmware. The `NRBK` v1 file contains at most two validated native
packages for one architecture and ABI, followed by a digest of the complete
header and payload. It is not a firmware or settings backup.

## Pico board map acceptance

The read-only map separates physical positions, GPIO IDs, board power/control pins,
and a documented subset of silicon mux roles from firmware-reported use. The common
non-wireless Pico/Pico 2 layout is based on the [manufacturer pin diagram](https://pip-assets.raspberrypi.com/categories/1005-raspberry-pi-pico-2/documents/RP-008301-DS-1-Pico-2-Pinout.pdf);
declared alternate functions follow the [Pico SDK GPIO tables](https://www.raspberrypi.com/documentation/pico-sdk/hardware.html).
The operator selects the board explicitly; a matching ABI only enables overlay,
not proof of physical model. Unit tests cover header positions and real snapshot
fixtures are rendered headlessly in the RP2040 and both RP2350 ABI Studio tests.

## Independent app rename acceptance

`tests/qemu_rename.py` covers the new revision token, stale/invalid input,
active-task rejection, peer preservation, boot-policy invalidation, CLI, and
reboot for C3/C6. Host flash tests interrupt every commit boundary; the signed
QEMU suite verifies that capability, query and mutation are all denied.

## App-owned word storage acceptance

`tests/qemu_app_data.py` builds native callers and checks peer namespace
separation, reboot persistence, new-revision isolation, no-op behavior and
write limits for ESP32-C3/C6. Its legacy-table mode confirms safe disable
without the new region. Host flash tests cover all interrupted commit bytes
and failed-write attempt accounting. Neither this feature nor the simulator
validates electrical endurance or data secrecy against physical access.


## Direct app dependency acceptance

The project QEMU suite checks the Studio project deployment path with missing,
incompatible and satisfied peer versions without mutating peers on rejection.
Manifest validation rejects duplicates, zero IDs, self-dependencies and
inverted ranges. The portable source archive preserves valid declarations.
This is a live host-side preflight and does not change the native package
format, provide an atomic transaction across management clients, or enforce
dependencies when the app is later launched or installed as a raw package.

### Transitive Studio dependency preflight

The Editor's **Transitive dependency preflight** and the CLI support a
read-only plan for a saved schema-1 project and one explicitly selected local
catalog. For example, on ESP32-C3 (architecture 1), a peer 62 at v3 requiring
peer 63 at v2 or newer can be described as follows:

```json
{
  "schema": 1,
  "peers": [
    {"id": 62, "version": 3, "architecture": 1,
     "dependencies": [{"id": 63, "min_version": 2}]},
    {"id": 63, "version": 2, "architecture": 1, "dependencies": []}
  ]
}
```

```sh
nrios-studio --plan-dependencies 1 ./nrios-project.json ./deps.json
nrios-studio --plan-dependencies 1 ./nrios-project.json ./deps.json serial:/dev/ttyUSB0
```

Choose the root's exact native target ID, not just its ISA family. The
catalog is at most 32 KiB and holds at most 32 different peer IDs with one
concrete revision each. Every peer must explicitly declare its own
dependencies, even if the list is empty. The plan follows reachable
declarations, intersects inclusive constraints, rejects cycles, unknown or
ambiguous identities, incompatible targets, and unsatisfiable ranges, and
lists prerequisites before users. It validates one explicitly chosen set of
revisions, not a package repository or an automatic version solver.

With a device, only INFO and LIST are needed. An installed ID and matching
version are a metadata match, not binary identity or proof of the catalog;
an installed in-range revision differing from the catalog is explicitly
unknown. Listing errors do not imply an empty device. No dependency is
installed, updated, downgraded or removed by the plan. Existing direct
deployment checks still run independently and firmware does not enforce the
catalog.

## ESP32-C3/C6 opt-in persistent fault diagnostics

The default firmware still supplies only volatile crash history. For a
disposable development image with a separate fault journal, run
`tools/build-fault-log.sh esp32c3` (or `esp32c6`). The image requires both
the development-only compile option and an exact partition declaration at
`0x11c000` for one 4 KiB sector. The original app, boot and data partitions
are unchanged. Signed policy, missing/conflicting partitions, encrypted
flash and incompatible journals do not expose or write the fault journal.
This does not authorize flashing a board or moving existing partitions.

The scheduler passes the latest fault out as metadata; flash programming
runs outside trap/slice dispatch when UART traffic is quiet. Nearby faults
can coalesce. At most four write attempts per boot and at most one per
500 ms are allowed. The journal appends to erased rows only (128 rows total)
and never erases or rotates flash. A full sector keeps its saved history;
buffered or excess faults can still appear in the existing volatile history.
A cut before commit leaves previously committed entries recoverable. An
uncertain write stops further appends until reboot.

The read-only Studio **Read saved faults** panel shows the most recent two
committed rows and their exact app ID/version, code CRC, cause and optional
image-relative code offset, not a memory dump. It labels the stored results
separately from RAM crash history. A CRC is for integrity/revision correlation,
not for authenticity or proof of a binary's identity. It does not expose
persistent crash diagnostics in protected production mode. Emulator and
host interruption fixtures do not establish physical flash endurance.

## Opt-in application event streaming

`tools/build-event-stream.sh esp32c3` (or `esp32c6`) selects the development
stream image without changing the existing partition map. Studio's Device
page can follow **Live application events**, filter its recent visible rows
by app ID and capture observed rows into the existing JSONL activity
recording if recording is explicitly enabled. The firmware retains only
16 recent numeric `emit` submissions across apps; Studio retains 128 recently
read rows. The kernel attributes app identity and version and timestamps
events using its uptime clock. It does not retrieve source, memory or arbitrary
text. Submitted values are observable even when the legacy eight-word RUN
buffer is full; the return code to the native app is unchanged.

Studio displays global overwrite loss and boot resets and only polls opt-in
at a bounded rate between foreground operations. The device does not send
unsolicited UART bytes. Read pages do not consume the ring. Plain first
queries establish only a volatile boot label, not authentication. Signed
deployment does not expose the stream. This is not a persistent log, remote
transport, universal SDK logger, or comprehensive log level/filter system.

## Local emulator source debugger

Studio's **Firmware debugger** uses GDB/MI on a user-selected loopback port.
Start a disposable emulator with a localhost-only GDB stub and use the exact
ELF from the image build. For an ESP development build, for example use
`CARGO_PROFILE_RELEASE_DEBUG=2 tools/build-firmware.sh` (C3) or
`CARGO_PROFILE_RELEASE_DEBUG=2 tools/build-c6.sh` (C6), and keep that build's
ELF. Symbol identity is operator-selected; a similarly named ELF is not proof
of a match. GDB 16.3 was used for verification.

**Step into line** and **Step over line** use GDB line tables; optimized code
may skip, reorder or inline lines. **Break at file and line** inserts a disabled
hardware breakpoint first and only enables a single exact returned location;
choose an executable line. **Show paused source** asks for the stopped frame
and shows a bounded read-only excerpt only from canonical workspace paths
under firmware/src, ports, core/src, sdk or examples. No automatic source
files, scripts, or debuginfod are loaded by GDB for this workflow. The excerpt
comes from the local checkout and may be stale if it was edited after building.
Use the matching checkout and an ELF with debug information; missing source is
reported rather than substituted.

For reproduction, run `python tests/qemu_source_debug.py --qemu /path/to/qemu-system-riscv32`
with `gdb-multiarch` and Clang/LLD installed. The RISC-V virtual-board fixture
verifies source breakpoints and line stepping; `--model esp32c3` or
`--model esp32c6` can test an actual firmware image and matching symbols with
`--image` and `--elf`. This is not relocated native-application debugging
or physical device debug. See the [GDB/MI program execution commands](https://sourceware.org/gdb/current/onlinedocs/gdb.html/GDB_002fMI-Program-Execution.html).

### Relocated native-app debugging acceptance path

A separate **QEMU-only development fixture** demonstrates source breakpoints
in an independently installed app, as distinct from the ordinary Studio
firmware debugger. Build the matching ELF and emulated image with
`tools/build-qemu-app-debug.sh esp32c3` (or `esp32c6`), then run
`python tests/qemu_native_app_debug.py --model esp32c3 --gdb gdb-multiarch --qemu /path/to/qemu-system-riscv32`.
Do not flash the fixture to a physical board. The opt-in hook is omitted
from default and signed firmware. It is an inert label before dispatch,
not a protocol command or an exposed debug service.

The Studio test harness uses two independently installed packages and a
disposable loopback GDB stub. It validates the stopped hook, target, ID,
revision, actual code extent and relocated slot, and then compares every
loaded executable byte with the exact packaged ELF. It rejects a package with
the same ID and version but different code. Only then does it load a private
snapshot of the app's ELF at the live address and enable a temporary hardware
breakpoint at an exact source line inside that app's code. Source paths are
validated against the project's declared local sources. The harness unloads
the symbols, detaches and checks that both installed apps still run. It does
not upload executable bytes or alter persistent storage through GDB.

The Studio **One-shot native app breakpoint (local emulator)** panel uses
the same checks. Connect the management panel to the disposable emulator
while it is running; install the test apps separately if needed. Save and
build the selected C/C++ project, then attach the Debugger panel to the
fixture's localhost GDB stub with the exact fixture ELF. Select a declared
translation unit and an executable line, then choose **Arm app dispatch
hook**. This only arms a temporary hardware stop; it does not start or
install an app. Choose **Continue**, switch to the management panel to
explicitly start the intended app on that emulator, and return after GDB
stops at dispatch. Choose **Run to selected app line** to verify the app
and continue to the one-shot line. The selected source is shown read-only;
temporary symbols and breakpoint state are discarded. The debugger does
not choose a UART/GDB pairing on the operator's behalf.

Use **Cancel app breakpoint** or detach to remove pending state. A changed
target, project, attached firmware ELF or declared project inputs requires
refreshing the selection and, where applicable, rebuilding. An unexpected
stop or failed verification closes the native debug connection instead of
leaving an uncertain temporary breakpoint. Signed builds and physical
serial selections cannot use this workflow. Continuous native stepping,
general platform support, and a managed simulator launcher remain open.


## STM32F205 Netduino2 simulator coverage

The Netduino2 QEMU machine is a Cortex-M3 model. QEMU maps 1 MiB of
read-only program memory and 128 KiB of SRAM, while ST specifies 768 KiB
of flash for the physical STM32F205RFT6. These images only target the
emulator; their INFO sizes describe the model. The probe reports native
ABI 0, zero slots, and no storage. The separate volatile development image
reports target ID 15, Thumb ABI 1, two slots, 768-byte code and 512-byte
stack limits, and zero persistent app storage. See the [QEMU board manual](https://www.qemu.org/docs/master/system/arm/stm32.html),
[QEMU 10.0.13 SoC geometry](https://github.com/qemu/qemu/blob/v10.0.13/include/hw/arm/stm32f205_soc.h)
and [STM32F205RF specifications](https://www.st.com/en/microcontrollers-microprocessors/stm32f205rf.html).

The port uses only the model's USART1, NVIC and SysTick. It has no physical
board startup/pin configuration, flash erase/program implementation, MPU
isolation, production protection, or measured hardware timings. Apps are
trusted development code and are deliberately lost on reset. The Studio
recipe builds the QEMU ELF and Studio rejects this profile on a physical
serial selection.

Build with `ports/stm32f205/build.sh`, then use
`python tests/stm32f205_qemu.py --qemu qemu-system-arm --studio`.
The suite validates vectors and load ranges, probe-only framing, independent
native install/run/update/remove, rejection of a package for another chip,
fault recovery and time slicing, loss of volatile packages across reboot,
and Studio's target-aware build/deploy.


## ESP32-S2 native ABI fixture (CPU only)

Espressif documents LX7 cores for both S2 and S3. The installed Espressif
QEMU has an S3 CPU model but no S2 machine. Wokwi documents a full S2
simulation service; it was not used or sent any project files. See the
[Espressif CPU comparison](https://docs.espressif.com/projects/esp-idf/en/v5.0.8/esp32s2/hw-reference/chip-series-comparison.html),
[Espressif's S3 QEMU guide](https://docs.espressif.com/projects/esp-idf/en/latest/esp32s3/api-guides/tools/qemu.html)
and the [Wokwi S2 documentation](https://docs.espressif.com/projects/esp-idf/en/latest/esp32s2/third-party-tools/wokwi.html).

```sh
python3 tests/s2_native_abi.py --gcc /path/to/xtensa-esp32s2-elf-gcc \
  --qemu /path/to/qemu-system-xtensa
```

The test builds C/C++ and C/assembly apps with the actual Espressif S2
cross toolchain (tested GCC 14.2). It explicitly selects [CALL0](https://gcc.gnu.org/onlinedocs/gcc/Xtensa-Options.html), follows
the project's native event callback ABI, and checks the same relocatable
objects that are linked. The fixture accepts one RX section, an aligned
entry, and no allocated data, unsupported relocations or unresolved
symbols. This is a link/format check for trusted code, not a proof that
arbitrary inputs cannot embed absolute instructions or access ROM.

In QEMU's **generic sim machine with an S3 CPU**, the S2-compiled harness
loads those exact bytes into two separate executable slots, verifies the
native event and return values, checks application stack placement and
kernel stack restoration, and re-executes the same bytes from a second
address. A wrong identity or damaged payload does not displace a resident
app. The test only executes its own trusted built fixtures. The offline
`tools/s2_fixture_package.py` builder can create an `.s2f` fixture file,
which uses a distinct magic and deliberately is **not** a deployable
`.nra` package.

The existing S2 serial probe remains architecture ID 13, ABI 0, with
no native slots or application-write path. Neither this test nor the probe
image checks S2 SoC boot, UART hardware, storage, permissions, scheduling or
physical execution.

## TMP102 and typed I²C module descriptions

ESP32-C3/C6 development profiles expose typed descriptions for BME280,
SSD1306 and TMP102. Studio shows the TMP102 temperature card only if
the device reports the driver. Choose an explicitly wired address and
read the last converted temperature. This is a manual session choice,
not persisted to the existing BME280/SSD1306 settings and not hardware
autodetection. The driver preserves temperature and alarm configuration;
it changes the register pointer to read and may clear an interrupt-mode
ALERT. It does not configure alerts or initiate a conversion.

Host register tests exercise the signed values, 12/13-bit layouts,
invalid padding, no-ACK and transfer timeouts. QEMU verifies the catalog,
address bounds, no-sensor behavior and lease refusal on the actual C3/C6
development firmware, and the signed firmware blocks both operations.
This is not a physical sensor or bus-timing test.

### Python CLI install preflight

`tools/nrios.py install` checks the NRA1 layout and CRCs before opening a
serial or emulator connection. An NRS2 envelope is accepted for structural
inspection and forwarded unchanged, not authenticated by the host. On the
same connection the CLI requests read-only INFO and only sends INSTALL if
the reported architecture, ABI, storage availability, and code/stack
limits permit it. The device remains authoritative for signature checking,
version policies, free slots, and flash writes. Probe-only firmware is not
treated as a runnable target.

`tests/test_cli_install_preflight.py` verifies no INSTALL is sent on a bad
file or invalid device report. The lifecycle and signed deployment QEMU
suites exercise rejection and successful install via the actual CLI.

### Saved TMP102 module profile (ESP32-C3/C6 development firmware)

Studio and the Python CLI can save one enabled/disabled TMP102 address
(`0x48`–`0x4b`) and read that saved address after reboot. Manual reads still
work independently. Saving checks the application's I²C lease, does not
probe the sensor, and does not change any TMP102 hardware configuration.
Saved reads reuse the manual read's signed-mode and lease checks. The
existing BME280/SSD1306 settings retain their own storage and wire formats.

The optional, unencrypted, uniquely matched `nrios-tmp102` sector at
`0x11d000` is separate from application data and fault records. Its journal
uses two verified append writes, rejects incompatible or committed damaged
data, and never erases or rewrites flash. It allows up to 256 record slots;
interrupted writes can consume a slot, while saving unchanged settings
does not. Firmware built with the new partition table exposes this feature;
legacy tables without it and signed firmware do not. This does not migrate
existing physical devices or authorize writing their partition table.

Host tests model power loss at every byte of a write. C3 and C6 QEMU tests
check legacy setting preservation, reboot, a native application's lease,
protected mode and rejected partition variants. The Rust Studio client
can be exercised via the same QEMU test with `--studio-client`. No
physical TMP102 sensor or board was tested.

### Studio compiler locations

The activity panel displays source-location buttons for supported rustc and
GCC/Clang diagnostics from desktop application builds. A button opens only a
saved, declared source/header of the same project (or the explicitly open
single-file source), positions the cursor at the start of the reported line,
and scrolls it into view. Studio rechecks canonical files, the manifest and
content digests; changed inputs and unsaved editor buffers are not replaced.
Unsupported locations remain plain text. Device activity never creates these
buttons. A failed Build & install stops before sending the install.

Host tests exercised real rustc and GCC diagnostic output. The QEMU UI
harness used Clang with a broken header in a multi-file project, clicked the
location and checked the cursor, verified the device inventory stayed empty,
then rebuilt and installed the fixed project with a linked warning on both
ESP32-C3 and ESP32-C6. This is not a physical board or desktop OS matrix test.

### C3/C6 development stack telemetry

The Studio Resources page and Python `stack-usage` command show the
reserved slot size and deepest **observed** stack-pointer position for each
active application revision. Only the numeric depth is reported, not stack
addresses or contents. The scheduler samples the saved register at each
successful trap return. Zero observed depth is distinct from an unobserved
stack. A pointer seen outside the slot is flagged instead of being used to
compute a depth. Paused tasks still own their slots; exit, stop, failure,
or budget exhaustion releases the assignment, not the firmware's static
reservation. Restarting with a fresh stack clears the observation.

This is a lower bound from trap boundaries, not measured writes, overall RAM
use, or an overflow/isolation guarantee. A deeper call can return between
samples. The fixed 2,048-byte RV32 assignment is distinct from the package's
declared stack budget. The feature is read-only and unavailable on signed or
older firmware. No flash writes, scheduler-policy changes or addresses are
part of this report.

`tests/qemu_stack_usage.py --studio-client` exercises two distinct real
native workloads, pause, release, zero-depth reuse, reboot, CLI and the
headless Studio view on C3/C6. Host tests reject malformed reports; signed
QEMU regressions confirm denial. No physical RAM tracing was performed.
