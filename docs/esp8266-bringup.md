# ESP8266: LX106 diagnostics and native instruction fixtures

This is a read-only diagnostic build. It identifies the ESP8266 probe
on the wire (14), but does not advertise an application ABI, slots,
flash size, peripherals or general application execution.

## Build and verify

Use the [Espressif ESP8266 RTOS SDK toolchain](https://docs.espressif.com/projects/esp8266-rtos-sdk/en/v3.4/get-started/linux-setup.html)
(GCC 8.4.0, esp-2020r3), Python with esptool 4.9.0, and a QEMU
Xtensa build that lists `lx106` in `-cpu help`:

```sh
tools/build-esp8266-probe.sh
python3 tests/lx106_probe.py --qemu /path/to/qemu-system-xtensa
```

Set `NRIOS_LX106_GCC` and pass `--gcc` if the cross-compiler is outside
PATH. The build never opens a serial port. The ROM V1 image is checked
against the linked executable, including its entry, relocations, bounded
SRAM segments and checksum. See the [ESP8266 image format](https://docs.espressif.com/projects/esptool/en/latest/esp8266/advanced-topics/firmware-image-format.html)
and the [Espressif SRAM layout](https://github.com/espressif/ESP8266_RTOS_SDK/blob/master/components/bootloader/subproject/main/esp8266.bootloader.ld).
The 1 MiB image header setting is a fixture choice, not a measured capacity.
UART0 reuses ROM console settings; real-board crystal-dependent baud and
watchdog behavior are not tested.

The separate `-M sim -cpu lx106` fixture puts an ELF in emulator RAM.
It executes two independently compiled CALL0 functions with distinct
stacks, checks the kernel stack is restored, and runs an escaped INFO
query through the same parser compiled for LX106. This is native
instruction/ABI coverage, not a flash boot or peripheral test. The C
decoder also has host tests for CRC, length, escaping and rejected
mutations shared with the S2 probe.

## Optional ESP8266 SoC model

The extra test uses [BekenEmulator](https://github.com/openshwprojects/BekenEmulator)
as a separate GPL-licensed test dependency at commit
`29a723f002ef8646ab3a8916be56d1f2ee659fd9`. With a clean local checkout
at that commit:

```sh
tools/build-esp8266-soc-test.sh /path/to/BekenEmulator
python3 tests/lx106_probe.py --qemu /path/to/qemu-system-xtensa \
  --soc-runner build/esp8266-probe/soc-runner
```

The runner loads the actual packaged ESP8266 probe into the ESP8266 SoC
model, feeds binary UART bytes, and verifies INFO, CRC rejection, denial of
install/remove/run, and unchanged emulated flash. It starts at the
application entry; it does not execute the silicon mask ROM or connect any
network backend. The firmware and separate native CALL0 fixtures are not
evidence of independently installed applications on ESP8266. No physical
ESP8266 was flashed or tested.

## Internal independent-app trial

```sh
tools/build-esp8266-probe.sh --lifecycle-selftest
python3 tests/lx106_lifecycle.py --soc-runner build/esp8266-probe/soc-runner
```

This separate image is a **disposable emulator fixture**. The build tool
pads the verified V1 image to 1 MiB and places the exact test marker at
0x7f000. Flash writes are permitted only to the 16 KiB test journal at
0x80000–0x83fff when that marker matches. The runtime shares the same
CRC-checked UART framing as the read-only probe; the normal image still
rejects mutation requests.

The journal uses two alternating 4 KiB banks per slot, writes data before
the commit checksum, verifies writes, and suspends the store on uncertain
I/O. The ESP8266 uses the [documented SDK ROM entry points](https://github.com/espressif/ESP8266_NONOS_SDK/blob/master/ld/eagle.rom.addr.v6.ld)
for aligned reads, programming and sector erasure. The SoC model services
these ROM calls; physical flash timing, wear and the silicon boot ROM were
not tested.

Only three explicitly allowlisted revisions of two fixed resident test
programs can execute, even when other packages have valid CRCs. The
complete metadata and four executable bytes must match. These fragments
are copied as an aligned IRAM word and run synchronously via the CALL0
trampoline on a separate stack. There is no hardware memory isolation or
general app scheduler in this fixture. INFO continues to advertise zero
supported application slots/ABI so installers will not select it.

The integration test drives install, list, execute, update and removal
through the modeled UART. It loads new CPU instances from captured flash,
verifies both apps survive reboot and one app does not overwrite the peer,
then checks simulated torn-commit fallback, exact byte confinement,
rollback denial and refusal of absent/mismatched layout. It uses no
network bridge or physical device.
