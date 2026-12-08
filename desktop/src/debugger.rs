use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(3);
const MAX_RECORD: usize = 16 * 1024;

pub struct Debugger {
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
    token: u32,
    stop_event: Option<String>,
    firmware_elf: PathBuf,
    firmware_digest: Option<[u8; 32]>,
}

pub enum Action {
    Registers,
    Backtrace,
    Step,
    StepSource,
    NextSource,
    Resume,
    Pause,
    Break(String),
    BreakLine {
        root: PathBuf,
        path: PathBuf,
        line: u32,
    },
    Detach,
}

impl Debugger {
    pub fn attach(executable: &str, elf: &Path, port: u16) -> Result<Self, String> {
        if !elf.is_file() {
            return Err(format!("ELF file not found: {}", elf.display()));
        }
        let firmware_elf = elf.canonicalize().map_err(|error| error.to_string())?;
        let firmware_digest = elf_digest(&firmware_elf).ok();
        let mut child = Command::new(executable)
            .env_remove("DEBUGINFOD_URLS")
            .args([
                "-nx",
                "-q",
                "--interpreter=mi2",
                "-iex",
                "set auto-load off",
                "-iex",
                "set debuginfod enabled off",
            ])
            .arg("--symbols")
            .arg(elf)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not launch GDB: {error}"))?;
        let input = child.stdin.take().ok_or("GDB stdin is unavailable")?;
        let output = child.stdout.take().ok_or("GDB stdout is unavailable")?;
        let (send, receive) = mpsc::sync_channel(256);
        std::thread::Builder::new()
            .name("nrios-gdb-output".into())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                while let Ok(Some(line)) = read_record(&mut reader) {
                    if send.send(line).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        let mut debugger = Self {
            child,
            input,
            output: receive,
            token: 0,
            stop_event: None,
            firmware_elf,
            firmware_digest,
        };
        debugger.mi("-gdb-set mi-async on")?;
        debugger.mi("-gdb-set debuginfod enabled off")?;
        debugger.mi("-gdb-set source open off").map_err(|error| {
            format!("GDB cannot disable source file access; choose a current GDB build ({error})")
        })?;
        debugger.mi(&format!("-target-select remote 127.0.0.1:{port}"))?;
        Ok(debugger)
    }

    pub fn perform(&mut self, action: Action) -> Result<String, String> {
        match action {
            Action::Registers => self.console("info registers"),
            Action::Backtrace => self.console("backtrace"),
            Action::Step => self.run_to_stop("-exec-step-instruction"),
            Action::StepSource => self.run_to_stop("-exec-step"),
            Action::NextSource => self.run_to_stop("-exec-next"),
            Action::BreakLine { root, path, line } => self.break_line(&root, &path, line),
            Action::Resume => {
                self.stop_event = None;
                self.mi("-exec-continue")
            }
            Action::Pause => self.run_to_stop("-exec-interrupt --all"),
            Action::Detach => self.mi("-target-detach"),
            Action::Break(symbol) => {
                let symbol = symbol.trim();
                if symbol.is_empty()
                    || symbol.len() > 160
                    || !symbol
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_:.<>".contains(&byte))
                {
                    return Err("Enter a function symbol such as main".into());
                }
                self.mi(&format!(
                    "-break-insert {}",
                    serde_json::to_string(symbol).map_err(|e| e.to_string())?
                ))
            }
        }
    }

    pub(crate) fn firmware_elf(&self) -> Result<&Path, String> {
        if self.firmware_digest != Some(elf_digest(&self.firmware_elf)?) {
            return Err(
                "The firmware ELF changed since debugger attach; detach and reattach".into(),
            );
        }
        Ok(&self.firmware_elf)
    }

    pub fn source_frame(&mut self, root: &Path) -> Result<crate::debug_source::Source, String> {
        let result = self.mi("-stack-info-frame")?;
        let location = crate::debug_source::frame(&result)
            .ok_or("No usable source line at this stop. Load the matching ELF with DWARF and halt in firmware code.")?;
        crate::debug_source::around(root, location)
    }

    fn break_line(&mut self, root: &Path, path: &Path, line: u32) -> Result<String, String> {
        use crate::debug_source;
        let path = debug_source::path_and_line(root, path, line)?;
        let text = path.to_str().ok_or("GDB requires a UTF-8 source path")?;
        let result = self.mi(&format!(
            "-break-insert -d -h --source {} --line {line}",
            serde_json::to_string(text).map_err(|e| e.to_string())?
        ))?;
        let (id, location) = debug_source::breakpoint(&result)
            .ok_or("GDB did not report a single disabled breakpoint")?;
        let matched = location.is_some_and(|location| {
            location.line == line
                && debug_source::validate_path(root, Path::new(&location.path))
                    .is_ok_and(|reported| reported == path)
        });
        if !matched {
            let _ = self.mi(&format!("-break-delete {id}"));
            return Err("GDB did not resolve that exact file and line. Choose an executable line in the matching ELF.".into());
        }
        self.mi(&format!("-break-enable {id}"))?;
        Ok(format!("Hardware breakpoint {id} at {text}:{line}"))
    }

    pub fn events(&self) -> impl Iterator<Item = String> + '_ {
        self.output.try_iter().take(64).filter_map(|line| {
            if let Some(details) = line.strip_prefix("*stopped,") {
                Some(format!("GDB paused · {details}"))
            } else if line.starts_with("*running,") {
                Some("GDB target running".into())
            } else {
                None
            }
        })
    }

