# Execution & Configuration Lock Mode

## Deployment profiles

| Profile | Available enforcement | Update and recovery |
| --- | --- | --- |
| Development | Normal application installation and available module controls. Diagnostics report the active execution mode. | Install, replace, remove, and configure through the supported management protocol. |
| Signed application profile | Ed25519 verification using the embedded release public key. Version checks and management mutation restrictions. The signed Pico board image also requires MPU availability. | An authorized signer can publish a newer package. The management protocol refuses app removal and restricted module writes. A recovery operator uses the separately secured board provisioning path. |
| Irreversible hardware protection | Requires the exact chip and revision, a reviewed hardware policy, and physical validation. | Verify the actual remaining debug and update paths as well as which recovery procedures require a complete erase. |

The NriOS CLI can read the application signing and unprivileged execution flags with `python3 tools/nrios.py security --port <device>`. These flags describe firmware behavior. Hardware secure boot, flash encryption, debugger settings, and fuse state require separate readings from trusted vendor tools.

## Read-only hardware reports

```sh
python3 tools/nrios.py ecm-report --port /dev/ttyUSB0
```

Studio displays the hardware observations under **Device & applications → ECM diagnostics**. On Pico 2 board builds in ARM and Hazard3 modes, the report keeps the firmware's signed-application and unprivileged-execution flags separate from the Boot ROM's secure-boot and debug-disable fuse observations. It also reports whether any documented runtime debug override bit is set, whether all documented overrides are locked, the RISC-V disable and glitch detector fuse flags, and the reported boot mode and chained-boot flag.

A clear debug-disable fuse alone does not determine SWD access. Debug keys, runtime overrides, and architecture selection also affect the available paths. A secure-boot fuse observation does not identify or authenticate the current firmware artifact. Compare the report with read-only vendor diagnostics and the deployment inventory during physical acceptance.

The command returns `null` for unavailable observations. Older firmware may report `hardware: null`; AN505 identifies itself as an emulator and supplies no hardware observations. No secrets, key material, unique IDs, or arbitrary OTP rows are read by this command. The NriOS UART protocol supplies no fuse-writing or hardware lock operation.

On Arduino Nano and Mega, the report shows BOOTRST, SPIEN, DWEN or JTAGEN, and the six lock bits LB1, LB2, BLB01, BLB02, BLB11 and BLB12. A programmed bit has a physical value of zero. Compare the report and the complete read-only fuse and lock values using a supported programmer on the exact board during physical acceptance. The AVR report omits the configured boot-section size. The AVR development profile shares the kernel's address space and allows unsigned apps.

AVR simulator images report a separate fixture source with synthetic observations. Only the board images read observations identified as hardware. Production AVR provisioning, boot layout, debug access and recovery behavior require separate physical verification.

When BLB01 is programmed, AVR firmware rejects package installation, replacement and removal before attempting a flash erase. Studio shows the lock and disables those controls. Installed packages remain available to list and run. The guard reads the hardware bit for each commit and does not change board settings.

ESP32 LX6, ESP32-S3, ESP32-C3 and ESP32-C6 report the secure-boot enable fuses, flash-encryption fuse parity and pad JTAG disable fuses. ESP32-S3, ESP32-C3 and ESP32-C6 also report the USB JTAG disable bit and soft JTAG disable parity. The firmware reads only the block 0 status registers used to decode those flags. The report leaves boot mode and chained state unknown. QEMU exercises blank and preloaded eFuse backing files and verifies that repeated reads preserve the files.

Compare the eFuse report with the vendor's read-only summary on each physical board. Actual firmware authentication, flash contents and available debug routes also depend on boot configuration and the other chip protections. The report is available in development and signed profiles. [ESP32 eFuse table](https://github.com/espressif/esp-idf/blob/v5.5.2/components/efuse/esp32/esp_efuse_table.csv) · [ESP32-S3 eFuse table](https://github.com/espressif/esp-idf/blob/v5.5.2/components/efuse/esp32s3/esp_efuse_table.csv)

STM32F100RB reads the `FLASH_OBR` and `FLASH_WRPR` shadow registers. STM32F405 reads `FLASH_OPTCR`. Both report readout protection and whether any application journal page group or sector has write protection. The F405 also reports level 2 readout protection. The F100 marks its observations unknown if the controller reports an option-byte error. The operation leaves option registers untouched. QEMU reports the fixture source and unknown values. Compare the board report with the vendor's read-only option-byte view on the exact MCU. [STM32F100 flash programming manual](https://www.st.com/resource/en/programming_manual/cd00283419-stm32f10xxx-flash-memory-microcontrollers-stmicroelectronics.pdf) · [STM32F405 reference manual](https://www.st.com/resource/en/reference_manual/dm00031020-stm32f405415-stm32f407417-stm32f427437-and-stm32f429439-advanced-armbased-32bit-mcus-stmicroelectronics.pdf)

On either STM32 board profile, one protected journal group or sector disables mutation of the entire app journal. An unknown protection state also disables writes. The management handler rejects installation, replacement and removal before calling the app store, and the flash driver checks protection again before unlocking. Studio displays the reason and disables installation and removal. Installed applications remain available to list and run. The QEMU test uses synthetic register values in RAM and verifies this behavior without programming option bytes.

## Before provisioning

1. Read the exact chip, board revision, and current hardware protection state using the documented read-only vendor tools. Match the report to the board being provisioned.
2. Finish configuring the modules and test the complete application set under the intended profile. The signed Pico profile starts its managed pins in safe defaults and ignores saved development pin assignments.
3. Build from the reviewed source with the authorized release public key. Keep the private key on the release-signing host. Confirm that package signatures, version checks, and recovery packages work on a sacrificial board.
4. Save the verified firmware, configuration, deployment inventory, and recovery materials. Confirm that authorized backups can be restored using the expected service tools. Record the backup location without recording private key material in the deployment log.
5. Review the selected chip protections with an authorized operator. Record which settings are reversible, whether source-level debugging and signed updates remain possible, and whether recovery erases existing data. Any irreversible action requires explicit confirmation for the specific board and protection settings.

