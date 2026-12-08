use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nrios_core::package::{Package, Target};
use object::{Object, ObjectSection};
use sha2::{Digest, Sha256};

use crate::build::{self, Artifact, Spec, Tools};

const MAX_ELF: u64 = 16 * 1024 * 1024;
const MAX_OUTPUT: u64 = 128 * 1024;
const DEADLINE: Duration = Duration::from_secs(8);
static NEXT_SNAPSHOT: AtomicU64 = AtomicU64::new(0);

pub struct Listing {
    pub elf: PathBuf,
    pub caption: String,
    pub instructions: String,
}

pub fn matches_editor(artifact: &Artifact, spec: &Spec) -> bool {
    if spec.target != artifact.target {
        return false;
    }
    let Ok(package) = Package::parse_for(&artifact.payload, artifact.target) else {
        return false;
    };
    let m = package.metadata;
    let length = m.name.iter().position(|&b| b == 0).unwrap_or(m.name.len());
    m.id == spec.id
        && m.version == spec.version
        && m.stack == spec.stack
        && m.name[..length] == *spec.name.as_bytes()
}

pub fn inspect(artifact: &Artifact, tools: &Tools, llvm_objdump: &str) -> Result<Listing, String> {
    let (elf, section) = verified_elf(artifact)?;
    let package = Package::parse_for(&artifact.payload, artifact.target)
        .map_err(|e| format!("The built application package is invalid: {e:?}"))?;
    let snapshot = SnapshotElf::create(&elf)?;
    let objdump = tool_name(artifact.target, tools, llvm_objdump)?;
    let mut command = Command::new(&objdump);
    command
        .env("LC_ALL", "C")
        .args(["-d", "-l", "-C", "-j", &section])
        .arg(&snapshot.path);
    let output =
        bounded_output(command).map_err(|e| format!("{}: {e}", Path::new(&objdump).display()))?;
    let instructions = output
        .split_once("Disassembly of section ")
        .map(|(_, rest)| format!("Disassembly of section {rest}"))
        .filter(|text| text.lines().any(is_instruction))
        .ok_or("The disassembler did not decode any application instructions")?;
    let m = package.metadata;
    let name = String::from_utf8_lossy(&m.name);
    let caption = format!(
        "{} · ID {} · v{} · {} · {} code bytes · entry +{:#x}",
        name.trim_end_matches('\0'),
        m.id,
        m.version,
        artifact.target.label(),
        package.code.len(),
        m.entry
    );
    Ok(Listing {
        elf: artifact.native_elf.clone(),
        caption,
        instructions,
    })
}

fn is_instruction(line: &str) -> bool {
    let Some((address, instruction)) = line.trim_start().split_once(':') else {
        return false;
    };
    !address.is_empty()
        && address.bytes().all(|b| b.is_ascii_hexdigit())
        && !instruction.trim().is_empty()
        && !instruction.contains("<unknown>")
}

pub(crate) fn verified_elf(artifact: &Artifact) -> Result<(Vec<u8>, String), String> {
    let package = Package::parse_for(&artifact.payload, artifact.target)
        .map_err(|e| format!("The built application package is invalid: {e:?}"))?;
    let file = fs::File::open(&artifact.native_elf)
        .map_err(|e| format!("Cannot read the linked ELF; rebuild the app ({e})"))?;
    let mut elf = Vec::new();
    file.take(MAX_ELF + 1)
        .read_to_end(&mut elf)
        .map_err(|e| e.to_string())?;
    if elf.len() as u64 > MAX_ELF {
        return Err("The linked ELF exceeds the 16 MiB inspection limit".into());
    }
    let digest: [u8; 32] = Sha256::digest(&elf).into();
    if digest != artifact.elf_digest {
        return Err("The linked ELF changed since the successful build; rebuild the app".into());
    }
    let (code, entry) = build::image(&elf, artifact.target)?;
    if code != package.code || entry != package.metadata.entry {
        return Err("The linked ELF does not match the application package".into());
    }
    let object = object::File::parse(elf.as_slice()).map_err(|e| e.to_string())?;
    let mut sections = object.sections().filter(|section| {
        matches!(section.flags(), object::SectionFlags::Elf { sh_flags: 6 })
            && section.address() == 0
            && section.data().is_ok_and(|bytes| bytes == package.code)
    });
    let section = sections
        .next()
        .ok_or("The linked ELF has no packaged executable section")?
        .name()
        .map_err(|e| e.to_string())?
        .to_owned();
    if sections.next().is_some() || section != ".text" {
        return Err("Expected exactly the .text application section".into());
    }
    Ok((elf, section))
}

