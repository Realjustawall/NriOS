//! Acceptance path for the explicitly instrumented local C3/C6 emulator.
//! No address is obtained from UART or guessed from the app's linked base.
use std::{
    fs::File,
    io::Read,
    path::{Component, Path},
};

use nrios_core::package::{MAX_CODE, Package, Target};
use object::{Object, ObjectSection, ObjectSymbol, SectionFlags};

use crate::{
    build::Artifact,
    debug_source::{self, Frame},
    debugger::Debugger,
    native_view::{SnapshotElf, verified_elf},
    project::Project,
};

const SLOT_STRIDE: u32 = 4096;
const HOOK: &str = "nrios_qemu_app_loaded";

pub struct Map {
    target: Target,
    hook: u32,
    arena: u32,
}

impl Map {
    pub fn from_local_elf(file: &Path, target: Target) -> Result<Self, String> {
        let bounds = match target {
            Target::Esp32C3 => 0x4038_0000..0x403e_0000,
            Target::Esp32C6 => 0x4080_0000..0x4088_0000,
            _ => return Err("The native debug fixture only supports the C3/C6 emulator".into()),
        };
        let mut bytes = vec![];
        File::open(file)
            .map_err(|error| error.to_string())?
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Err("Firmware ELF exceeds the debug fixture limit".into());
        }
        let elf = object::File::parse(bytes.as_slice()).map_err(|error| error.to_string())?;
        if elf.architecture() != object::Architecture::Riscv32 || !elf.is_little_endian() {
            return Err("Expected a little-endian RV32 emulator firmware ELF".into());
        }
        let symbol =
            |name| -> Result<u32, String> {
                let mut candidates = elf.symbols().filter(|symbol| symbol.name() == Ok(name));
                let symbol = candidates
                    .next()
                    .ok_or_else(|| format!("Missing emulator symbol {name}"))?;
                let section = symbol
                    .section_index()
                    .and_then(|index| elf.section_by_index(index).ok());
                if candidates.next().is_some() || !section.is_some_and(|section| {
                    matches!(section.flags(), SectionFlags::Elf { sh_flags } if sh_flags & 6 == 6)
                        && section.address() <= symbol.address()
                        && symbol.address().saturating_sub(section.address()) < section.size()
                }) {
                    return Err(format!("Invalid or ambiguous emulator symbol {name}"));
                }
                u32::try_from(symbol.address()).map_err(|error| error.to_string())
            };
        let hook = symbol(HOOK)?;
        let arena = symbol("nrios_code")?;
        if !bounds.contains(&arena)
            || !arena.is_multiple_of(SLOT_STRIDE)
            || arena
                .checked_add(2 * SLOT_STRIDE)
                .is_none_or(|end| end > bounds.end)
            || hook % 4 != 0
            || !(0x4200_0000..0x4300_0000).contains(&hook)
        {
            return Err("Unexpected firmware emulator code layout".into());
        }
        Ok(Self {
            target,
            hook,
            arena,
        })
    }

    pub fn arm(&self, debugger: &mut Debugger) -> Result<u32, String> {
        if read_exact(debugger, self.hook, 4)? != [0x67, 0x80, 0, 0] {
            return Err("The emulator hook does not match the selected development ELF".into());
        }
        let result = debugger.mi(&format!("-break-insert -d -t -h *{:#x}", self.hook))?;
        let (id, _) =
            debug_source::breakpoint(&result).ok_or("Cannot track the emulator hook breakpoint")?;
        if breakpoint_address(&result) != Some(self.hook) {
            let _ = delete_breakpoint(debugger, id);
            return Err("GDB did not bind the exact emulator hook".into());
        }
        if let Err(error) = debugger.mi(&format!("-break-enable {id}")) {
            let _ = delete_breakpoint(debugger, id);
            return Err(error);
        }
        Ok(id)
    }

    fn verify(&self, debugger: &mut Debugger, artifact: &Artifact) -> Result<Loaded, String> {
        if artifact.target != self.target {
            return Err("The selected application has the wrong emulator target".into());
        }
        if register(debugger, "pc")? != self.hook {
            return Err("Pause at the emulator's initial native dispatch hook first".into());
        }
        let package = Package::parse_for(&artifact.payload, artifact.target)
            .map_err(|error| format!("Invalid native package: {error:?}"))?;
        let (elf, _) = verified_elf(artifact)?;
        let values = ["a0", "a1", "a2", "a3", "a4", "a5", "a6"].map(|reg| register(debugger, reg));
        let [arch, slot, id, version, base, size, entry] = values;
        let (arch, slot, id, version, base, size, entry) =
            (arch?, slot?, id?, version?, base?, size?, entry?);
        if arch != u32::from(self.target.architecture())
            || slot >= 2
            || id != package.metadata.id
            || version != package.metadata.version
            || base != self.arena + slot * SLOT_STRIDE
            || size as usize != package.code.len()
            || entry != u32::from(package.metadata.entry)
            || entry >= size
        {
            return Err(
                "The stopped app identity, revision or executable slot does not match".into(),
            );
        }
        // Full equality, not CRC alone. At this stop scheduling is halted.
        if read_exact(debugger, base, size as usize)? != package.code {
            return Err("Live executable bytes do not match the linked application".into());
        }
        Ok(Loaded {
            base,
            size,
            code: package.code.to_vec(),
            breakpoint: None,
            elf: SnapshotElf::create(&elf)?,
        })
    }

    pub fn bind_one_line(
        &self,
        debugger: &mut Debugger,
        artifact: &Artifact,
        project: &Project,
        file: &Path,
        line: u32,
    ) -> Result<Loaded, String> {
        if !crate::native_view::matches_editor(artifact, &project.spec(self.target)) {
            return Err("The selected project and linked application do not match".into());
        }
        let expected = project_file(project, file, line)?;
        let mut loaded = self.verify(debugger, artifact)?;
        let path = loaded
            .elf
            .path
            .to_str()
            .ok_or("Cannot express private ELF path in GDB")?;
        if path.chars().any(char::is_control) || path.len() > 2048 {
            return Err("Cannot express private ELF path in GDB".into());
        }
        let quoted = serde_json::to_string(path).map_err(|error| error.to_string())?;
        debugger.console(&format!("add-symbol-file {quoted} {:#x}", loaded.base))?;
        let result = (|| {
            let quoted =
                serde_json::to_string(expected.to_str().ok_or("Source path is not UTF-8")?)
                    .map_err(|error| error.to_string())?;
            let reply = debugger.mi(&format!(
                "-break-insert -d -t -h --source {quoted} --line {line}"
            ))?;
            let (id, frame) = debug_source::breakpoint(&reply).ok_or("No unique GDB breakpoint")?;
            loaded.breakpoint = Some(id);
            let address = breakpoint_address(&reply);
            let exact = address.is_some_and(|pc| loaded.contains(pc))
                && frame.is_some_and(|at| {
                    at.line == line
                        && project_file(project, Path::new(&at.path), line)
                            .is_ok_and(|f| f == expected)
                });
            if !exact {
                return Err(
                    "GDB did not resolve that exact line inside the verified app code".into(),
                );
            }
            debugger.mi(&format!("-break-enable {id}"))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = loaded.unbind(debugger);
        }
        result.map(|()| loaded)
    }
}

