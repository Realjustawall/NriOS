# ESP32-P4: single-core boot diagnostics in QEMU

This bring-up is **not** a supported installation target or a native application
profile. It starts from a real image through the ESP32-P4 ROM and second-stage
bootloader. On UART0, it accepts a framed empty INFO request and reports the
reserved P4 device ID (12) and detected flash capacity. The application ABI,
slots, code/stack limits, SRAM size, and app store size are zero: the probe
advertises no application execution, app storage, or SRAM configuration.
Commands other than empty INFO are rejected. No flash writes, pin management,
hardware security changes, or second-core initialization are exposed.

## Reproduce

With Rust, espflash 4.7.0 (P4 image support), and an Espressif QEMU binary
whose machine list contains `esp32p4`:

```sh
rustup target add riscv32imafc-unknown-none-elf
tools/build-p4-probe.sh
python3 tests/p4_probe_qemu.py --qemu /path/to/qemu-system-riscv32
```

The test boots from a copy of the merged 4 MiB image, validates the UART
handshake, checks that malformed INFO and app installation/removal/execution
are rejected, and compares the entire backing flash file against the original.
Verified on Espressif QEMU 9.2.2, build `esp_develop_9.2.2_20261109` (ROM
`esp32p4-eco5-20250430`, emulated chip revision v3.1). No physical-board
behavior or other silicon revision was tested.

UART0 uses GPIO37 (TX) and GPIO38 (RX), as in the
[Espressif hardware design checklist](https://docs.espressif.com/projects/esp-hardware-design-guidelines/en/latest/esp32p4/schematic-checklist-esp32p4.html).
The image uses the documented
[P4 flash offsets](https://docs.espressif.com/projects/esptool/en/latest/esp32p4/esptool/flashing-firmware.html):
bootloader 0x2000 and partition table 0x8000. This is a QEMU fixture only;
production configurations must be verified for the exact board and revision.

The shared C3/C6 context switch installs a conventional RISC-V vectored
`mtvec` table. P4 uses the CLIC path, with CLIC mode and separate interrupt
table setup in [ESP-HAL](https://docs.espressif.com/projects/rust/esp-hal/main/esp32p4/src/esp_hal/interrupt/riscv.rs.html).
The probe does not call the C3/C6 switch code. Before enabling apps,
verify P4-specific exception and timer handling, application code/stack
placement and isolation, persistent flash updates, and peer-safe lifecycle.

## Internal CLIC test fixture

```sh
tools/build-p4-probe.sh --clic-selftest
python3 tests/p4_probe_qemu.py --clic-selftest --qemu /path/to/qemu-system-riscv32
```

This opt-in firmware copies two fixed position-independent integer fixtures
into executable internal SRAM. One yields twice through ECALL with its
registers and PC preserved across an intervening slice of the other fixture.
The other loops until a real SYSTIMER target-0 interrupt arrives on CLIC
vector 16. The test verifies the raw SYSTIMER flag, separate stack canaries,
return to kernel thread mode with the original trap CSRs, and illegal
instruction handling, including a floating-point instruction with FS disabled.
The guest then runs the same read-only UART protocol test.

The test preserves CLIC mode and uses its separate MTVT handler-address table.
ESP-HAL's critical section raises `mintthresh`, so changing MIE alone does not
permit the timer interrupt. The transition lowers the threshold only once the
fixture registers and vectors are in place, masks it on trap entry, then
restores the saved state. All fixture code runs in machine mode; this is **not**
an isolation test and accepts no native app binaries or other untrusted code.
Persistent independent installation, privilege protection, physical timing
and cache behavior, and multi-core scheduling remain unverified.

## Internal flash store fixture

```sh
tools/build-p4-probe.sh --storage-selftest
python3 tests/p4_storage_qemu.py --qemu /path/to/qemu-system-riscv32
```

This separate build tests the transactional two-slot store on the real QEMU
SPI flash backing file. It accepts checksummed P4 storage-test packages
(architecture ID 12) for install, list, remove, and byte-exact export. It
rejects other architectures, corrupt packages, rollback, and all execution
commands. Production discovery still reports zero execution ABI, slots,
limits, and store size. This fixture is not selected by Studio or the
production installer and cannot be combined with the signed profile.

The firmware enables the journal only with a valid ESP partition table
containing exactly the unflagged factory app at 0x10000 and the unflagged
16 KiB test partition at 0x110000. Incorrect geometry, capacity, flags,
ambiguous ownership, or boot flash encryption keeps storage disabled.
The fixture uses the flash driver's real erase and program operations.
In the tested emulator build, raw reads using the DIO image were shifted
by one byte despite successful boot; the DOUT storage image had correct
reads. This is a QEMU fixture configuration, not a physical-board claim.

Tests cover two independent app revisions, export paging, reboot, a
synthetically torn update commit with fallback to the prior revision,
slot reuse, and byte-for-byte flash confinement. A bootable, checksum-correct
table with the wrong journal owner must reject reads and writes without
changing the backing image. No package is executed; the CLIC fixture and the
storage fixture are deliberately separate.

## PMP and the boot contract

```sh
python3 tests/p4_pmp_qemu.py --qemu /path/to/qemu-system-riscv32
```

This separate test loads a small ELF directly into the virtual CPU's SRAM at
reset. It verifies U-mode ECALL, permitted reads/writes on the app stack,
access faults on the peer and kernel data pages and the SYSTIMER MMIO range,
writes denied on the RX code page, instruction fetch denied on the stack, and
a trap on WFI. Each case tests exact restoration of the reserved PMP CSRs.
This demonstrates the behavior of the QEMU CPU model in the fixture, not of
a physical board or of a full OS boot chain. See the [ESP32-P4 HP core
description](https://documentation.espressif.com/esp32-p4_technical_reference_manual_en.pdf#page=69)
for the documented U-mode and PMP features.

On the normal ROM + bundled ESP-IDF bootloader path, the observed
`pmpcfg0` was `0x9d9d9b9b`: existing locked regions already occupy the
higher-priority entries. The firmware test verifies that the fixture refuses
to enter its restricted mode on this layout and does not change those
registers. It does not remove, reorder, or reinterpret any inherited
protection. The boot-path fixture still runs only its own immutable M-mode
samples; its CLIC timer test is not a preemption test of untrusted U-mode
programs. A compatible boot contract must reserve safe entries before any
external package is allowed to execute. The read-only probe and separate
storage fixture still advertise no executable application ABI.

## Internal end-to-end flash and execution trial

```sh
tools/build-p4-probe.sh --lifecycle-selftest
python3 tests/p4_lifecycle_qemu.py --qemu /path/to/qemu-system-riscv32
```

This opt-in DOUT image combines the stock ROM/ESP-IDF boot, the fenced
two-slot flash journal, and CLIC execution. RUN takes an installed ID and
loads its validated snapshot into SRAM only if the P4 package matches one of
three built-in test revisions, including the complete executable bytes,
app ID, version, name, stack, and entry offset. A matching checksum does not
grant execution. All three are tiny fixed machine-code programs; the result
is read from the exit syscall, with a bounded timer window. The image
does not start arbitrary packages or offer background application scheduling.

The test installs and runs both app IDs, replaces one, reboots, runs both
again, then removes one without affecting the other. It also checks
valid-checksum changes to code, syscall, name, version, entry, and stack are
rejected at RUN while the peer remains usable. The bootloader's locked
protection is unchanged. The trial is a trusted-only QEMU fixture, not an
isolation fallback and not part of device discovery or the public installer.
