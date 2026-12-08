use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(3);

pub struct Debugger {
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
    token: u32,
    stop_event: Option<String>,
}

pub enum Action {
    Registers,
    Backtrace,
    Step,
    Resume,
    Pause,
    Break(String),
    Detach,
}

impl Debugger {
    pub fn attach(executable: &str, elf: &Path, port: u16) -> Result<Self, String> {
        if !elf.is_file() {
            return Err(format!("ELF file not found: {}", elf.display()));
        }
        let mut child = Command::new(executable)
            .args([
                "-nx",
                "-q",
                "--interpreter=mi2",
                "-iex",
                "set auto-load off",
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
                for line in BufReader::new(output).lines().map_while(Result::ok) {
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
        };
        debugger.mi("-gdb-set mi-async on")?;
        debugger.mi(&format!("-target-select remote 127.0.0.1:{port}"))?;
        Ok(debugger)
    }

    pub fn perform(&mut self, action: Action) -> Result<String, String> {
        match action {
            Action::Registers => self.console("info registers"),
            Action::Backtrace => self.console("backtrace"),
            Action::Step => self.run_to_stop("-exec-step-instruction"),
            Action::Resume => self.mi("-exec-continue"),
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

    fn run_to_stop(&mut self, command: &str) -> Result<String, String> {
        self.stop_event = None;
        self.mi(command)?;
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

    fn console(&mut self, value: &str) -> Result<String, String> {
        self.mi(&format!(
            "-interpreter-exec console {}",
            serde_json::to_string(value).map_err(|e| e.to_string())?
        ))
    }

    fn mi(&mut self, operation: &str) -> Result<String, String> {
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