pub struct Loaded {
    base: u32,
    size: u32,
    code: Vec<u8>,
    breakpoint: Option<u32>,
    elf: SnapshotElf,
}

impl Loaded {
    fn contains(&self, pc: u32) -> bool {
        pc >= self.base && pc - self.base < self.size
    }

    pub fn stopped_source(
        &self,
        debugger: &mut Debugger,
        project: &Project,
    ) -> Result<Frame, String> {
        if !self.contains(register(debugger, "pc")?) {
            return Err("The halted PC is outside the verified native application".into());
        }
        if read_exact(debugger, self.base, self.size as usize)? != self.code {
            return Err("The native executable slot changed after binding".into());
        }
        let frame = debug_source::frame(&debugger.mi("-stack-info-frame")?)
            .ok_or("No matching source line at this app stop")?;
        project_file(project, Path::new(&frame.path), frame.line)?;
        Ok(frame)
    }

    pub fn unbind(&self, debugger: &mut Debugger) -> Result<(), String> {
        let deletion = self.breakpoint.map(|id| delete_breakpoint(debugger, id));
        let removal = debugger.console(&format!("remove-symbol-file -a {:#x}", self.base));
        if let Some(result) = deletion {
            result?;
        }
        removal.map(|_| ())
    }
}

pub struct Armed {
    map: Map,
    hook_breakpoint: u32,
    project: Project,
    artifact: Artifact,
    path: std::path::PathBuf,
    line: u32,
}