fn tool_name(target: Target, tools: &Tools, llvm_objdump: &str) -> Result<OsString, String> {
    let compiler = match target {
        Target::Atmega328p | Target::Atmega2560 => &tools.avr_gcc,
        Target::Esp32Xtensa => &tools.xtensa_gcc,
        Target::Esp32S3 => &tools.xtensa_s3_gcc,
        _ => return Ok(OsString::from(llvm_objdump)),
    };
    let path = Path::new(compiler);
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let Some(prefix) = name.strip_suffix("gcc") else {
        return Err(format!(
            "Use the target GCC executable for {} so Studio can find its objdump",
            target.label()
        ));
    };
    let mut tool = path.with_file_name(format!("{prefix}objdump"));
    if let Some(extension) = path.extension() {
        tool.set_extension(extension);
    }
    Ok(tool.into_os_string())
}

pub(crate) struct SnapshotElf {
    pub(crate) path: PathBuf,
    directory: PathBuf,
}

impl SnapshotElf {
    pub(crate) fn create(bytes: &[u8]) -> Result<Self, String> {
        let root = std::env::temp_dir();
        for _ in 0..32 {
            let n = NEXT_SNAPSHOT.fetch_add(1, Ordering::Relaxed);
            let directory = root.join(format!("nrios-inspect-{}-{n}", std::process::id()));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("Cannot make an inspection snapshot: {error}")),
            }
            let snapshot = Self {
                path: directory.join("app.elf"),
                directory,
            };
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&snapshot.path)
                .map_err(|e| e.to_string())?;
            file.write_all(bytes).map_err(|e| e.to_string())?;
            return Ok(snapshot);
        }
        Err("Could not allocate an ELF inspection snapshot".into())
    }
}