    pub(crate) fn run_to_stop(&mut self, command: &str) -> Result<String, String> {
        self.stop_event = None;
        self.mi(command)?;
        self.wait_for_stop()
    }

    pub(crate) fn wait_for_stop(&mut self) -> Result<String, String> {
        if let Some(event) = self.stop_event.take() {
            return Ok(event);
        }
        let deadline = Instant::now() + DEADLINE;
        loop {
            let time = deadline.saturating_duration_since(Instant::now());
            if time.is_zero() {
                return Err("GDB target did not stop in time".into());
            }
            let line = self
                .output
                .recv_timeout(time)
                .map_err(|error| error.to_string())?;
            if let Some(details) = line.strip_prefix("*stopped,") {
                return Ok(format!("GDB paused · {details}"));
            }
        }
    }

    pub(crate) fn console(&mut self, value: &str) -> Result<String, String> {
        self.mi(&format!(
            "-interpreter-exec console {}",
            serde_json::to_string(value).map_err(|e| e.to_string())?
        ))
    }

    pub(crate) fn mi(&mut self, operation: &str) -> Result<String, String> {
        self.token = self.token.wrapping_add(1);
        let token = format!("{}^", self.token);
        writeln!(self.input, "{}{operation}", self.token)
            .and_then(|()| self.input.flush())
            .map_err(|error| format!("GDB command failed: {error}"))?;
        let start = Instant::now();
        let mut diagnostics = String::new();
        loop {
            let time = DEADLINE.saturating_sub(start.elapsed());
            if time.is_zero() {
                return Err("GDB response timed out".into());
            }
            let line = self
                .output
                .recv_timeout(time)
                .map_err(|error| format!("GDB response unavailable: {error}"))?;
            if let Some(details) = line.strip_prefix("*stopped,") {
                self.stop_event = Some(format!("GDB paused · {details}"));
            } else if line.starts_with("*running,") {
                self.stop_event = None;
            }
            if let Some(result) = line.strip_prefix(&token) {
                if let Some(error) = result.strip_prefix("error,msg=") {
                    return Err(
                        serde_json::from_str::<String>(error).unwrap_or_else(|_| error.into())
                    );
                }
                if result.starts_with("error") {
                    return Err(result.to_owned());
                }
                if diagnostics.trim().is_empty() {
                    return Ok(format!("GDB {result}"));
                }
                return Ok(diagnostics.trim().to_owned());
            }
            if let Some(console) = line.strip_prefix('~')
                && diagnostics.len() < 12_000
            {
                diagnostics.push_str(
                    &serde_json::from_str::<String>(console).unwrap_or_else(|_| console.into()),
                );
            }
        }
    }
}

fn elf_digest(path: &Path) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut digest = Sha256::new();
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    if file.metadata().map_err(|error| error.to_string())?.len() > 16 * 1024 * 1024 {
        return Err("Firmware ELF is too large for native debug verification".into());
    }
    let mut bytes = vec![];
    std::io::Read::by_ref(&mut file)
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("Firmware ELF is too large for native debug verification".into());
    }
    digest.update(bytes);
    Ok(digest.finalize().into())
}