impl Armed {
    pub fn new(
        debugger: &mut Debugger,
        artifact: Artifact,
        project: Project,
        file: &Path,
        line: u32,
    ) -> Result<Self, String> {
        if !crate::native_view::matches_editor(&artifact, &project.spec(artifact.target)) {
            return Err("Build the exact saved C/C++ project before arming native debug".into());
        }
        require_current_inputs(&project, &artifact)?;
        let path = project_file(&project, file, line)?;
        verified_elf(&artifact)?;
        let map = Map::from_local_elf(debugger.firmware_elf()?, artifact.target)?;
        let hook_breakpoint = map.arm(debugger)?;
        Ok(Self {
            map,
            hook_breakpoint,
            project,
            artifact,
            path,
            line,
        })
    }

    pub fn matches(&self, project: &Project, artifact: &Artifact) -> bool {
        &self.project == project
            && self.artifact.target == artifact.target
            && self.artifact.elf_digest == artifact.elf_digest
            && self.artifact.project_inputs == artifact.project_inputs
    }

    pub fn selection(&self) -> String {
        let path = self
            .path
            .strip_prefix(&self.project.root)
            .unwrap_or(&self.path);
        let spec = self.project.spec(self.artifact.target);
        format!(
            "App {} v{} · {}:{}",
            spec.id,
            spec.version,
            path.display(),
            self.line
        )
    }

    pub fn cancel(&self, debugger: &mut Debugger) -> Result<(), String> {
        delete_breakpoint(debugger, self.hook_breakpoint)
    }

    pub fn advance(&self, debugger: &mut Debugger) -> Result<debug_source::Source, String> {
        // The temporary hook may already have disappeared on hit.
        self.cancel(debugger)?;
        require_current_inputs(&self.project, &self.artifact)?;
        let loaded = self.map.bind_one_line(
            debugger,
            &self.artifact,
            &self.project,
            &self.path,
            self.line,
        )?;
        let result = (|| {
            let stop = match debugger.run_to_stop("-exec-continue") {
                Ok(stop) => stop,
                Err(error) => {
                    let _ = debugger.perform(crate::debugger::Action::Pause);
                    return Err(error);
                }
            };
            let details = stop
                .strip_prefix("GDB paused · ")
                .ok_or("Invalid GDB stop")?;
            let reason = debug_source::string_field(details, "reason");
            let id = debug_source::string_field(details, "bkptno").and_then(|n| n.parse().ok());
            if reason.as_deref() != Some("breakpoint-hit") || id != loaded.breakpoint {
                return Err(
                    "The emulator stopped somewhere other than the verified native breakpoint"
                        .into(),
                );
            }
            let at = loaded.stopped_source(debugger, &self.project)?;
            let path = project_file(&self.project, Path::new(&at.path), at.line)?;
            if path != self.path || at.line != self.line {
                return Err("The stopped native line does not match the selected line".into());
            }
            require_current_inputs(&self.project, &self.artifact)?;
            let content = debug_source::read_source(&path)?;
            let relative = path
                .strip_prefix(&self.project.root)
                .map_err(|error| error.to_string())?;
            debug_source::excerpt(relative.to_owned(), &content, at.line)
        })();
        loaded.unbind(debugger)?;
        result
    }
}

fn require_current_inputs(project: &Project, artifact: &Artifact) -> Result<(), String> {
    if artifact.project_inputs != Some(crate::build::project_inputs(project)?) {
        return Err(
            "Declared sources or project settings changed since this build; rebuild first".into(),
        );
    }
    Ok(())
}

fn delete_breakpoint(debugger: &mut Debugger, id: u32) -> Result<(), String> {
    match debugger.mi(&format!("-break-delete {id}")) {
        Ok(_) => Ok(()),
        Err(error) if error.contains("No breakpoint number") => Ok(()),
        Err(error) => Err(error),
    }
}

fn project_file(project: &Project, path: &Path, line: u32) -> Result<std::path::PathBuf, String> {
    let bad =
        || "Source location is not a declared file in the exact local app project".to_string();
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir))
        || line == 0
        || line > 200_000
    {
        return Err(bad());
    }
    let canonical = project.root.join(path).canonicalize().map_err(|_| bad())?;
    if canonical
        .to_str()
        .is_none_or(|s| s.len() > 2048 || s.chars().any(char::is_control))
        || !canonical.starts_with(&project.root)
        || !project
            .files
            .iter()
            .any(|file| file.build_input && file.path == canonical)
        || debug_source::read_source(&canonical)?.lines().count() < line as usize
    {
        return Err(bad());
    }
    Ok(canonical)
}

fn breakpoint_address(reply: &str) -> Option<u32> {
    let details = debug_source::field(reply.strip_prefix("GDB done,")?, "bkpt")?
        .strip_prefix('{')?
        .strip_suffix('}')?;
    parse_number(&debug_source::string_field(details, "addr")?)
}