impl Drop for SnapshotElf {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn bounded_output(mut command: Command) -> Result<String, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not launch disassembler ({e})"))?;
    let stdout = child.stdout.take().expect("piped disassembly output");
    let reader = match thread::Builder::new()
        .name("nrios-objdump-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .take(MAX_OUTPUT + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        }) {
        Ok(reader) => reader,
        Err(error) => {
            stop(&mut child);
            return Err(format!("could not read disassembler output ({error})"));
        }
    };
    let deadline = Instant::now() + DEADLINE;
    while !reader.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if !reader.is_finished() {
        stop(&mut child);
        return Err("the disassembler timed out".into());
    }
    let bytes = match reader.join() {
        Ok(Ok(bytes)) => bytes,
        failure => {
            stop(&mut child);
            return Err(match failure {
                Ok(Err(error)) => error.to_string(),
                _ => "the disassembler output reader failed".into(),
            });
        }
    };
    if bytes.len() as u64 > MAX_OUTPUT {
        stop(&mut child);
        return Err("the disassembly exceeds the 128 KiB inspection limit".into());
    }
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(String::from_utf8_lossy(&bytes).into_owned())
            } else {
                Err(format!(
                    "disassembly failed ({status}); check the tool supports this architecture"
                ))
            };
        }
        if Instant::now() >= deadline {
            stop(&mut child);
            return Err("the disassembler timed out".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn stop(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use build::Language;

    #[test]
    fn disassembler_uses_the_matching_toolchain() {
        let tools = Tools {
            rustc: "rustc".into(),
            clang: "clang".into(),
            avr_gcc: "/toolchains/AVR GCC/bin/avr-gcc".into(),
            xtensa_gcc: "xtensa-esp32-elf-gcc".into(),
            xtensa_s3_gcc: "tools/xtensa-esp32s3-elf-gcc.exe".into(),
        };
        assert_eq!(
            tool_name(Target::Rp2040, &tools, "LLVM Tool").unwrap(),
            "LLVM Tool"
        );
        assert_eq!(
            tool_name(Target::Atmega328p, &tools, "llvm-objdump").unwrap(),
            "/toolchains/AVR GCC/bin/avr-objdump"
        );
        assert_eq!(
            tool_name(Target::Esp32S3, &tools, "llvm-objdump").unwrap(),
            "tools/xtensa-esp32s3-elf-objdump.exe"
        );
    }

    #[cfg(unix)]
    #[test]
    fn disassembler_output_has_a_hard_limit() {
        let mut command = Command::new("head");
        command.args(["-c", "131073", "/dev/zero"]);
        assert!(bounded_output(command).err().unwrap().contains("128 KiB"));
    }

    #[test]
    #[ignore = "requires LLVM (Clang/LLD and objdump), AVR-GCC and Xtensa-S3 GCC"]
    fn native_studio_disassembly_across_architectures() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let tools = crate::environment_tools();
        let scratch = SnapshotElf::create(b"").unwrap();
        let source = scratch.directory.join("fixture.S");
        let (name, version) = ("Assembly sample", 3);
        for (index, (target, opcode)) in [
            (Target::Esp32C3, "jr"),
            (Target::Rp2040, "bx"),
            (Target::Atmega328p, "ijmp"),
            (Target::Esp32S3, "jx"),
        ]
        .into_iter()
        .enumerate()
        {
            let (_, code) = Language::Assembly.template(target);
            fs::write(&source, code).unwrap();
            let spec = Spec {
                id: 501 + index as u32,
                version,
                name: name.into(),
                stack: 128,
                target,
            };
            let artifact = build::build(&root, &source, Language::Assembly, &spec, &tools).unwrap();
            let listing = inspect(&artifact, &tools, "llvm-objdump").unwrap();
            assert!(
                listing.instructions.contains("nrios_app_main"),
                "{}",
                listing.instructions
            );
            assert!(
                listing.instructions.contains(opcode),
                "{}",
                listing.instructions
            );
            assert!(listing.caption.contains("v3") && listing.caption.contains("entry +"));
            assert!(matches_editor(&artifact, &spec));
            let stale = Spec {
                version: version + 1,
                ..spec.clone()
            };
            assert!(!matches_editor(&artifact, &stale));
            crate::studio::Studio::assert_native_listing_render(
                &root,
                spec,
                artifact.clone(),
                listing,
            );

            if target == Target::Esp32C3 {
                let c = scratch.directory.join("fixture.c");
                let (_, body) = Language::C.template(target);
                fs::write(&c, body).unwrap();
                let c_artifact = build::build(&root, &c, Language::C, &stale, &tools).unwrap();
                let c_listing = inspect(&c_artifact, &tools, "llvm-objdump").unwrap();
                assert!(
                    c_listing.instructions.contains("fixture.c:"),
                    "{}",
                    c_listing.instructions
                );
            }
            let mut swapped = artifact.clone();
            let scratch = SnapshotElf::create(b"not an executable").unwrap();
            swapped.native_elf = scratch.path.clone();
            assert!(
                inspect(&swapped, &tools, "missing-disassembler")
                    .err()
                    .unwrap()
                    .contains("changed")
            );
            let mut mismatched = artifact;
            // Another valid version's package with different machine code
            // cannot be inspected using the original code and symbols.
            let changed_code = code.replace(opcode, if target.is_thumb() { "blx" } else { opcode });
            if changed_code != code {
                fs::write(&source, changed_code).unwrap();
                let new = build::build(&root, &source, Language::Assembly, &stale, &tools).unwrap();
                mismatched.payload = new.payload;
                assert!(
                    inspect(&mismatched, &tools, "missing-disassembler")
                        .err()
                        .unwrap()
                        .contains("does not match")
                );
            }
        }
    }
}