NriOS image builders generate artifacts. The UART protocol applies software policy and exposes diagnostics. Permanent hardware protection requires a separate authorized provisioning workflow. The firmware remains unauthenticated when a board allows arbitrary replacement of its boot image, even with application signature checks enabled.

## Offline Pico 2 boot signing

Build the persistent, MPU-protected application-signing image with the Ed25519 **application public key**. On the offline boot signing host, use the separate **secp256k1 boot private key** and independently supplied boot public key. The only required external tools for the second step are OpenSSL and picotool. The workflow is tested with picotool 2.3.1.

```sh
ports/rp2350/build.sh --signed APP_PUBLIC.pem
python3 ports/rp2350/boot-image.py seal \
  build/rp2350/signed/<ed25519-public-key-hex>/nrios-pico2-signed.bin \
  nrios-pico2-release-1.0.uf2 --private-key BOOT_PRIVATE.pem --public-key BOOT_PUBLIC.pem --version 1.0
python3 ports/rp2350/boot-image.py verify \
  nrios-pico2-release-1.0.uf2 --public-key BOOT_PUBLIC.pem
```

The sealer preserves the input BIN payload except for the required metadata link. The verifier checks the RP2350 ARM Secure image family, boot vector, complete signed load map, firmware flash boundary, image hash, signature, and the trusted boot key. Its JSON output includes the boot public-key fingerprint (SHA-256 of the 64-byte uncompressed coordinate data) and the UF2 SHA-256. The incrementable version in the signed metadata remains an informational release value in this workflow. Enforcing boot rollback requires separate hardware provisioning.

This workflow acts on files only. It produces no OTP configuration file and performs no upload, reset, or fuse write. Hardware verification still requires a Pico 2 with the authorized key enrolled, an independently verified boot and recovery policy, and a physical boot test. Replacing the firmware with a different artifact remains possible on a board without hardware secure boot enforcement.

The file-based integration test sets `NRIOS_TEST_PICOTOOL` to the picotool executable then runs `python3 tests/thumb_mpu.py --model mps2-an505 --signed-m33`. The test uses disposable keys and checks a signature failure after modifying the image, rejection of a different trusted key, and rejection of an unverified trailing page. [Official picotool seal documentation](https://github.com/raspberrypi/picotool/blob/2.3.1/README.md#seal)

## Target-specific boundaries

- ESP32-C3 and ESP32-C6 use the HAL's read-only eFuse accessors for the ECM report. QEMU verifies report decoding, signed application policy and restart persistence. Compare the observations and verify actual boot, flash encryption, debugger access and recovery on the exact board before provisioning. [ESP32-C3 security documentation](https://docs.espressif.com/projects/esp-idf/en/stable/esp32c3/security/security.html) · [ESP32-C6 security documentation](https://docs.espressif.com/projects/esp-idf/en/stable/esp32c6/security/security.html)
- ESP32 LX6 and ESP32-S3 enforce signed applications and software version checks in QEMU. Both have been tested after ROM boot from emulated flash and use a plaintext ESP-IDF boot chain. With a matching signed journal, both retain software version checks across restart. When the read-only fuse report indicates secure boot or flash encryption, both kernels skip the raw journal. The application store then uses volatile RAM and the signed profile still requires package signatures. Version checks in this mode cover packages installed during the current boot. The tested QEMU PMS implementation stores register values without performing access checks. Physical memory enforcement, secure boot, flash encryption, and provisioned hardware controls require separate validation. [ESP32-S3 security documentation](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/security/security.html)
- On Pico with RP2040, the signed board image combines application signature verification with MPU enforcement. Physical validation must cover boot image replacement, SWD access, peripheral reachability, and flash transactions. The signed software profile supplies no hardware secure-boot or flash-encryption guarantee.
- Pico 2 RP2350 ARM has opt-in signed packages and Armv8-M MPU protection. The signed image requires the flash journal. Its AN505 fixture verifies software signing, rollback rejection and MPU enforcement. Physical MPU checks must include bus and DMA reachability, and require verification on the exact board. Boot-image authentication, debug locks and provisioning recovery remain hardware acceptance gates. [RP2350 datasheet](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf)
- Pico 2 RP2350 Hazard3 has an opt-in signed application profile with a separate flash journal. The QEMU virt CPU fixture verifies signing, rollback checks, U-mode access denial, and refusal to start apps when PMP is unavailable. Physically validate the boot configuration, PMP on the exact board, MMIO and DMA reachability, flash update recovery, and debug controls. The vendor's built-in RP2350 secure-boot fuse selects ARM and disables Hazard3. Keep fuse programming out of the Hazard3 software acceptance procedure. [RP2350 datasheet, sections 3.8.8 and 5.3](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf)
- STM32F100RB lacks a physical MPU. The Cortex-M3 MPU validation image is for QEMU. Review any hardware readout protection against the exact STM32 device documentation and record the recovery and erase behavior.
- STM32F405 tests combine Ed25519 and MPU on its QEMU model. The board journal and physical readout protection still need validation. Review the exact MCU marking, backup, debug, and recovery path before provisioning.
- For AVR, consult the datasheet for the installed part. Check the programmed boot section, bootloader compatibility, ISP access, and lock-bit erase behavior on a spare device before approving a production profile.

Signed updates cover application package bytes. Firmware images, hardware configuration, and physical debug access remain separate trust boundaries. Repeat the deployment review when the board revision, release key, or recovery path changes.
