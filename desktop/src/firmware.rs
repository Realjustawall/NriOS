use std::path::{Path, PathBuf};
use std::process::Command;

use nrios_core::package::Target;

use crate::build::Tools;

#[derive(Clone, Copy)]
struct Recipe {
    script: &'static str,
    args: &'static [&'static str],
    output: &'static str,
    emulator_only: bool,
}

impl Recipe {
    fn for_target(target: Target) -> Self {
        let (script, args, output): (&str, &[&str], &str) = match target {
            Target::Esp32C3 => ("tools/build-firmware.sh", &[], "build/nrios-esp32c3.bin"),
            Target::Esp32C6 => ("tools/build-c6.sh", &[], "build/nrios-esp32c6.bin"),
            Target::Esp32Xtensa => (
                "ports/esp32xtensa/build.sh",
                &["esp32"],
                "build/esp32xtensa/nrios-qemu.elf",
            ),
            Target::Esp32S3 => (
                "ports/esp32xtensa/build.sh",
                &["esp32s3"],
                "build/esp32s3xtensa/nrios-qemu.elf",
            ),
            Target::Atmega328p => (
                "ports/avr/build.sh",
                &["atmega328p"],
                "build/avr/atmega328p/nrios.hex",
            ),
            Target::Atmega2560 => (
                "ports/avr/build.sh",
                &["atmega2560"],
                "build/avr/atmega2560/nrios.hex",
            ),
            Target::Stm32f100rb => (
                "ports/stm32f100/build.sh",
                &[],
                "build/stm32f100/nrios-board.elf",
            ),
            Target::Stm32f205Qemu => (
                "ports/stm32f205/build.sh", &[], "build/stm32f205/nrios-qemu.elf",
            ),
            Target::Stm32f405 => (
                "ports/stm32f405/build.sh",
                &[],
                "build/stm32f405/nrios-board.bin",
            ),
            Target::Rp2040 => ("ports/rp2040/build.sh", &[], "build/rp2040/nrios-pico.uf2"),
            Target::Rp2350Arm => ("ports/rp2350/build.sh", &[], "build/rp2350/nrios-pico2.uf2"),
            Target::Rp2350Riscv => (
                "ports/rp2350/build.sh",
                &["--riscv"],
                "build/rp2350/nrios-hazard3.uf2",
            ),
        };
        Self {
            script,
            args,
            output,
            emulator_only: target.is_xtensa() || target == Target::Stm32f205Qemu,
        }
    }
}

pub struct Firmware {
    pub path: PathBuf,
    pub message: String,
    pub diagnostics: String,
}

pub fn default_merged_image(root: &Path, target: Target) -> PathBuf {
    root.join(Recipe::for_target(target).output)
}