fn parse_number(value: &str) -> Option<u32> {
    let base = value.split_ascii_whitespace().next()?;
    if let Some(hex) = base.strip_prefix("0x") {
        u32::from_str_radix(hex, 16).ok()
    } else {
        base.parse().ok()
    }
}

fn register(debugger: &mut Debugger, name: &'static str) -> Result<u32, String> {
    let result = debugger.mi(&format!("-data-evaluate-expression \"${name}\""))?;
    result
        .strip_prefix("GDB done,")
        .and_then(|r| debug_source::string_field(r, "value"))
        .and_then(|s| parse_number(&s))
        .ok_or_else(|| format!("Invalid GDB register {name}"))
}

fn read_exact(debugger: &mut Debugger, base: u32, length: usize) -> Result<Vec<u8>, String> {
    if length == 0 || length > MAX_CODE {
        return Err("Invalid emulator byte extent".into());
    }
    let reply = debugger.mi(&format!("-data-read-memory-bytes {base:#x} {length}"))?;
    decode_bytes(&reply, base, length)
        .ok_or("GDB did not return the exact requested byte extent".into())
}

fn decode_bytes(reply: &str, base: u32, length: usize) -> Option<Vec<u8>> {
    let fields = debug_source::field(reply.strip_prefix("GDB done,")?, "memory")?
        .strip_prefix("[{")?
        .strip_suffix("}]")?;
    let number = |name| parse_number(&debug_source::string_field(fields, name)?);
    let hex = debug_source::field(fields, "contents")?
        .strip_prefix('"')?
        .strip_suffix('"')?;
    if number("begin")? != base
        || number("offset")? != 0
        || number("end")? != base.checked_add(u32::try_from(length).ok()?)?
        || hex.len() != length * 2
        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    (0..length)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

#[test]
fn memory_mi_reply_must_match_exact_extent() {
    let good = r#"GDB done,memory=[{begin="0x40381000",offset="0x00000000",end="0x40381004",contents="67800000"}]"#;
    assert_eq!(
        decode_bytes(good, 0x4038_1000, 4).unwrap(),
        [0x67, 0x80, 0, 0]
    );
    assert!(decode_bytes(good, 0x4038_1004, 4).is_none());
    assert!(decode_bytes(good, 0x4038_1000, 3).is_none());
}

#[test]
#[ignore = "requires a disposable C3/C6 emulator, GDB and Clang/LLD"]
fn qemu_native_app_source_breakpoint() {
    use crate::{
        build::{self, Spec},
        device::{Client, Endpoint},
    };
    let env = |name| std::env::var(name).unwrap();
    let target = match env("NRIOS_NATIVE_DEBUG_MODEL").as_str() {
        "esp32c3" => Target::Esp32C3,
        "esp32c6" => Target::Esp32C6,
        _ => panic!("unsupported test model"),
    };
    let firmware = env("NRIOS_NATIVE_DEBUG_ELF");
    let gdb = env("NRIOS_NATIVE_DEBUG_GDB");
    let port = env("NRIOS_NATIVE_DEBUG_PORT").parse().unwrap();
    let endpoint = Endpoint::Emulator(env("NRIOS_NATIVE_DEBUG_SERIAL").parse().unwrap());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let work = std::path::PathBuf::from(env("NRIOS_NATIVE_DEBUG_ROOT"));
    let build_pair = |file: &str, id, version, name: &str, emit: u32| {
        let spec = Spec {
            id,
            version,
            name: name.into(),
            stack: 256,
            target,
        };
        let project =
            Project::create_example(&work.join(file).join("nrios-project.json"), &spec).unwrap();
        std::fs::write(
            project.root.join("main.c"),
            concat!(
                "#include \"nrios_app.h\"\n#include \"value.h\"\n",
                "int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {\n",
                "    uint32_t result = value();\n",
                "    return emit(ctx, result);\n}\n",
            ),
        )
        .unwrap();
        std::fs::write(
            project.root.join("value.cpp"),
            format!("#include \"value.h\"\nuint32_t value(void) {{ return {emit}; }}\n"),
        )
        .unwrap();
        let artifact =
            build::build_project(root, &project, &spec, &crate::environment_tools()).unwrap();
        (project, artifact)
    };
    let (a, first) = build_pair("owner app one", 51, 2, "Fixture One", 701);
    let (b, second) = build_pair("owner app two", 52, 4, "Fixture Two", 802);
    let (wrong_project, wrong) = build_pair("owner wrong match", 52, 4, "Fixture Two", 803);
    let mut device = Client::open(&endpoint).unwrap();
    assert_eq!(device.deploy_project(&first.payload, &a).unwrap().id, 51);
    assert_eq!(device.deploy_project(&second.payload, &b).unwrap().id, 52);
    assert_eq!(device.run(51).unwrap().events, [701]);
    let map = Map::from_local_elf(Path::new(&firmware), target).unwrap();
    let mut dbg = Debugger::attach(&gdb, Path::new(&firmware), port).unwrap();
    map.arm(&mut dbg).unwrap();
    dbg.perform(crate::debugger::Action::Resume).unwrap();
    device.start(52).unwrap();
    let hook_stop = dbg.wait_for_stop().unwrap();
    assert!(hook_stop.contains("breakpoint-hit"), "{hook_stop}");
    assert!(
        map.bind_one_line(&mut dbg, &first, &a, Path::new("main.c"), 4)
            .err()
            .unwrap()
            .contains("identity"),
        "peer source cannot bind to this stop"
    );
    assert!(
        map.bind_one_line(&mut dbg, &wrong, &wrong_project, Path::new("main.c"), 4)
            .err()
            .unwrap()
            .contains("Live executable bytes"),
        "same metadata isn't enough"
    );
    assert!(
        map.bind_one_line(&mut dbg, &second, &b, Path::new("/etc/passwd"), 1)
            .is_err()
    );
    let binding = map
        .bind_one_line(&mut dbg, &second, &b, Path::new("main.c"), 4)
        .unwrap();
    assert_eq!(
        binding.base,
        map.arena + SLOT_STRIDE,
        "target must use the peer slot"
    );
    dbg.perform(crate::debugger::Action::Resume).unwrap();
    let source_stop = dbg.wait_for_stop().unwrap();
    assert!(source_stop.contains("breakpoint-hit"), "{source_stop}");
    let at = binding.stopped_source(&mut dbg, &b).unwrap();
    assert_eq!(at.line, 4);
    assert_eq!(
        project_file(&b, Path::new(&at.path), 4).unwrap(),
        b.root.join("main.c")
    );
    binding.unbind(&mut dbg).unwrap();
    dbg.perform(crate::debugger::Action::Detach).unwrap();
    let observed = device.apps().unwrap();
    assert_eq!(
        observed
            .iter()
            .map(|app| (app.id, app.version))
            .collect::<Vec<_>>(),
        [(51, 2), (52, 4)]
    );
    assert_eq!(device.run(51).unwrap().events, [701]);
    assert_eq!(device.run(52).unwrap().events, [802]);

    let before = device.apps().unwrap();
    crate::studio::Studio::assert_native_operator_gate(
        root,
        device.snapshot().unwrap(),
        b.clone(),
        second.clone(),
    );
    let mut operator = Debugger::attach(&gdb, Path::new(&firmware), port).unwrap();
    let source_file = b.root.join("main.c");
    let original = std::fs::read(&source_file).unwrap();
    let mut edited = original.clone();
    edited.extend_from_slice(b"// changed after build\n");
    std::fs::write(&source_file, &edited).unwrap();
    assert!(
        Armed::new(
            &mut operator,
            second.clone(),
            b.clone(),
            Path::new("main.c"),
            4
        )
        .err()
        .unwrap()
        .contains("rebuild")
    );
    std::fs::write(&source_file, &original).unwrap();
    let cancelled = Armed::new(
        &mut operator,
        second.clone(),
        b.clone(),
        Path::new("main.c"),
        4,
    )
    .unwrap();
    cancelled.cancel(&mut operator).unwrap();
    let armed = Armed::new(&mut operator, second, b, Path::new("main.c"), 4).unwrap();
    assert!(armed.selection().contains("App 52 v4"));
    operator.perform(crate::debugger::Action::Resume).unwrap();
    device.start(52).unwrap();
    assert!(operator.wait_for_stop().unwrap().contains("breakpoint-hit"));
    let source = armed.advance(&mut operator).unwrap();
    assert_eq!(
        (source.relative.as_path(), source.line),
        (Path::new("main.c"), 4)
    );
    assert!(
        source
            .lines
            .iter()
            .any(|(line, value)| *line == 4 && value.contains("result = value()"))
    );
    operator.perform(crate::debugger::Action::Detach).unwrap();
    assert_eq!(device.apps().unwrap(), before);
    assert_eq!(device.run(51).unwrap().events, [701]);
    assert_eq!(device.run(52).unwrap().events, [802]);
}
