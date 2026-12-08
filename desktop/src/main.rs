mod activity;
mod build;
mod debugger;
mod device;
mod studio;
mod theme;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let cwd = std::env::current_dir().unwrap_or_default();
            if cwd.join("sdk/rv32-app.ld").is_file() {
                cwd
            } else {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
            }
        });
    eframe::run_native(
        "NriOS Studio",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 800.0])
                .with_min_inner_size([900.0, 620.0]),
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(move |context| Ok(Box::new(studio::Studio::new(context, root)))),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use nrios_core::gpio::{Config, Mode, Pull};
    use nrios_core::package::Target;

    use crate::build::{self, Language, Spec, Tools};
    use crate::device::{Client, Endpoint, Gpio};

    #[test]
    #[ignore = "requires ESP32-C3 QEMU and all app compilers on PATH"]
    fn native_studio_toolchains_and_device() {
        let target = std::env::var("NRIOS_TEST_ARCH")
            .ok()
            .and_then(|value| value.parse().ok())
            .and_then(Target::from_architecture)
            .unwrap_or(Target::Esp32C3);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let work = root.join("build/studio-test-source");
        fs::create_dir_all(&work).unwrap();
        let tools = Tools {
            rustc: "rustc".into(),
            clang: "clang".into(),
            avr_gcc: "avr-gcc".into(),
            xtensa_gcc: std::env::var("NRIOS_XTENSA_GCC")
                .unwrap_or_else(|_| "xtensa-esp32-elf-gcc".into()),
            xtensa_s3_gcc: std::env::var("NRIOS_XTENSA_S3_GCC")
                .unwrap_or_else(|_| "xtensa-esp32s3-elf-gcc".into()),
        };
        let mut apps = Vec::new();
        for (index, language) in [
            Language::Rust,
            Language::C,
            Language::Cpp,
            Language::Assembly,
        ]
        .into_iter()
        .enumerate()
        {
            let (file, source) = language.template(target);
            let path = work.join(file);
            fs::write(&path, source).unwrap();
            let spec = Spec {
                id: index as u32 + 11,
                version: 1,
                stack: 512,
                name: format!("Studio {index}"),
                target,
            };
            let app = build::build(&root, &path, language, &spec, &tools).unwrap();
            apps.push(app);
        }

        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        let mut snapshot = client.snapshot().unwrap();
        assert_eq!(snapshot.info.target(), Some(target));
        use nrios_core::ecm::{
            DEBUG_DISABLE_FUSE, ESP_FLASH_ENCRYPTION, ESP_SOFT_JTAG_DISABLE, ESP_USB_JTAG_DISABLE,
            SECURE_BOOT_FUSE, Source,
        };
        let report = snapshot.ecm.unwrap();
        let source = if target == Target::Esp32C6 {
            Source::Esp32C6Efuse
        } else {
            Source::Esp32C3Efuse
        };
        assert_eq!(report.source, source);
        assert_eq!(report.boot, None);
        assert_eq!(report.chained, None);
        for flag in [
            SECURE_BOOT_FUSE,
            ESP_FLASH_ENCRYPTION,
            DEBUG_DISABLE_FUSE,
            ESP_USB_JTAG_DISABLE,
            ESP_SOFT_JTAG_DISABLE,
        ] {
            assert_eq!(report.flag(flag), Some(false));
        }
        assert_eq!(snapshot.apps.len(), 0);
        let bus = snapshot.i2c.unwrap();
        let (sda, scl) = if target == Target::Esp32C6 { (6, 7) } else { (4, 5) };
        assert_eq!((bus.sda, bus.scl, bus.write_limit, bus.read_limit), (sda, scl, 16, 16));
        assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
        assert_eq!(snapshot.ssd1306.unwrap().addresses, [0x3c, 0x3d]);
        for error in [client.bme280_sample(0x76).unwrap_err(), client.ssd1306_show(0x3d, "Ready", "NriOS").unwrap_err()] {
            assert!(matches!(error.as_str(), "I²C transaction timed out" | "I²C device did not acknowledge"));
        }
        let spi = snapshot.spi.unwrap();
        let pins = if target == Target::Esp32C6 { (18, 19, 20, 21) } else { (6, 7, 0, 1) };
        assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), pins);
        assert_eq!((spi.clock_hz, spi.max_bytes), (500_000, 32));
        assert_eq!(client.spi_transfer(3, &[0x9f, 0x00]).unwrap(), vec![0; 2]);
        let (pwm_pin, adc_pin) = if target == Target::Esp32C6 { (22, 0) } else { (10, 3) };
        let idle = snapshot.pwm.unwrap();
        assert_eq!((idle.pin, idle.frequency_hz, idle.active), (pwm_pin, 1_000, false));
        let pwm = client.pwm_write(128).unwrap();
        assert_eq!((pwm.pin, pwm.frequency_hz, pwm.duty, pwm.active), (pwm_pin, 1_000, 128, true));
        let adc = snapshot.adc.unwrap();
        assert_eq!((adc.pin, adc.bits, adc.reference), (adc_pin, 12, 2));
        assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
        for (index, (artifact, event)) in apps.iter().zip([202, 101, 303, 404]).enumerate() {
            let app = client.install(&artifact.payload).unwrap();
            assert_eq!(app.id, index as u32 + 11);
            let result = client.run(app.id).unwrap();
            assert_eq!(result.events, [event]);
            client.remove(app.id).unwrap();
        }
        let Gpio::Supported(pins) = &snapshot.gpio else {
            panic!("missing GPIO catalog")
        };
        assert_eq!(pins.len(), 2);
        let pin_number = pins[0].number;
        let config = Config {
            mode: Mode::Output,
            initial_high: true,
            pull: Pull::Floating,
        };
        let configured = client.configure(pin_number, config).unwrap();
        assert_eq!(configured[0].config, config);
        assert!(configured[0].high);
        assert!(!client.write_gpio(pin_number, false).unwrap()[0].high);
        snapshot = client.snapshot().unwrap();
        assert!(snapshot.apps.is_empty());
    }

    #[test]
    #[ignore = "requires a configured AVR or Cortex-M simulator and its compilers"]
    fn native_studio_secondary_target() {
        let architecture = std::env::var("NRIOS_TEST_ARCH").unwrap().parse().unwrap();
        let target = Target::from_architecture(architecture).unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let work = root
            .join("build/studio-test-source")
            .join(format!("target-{architecture}"));
        fs::create_dir_all(&work).unwrap();
        let tools = Tools {
            rustc: "rustc".into(),
            clang: "clang".into(),
            avr_gcc: "avr-gcc".into(),
            xtensa_gcc: std::env::var("NRIOS_XTENSA_GCC")
                .unwrap_or_else(|_| "xtensa-esp32-elf-gcc".into()),
            xtensa_s3_gcc: std::env::var("NRIOS_XTENSA_S3_GCC")
                .unwrap_or_else(|_| "xtensa-esp32s3-elf-gcc".into()),
        };
        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        let snapshot = client.snapshot().unwrap();
        assert_eq!(snapshot.info.target(), Some(target));
        if target.is_xtensa() {
            use nrios_core::ecm::{
                DEBUG_DISABLE_FUSE, ESP_FLASH_ENCRYPTION, ESP_SOFT_JTAG_DISABLE,
                ESP_USB_JTAG_DISABLE, SECURE_BOOT_FUSE, Source,
            };
            let report = snapshot.ecm.unwrap();
            let s3 = target == Target::Esp32S3;
            assert_eq!(report.source, if s3 { Source::Esp32S3Efuse } else { Source::Esp32Efuse });
            for flag in [SECURE_BOOT_FUSE, DEBUG_DISABLE_FUSE, ESP_FLASH_ENCRYPTION] {
                assert_eq!(report.flag(flag), Some(false));
            }
            for flag in [ESP_USB_JTAG_DISABLE, ESP_SOFT_JTAG_DISABLE] {
                assert_eq!(report.flag(flag), s3.then_some(false));
            }
            let bus = snapshot.i2c.unwrap();
            let (sda, scl) = if target == Target::Esp32Xtensa { (21, 22) } else { (8, 9) };
            assert_eq!((bus.sda, bus.scl, bus.write_limit, bus.read_limit), (sda, scl, 16, 16));
            let pwm = snapshot.pwm.unwrap();
            let pin = if s3 { 14 } else { 4 };
            assert_eq!((pwm.pin, pwm.frequency_hz, pwm.duty, pwm.active), (pin, 1000, 0, false));
            assert_eq!(client.pwm_write(128).unwrap_err(), "GPIO is unavailable for this operation");
            let adc = snapshot.adc.unwrap();
            assert_eq!((adc.pin, adc.bits, adc.reference), (if s3 { 6 } else { 34 }, 12, 2));
            assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
            assert_eq!(
                client.i2c_transfer(0x76, &[0xd0], 1).unwrap_err(),
                "GPIO is unavailable for this operation"
            );
            let spi = snapshot.spi.unwrap();
            let pins = if target == Target::Esp32Xtensa { (25, 23, 26, 27) } else { (12, 11, 13, 10) };
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), pins);
            assert_eq!((spi.max_bytes, spi.clock_hz), (32, 500_000));
            assert_eq!(
                client.spi_transfer(3, &[0xa5]).unwrap_err(),
                "GPIO is unavailable for this operation"
            );
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            let display = snapshot.ssd1306.unwrap();
            assert_eq!(display.addresses, [0x3c, 0x3d]);
            assert_eq!((display.width, display.height, display.max_text), (128, 64, 16));
            assert_eq!(client.bme280_sample(0x76).unwrap_err(), "GPIO is unavailable for this operation");
            assert_eq!(
                client.ssd1306_show(0x3d, "Ready", "NriOS").unwrap_err(),
                "GPIO is unavailable for this operation"
            );
        }
        if target == Target::Rp2350Arm {
            let report = snapshot.ecm.unwrap();
            assert_eq!(report.source, nrios_core::ecm::Source::An505);
            assert_eq!(report.flag(nrios_core::ecm::SECURE_BOOT_FUSE), None);
            assert_eq!(report.boot, None);
        }
        if let Some(source) = match target {
            Target::Stm32f100rb => Some(nrios_core::ecm::Source::Stm32F100Fixture),
            Target::Stm32f405 => Some(nrios_core::ecm::Source::Stm32F405Fixture),
            _ => None,
        } {
            let report = snapshot.ecm.unwrap();
            assert_eq!(report, nrios_core::ecm::Report::new(source));
        }
        if target == Target::Stm32f405 && let Some(spi) = snapshot.spi {
            assert!(matches!(snapshot.gpio, Gpio::Unavailable(_)));
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), (5, 7, 6, 4));
            assert_eq!(client.spi_transfer(3, &[0x9f, 0x00]).unwrap(), vec![0; 2]);
            let pwm = client.pwm_write(128).unwrap();
            assert_eq!((pwm.pin, pwm.frequency_hz, pwm.duty, pwm.active), (0x16, 1_000, 128, true));
            let adc = snapshot.adc.unwrap();
            assert_eq!((adc.pin, adc.bits, adc.reference), (0x10, 12, 2));
            assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
        }
        if target == Target::Stm32f100rb && let Some(spi) = snapshot.spi {
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), (0x1d, 0x1f, 0x1e, 0x1c));
            assert_eq!(client.spi_transfer(3, &[0x9f, 0x00]).unwrap(), vec![0; 2]);
            assert!(snapshot.pwm.is_none());
            let adc = snapshot.adc.unwrap();
            assert_eq!((adc.pin, adc.bits, adc.reference), (0x20, 12, 2));
            assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
        }
        if matches!(target, Target::Stm32f100rb | Target::Stm32f405) && let Some(i2c) = snapshot.i2c {
            let (sda, scl) = if target == Target::Stm32f100rb { (0x17, 0x16) } else { (0x19, 0x18) };
            assert_eq!((i2c.sda, i2c.scl, i2c.write_limit, i2c.read_limit), (sda, scl, 16, 16));
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            assert_eq!(snapshot.ssd1306.unwrap().addresses, [0x3c, 0x3d]);
            assert_eq!(client.i2c_transfer(0x76, &[0xd0], 1).unwrap_err(), "I²C transaction timed out");
            assert_eq!(client.bme280_sample(0x76).unwrap_err(), "I²C transaction timed out");
            assert_eq!(client.ssd1306_show(0x3d, "Ready", "NriOS").unwrap_err(), "I²C transaction timed out");
        }
        if target == Target::Rp2040 {
            let bus = snapshot.i2c.unwrap();
            assert_eq!(
                (bus.sda, bus.scl, bus.write_limit, bus.read_limit),
                (4, 5, 16, 16)
            );
            assert_eq!(client.i2c_transfer(0x50, &[0x30], 2).unwrap(), [0x30, 0x31]);
            let spi = snapshot.spi.unwrap();
            assert_eq!(
                (spi.sck, spi.mosi, spi.miso, spi.cs, spi.max_bytes),
                (10, 11, 8, 9, 32)
            );
            assert_eq!(spi.clock_hz, 992_063);
            assert_eq!(client.spi_transfer(2, &[0x10, 0xab]).unwrap(), [0xb7, 0x0c]);
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            let sample = client.bme280_sample(0x76).unwrap();
            assert_eq!(sample.temperature_centi, 2508);
            assert_eq!(sample.pressure_pa, 100653);
            assert!((47498..=47538).contains(&sample.humidity_milli));
            let display = snapshot.ssd1306.unwrap();
            assert_eq!(display.addresses, [0x3c, 0x3d]);
            assert_eq!(
                (display.width, display.height, display.max_text),
                (128, 64, 16)
            );
            client.ssd1306_show(0x3c, "Ready", "NriOS").unwrap();
            let pixels = client.i2c_transfer(0x3e, &[44], 8).unwrap();
            assert!(pixels.iter().any(|&byte| byte != 0));
        }
        let is_avr = matches!(target, Target::Atmega328p | Target::Atmega2560);
        if is_avr {
            use nrios_core::ecm::{AVR_BOOTRST, AVR_DEBUG_ENABLE, AVR_SPIEN, SECURE_BOOT_FUSE, Source};
            let ecm = snapshot.ecm.unwrap();
            let nano = target == Target::Atmega328p;
            assert_eq!(ecm.source, if nano { Source::AvrNanoFixture } else { Source::AvrMegaFixture });
            assert_eq!(ecm.flag(AVR_BOOTRST), Some(nano));
            assert_eq!(ecm.flag(AVR_SPIEN), Some(true));
            assert_eq!(ecm.flag(AVR_DEBUG_ENABLE), Some(!nano));
            assert_eq!(ecm.flag(SECURE_BOOT_FUSE), None);
            if std::env::var_os("NRIOS_TEST_AVR_FLASH_LOCKED").is_some() {
                assert!(snapshot.app_flash_locked());
                let model = if nano { "atmega328p" } else { "atmega2560" };
                let package = fs::read(root.join(format!("build/avr/{model}/app-101.nra"))).unwrap();
                assert_eq!(
                    client.install(&package).unwrap_err(),
                    "AVR BLB01 locks application flash writes"
                );
                return;
            }
            assert!(!snapshot.app_flash_locked());
            assert!(!snapshot.scheduler.as_ref().unwrap().isolated);
            let bus = snapshot.i2c.unwrap();
            let twi_pins = if target == Target::Atmega328p {
                (18, 19)
            } else {
                (20, 21)
            };
            assert_eq!((bus.sda, bus.scl), twi_pins);
            assert_eq!((bus.write_limit, bus.read_limit), (16, 16));
            assert_eq!(client.i2c_transfer(0x54, &[0x30], 2).unwrap(), [0x30, 0x31]);
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            let sample = client.bme280_sample(0x76).unwrap();
            assert_eq!(sample.temperature_centi, 2508);
            assert_eq!(sample.pressure_pa, 100653);
            assert_eq!(sample.humidity_milli, 47515);
            let display = snapshot.ssd1306.unwrap();
            assert_eq!(display.addresses, [0x3c, 0x3d]);
            assert_eq!((display.width, display.height, display.max_text), (128, 64, 16));
            client.ssd1306_show(0x3c, "A", "B").unwrap();
            client.i2c_transfer(0x3e, &[0xfd, 2], 0).unwrap();
            assert_eq!(
                client.i2c_transfer(0x3e, &[60], 8).unwrap(),
                [0x7c, 0x7e, 0x13, 0x13, 0x7e, 0x7c, 0, 0]
            );
            let spi = snapshot.spi.unwrap();
            let pins = if target == Target::Atmega328p {
                (13, 11, 12, 10)
            } else {
                (52, 51, 50, 53)
            };
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), pins);
            assert_eq!((spi.max_bytes, spi.clock_hz), (32, 1_000_000));
            assert_eq!(client.spi_transfer(2, &[0x10, 0xab]).unwrap(), [0xb7, 0x0c]);
            client
                .configure(
                    13,
                    Config {
                        mode: Mode::Input,
                        initial_high: false,
                        pull: Pull::Up,
                    },
                )
                .unwrap();
            if target == Target::Atmega328p {
                assert!(
                    client
                        .spi_transfer(0, &[0x10])
                        .unwrap_err()
                        .contains("already in use")
                );
            } else {
                assert_eq!(client.spi_transfer(0, &[0x10]).unwrap(), [0xb5]);
            }
            client.configure(13, Config::default()).unwrap();
            assert_eq!(client.spi_transfer(0, &[0x10]).unwrap(), [0xb5]);
        }
        let languages: &[(Language, u32)] = if target.is_thumb() || target == Target::Rp2350Riscv {
            &[
                (Language::Rust, 202),
                (Language::C, 101),
                (Language::Cpp, 303),
                (Language::Assembly, 404),
            ]
        } else {
            &[
                (Language::C, 101),
                (Language::Cpp, 303),
                (Language::Assembly, 404),
            ]
        };
        for (index, &(language, event)) in languages.iter().enumerate() {
            let (name, source) = language.template(target);
            let path = work.join(name);
            fs::write(&path, source).unwrap();
            let id = (index + 1) as u32;
            let spec = Spec {
                id,
                version: 1,
                stack: 128,
                name: format!("Studio {id}"),
                target,
            };
            let artifact = build::build(&root, &path, language, &spec, &tools).unwrap();
            assert_eq!(client.install(&artifact.payload).unwrap().id, id);
            assert_eq!(client.run(id).unwrap().events, [event]);
            if index == 0
                && (target.is_thumb() || target.is_xtensa() || is_avr || target == Target::Rp2350Riscv)
            {
                let started = client.start(id).unwrap();
                assert!(
                    started
                        .tasks
                        .iter()
                        .any(|task| task.id == id && task.state == 1)
                );
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                loop {
                    let scheduler = client.scheduler().unwrap().unwrap();
                    let task = scheduler.tasks.iter().find(|task| task.id == id).unwrap();
                    if task.state != 1 {
                        assert_eq!(task.state, 2);
                        assert_eq!(task.last_event, Some(event));
                        let changes = crate::activity::task_changes(Some(&started), &scheduler);
                        assert!(changes.iter().any(|line| line.starts_with(&format!("Task {id} · Exited"))
                            && line.ends_with(&format!("last event {event}"))));
                        break;
                    }
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            client.remove(id).unwrap();
        }
        {
            let language = Language::Assembly;
            let (name, source) = language.template(target);
            let path = work.join(name);
            let (source, instruction, diagnosis) = if target.is_xtensa() {
                (source.replace("jx a8", "ill"), "ill", "raised an Xtensa exception")
            } else if is_avr {
                (
                    source.replace("ijmp", ".Lspin:\n    rjmp .Lspin"),
                    "rjmp .Lspin",
                    "exceeded its execution budget",
                )
            } else if target.is_thumb() {
                (source.replace("bx r2", "udf #0x42"), "udf #0x42", "raised HardFault")
            } else {
                (source.replace("jr t0", "unimp"), "unimp", "raised a RISC-V trap")
            };
            fs::write(&path, &source).unwrap();
            let mut spec = Spec {
                id: 21,
                version: 1,
                stack: 128,
                name: "Test fault".into(),
                target,
            };
            let artifact = build::build(&root, &path, language, &spec, &tools).unwrap();
            client.install(&artifact.payload).unwrap();
            if is_avr {
                let active = client.start(spec.id).unwrap();
                assert!(
                    active
                        .tasks
                        .iter()
                        .any(|task| task.id == spec.id && task.state == 1)
                );
                let stopped = client.stop(spec.id).unwrap();
                assert!(
                    stopped
                        .tasks
                        .iter()
                        .any(|task| task.id == spec.id && task.state == 4)
                );
            }
            let (error, location) = match client.run_with_location(spec.id, artifact.symbols.is_some()) {
                Err(error) => error,
                Ok(_) => panic!("The test application did not fault"),
            };
            assert!(error.starts_with(&format!("Application 21 {diagnosis} at PC 0x")));
            if std::env::var_os("NRIOS_REQUIRE_SOURCE_LOCATION").is_some() {
                let location = location.expect("Firmware must report the app-relative location");
                assert_eq!(location.app_id, spec.id);
                assert!(location.offset > 0);
                let resolved = artifact.fault_source(location, "llvm-addr2line").unwrap().unwrap();
                let line = source.lines().position(|line| line.trim() == instruction).unwrap() + 1;
                let filename = path.file_name().unwrap().to_str().unwrap();
                assert!(resolved.contains(&format!("{filename}:{line}")), "{resolved}");
                let wrong_version = nrios_core::protocol::FaultLocation { version: 2, ..location };
                assert_eq!(artifact.fault_source(wrong_version, "llvm-addr2line").unwrap(), None);
                let wrong_code = nrios_core::protocol::FaultLocation {
                    code_crc: location.code_crc ^ 1,
                    ..location
                };
                assert_eq!(artifact.fault_source(wrong_code, "llvm-addr2line").unwrap(), None);
            }
            if is_avr {
                fs::write(&path, source.replace(".Lspin:", "    cli\n.Lspin:")).unwrap();
                spec.version = 2;
                let artifact = build::build(&root, &path, language, &spec, &tools).unwrap();
                client.install(&artifact.payload).unwrap();
                assert_eq!(
                    client.run(spec.id).unwrap_err(),
                    "Application 21 caused a watchdog reset"
                );
                let recovered = client.snapshot().unwrap();
                assert_eq!(recovered.watchdog_app, Some(spec.id));
                assert!(recovered.scheduler.unwrap().tasks.is_empty());
            }
            client.remove(spec.id).unwrap();
        }
    }

}