fn read_record(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut buffer = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if buffer.is_empty() {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        let length = available
            .iter()
            .position(|&b| b == b'\n')
            .map_or(available.len(), |i| i + 1);
        if buffer.len() + length > MAX_RECORD {
            return Err(io::Error::other("GDB MI record exceeded 16 KiB"));
        }
        buffer.extend_from_slice(&available[..length]);
        reader.consume(length);
        if buffer.last() == Some(&b'\n') {
            let mut line = String::from_utf8_lossy(&buffer).into_owned();
            while line.ends_with(['\n', '\r']) {
                line.pop();
            }
            return Ok(Some(line));
        }
    }
}

impl Drop for Debugger {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_mi_record_is_not_buffered() {
        let data = vec![b'x'; MAX_RECORD * 2];
        let mut reader = BufReader::with_capacity(64, io::Cursor::new(data));
        assert!(read_record(&mut reader).is_err());
    }

    #[test]
    #[ignore = "requires local QEMU, matching ELF and GDB"]
    fn native_debugger_source_controls() {
        let env = |name| std::env::var(name).unwrap();
        let port = env("NRIOS_GDB_TEST_PORT").parse().unwrap();
        let elf = env("NRIOS_GDB_TEST_ELF");
        let gdb = env("NRIOS_GDB_TEST_PROGRAM");
        let model = env("NRIOS_GDB_TEST_MODEL");
        let path = PathBuf::from(env("NRIOS_GDB_TEST_SOURCE"));
        let line = env("NRIOS_GDB_TEST_LINE").parse().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut debugger = Debugger::attach(&gdb, Path::new(&elf), port).unwrap();
        assert!(
            debugger.source_frame(root).is_err(),
            "reset trampoline has no source"
        );
        assert!(
            debugger
                .perform(Action::BreakLine {
                    root: root.into(),
                    path: PathBuf::from("/etc/passwd"),
                    line: 1,
                })
                .is_err()
        );
        let installed = debugger
            .perform(Action::BreakLine {
                root: root.into(),
                path: path.clone(),
                line,
            })
            .unwrap();
        assert!(installed.contains("Hardware breakpoint"));
        let stopped = debugger.run_to_stop("-exec-continue").unwrap();
        assert!(stopped.contains("breakpoint-hit"), "{stopped}");
        let at = debugger.source_frame(root).unwrap();
        assert_eq!((&at.relative, at.line), (&path, line));
        if model == "virt" {
            debugger.perform(Action::NextSource).unwrap();
            let at = debugger.source_frame(root).unwrap();
            assert!(
                at.lines
                    .iter()
                    .any(|(n, text)| *n == at.line && text.contains("DEBUG_CALL")),
                "{at:?}"
            );
            debugger.perform(Action::StepSource).unwrap();
            let at = debugger.source_frame(root).unwrap();
            assert!(at.line < line, "{at:?}");
            assert!(
                at.lines
                    .iter()
                    .any(|(_, text)| text.contains("DEBUG_STEP_INSIDE"))
            );
        } else {
            debugger.perform(Action::NextSource).unwrap();
            let at = debugger.source_frame(root).unwrap();
            assert_eq!(at.relative, path);
            assert_ne!(at.line, line);
        }
        debugger.perform(Action::Detach).unwrap();
    }

    #[test]
    #[ignore = "requires a stopped QEMU system and an available GDB stub"]
    fn native_debugger_attaches_to_loopback_stub() {
        let port = std::env::var("NRIOS_GDB_TEST_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let elf = std::env::var_os("NRIOS_GDB_TEST_ELF").unwrap();
        let mut debugger = Debugger::attach("gdb-multiarch", Path::new(&elf), port).unwrap();
        assert!(debugger.perform(Action::Registers).unwrap().contains("pc"));
        assert!(
            debugger
                .perform(Action::Break("main".into()))
                .unwrap()
                .contains("bkpt")
        );
        debugger.perform(Action::Step).unwrap();
        debugger.perform(Action::Backtrace).unwrap();
        debugger.perform(Action::Detach).unwrap();
    }
}
