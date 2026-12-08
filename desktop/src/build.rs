use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use nrios_core::crc32;
use nrios_core::package::{ABI, Package, Target};
use nrios_core::protocol::FaultLocation;
use object::{Object, ObjectSection, ObjectSegment, SectionKind, SegmentFlags};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Rust,
    C,
    Cpp,
    Assembly,
}

impl Language {
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Rust),
            "c" => Some(Self::C),
            "cpp" | "cc" | "cxx" => Some(Self::Cpp),
            "s" | "asm" => Some(Self::Assembly),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Assembly => "Assembly",
        }
    }

    pub fn template(self, target: Target) -> (&'static str, &'static str) {
        if matches!(target, Target::Atmega328p | Target::Atmega2560) && self == Self::Assembly {
            return (
                "app.S",
                ".section .text.nrios_app_main,\"ax\",@progbits\n.global nrios_app_main\nnrios_app_main:\n    movw r30, r24\n    movw r24, r22\n    ldi r22, 0\n    ldi r23, 0\n    ldi r20, 148\n    ldi r21, 1\n    ijmp\n",
            );
        }
        if target.is_xtensa() && self == Self::Assembly {
            return (
                "app.S",
                ".section .text.nrios_app_main,\"ax\",@progbits\n.balign 4\n.global nrios_app_main\nnrios_app_main:\n    mov a8, a2\n    mov a2, a3\n    movi a3, 404\n    jx a8\n",
            );
        }
        if target.is_thumb() && self == Self::Assembly {
            return (
                "app.S",
                ".syntax unified\n.thumb\n.section .text.nrios_app_main,\"ax\",%progbits\n.thumb_func\n.global nrios_app_main\nnrios_app_main:\n    mov r2, r0\n    mov r0, r1\n    movs r1, #101\n    lsls r1, r1, #2\n    bx r2\n",
            );
        }
        match self {
            Self::Rust => ("app.rs", include_str!("../../examples/signal.rs")),
            Self::C => ("app.c", include_str!("../../examples/counter.c")),
            Self::Cpp => (
                "app.cpp",
                "#include \"nrios_app.h\"\n\nextern \"C\" int32_t nrios_app_main(nrios_emit_fn emit, void *context) {\n    return emit(context, 303);\n}\n",
            ),
            Self::Assembly => (
                "app.S",
                ".section .text.nrios_app_main,\"ax\",@progbits\n.balign 2\n.global nrios_app_main\nnrios_app_main:\n    mv t0, a0\n    mv a0, a1\n    li a1, 404\n    jr t0\n",
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub id: u32,
    pub version: u32,
    pub stack: u16,
    pub name: String,
    pub target: Target,
}

#[derive(Clone, Debug)]
pub struct Artifact {
    pub path: PathBuf,
    pub payload: Vec<u8>,
    pub diagnostics: String,
    pub code_bytes: usize,
    pub target: Target,
    pub symbols: Option<PathBuf>,
}

impl Artifact {
    pub fn fault_source(&self, fault: FaultLocation, addr2line: &str) -> Result<Option<String>, String> {
        let Some(symbols) = &self.symbols else {
            return Ok(None);
        };
        let package = Package::parse_for(&self.payload, self.target)
            .map_err(|error| format!("Could not read the built application: {error:?}"))?;
        if package.metadata.id != fault.app_id
            || package.metadata.version != fault.version
            || crc32(package.code) != fault.code_crc
            || usize::from(fault.offset) >= package.code.len()
        {
            return Ok(None);
        }
        let elf = fs::read(symbols).map_err(|error| error.to_string())?;
        if image(&elf, self.target)?.0 != package.code {
            return Err("The debug ELF code differs from the built application".into());
        }
        let output = Command::new(addr2line)
            .args(["-f", "-C", "-e"])
            .arg(symbols)
            .arg(format!("{:#x}", fault.offset))
            .output()
            .map_err(|error| format!("Could not launch addr2line: {error}"))?;
        if !output.status.success() {
            return Err(format!("addr2line failed: {}", output_text(&output)));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut lines = stdout.lines();
        let function = lines.next().unwrap_or("??");
        let Some(location) = lines.next().filter(|line| !line.starts_with("??")) else {
            return Ok(None);
        };
        Ok(Some(if function == "??" {
            location.to_owned()
        } else {
            format!("{location} · {function}")
        }))
    }
}

#[derive(Clone, Debug)]
pub struct Tools {
    pub rustc: String,
    pub clang: String,
    pub avr_gcc: String,
    pub xtensa_gcc: String,
    pub xtensa_s3_gcc: String,
}

pub fn build(
    root: &Path,
    path: &Path,
    language: Language,
    spec: &Spec,
    tools: &Tools,
) -> Result<Artifact, String> {
    validate(spec)?;
    let parent = root.join("build/studio/packages");
    fs::create_dir_all(&parent).map_err(|error| error.to_string())?;
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let scratch = parent.join(format!(".build-{}-{suffix}", std::process::id()));
    fs::create_dir(&scratch).map_err(|error| error.to_string())?;
    let result = compile(root, path, language, spec, tools, &scratch, &parent);
    let _ = fs::remove_dir_all(scratch);
    result
}

fn compile(
    root: &Path,
    path: &Path,
    language: Language,
    spec: &Spec,
    tools: &Tools,
    scratch: &Path,
    parent: &Path,
) -> Result<Artifact, String> {
    let elf_path = scratch.join("app.elf");
    let avr = matches!(spec.target, Target::Atmega328p | Target::Atmega2560);
    let arm = spec.target.is_thumb();
    let keep_symbols = !avr;
    let linker = root.join(match spec.target {
        Target::Rp2040 | Target::Stm32f405 | Target::Rp2350Arm => "ports/rp2040/app.ld",
        Target::Stm32f100rb => "ports/stm32f100/app.ld",
        Target::Esp32Xtensa | Target::Esp32S3 => "ports/esp32xtensa/app.ld",
        _ => "sdk/rv32-app.ld",
    });
    let mut compiler;
    if avr {
        if language == Language::Rust {
            return Err("The Nano profile currently uses AVR-GCC for C, C++, and Assembly".into());
        }
        compiler = Command::new(&tools.avr_gcc);
        compiler
            .args([
                if spec.target == Target::Atmega328p {
                    "-mmcu=atmega328p"
                } else {
                    "-mmcu=atmega2560"
                },
                "-Os",
                "-mrelax",
                "-ffreestanding",
                "-fno-jump-tables",
                "-ffunction-sections",
                "-fdata-sections",
                "-nostdlib",
                "-Wl,--gc-sections",
            ])
            .arg("-T")
            .arg(root.join("ports/avr/app.ld"))
            .arg("-I")
            .arg(root.join("sdk"));
        match language {
            Language::Cpp => {
                compiler.args(["-xc++", "-fno-exceptions", "-fno-rtti"]);
            }
            Language::Assembly => {
                compiler.arg("-xassembler-with-cpp");
            }
            _ => {}
        }
    } else if spec.target.is_xtensa() {
        if language == Language::Rust {
            return Err(
                "The Xtensa call0 profile uses Espressif GCC for C, C++, and Assembly".into(),
            );
        }
        compiler = Command::new(if spec.target == Target::Esp32S3 {
            &tools.xtensa_s3_gcc
        } else {
            &tools.xtensa_gcc
        });
        compiler
            .args([
                "-mabi=call0",
                "-mno-longcalls",
                "-fno-use-linker-plugin",
                "-fno-builtin",
                "-Os",
                "-ffreestanding",
                "-fPIC",
                "-fno-jump-tables",
                "-falign-functions=4",
                "-ffunction-sections",
                "-fdata-sections",
                "-nostdlib",
                "-Wl,--gc-sections",
            ])
            .arg("-T")
            .arg(&linker)
            .arg("-I")
            .arg(root.join("sdk"));
        match language {
            Language::Cpp => {
                compiler.args(["-xc++", "-fno-exceptions", "-fno-rtti"]);
            }
            Language::Assembly => {
                compiler.arg("-xassembler-with-cpp");
            }
            _ => {}
        }
    } else {
        match language {
            Language::Rust => {
                compiler = Command::new(&tools.rustc);
                compiler
                    .args([
                        "--edition=2024",
                        match spec.target {
                            Target::Rp2040 => "--target=thumbv6m-none-eabi",
                            Target::Rp2350Arm => "--target=thumbv8m.main-none-eabi",
                            Target::Rp2350Riscv => "--target=riscv32imac-unknown-none-elf",
                            Target::Stm32f100rb => "--target=thumbv7m-none-eabi",
                            Target::Stm32f405 => "--target=thumbv7em-none-eabi",
                            _ => "--target=riscv32imc-unknown-none-elf",
                        },
                        "--crate-name=nrios_app",
                        "-Copt-level=s",
                        "-Cpanic=abort",
                        "-Crelocation-model=pic",
                        "-Clink-arg=--no-relax",
                    ])
                    .arg(format!("-Clink-arg=-T{}", linker.display()));
            }
            language => {
                compiler = Command::new(&tools.clang);
                if arm {
                    compiler.args([
                        "--target=arm-none-eabi",
                        match spec.target {
                            Target::Rp2040 => "-mcpu=cortex-m0plus",
                            Target::Rp2350Arm => "-mcpu=cortex-m33",
                            Target::Stm32f405 => "-mcpu=cortex-m4",
                            _ => "-mcpu=cortex-m3",
                        },
                        "-mthumb",
                        "-mfloat-abi=soft",
                    ]);
                } else {
                    compiler.args([
                        "--target=riscv32-unknown-none-elf",
                        if spec.target == Target::Rp2350Riscv { "-march=rv32imac" } else { "-march=rv32imc" },
                        "-mabi=ilp32",
                        "-mno-relax",
                    ]);
                }
                compiler
                    .args([
                        "-Os",
                        "-ffreestanding",
                        "-ffunction-sections",
                        "-fdata-sections",
                        "-fPIC",
                        "-fno-unwind-tables",
                        "-fno-asynchronous-unwind-tables",
                        "-nostdlib",
                        "-fuse-ld=lld",
                        "-Wl,--no-relax,--gc-sections",
                    ])
                    .arg("-Xlinker")
                    .arg("-T")
                    .arg("-Xlinker")
                    .arg(&linker)
                    .arg("-I")
                    .arg(root.join("sdk"));
                match language {
                    Language::Cpp => {
                        compiler.args(["-xc++", "-nostdinc++", "-fno-exceptions", "-fno-rtti"]);
                    }
                    Language::Assembly => {
                        compiler.arg("-xassembler-with-cpp");
                    }
                    _ => {}
                }
            }
        }
    }
    if keep_symbols {
        compiler.arg(if language == Language::Rust { "-Cdebuginfo=1" } else { "-g" });
    }
    let output = compiler
        .arg(path)
        .arg("-o")
        .arg(&elf_path)
        .output()
        .map_err(|error| {
            format!(
                "Could not launch the {} compiler: {error}",
                language.label()
            )
        })?;
    let diagnostics = output_text(&output);
    if !output.status.success() {
        return Err(format!(
            "{} compiler exited with {}\n{diagnostics}",
            language.label(),
            output.status
        ));
    }
    let bytes = fs::read(&elf_path).map_err(|error| error.to_string())?;
    let (code, entry) = image(&bytes, spec.target)?;
    let payload = package(code, entry, spec)?;
    let path = parent.join(format!(
        "app-{}-v{}-{}.nra",
        spec.id,
        spec.version,
        crc32(&payload)
    ));
    fs::write(scratch.join("package.nra"), &payload).map_err(|error| error.to_string())?;
    let symbols = if keep_symbols {
        let build_id = scratch.file_name().unwrap().to_string_lossy();
        let symbols = parent.join(format!(
            "app-{}-v{}{}.elf",
            spec.id,
            spec.version,
            build_id.trim_start_matches(".build")
        ));
        fs::rename(&elf_path, &symbols).map_err(|error| error.to_string())?;
        Some(symbols)
    } else {
        None
    };
    fs::rename(scratch.join("package.nra"), &path).map_err(|error| error.to_string())?;
    Ok(Artifact {
        path,
        payload,
        diagnostics,
        code_bytes: code.len(),
        target: spec.target,
        symbols,
    })
}

fn image(bytes: &[u8], target: Target) -> Result<(&[u8], u16), String> {
    let parsed = object::File::parse(bytes).map_err(|error| error.to_string())?;
    let expected_architecture = match target {
        Target::Esp32C3 | Target::Esp32C6 | Target::Rp2350Riscv => object::Architecture::Riscv32,
        Target::Esp32Xtensa | Target::Esp32S3 => object::Architecture::Xtensa,
        Target::Atmega328p | Target::Atmega2560 => object::Architecture::Avr,
        Target::Stm32f100rb | Target::Rp2040 | Target::Stm32f405 | Target::Rp2350Arm => {
            object::Architecture::Arm
        }
    };
    if parsed.format() != object::BinaryFormat::Elf
        || parsed.architecture() != expected_architecture
        || !parsed.is_little_endian()
        || parsed.kind() != object::ObjectKind::Executable
    {
        return Err(format!(
            "Expected a native ELF executable for {}",
            target.label()
        ));
    }
    let object::FileFlags::Elf { e_flags, .. } = parsed.flags() else {
        unreachable!()
    };
    let valid_flags = match target {
        Target::Esp32C3 | Target::Esp32C6 | Target::Rp2350Riscv => e_flags & !1 == 0,
        Target::Esp32Xtensa | Target::Esp32S3 => e_flags & !0x300 == 0,
        Target::Atmega328p => e_flags & 0x7f == 5,
        Target::Atmega2560 => e_flags & 0x7f == 6,
        Target::Stm32f100rb | Target::Rp2040 | Target::Stm32f405 | Target::Rp2350Arm => {
            e_flags & 0xff00_0400 == 0x0500_0000
        }
    };
    if !valid_flags
        || !parsed
            .imports()
            .map_err(|error| error.to_string())?
            .is_empty()
    {
        return Err("ELF ABI flags or imports are incompatible".into());
    }
    let mut segments = parsed.segments();
    let segment = segments.next().ok_or("ELF has no loadable segment")?;
    let data = segment.data().map_err(|error| error.to_string())?;
    if segments.next().is_some()
        || segment.address() != 0
        || segment.size() != data.len() as u64
        || segment.flags() != (SegmentFlags::Elf { p_flags: 5 })
    {
        return Err("Expected a single read-execute load segment at zero".into());
    }
    let mut executable = false;
    for section in parsed.sections() {
        if section.relocations().next().is_some() {
            return Err("ELF contains unresolved relocations".into());
        }
        let object::SectionFlags::Elf { sh_flags } = section.flags() else {
            continue;
        };
        if section.size() == 0 || sh_flags & 2 == 0 {
            continue;
        }
        if executable
            || section.kind() != SectionKind::Text
            || sh_flags != 6
            || section.address() != 0
            || section.data().map_err(|error| error.to_string())? != data
        {
            return Err("ELF contains an unexpected allocated section".into());
        }
        executable = true;
    }
    let mut entry =
        u16::try_from(parsed.entry()).map_err(|_| "ELF entry is outside the ABI range")?;
    if target.is_thumb() {
        if entry & 1 == 0 {
            return Err("Cortex-M entry must identify a Thumb function".into());
        }
        entry &= !1;
    }
    if !executable || data.len() > target.limits().0 {
        return Err("ELF has no ABI-compatible executable section".into());
    }
    if matches!(target, Target::Atmega328p | Target::Atmega2560) {
        let mut opcodes = data.chunks_exact(2);
        while let Some(bytes) = opcodes.next() {
            let word = u16::from_le_bytes([bytes[0], bytes[1]]);
            if word & 0xfe0c == 0x940c {
                return Err(
                    "AVR absolute calls or jumps prevent relocation between flash banks".into(),
                );
            }
            if matches!(word & 0xfe0f, 0x9000 | 0x9200) {
                opcodes.next();
            }
        }
    }
    Ok((data, entry))
}

fn validate(spec: &Spec) -> Result<(), String> {
    if spec.id == 0 || spec.version == 0 {
        return Err("Application ID and version must be nonzero".into());
    }
    if spec.name.is_empty()
        || spec.name.len() > 16
        || !spec.name.bytes().all(|b| (32..=126).contains(&b))
    {
        return Err("Application name must have 1–16 printable ASCII bytes".into());
    }
    let stack_limit = spec.target.limits().1;
    if !(16..=stack_limit).contains(&usize::from(spec.stack)) || !spec.stack.is_multiple_of(16) {
        return Err(format!(
            "Stack declaration must be 16–{stack_limit} bytes, aligned to 16"
        ));
    }
    Ok(())
}

fn package(code: &[u8], entry: u16, spec: &Spec) -> Result<Vec<u8>, String> {
    let mut output = Vec::with_capacity(48 + code.len());
    output.extend(b"NRA1");
    output.extend(spec.target.architecture().to_le_bytes());
    output.extend(ABI.to_le_bytes());
    output.extend(spec.id.to_le_bytes());
    output.extend(spec.version.to_le_bytes());
    output.extend((code.len() as u16).to_le_bytes());
    output.extend(entry.to_le_bytes());
    output.extend(spec.stack.to_le_bytes());
    output.extend(0u16.to_le_bytes());
    output.extend(spec.name.as_bytes());
    output.resize(40, 0);
    output.extend(crc32(code).to_le_bytes());
    output.extend(crc32(&output).to_le_bytes());
    output.extend(code);
    Package::parse_for(&output, spec.target)
        .map_err(|error| format!("Could not package ELF: {error:?}"))?;
    Ok(output)
}

fn output_text(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    format!("{stdout}{stderr}").trim().to_owned()
}