pub fn build(root: &Path, target: Target, tools: &Tools) -> Result<Firmware, String> {
    let recipe = Recipe::for_target(target);
    if !root.join(recipe.script).is_file() {
        return Err(format!(
            "Firmware build script missing: {}",
            root.join(recipe.script).display()
        ));
    }
    let shell = std::env::var_os("NRIOS_SHELL").unwrap_or_else(|| "sh".into());
    let output = Command::new(&shell)
        .current_dir(root)
        .arg(recipe.script)
        .args(recipe.args)
        .env("AVR_GCC", &tools.avr_gcc)
        .env("NRIOS_XTENSA_GCC", &tools.xtensa_gcc)
        .env("NRIOS_XTENSA_S3_GCC", &tools.xtensa_s3_gcc)
        // The studio's Xtensa presets are for direct QEMU boot, not flash ELFs.
        .env_remove("NRIOS_XTENSA_FLASH_OUTPUT_DIR")
        .env_remove("NRIOS_S3_FLASH_ELF")
        .output()
        .map_err(|error| {
            format!(
                "Could not start {:?}: {error}. Set NRIOS_SHELL to a POSIX shell if needed.",
                shell
            )
        })?;
    let diagnostics = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(format!(
            "Firmware build failed for {} ({})\n{}",
            target.label(),
            output.status,
            diagnostics
        ));
    }
    let path = root.join(recipe.output);
    if !path
        .metadata()
        .is_ok_and(|info| info.is_file() && info.len() > 0)
    {
        return Err(format!("Build did not produce {}", path.display()));
    }
    let profile = if recipe.emulator_only {
        "QEMU-only firmware"
    } else {
        "Development firmware"
    };
    Ok(Firmware {
        message: format!(
            "{profile} built for {} · {}",
            target.label(),
            path.display()
        ),
        path,
        diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn supported_processors_map_to_distinct_documented_artifacts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut outputs = BTreeSet::new();
        for architecture in (1..=11).chain([nrios_core::package::ARCH_STM32F205_QEMU]) {
            let target = Target::from_architecture(architecture).unwrap();
            let recipe = Recipe::for_target(target);
            assert!(root.join(recipe.script).is_file(), "{}", recipe.script);
            assert!(outputs.insert(recipe.output), "{}", recipe.output);
            assert_eq!(recipe.emulator_only, recipe.output.ends_with("-qemu.elf"));
        }
        assert_eq!(Recipe::for_target(Target::Rp2350Riscv).args, ["--riscv"]);
    }
}

/// Identifies an ESP chip that the operator has already put in its ROM bootloader.
/// This only sends synchronization and information requests; it does not flash,
/// load the RAM stub, or intentionally reset the chip.
pub fn probe_esp_bootloader(port: &str) -> Result<Target, String> {
    let program = std::env::var_os("ESPFLASH").unwrap_or_else(|| "espflash".into());
    let output = Command::new(&program)
        .args([
            "board-info",
            "--before",
            "no-reset",
            "--after",
            "no-reset",
            "--no-stub",
            "--non-interactive",
            "--skip-update-check",
        ])
        .arg(format!("--port={port}"))
        .output()
        .map_err(|error| {
            format!(
                "Could not start {:?}: {error}. Install espflash 4.7 or set ESPFLASH.",
                program
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "Could not read the ESP ROM bootloader on {port}. Put the board in download mode and try again.\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    parse_esp_board_info(&String::from_utf8_lossy(&output.stdout))
}

fn parse_esp_board_info(output: &str) -> Result<Target, String> {
    let mut chips = output.lines().filter_map(|line| {
        line.trim()
            .strip_prefix("Chip type:")?
            .split_whitespace()
            .next()
    });
    let chip = chips.next().ok_or("espflash did not report a chip type")?;
    if chips.next().is_some() {
        return Err("espflash reported more than one chip type".into());
    }
    let target = match chip.to_ascii_lowercase().as_str() {
        "esp32" => Target::Esp32Xtensa,
        "esp32s3" | "esp32-s3" => Target::Esp32S3,
        "esp32c3" | "esp32-c3" => Target::Esp32C3,
        "esp32c6" | "esp32-c6" => Target::Esp32C6,
        _ => return Err(format!("{chip} is not supported by this NriOS build")),
    };
    Ok(target)
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    #[test]
    fn esp_probe_does_not_guess_at_missing_or_unsupported_targets() {
        for (chip, target) in [
            ("esp32c3", Target::Esp32C3),
            ("esp32c6", Target::Esp32C6),
            ("esp32", Target::Esp32Xtensa),
            ("esp32s3", Target::Esp32S3),
        ] {
            let output =
                format!("Chip type:         {chip} (revision v0.4)\r\nFlash size:        4MB");
            assert_eq!(parse_esp_board_info(&output).unwrap(), target);
        }
        assert!(parse_esp_board_info("Flash size: 4MB").is_err());
        assert!(parse_esp_board_info("Chip type: esp32s2").is_err());
        assert!(parse_esp_board_info("Chip type: esp32c3\nChip type: esp32").is_err());
    }
}
