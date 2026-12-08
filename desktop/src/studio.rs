use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText};
use nrios_core::gpio::{Config, Mode, Pull};
use nrios_core::package::Target;
use serde::{Deserialize, Serialize};

use crate::activity::{Recording, task_changes};
use crate::build::{self, Artifact, Language, Spec, Tools};
use crate::debugger::{Action, Debugger};
use crate::device::{self, Client, Endpoint, Gpio, Pin, Snapshot};
use crate::theme::Theme;

const MAX_SOURCE: u64 = 512 * 1024;
const TASK_POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Editor,
    Device,
    Modules,
    Debugger,
    Settings,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    light: bool,
    accent: [u8; 3],
    scale: f32,
    editor_size: f32,
    rustc: String,
    clang: String,
    avr_gcc: String,
    xtensa_gcc: String,
    xtensa_s3_gcc: String,
    gdb: String,
    addr2line: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            light: false,
            accent: [92, 231, 173],
            scale: 1.0,
            editor_size: 15.0,
            rustc: "rustc".into(),
            clang: "clang".into(),
            avr_gcc: "avr-gcc".into(),
            xtensa_gcc: "xtensa-esp32-elf-gcc".into(),
            xtensa_s3_gcc: "xtensa-esp32s3-elf-gcc".into(),
            gdb: "gdb-multiarch".into(),
            addr2line: "llvm-addr2line".into(),
        }
    }
}

struct Log {
    level: &'static str,
    message: String,
}

enum Reply {
    Build(Artifact),
    Device(Snapshot),
    Installed(device::App),
    Removed(u32),
    Run(u32, device::Execution),
    SourceLocation(String),
    Tasks(device::Scheduler, String),
    Activity(Result<Option<device::Scheduler>, String>),
    Pins(Vec<Pin>, String),
    BusRead(&'static str, Vec<u8>),
    Pwm(device::Pwm),
    Adc(u16),
    Environment(u8, device::EnvironmentalSample),
    DisplayUpdated(u8),
    Debugger(Option<Debugger>, Result<String, String>),
    Ports(Vec<String>),
}

type JobResult = (Option<Client>, Result<Reply, String>);

pub struct Studio {
    root: PathBuf,
    preferences: Preferences,
    page: Page,
    source_path: String,
    open_path: Option<PathBuf>,
    source: String,
    saved: String,
    language: Language,
    spec: Spec,
    artifact: Option<Artifact>,
    package_path: String,
    serial_mode: bool,
    port: String,
    emulator_port: String,
    ports: Vec<String>,
    endpoint: Option<Endpoint>,
    client: Option<Client>,
    snapshot: Option<Snapshot>,
    pin_selection: Option<u8>,
    pin_config: Config,
    i2c_address: String,
    i2c_write: String,
    i2c_read: u8,
    spi_mode: u8,
    spi_write: String,
    pwm_duty: u8,
    adc_latest: Option<u16>,
    bme280_address: u8,
    bme280_latest: Option<(u8, device::EnvironmentalSample)>,
    ssd1306_address: u8,
    ssd1306_lines: [String; 2],
    debugger: Option<Debugger>,
    debug_port: String,
    debug_elf: String,
    debug_symbol: String,
    worker: Option<Receiver<JobResult>>,
    connect_pending: Option<Endpoint>,
    confirmation: Option<u32>,
    status: String,
    logs: VecDeque<Log>,
    recording: Option<Recording>,
    next_task_poll: Option<Instant>,
    log_filter: String,
    show_output: bool,
}

impl Studio {
    pub fn new(context: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        let root = root.canonicalize().unwrap_or(root);
        let settings = root.join("build/studio/settings.json");
        let (preferences, settings_error) = match fs::read(settings) {
            Ok(bytes) => match serde_json::from_slice::<Preferences>(&bytes) {
                Ok(mut preferences) => {
                    preferences.scale = preferences.scale.clamp(0.8, 1.35);
                    preferences.editor_size = preferences.editor_size.clamp(12.0, 24.0);
                    (preferences, None)
                }
                Err(error) => (
                    Preferences::default(),
                    Some(format!("Settings could not be loaded: {error}")),
                ),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (Preferences::default(), None)
            }
            Err(error) => (
                Preferences::default(),
                Some(format!("Settings could not be read: {error}")),
            ),
        };
        Theme::new(preferences.light, preferences.accent).apply(
            &context.egui_ctx,
            preferences.light,
            preferences.scale,
        );
        let source = include_str!("../../examples/signal.rs").to_owned();
        let mut studio = Self {
            root,
            preferences,
            page: Page::Editor,
            source_path: "apps/signal.rs".into(),
            open_path: None,
            saved: source.clone(),
            source,
            language: Language::Rust,
            spec: Spec {
                id: 2,
                version: 1,
                stack: 512,
                name: "Signal".into(),
                target: Target::Esp32C3,
            },
            artifact: None,
            package_path: String::new(),
            serial_mode: true,
            port: String::new(),
            emulator_port: "5555".into(),
            ports: Vec::new(),
            endpoint: None,
            client: None,
            snapshot: None,
            pin_selection: None,
            pin_config: Config::default(),
            i2c_address: String::new(),
            i2c_write: String::new(),
            i2c_read: 1,
            spi_mode: 0,
            spi_write: String::new(),
            pwm_duty: 0,
            adc_latest: None,
            bme280_address: 0x76,
            bme280_latest: None,
            ssd1306_address: 0x3c,
            ssd1306_lines: Default::default(),
            debugger: None,
            debug_port: "3333".into(),
            debug_elf: "target/riscv32imc-unknown-none-elf/release/nrios-esp32c3".into(),
            debug_symbol: "main".into(),
            worker: None,
            connect_pending: None,
            confirmation: None,
            status: "No device connected".into(),
            logs: VecDeque::new(),
            recording: None,
            next_task_poll: None,
            log_filter: String::new(),
            show_output: true,
        };
        if let Some(error) = settings_error {
            studio.log("ERROR", error);
        }
        studio
    }

    fn theme(&self) -> Theme {
        Theme::new(self.preferences.light, self.preferences.accent)
    }

    fn log(&mut self, level: &'static str, text: impl Into<String>) {
        if self.logs.len() == 220 {
            self.logs.pop_front();
        }
        let mut message = text.into();
        if let Some((index, _)) = message.char_indices().nth(12_000) {
            message.truncate(index);
            message.push_str("\n[output truncated]");
        }
        let write_error = self
            .recording
            .as_mut()
            .and_then(|recording| recording.write(level, &message).err());
        self.logs.push_back(Log { level, message });
        if let Some(error) = write_error {
            self.recording = None;
            self.next_task_poll = None;
            self.error(format!("Activity recording stopped: {error}"));
        }
    }

    fn error(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.status = message
            .lines()
            .next()
            .unwrap_or("Operation failed")
            .to_owned();
        self.log("ERROR", message);
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        status: &str,
        action: impl FnOnce() -> Result<Reply, String> + Send + 'static,
    ) {
        self.start_job(ctx, Some(status), move || (None, action()));
    }

    fn start_job(
        &mut self,
        ctx: &egui::Context,
        status: Option<&str>,
        action: impl FnOnce() -> JobResult + Send + 'static,
    ) {
        if self.worker.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let context = ctx.clone();
        let thread = thread::Builder::new()
            .name("nrios-studio-work".into())
            .spawn(move || {
                let _ = send.send(action());
                context.request_repaint();
            });
        match thread {
            Ok(_) => {
                if let Some(status) = status {
                    self.status = status.to_owned();
                }
                self.worker = Some(receive);
            }
            Err(error) => self.error(error.to_string()),
        }
    }

    fn request(
        &mut self,
        ctx: &egui::Context,
        status: &str,
        action: impl FnOnce(&mut Client) -> Result<Reply, String> + Send + 'static,
    ) {
        if self.worker.is_some() {
            return;
        }
        if let Some(mut client) = self.client.take() {
            self.start_job(ctx, Some(status), move || {
                let result = action(&mut client);
                (Some(client), result)
            });
        } else {
            self.endpoint = None;
            self.snapshot = None;
            self.error("Device session was lost. Connect again.");
        }
    }

    fn poll(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        let (client, result) = match worker.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => {
                (None, Err("Background operation ended unexpectedly".into()))
            }
            Err(TryRecvError::Empty) => return,
        };
        self.worker = None;
        if let Some(client) = client {
            self.client = Some(client);
        }
        match result {
            Err(error) => {
                self.connect_pending = None;
                self.error(error);
            }
            Ok(reply) => {
                let message = match reply {
                    Reply::Build(artifact) => {
                        if !artifact.diagnostics.is_empty() {
                            self.log("BUILD", artifact.diagnostics.clone());
                        }
                        let message = format!(
                            "Built {} bytes of native code · {}",
                            artifact.code_bytes,
                            artifact.path.display()
                        );
                        self.artifact = Some(artifact);
                        message
                    }
                    Reply::Device(snapshot) => {
                        if let Some(endpoint) = self.connect_pending.take() {
                            self.log("DEVICE", format!("Connected to {}", endpoint.label()));
                            self.endpoint = Some(endpoint);
                        }
                        if let Gpio::Supported(pins) = &snapshot.gpio
                            && let Some(pin) = pins
                                .iter()
                                .find(|pin| Some(pin.number) == self.pin_selection)
                                .or_else(|| pins.first())
                        {
                            self.pin_selection = Some(pin.number);
                            self.pin_config = pin.config;
                        }
                        if let Some(pwm) = snapshot.pwm {
                            self.pwm_duty = pwm.duty;
                        }
                        let label = snapshot.info.label();
                        if self.recording.is_some() {
                            let previous = self.snapshot.as_ref().and_then(|old| old.scheduler.as_ref());
                            if let Some(scheduler) = &snapshot.scheduler {
                                for event in task_changes(previous, scheduler) {
                                    self.log("TASK", event);
                                }
                            }
                            self.next_task_poll = self.recording.as_ref().map(|_| Instant::now());
                        }
                        self.snapshot = Some(snapshot);
                        format!("Read {label} device state")
                    }
                    Reply::Installed(app) => {
                        let message = format!(
                            "Installed {} · version {} · ID {}",
                            app.name, app.version, app.id
                        );
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.apps.retain(|entry| entry.id != app.id);
                            snapshot.apps.push(app);
                            snapshot.apps.sort_by_key(|entry| entry.id);
                        }
                        message
                    }
                    Reply::Removed(id) => {
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.apps.retain(|app| app.id != id);
                        }
                        format!("Removed application {id}")
                    }
                    Reply::Run(id, execution) => {
                        format!(
                            "Application {id} returned {} · events {:?}",
                            execution.exit_code, execution.events
                        )
                    }
                    Reply::SourceLocation(source) => source,
                    Reply::Tasks(scheduler, message) => {
                        self.update_scheduler(scheduler);
                        message
                    }
                    Reply::Activity(result) => {
                        match result {
                            Ok(Some(scheduler)) => self.update_scheduler(scheduler),
                            Ok(None) => {
                                self.next_task_poll = None;
                                if let Some(snapshot) = &mut self.snapshot {
                                    snapshot.scheduler = None;
                                }
                            }
                            Err(error) => {
                                self.next_task_poll = None;
                                self.log("ERROR", format!("Task monitoring paused: {error}"));
                            }
                        }
                        return;
                    }
                    Reply::Pins(pins, message) => {
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.gpio = Gpio::Supported(pins);
                        }
                        message
                    }
                    Reply::BusRead(bus, bytes) => {
                        if bytes.is_empty() {
                            format!("{bus} write completed")
                        } else {
                            let data = bytes
                                .iter()
                                .map(|byte| format!("{byte:02X}"))
                                .collect::<Vec<_>>()
                                .join(" ");
                            format!("{bus} read {} bytes · {data}", bytes.len())
                        }
                    }
                    Reply::Pwm(pwm) => {
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.pwm = Some(pwm);
                        }
                        self.pwm_duty = pwm.duty;
                        format!("PWM duty {} / 255 applied", pwm.duty)
                    }
                    Reply::Environment(address, sample) => {
                        self.bme280_latest = Some((address, sample));
                        format!("BME280 at 0x{address:02X} sampled")
                    }
                    Reply::DisplayUpdated(address) => format!("SSD1306 at 0x{address:02X} updated"),
                    Reply::Adc(value) => {
                        self.adc_latest = Some(value);
                        format!("ADC raw sample {value}")
                    }
                    Reply::Debugger(debugger, result) => {
                        self.debugger = debugger;
                        match result {
                            Ok(message) => message,
                            Err(error) => {
                                self.error(error);
                                return;
                            }
                        }
                    }
                    Reply::Ports(ports) => {
                        let message = format!("Found {} serial interfaces", ports.len());
                        self.ports = ports;
                        message
                    }
                };
                self.status = message.clone();
                self.log("INFO", message);
            }
        }
    }

    fn resolved_path(&self) -> PathBuf {
        self.root.join(self.source_path.trim())
    }

    fn open_source(&mut self) -> Result<(), String> {
        if self.source != self.saved {
            return Err("Save the current source before opening another file".into());
        }
        let path = self.resolved_path();
        let language =
            Language::from_path(&path).ok_or("Choose a Rust, C, C++, or Assembly source file")?;
        if fs::metadata(&path)
            .map_err(|error| error.to_string())?
            .len()
            > MAX_SOURCE
        {
            return Err("Source file exceeds the 512 KiB editor limit".into());
        }
        let source = fs::read_to_string(&path).map_err(|error| error.to_string())?;
        self.source = source.clone();
        self.saved = source;
        self.open_path = Some(path);
        self.language = language;
        self.artifact = None;
        self.status = "Source opened".into();
        Ok(())
    }

    fn save_source(&mut self) -> Result<PathBuf, String> {
        let path = self.resolved_path();
        let language = Language::from_path(&path)
            .ok_or("Choose an extension supported by the selected compiler")?;
        self.language = language;
        if self.source.len() as u64 > MAX_SOURCE {
            return Err("Source file exceeds the 512 KiB editor limit".into());
        }
        if self.open_path.as_ref() == Some(&path) {
            if fs::read_to_string(&path).map_err(|error| error.to_string())? != self.saved {
                return Err("The file changed on disk. Save to a different source path.".into());
            }
            if self.source != self.saved {
                fs::write(&path, &self.source).map_err(|error| error.to_string())?;
            }
        } else {
            let parent = path.parent().ok_or("Source path has no parent directory")?;
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .and_then(|mut file| file.write_all(self.source.as_bytes()))
                .map_err(|error| {
                    format!(
                        "Could not create {}: {error}. Open an existing file before editing it.",
                        path.display()
                    )
                })?;
        }
        self.saved = self.source.clone();
        self.open_path = Some(path.clone());
        self.status = format!("Saved {}", path.display());
        Ok(path)
    }

    fn build(&mut self, ctx: &egui::Context) {
        self.artifact = None;
        let path = match self.save_source() {
            Ok(path) => path,
            Err(error) => {
                self.error(error);
                return;
            }
        };
        let root = self.root.clone();
        let language = self.language;
        let spec = self.spec.clone();
        let tools = Tools {
            rustc: self.preferences.rustc.clone(),
            clang: self.preferences.clang.clone(),
            avr_gcc: self.preferences.avr_gcc.clone(),
            xtensa_gcc: self.preferences.xtensa_gcc.clone(),
            xtensa_s3_gcc: self.preferences.xtensa_s3_gcc.clone(),
        };
        self.start(ctx, "Compiling native application…", move || {
            build::build(&root, &path, language, &spec, &tools).map(Reply::Build)
        });
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let endpoint = if self.serial_mode {
            if self.port.trim().is_empty() {
                self.error("Select or enter a serial interface");
                return;
            }
            Endpoint::Serial(self.port.trim().to_owned())
        } else {
            let Ok(port @ 1..) = self.emulator_port.parse::<u16>() else {
                self.error("Enter a valid local TCP port");
                return;
            };
            Endpoint::Emulator(port)
        };
        self.connect_pending = Some(endpoint.clone());
        self.start_job(
            ctx,
            Some("Reading device capability information…"),
            move || match Client::open(&endpoint).and_then(|mut client| {
                let snapshot = client.snapshot()?;
                Ok((client, snapshot))
            }) {
                Ok((client, snapshot)) => (Some(client), Ok(Reply::Device(snapshot))),
                Err(error) => (None, Err(error)),
            },
        );
    }

    fn install(&mut self, ctx: &egui::Context) {
        if let Some(artifact) = &self.artifact {
            let payload = artifact.payload.clone();
            self.request(ctx, "Installing native application…", move |client| {
                client.install(&payload).map(Reply::Installed)
            });
        }
    }

    fn run_application(&mut self, ctx: &egui::Context, id: u32) {
        let artifact = self.source_artifact().cloned();
        let addr2line = self.preferences.addr2line.clone();
        self.request(ctx, "Running native application…", move |client| {
            let Some(artifact) = artifact else {
                return client.run(id).map(|result| Reply::Run(id, result));
            };
            match client.run_with_location(id, true) {
                Ok(result) => Ok(Reply::Run(id, result)),
                Err((mut message, location)) => {
                    if let Some(location) = location {
                        match artifact.fault_source(location, &addr2line) {
                            Ok(Some(source)) => message.push_str(&format!("\nSource {source}")),
                            Ok(None) => {}
                            Err(error) => message.push_str(&format!("\nSource lookup failed · {error}")),
                        }
                    }
                    Err(message)
                }
            }
        });
    }

    fn source_artifact(&self) -> Option<&Artifact> {
        let target = self.snapshot.as_ref()?.info.target()?;
        self.artifact
            .as_ref()
            .filter(|artifact| artifact.target == target && artifact.symbols.is_some())
    }

    fn locate_last_fault(&mut self, ctx: &egui::Context) {
        let Some(artifact) = self.source_artifact().cloned() else {
            return;
        };
        let addr2line = self.preferences.addr2line.clone();
        self.request(ctx, "Looking up the application fault…", move |client| {
            let location = client.last_fault_location()?.ok_or(
                "The device has no application-relative location for the last fault",
            )?;
            let source = artifact.fault_source(location, &addr2line)?.ok_or(
                "No matching source line in the current build's debug ELF",
            )?;
            Ok(Reply::SourceLocation(format!("Application {} · {source}", location.app_id)))
        });
    }

    fn install_package(&mut self, ctx: &egui::Context) {
        let path = self.root.join(self.package_path.trim());
        let Some(target) = self
            .snapshot
            .as_ref()
            .and_then(|current| current.info.target())
        else {
            return;
        };
        let signed = self
            .snapshot
            .as_ref()
            .and_then(|current| current.security)
            .is_some_and(|policy| policy.signed);
        self.request(
            ctx,
            "Validating and installing application package…",
            move |client| {
                use nrios_core::package::{MAX_INSTALL, Package, signed_parts};
                use std::io::Read;
                let mut payload = Vec::with_capacity(MAX_INSTALL);
                fs::File::open(&path)
                    .map_err(|error| error.to_string())?
                    .take(MAX_INSTALL as u64 + 1)
                    .read_to_end(&mut payload)
                    .map_err(|error| error.to_string())?;
                let package = if signed {
                    signed_parts(&payload)
                        .ok_or("Select a signed NRS2 application envelope")?
                        .1
                } else {
                    payload.as_slice()
                };
                Package::parse_for(package, target)
                    .map_err(|error| format!("Invalid NriOS package: {error:?}"))?;
                client.install(&payload).map(Reply::Installed)
            },
        );
    }

    fn export_log(&mut self) {
        let directory = self.root.join("build/studio");
        let path = directory.join("activity.log");
        let mut contents = String::new();
        for log in &self.logs {
            contents.push_str(&format!("[{}] {}\n", log.level, log.message));
        }
        match fs::create_dir_all(directory).and_then(|()| fs::write(&path, contents)) {
            Ok(()) => self.status = format!("Exported {}", path.display()),
            Err(error) => self.error(error.to_string()),
        }
    }

    fn toggle_recording(&mut self) {
        if self.recording.is_some() {
            self.log("INFO", "Activity recording stopped");
            self.next_task_poll = None;
            if let Some(recording) = self.recording.take() {
                let path = recording.path.clone();
                match recording.finish() {
                    Ok(()) => self.status = format!("Saved {}", path.display()),
                    Err(error) => self.error(format!("Could not finish activity recording: {error}")),
                }
            }
            return;
        }
        let recording = match Recording::create(&self.root.join("build/studio/logs")) {
            Ok(recording) => recording,
            Err(error) => {
                self.error(format!("Could not start activity recording: {error}"));
                return;
            }
        };
        self.status = format!("Recording {}", recording.path.display());
        self.recording = Some(recording);
        let session = self.endpoint.as_ref().map_or_else(
            || "without a connected device".to_owned(),
            |endpoint| format!("for {}", endpoint.label()),
        );
        self.log("INFO", format!("Activity recording started {session}"));
        if let Some(scheduler) = self.snapshot.as_ref().and_then(|snapshot| snapshot.scheduler.as_ref()) {
            for event in task_changes(None, scheduler) {
                self.log("TASK", event);
            }
        }
        self.next_task_poll = self.recording.as_ref().map(|_| Instant::now());
    }

    fn update_scheduler(&mut self, scheduler: device::Scheduler) {
        if let Some(snapshot) = &mut self.snapshot {
            let events = if self.recording.is_some() {
                task_changes(snapshot.scheduler.as_ref(), &scheduler)
            } else {
                Vec::new()
            };
            snapshot.scheduler = Some(scheduler);
            for event in events {
                self.log("TASK", event);
            }
        }
    }

    fn poll_activity(&mut self, ctx: &egui::Context) {
        let Some(next) = self.next_task_poll else {
            return;
        };
        if self.worker.is_some()
            || !self.snapshot.as_ref().is_some_and(|snapshot| snapshot.scheduler.is_some())
        {
            return;
        }
        let remaining = next.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            ctx.request_repaint_after(remaining);
            return;
        }
        let Some(mut client) = self.client.take() else {
            return;
        };
        self.next_task_poll = Some(Instant::now() + TASK_POLL_INTERVAL);
        self.start_job(ctx, None, move || {
            let result = Reply::Activity(client.scheduler());
            (Some(client), Ok(result))
        });
    }

    fn navigation(&mut self, ctx: &egui::Context) {
        let theme = self.theme();
        egui::SidePanel::left("studio-navigation")
            .resizable(false)
            .exact_width(212.0)
            .frame(
                egui::Frame::new()
                    .fill(theme.panel)
                    .stroke(egui::Stroke::new(1.0_f32, theme.line))
                    .inner_margin(18),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (bounds, _) =
                        ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(bounds, 7, theme.accent);
                    let p = bounds.min;
                    for line in [
                        [p + egui::vec2(9.0, 25.0), p + egui::vec2(9.0, 9.0)],
                        [p + egui::vec2(9.0, 9.0), p + egui::vec2(25.0, 25.0)],
                        [p + egui::vec2(25.0, 25.0), p + egui::vec2(25.0, 9.0)],
                    ] {
                        painter.line_segment(line, egui::Stroke::new(2.4_f32, theme.accent_ink));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("NriOS Studio").strong().size(17.5));
                        ui.label(theme.muted("Embedded workspace").size(11.0));
                    });
                });
                ui.add_space(28.0);
                for (page, label) in [
                    (Page::Editor, "Code editor"),
                    (Page::Device, "Device & applications"),
                    (Page::Modules, "GPIO & modules"),
                    (Page::Debugger, "Firmware debugger"),
                    (Page::Settings, "Preferences"),
                ] {
                    let selected = self.page == page;
                    let label = RichText::new(label).size(14.0).color(if selected {
                        theme.accent
                    } else {
                        theme.text
                    });
                    let button = egui::Button::new(label)
                        .fill(if selected {
                            theme.raised
                        } else {
                            Color32::TRANSPARENT
                        })
                        .min_size(egui::vec2(172.0, 38.0));
                    if ui.add(button).clicked() {
                        self.page = page;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let label = self
                        .endpoint
                        .as_ref()
                        .map(Endpoint::label)
                        .unwrap_or_else(|| "No device connected".into());
                    ui.label(theme.muted(label).size(12.0));
                    ui.label(
                        RichText::new(if self.endpoint.is_some() {
                            "DEVICE SESSION"
                        } else {
                            "OFFLINE WORKSPACE"
                        })
                        .size(10.0)
                        .color(theme.accent),
                    );
                });
            });
    }

    fn output(&mut self, ctx: &egui::Context) {
        let theme = self.theme();
        egui::TopBottomPanel::bottom("output")
            .resizable(self.show_output)
            .default_height(if self.show_output { 158.0 } else { 45.0 })
            .min_height(45.0)
            .frame(
                egui::Frame::new()
                    .fill(theme.panel)
                    .stroke(egui::Stroke::new(1.0_f32, theme.line))
                    .inner_margin(10),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .button(if self.show_output {
                            "Hide activity"
                        } else {
                            "Show activity"
                        })
                        .clicked()
                    {
                        self.show_output = !self.show_output;
                    }
                    if self.worker.is_some() {
                        ui.spinner();
                    }
                    ui.add(egui::Label::new(theme.muted(&self.status)).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Export log").clicked() {
                            self.export_log();
                        }
                        let (label, hint) = match &self.recording {
                            Some(recording) => ("Stop recording", recording.path.display().to_string()),
                            None => ("Record activity", "Write Studio activity and observed task changes to a new JSONL file".into()),
                        };
                        if ui.button(label).on_hover_text(hint).clicked() {
                            self.toggle_recording();
                        }
                        if self.show_output {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.log_filter)
                                    .hint_text("Filter")
                                    .desired_width(100.0),
                            );
                        }
                    });
                });
                if self.show_output {
                    ui.separator();
                    let filter = self.log_filter.to_lowercase();
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if self.logs.is_empty() {
                                ui.label(
                                    theme.muted(
                                        "Build diagnostics and device responses appear here.",
                                    ),
                                );
                            }
                            for log in &self.logs {
                                if !filter.is_empty()
                                    && !log.message.to_lowercase().contains(&filter)
                                    && !log.level.to_lowercase().contains(&filter)
                                {
                                    continue;
                                }
                                ui.horizontal_top(|ui| {
                                    let color = if log.level == "ERROR" {
                                        theme.error
                                    } else {
                                        theme.accent
                                    };
                                    ui.label(RichText::new(log.level).monospace().color(color));
                                    ui.label(RichText::new(&log.message).monospace().size(12.0));
                                });
                            }
                        });
                }
            });
    }

    fn heading(&self, ui: &mut egui::Ui, heading: &str, caption: impl Into<String>) {
        ui.label(RichText::new(heading).strong().size(31.0));
        ui.label(self.theme().muted(caption));
        ui.add_space(13.0);
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        self.heading(ui, "Code editor", "ESP32-C3 · RV32IMC · Native ABI 1");
        let enabled = self.worker.is_none();
        let mut changed = false;
        ui.add_enabled_ui(enabled, |ui| {
            theme.card().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.source_path)
                            .hint_text("Application source path")
                            .desired_width(245.0),
                    );
                    if ui.button("Open").clicked()
                        && let Err(error) = self.open_source()
                    {
                        self.error(error);
                    }
                    if ui.button("Save").clicked()
                        && let Err(error) = self.save_source()
                    {
                        self.error(error);
                    }
                    ui.menu_button("New from template", |ui| {
                        for language in [
                            Language::Rust,
                            Language::C,
                            Language::Cpp,
                            Language::Assembly,
                        ] {
                            if ui
                                .add_enabled(
                                    self.source == self.saved,
                                    egui::Button::new(language.label()),
                                )
                                .clicked()
                            {
                                let (name, source) = language.template(self.spec.target);
                                self.source_path = format!("apps/{name}");
                                self.open_path = None;
                                self.source = source.into();
                                self.saved = self.source.clone();
                                self.language = language;
                                changed = true;
                                ui.close();
                            }
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let supported = self.snapshot.as_ref().is_some_and(|snapshot| {
                            snapshot.info.target() == Some(self.spec.target)
                                && snapshot.info.slots > 0
                                && !snapshot.app_flash_locked()
                        });
                        if ui
                            .add_enabled(
                                supported && self.artifact.is_some(),
                                egui::Button::new("Install"),
                            )
                            .clicked()
                        {
                            self.install(ui.ctx());
                        }
                        if ui.add(theme.action("Build")).clicked() {
                            self.build(ui.ctx());
                        }
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("App name");
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut self.spec.name).desired_width(108.0))
                        .changed();
                    ui.label("ID");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.spec.id).range(1..=u32::MAX))
                        .changed();
                    ui.label("Version");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.spec.version).range(1..=u32::MAX))
                        .changed();
                    ui.label("Stack");
                    let stack_limit = self.spec.target.limits().1 as u16;
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut self.spec.stack)
                                .range(16..=stack_limit)
                                .speed(16),
                        )
                        .changed();
                    egui::ComboBox::from_id_salt("native-target")
                        .selected_text(self.spec.target.label())
                        .show_ui(ui, |ui| {
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Esp32C3,
                                    Target::Esp32C3.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Atmega328p,
                                    Target::Atmega328p.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Atmega2560,
                                    Target::Atmega2560.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Stm32f100rb,
                                    Target::Stm32f100rb.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Stm32f405,
                                    Target::Stm32f405.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Esp32C6,
                                    Target::Esp32C6.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Esp32Xtensa,
                                    Target::Esp32Xtensa.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Esp32S3,
                                    Target::Esp32S3.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Rp2040,
                                    Target::Rp2040.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Rp2350Arm,
                                    Target::Rp2350Arm.label(),
                                )
                                .changed();
                            changed |= ui
                                .selectable_value(
                                    &mut self.spec.target,
                                    Target::Rp2350Riscv,
                                    Target::Rp2350Riscv.label(),
                                )
                                .changed();
                        });
                    self.spec.stack = self.spec.stack.min(self.spec.target.limits().1 as u16);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(theme.muted(self.language.label()));
                    });
                });
            });
            ui.add_space(10.0);
            let font = egui::FontId::monospace(self.preferences.editor_size);
            let color = theme.text;
            let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, _width: f32| {
                let job = syntax(buffer.as_str(), &font, color, theme);
                ui.fonts(|fonts| fonts.layout_job(job))
            };
            egui::ScrollArea::both()
                .id_salt("source-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let output = egui::TextEdit::multiline(&mut self.source)
                        .id(egui::Id::new("nrios-source"))
                        .code_editor()
                        .font(font.clone())
                        .layouter(&mut layouter)
                        .desired_width(ui.available_width().max(540.0))
                        .desired_rows(15)
                        .show(ui);
                    changed |= output.response.changed();
                });
        });
        if changed {
            self.artifact = None;
        }
    }

    fn device(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        self.heading(
            ui,
            "Device & applications",
            self.endpoint
                .as_ref()
                .map(Endpoint::label)
                .unwrap_or_else(|| {
                    "Connect over serial or to an Espressif QEMU UART session.".into()
                }),
        );
        let enabled = self.worker.is_none();
        theme.card().show(ui, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal(|ui| {
                    if self.endpoint.is_some() {
                        if ui.add(theme.action("Refresh")).clicked() {
                            self.request(ui.ctx(), "Refreshing device…", |client| {
                                client.snapshot().map(Reply::Device)
                            });
                        }
                        if ui.button("Disconnect").clicked() {
                            self.endpoint = None;
                            self.client = None;
                            self.snapshot = None;
                            self.pin_selection = None;
                            self.adc_latest = None;
                            self.bme280_latest = None;
                            self.status = "Device session closed".into();
                            self.log("DEVICE", "Device session closed");
                        }
                        return;
                    }
                    ui.selectable_value(&mut self.serial_mode, true, "Serial");
                    ui.selectable_value(&mut self.serial_mode, false, "Local QEMU");
                    if self.serial_mode {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.port)
                                .desired_width(220.0)
                                .hint_text("Serial interface"),
                        );
                        if ui.button("Scan").clicked() {
                            self.start(ui.ctx(), "Scanning serial interfaces…", || {
                                serialport::available_ports()
                                    .map(|ports| {
                                        Reply::Ports(
                                            ports.into_iter().map(|port| port.port_name).collect(),
                                        )
                                    })
                                    .map_err(|error| error.to_string())
                            });
                        }
                        if !self.ports.is_empty() {
                            ui.menu_button("Interfaces", |ui| {
                                for port in &self.ports {
                                    if ui.button(port).clicked() {
                                        self.port.clone_from(port);
                                        ui.close();
                                    }
                                }
                            });
                        }
                    } else {
                        ui.label("TCP port");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.emulator_port).desired_width(72.0),
                        );
                    }
                    if ui.add(theme.action("Connect")).clicked() {
                        self.connect(ui.ctx());
                    }
                });
            });
        });
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        ui.add_space(14.0);
        ui.columns(3, |cols| {
            metric(
                &mut cols[0],
                theme,
                "Flash",
                format!("{} KiB", snapshot.info.flash / 1024),
            );
            metric(
                &mut cols[1],
                theme,
                "Chip SRAM",
                format!("{} KiB", snapshot.info.sram / 1024),
            );
            metric(
                &mut cols[2],
                theme,
                "Application slots",
                format!("{} / {}", snapshot.apps.len(), snapshot.info.slots),
            );
        });
        ui.add_space(10.0);
        ui.label(theme.muted(format!(
            "{} · ABI {} · {} B code limit · {} B stack limit · {} KiB registry",
            snapshot.info.label(),
            snapshot.info.abi,
            snapshot.info.code_bytes,
            snapshot.info.stack_bytes,
            snapshot.info.storage / 1024
        )));
        ui.add_space(11.0);
        let is_thumb = snapshot.info.target().is_some_and(Target::is_thumb);
        let is_xtensa = snapshot.info.target().is_some_and(Target::is_xtensa);
        let signed = snapshot.security.is_some_and(|policy| policy.signed);
        let app_flash_lock_reason = snapshot.app_flash_lock_reason();
        let app_flash_locked = app_flash_lock_reason.is_some();
        if let Some(policy) = snapshot.security {
            ui.label(theme.muted(format!(
                "Deployment: {} · Isolation: {}",
                if policy.signed {
                    "Ed25519 signed packages"
                } else {
                    "Development"
                },
                if policy.isolated && is_thumb {
                    "MPU unprivileged mode"
                } else if policy.isolated {
                    "PMP user mode"
                } else {
                    "Trusted tasks"
                },
            )));
        }
        if let Some(report) = snapshot.ecm {
            ui.collapsing("ECM diagnostics", |ui| {
                use nrios_core::ecm::{self, Boot, Source};

                let fixture = match report.source {
                    Source::An505 => Some("AN505"),
                    Source::Stm32F100Fixture
                        if report.flag(ecm::STM32_APP_FLASH_WRITE_PROTECTION).is_none() =>
                    {
                        Some("STM32F100RB")
                    }
                    Source::Stm32F405Fixture
                        if report.flag(ecm::STM32_APP_FLASH_WRITE_PROTECTION).is_none() =>
                    {
                        Some("STM32F405")
                    }
                    _ => None,
                };
                if let Some(fixture) = fixture {
                    ui.label(theme.muted(format!(
                        "Hardware observations unavailable in the {fixture} emulator"
                    )));
                    return;
                }
                let flags = |ui: &mut egui::Ui, states: &[(u16, &str)], set, clear| {
                    for &(flag, label) in states {
                        let state = match report.flag(flag) {
                            Some(true) => set,
                            Some(false) => clear,
                            None => "Unknown",
                        };
                        ui.label(theme.muted(format!("{label} · {state}")));
                    }
                };
                let esp = match report.source {
                    Source::Esp32Efuse => Some("ESP32"),
                    Source::Esp32S3Efuse => Some("ESP32-S3"),
                    Source::Esp32C3Efuse => Some("ESP32-C3"),
                    Source::Esp32C6Efuse => Some("ESP32-C6"),
                    _ => None,
                };
                if report.source == Source::Rp2350 {
                    let boot = match report.boot {
                        Some(Boot::Normal) => "Normal",
                        Some(Boot::Bootsel) => "BOOTSEL",
                        Some(Boot::RamImage) => "RAM image",
                        Some(Boot::FlashUpdate) => "Flash update",
                        Some(Boot::PcSp) => "PC/SP reboot",
                        None => "Unknown",
                    };
                    let chained = match report.chained {
                        Some(true) => " · Chained",
                        Some(false) => " · Direct",
                        None => "",
                    };
                    ui.label(theme.muted(format!("RP2350 boot · {boot}{chained}")));
                    flags(ui, &[
                        (ecm::SECURE_BOOT_FUSE, "Secure boot fuse"),
                        (ecm::SECURE_DEBUG_DISABLE_FUSE, "Secure debug disable fuse"),
                        (ecm::DEBUG_DISABLE_FUSE, "Debug disable fuse"),
                        (ecm::DEBUG_OVERRIDE_SET, "Runtime debug override bits"),
                        (ecm::DEBUG_OVERRIDES_LOCKED, "All debug overrides locked"),
                        (ecm::RISCV_DISABLE_FUSE, "RISC-V disable fuse"),
                        (ecm::GLITCH_DETECTOR_FUSE, "Glitch detector fuse"),
                    ], "Set", "Clear");
                } else if let Some(chip) = esp {
                    let has_usb_jtag = report.source != Source::Esp32Efuse;
                    ui.label(theme.muted(format!("{chip} eFuse registers")));
                    flags(ui, &[
                        (ecm::SECURE_BOOT_FUSE, "Secure boot fuse"),
                        (ecm::DEBUG_DISABLE_FUSE, if has_usb_jtag { "Pad JTAG disable fuse" } else { "JTAG disable fuse" }),
                    ], "Set", "Clear");
                    flags(ui, &[(ecm::ESP_FLASH_ENCRYPTION, "Flash encryption fuse count")], "Odd parity", "Even parity");
                    if has_usb_jtag {
                        flags(ui, &[(ecm::ESP_USB_JTAG_DISABLE, "USB JTAG disable fuse")], "Set", "Clear");
                        flags(ui, &[(ecm::ESP_SOFT_JTAG_DISABLE, "Soft JTAG disable fuse count")], "Odd parity", "Even parity");
                    }
                } else if matches!(
                    report.source,
                    Source::Stm32F100Options
                        | Source::Stm32F405Options
                        | Source::Stm32F100Fixture
                        | Source::Stm32F405Fixture
                ) {
                    let heading = match report.source {
                        Source::Stm32F405Options => "STM32F405 flash options",
                        Source::Stm32F100Fixture => "STM32F100RB modeled flash options",
                        Source::Stm32F405Fixture => "STM32F405 modeled flash options",
                        _ => "STM32F100RB flash options",
                    };
                    ui.label(theme.muted(heading));
                    flags(
                        ui,
                        &[
                            (ecm::STM32_READ_PROTECTION, "Flash readout protection"),
                            (ecm::STM32_APP_FLASH_WRITE_PROTECTION, "App journal write protection"),
                        ],
                        "Active",
                        "Inactive",
                    );
                    if matches!(report.source, Source::Stm32F405Options | Source::Stm32F405Fixture) {
                        flags(
                            ui,
                            &[(ecm::STM32_PERMANENT_READ_PROTECTION, "Readout protection level 2")],
                            "Set",
                            "Clear",
                        );
                    }
                } else {
                    let (heading, debug) = match report.source {
                        Source::AvrNano => ("ATmega328P fuse and lock bits", "DWEN"),
                        Source::AvrMega => ("ATmega2560 fuse and lock bits", "JTAGEN"),
                        Source::AvrNanoFixture => ("ATmega328P modeled fuse and lock bits", "DWEN"),
                        Source::AvrMegaFixture => ("ATmega2560 modeled fuse and lock bits", "JTAGEN"),
                        _ => unreachable!("Non-AVR reports are handled above"),
                    };
                    ui.label(theme.muted(heading));
                    flags(ui, &[
                        (ecm::AVR_BOOTRST, "BOOTRST"),
                        (ecm::AVR_SPIEN, "SPIEN"),
                        (ecm::AVR_DEBUG_ENABLE, debug),
                        (ecm::AVR_LB1, "LB1"),
                        (ecm::AVR_LB2, "LB2"),
                        (ecm::AVR_BLB01, "BLB01"),
                        (ecm::AVR_BLB02, "BLB02"),
                        (ecm::AVR_BLB11, "BLB11"),
                        (ecm::AVR_BLB12, "BLB12"),
                    ], "Programmed", "Unprogrammed");
                }
            });
        }
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Installed applications").strong().size(19.0));
            if let Some(reason) = app_flash_lock_reason {
                ui.label(theme.muted(reason));
            } else if snapshot.info.target().is_some() && snapshot.info.slots > 0 {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.package_path)
                            .hint_text(if signed {
                                "Signed .nrs package path"
                            } else {
                                "Existing .nra package path"
                            })
                            .desired_width(275.0),
                    );
                    if ui
                        .add_enabled(
                            enabled && !self.package_path.trim().is_empty(),
                            egui::Button::new("Install package"),
                        )
                        .clicked()
                    {
                        self.install_package(ui.ctx());
                    }
                });
            }
            if snapshot.apps.is_empty() {
                ui.label(theme.muted(if snapshot.info.slots == 0 {
                    "Application storage is unavailable on this device."
                } else {
                    "No native applications are installed."
                }));
            }
            let tasks = snapshot.scheduler.as_ref();
            for app in snapshot.apps {
                let active = tasks.is_some_and(|scheduler| {
                    scheduler
                        .tasks
                        .iter()
                        .any(|task| task.id == app.id && task.state == 1)
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&app.name).strong());
                        ui.label(
                            theme
                                .muted(format!(
                                    "ID {} · v{} · {} B code · {} B stack",
                                    app.id, app.version, app.code_bytes, app.stack_bytes
                                ))
                                .size(12.0),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                enabled && !active && !app_flash_locked,
                                egui::Button::new("Remove"),
                            )
                            .clicked()
                        {
                            self.confirmation = Some(app.id);
                        }
                        if ui
                            .add_enabled(enabled && !active, theme.action("Run"))
                            .clicked()
                        {
                            self.run_application(ui.ctx(), app.id);
                        }
                        if tasks.is_some()
                            && ui
                                .add_enabled(
                                    enabled,
                                    egui::Button::new(if active { "Stop" } else { "Start task" }),
                                )
                                .clicked()
                        {
                            let id = app.id;
                            self.request(ui.ctx(), "Updating application task…", move |client| {
                                let (scheduler, action) = if active {
                                    (client.stop(id)?, "Stopped")
                                } else {
                                    (client.start(id)?, "Started")
                                };
                                Ok(Reply::Tasks(
                                    scheduler,
                                    format!("{action} application {id}"),
                                ))
                            });
                        }
                    });
                });
            }
        });
        if let Some(scheduler) = snapshot.scheduler {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(RichText::new("Task diagnostics").strong().size(19.0));
                if ui.add_enabled(
                    enabled && self.source_artifact().is_some(),
                    egui::Button::new("Locate last fault"),
                ).clicked() {
                    self.locate_last_fault(ui.ctx());
                }
                ui.label(theme.muted(if scheduler.isolated && is_thumb {
                    "MPU unprivileged mode"
                } else if scheduler.isolated {
                    "PMP user mode"
                } else if is_thumb {
                    "Trusted tasks · privileged Thread mode"
                } else if is_xtensa {
                    "Trusted tasks · privileged Xtensa"
                } else if matches!(
                    snapshot.info.target(),
                    Some(Target::Atmega328p | Target::Atmega2560)
                ) {
                    "Trusted AVR tasks · shared address space"
                } else {
                    "Trusted tasks · machine mode"
                }));
                if let Some(id) = snapshot.watchdog_app {
                    ui.label(format!("Application {id} caused a watchdog reset"));
                }
                for task in scheduler.tasks {
                    ui.label(format!(
                        "ID {} · {} · {} time slices",
                        task.id,
                        task.state_name(),
                        task.quanta
                    ));
                    if (is_thumb && task.state == 3) || task.state == 5 {
                        let reason = if task.state == 3 {
                            "HardFault"
                        } else {
                            "Execution budget exceeded"
                        };
                        ui.label(
                            theme
                                .muted(format!("{reason} · PC {:#010x}", task.pc))
                                .monospace(),
                        );
                    } else if task.state == 3 {
                        ui.label(
                            theme
                                .muted(format!(
                                    "Trap {} · PC {:#010x} · address {:#010x}",
                                    task.cause, task.pc, task.address
                                ))
                                .monospace(),
                        );
                    } else if task.state == 2 {
                        ui.label(theme.muted(format!("Exit code {}", task.exit_code)));
                    }
                    if let Some(event) = task.last_event {
                        ui.label(theme.muted(format!("Last event {event}")));
                    }
                }
            });
        }
    }

    fn modules(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        self.heading(
            ui,
            "GPIO & modules",
            "Match each assignment to the connected board’s pinout before applying it.",
        );
        let Some(snapshot) = self.snapshot.as_ref() else {
            ui.label(theme.muted("Connect a device to read its available GPIOs."));
            return;
        };
        let is_avr = matches!(
            snapshot.info.target(),
            Some(Target::Atmega328p | Target::Atmega2560)
        );
        let target = snapshot.info.target();
        let is_stm32 = matches!(target, Some(Target::Stm32f100rb | Target::Stm32f405));
        let gpio_prefix = if is_avr { "Arduino D" } else { "GPIO " };
        let pin_label = |pin: u8, prefix: &str| {
            if is_stm32 {
                format!("P{}{}", char::from(b'A' + (pin >> 4)), pin & 0xf)
            } else {
                format!("{prefix}{pin}")
            }
        };
        let volatile_gpio = matches!(
            target,
            Some(Target::Stm32f405 | Target::Esp32Xtensa | Target::Esp32S3)
        ) || (matches!(target, Some(Target::Rp2040 | Target::Rp2350Arm | Target::Rp2350Riscv))
            && snapshot.info.storage == 0);
        let bus = snapshot.i2c;
        let spi = snapshot.spi;
        let bme280 = snapshot.bme280;
        let ssd1306 = snapshot.ssd1306;
        let pwm = snapshot.pwm;
        let adc = snapshot.adc;
        let (pins, has_gpio) = match &snapshot.gpio {
            Gpio::Unavailable(message) => {
                ui.label(theme.muted(message));
                (Vec::new(), false)
            }
            Gpio::Supported(pins) => (pins.clone(), true),
        };
        let spi_clock_claimed = target == Some(Target::Atmega328p)
            && spi.is_some_and(|bus| {
                pins.iter()
                    .any(|pin| pin.number == bus.sck && pin.config.mode != Mode::Free)
            });
        let managed_pin_claimed = |number| {
            target == Some(Target::Esp32C3)
                && pins.iter().any(|pin| pin.number == number && pin.config.mode != Mode::Free)
        };
        let pwm_pin_claimed = pwm.is_some_and(|channel| managed_pin_claimed(channel.pin));
        let adc_pin_claimed = adc.is_some_and(|channel| managed_pin_claimed(channel.pin));
        let enabled = self.worker.is_none();
        let writable = !snapshot.security.is_some_and(|policy| policy.signed);
        if !writable {
            ui.label(theme.muted("Signed deployment profile · GPIO configuration is read-only"));
        }
        ui.add_enabled_ui(enabled, |ui| {
            if has_gpio && ui.button("Read current levels").clicked() {
                self.request(ui.ctx(), "Reading GPIO…", |client| {
                    client.snapshot().map(Reply::Device)
                });
            }
            for status in pins {
                theme.card().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let selected = self.pin_selection == Some(status.number);
                        if ui
                            .selectable_label(
                                selected,
                                RichText::new(pin_label(status.number, gpio_prefix)).strong(),
                            )
                            .clicked()
                        {
                            self.pin_selection = Some(status.number);
                            self.pin_config = status.config;
                        }
                        ui.label(theme.muted(mode_name(status.config.mode)));
                        if pwm.is_some_and(|channel| channel.active && channel.pin == status.number) {
                            ui.label(theme.muted("PWM active"));
                        }
                        if status.config.mode != Mode::Free {
                            ui.label(
                                RichText::new(if status.high { "HIGH" } else { "LOW" })
                                    .color(theme.accent)
                                    .monospace(),
                            );
                        }
                        if status.config.mode == Mode::Output
                            && ui
                                .add_enabled(writable, egui::Button::new("Toggle output"))
                                .clicked()
                        {
                            let name = pin_label(status.number, gpio_prefix);
                            self.request(ui.ctx(), "Setting output level…", move |client| {
                                client.write_gpio(status.number, !status.high).map(|pins| {
                                    Reply::Pins(pins, format!("{name} level changed"))
                                })
                            });
                        }
                    });
                });
            }
            if has_gpio && let Some(pin) = self.pin_selection {
                ui.add_space(10.0);
                theme.card().show(ui, |ui| {
                    ui.label(RichText::new(format!("{} configuration", pin_label(pin, gpio_prefix))).strong());
                    egui::ComboBox::from_id_salt("gpio-mode")
                        .selected_text(mode_name(self.pin_config.mode))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.pin_config.mode,
                                Mode::Free,
                                "Unassigned",
                            );
                            ui.selectable_value(
                                &mut self.pin_config.mode,
                                Mode::Input,
                                "Digital input",
                            );
                            ui.selectable_value(
                                &mut self.pin_config.mode,
                                Mode::Output,
                                "Digital output",
                            );
                        });
                    match self.pin_config.mode {
                        Mode::Free => self.pin_config = Config::default(),
                        Mode::Output => {
                            self.pin_config.pull = Pull::Floating;
                            ui.checkbox(
                                &mut self.pin_config.initial_high,
                                if volatile_gpio {
                                    "Set high when applied"
                                } else {
                                    "Start high after reboot"
                                },
                            );
                        }
                        Mode::Input => {
                            self.pin_config.initial_high = false;
                            ui.horizontal(|ui| {
                                ui.selectable_value(
                                    &mut self.pin_config.pull,
                                    Pull::Floating,
                                    "Floating",
                                );
                                ui.selectable_value(&mut self.pin_config.pull, Pull::Up, "Pull-up");
                                if !is_avr {
                                    ui.selectable_value(
                                        &mut self.pin_config.pull,
                                        Pull::Down,
                                        "Pull-down",
                                    );
                                }
                            });
                        }
                    }
                    if ui
                        .add_enabled(writable, theme.action("Apply & save to device"))
                        .clicked()
                    {
                        let config = self.pin_config;
                        let refresh_pwm = target == Some(Target::Esp32C3) && pwm.is_some_and(|channel| channel.pin == pin);
                        self.request(ui.ctx(), "Saving GPIO configuration…", move |client| {
                            let pins = client.configure(pin, config)?;
                            if refresh_pwm {
                                client.snapshot().map(Reply::Device)
                            } else {
                                Ok(Reply::Pins(pins, format!("Saved GPIO {pin} configuration")))
                            }
                        });
                    }
                });
            }
        });
        if let Some(bus) = bus {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(RichText::new("I²C transaction").strong().size(19.0));
                let (sda, scl) = match target {
                    Some(Target::Atmega328p) if (bus.sda, bus.scl) == (18, 19) => {
                        ("A4 (D18)".into(), "A5 (D19)".into())
                    }
                    Some(Target::Atmega328p | Target::Atmega2560) => {
                        (format!("D{}", bus.sda), format!("D{}", bus.scl))
                    }
                    _ => (pin_label(bus.sda, "GPIO "), pin_label(bus.scl, "GPIO ")),
                };
                let speed = if is_stm32 || target.is_some_and(Target::is_xtensa) {
                    "Standard-mode"
                } else {
                    "100 kHz"
                };
                ui.label(theme.muted(format!("{speed} · SDA {sda} · SCL {scl}")));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.i2c_address)
                            .desired_width(68.0)
                            .hint_text("Address hex"),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.i2c_write)
                            .desired_width(160.0)
                            .hint_text("Write bytes (hex)"),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.i2c_read)
                            .range(0..=bus.read_limit)
                            .suffix(" bytes read"),
                    );
                    if ui
                        .add_enabled(writable && enabled, theme.action("Transfer"))
                        .clicked()
                    {
                        let decoded = self.parse_i2c(bus.write_limit);
                        match decoded {
                            Ok((address, write)) => {
                                let read = self.i2c_read;
                                self.request(ui.ctx(), "Transferring I²C…", move |client| {
                                    client
                                        .i2c_transfer(address, &write, read)
                                        .map(|bytes| Reply::BusRead("I²C", bytes))
                                });
                            }
                            Err(error) => self.error(error),
                        }
                    }
                });
            });
        }
        if let Some(spi) = spi {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(RichText::new("SPI transaction").strong().size(19.0));
                let gpio_spi = matches!(target, Some(Target::Esp32C3 | Target::Esp32C6))
                    || target.is_some_and(Target::is_xtensa);
                let prefix = if is_avr {
                    "D"
                } else if gpio_spi {
                    "GPIO "
                } else {
                    "GP"
                };
                let speed = if gpio_spi {
                    format!("Up to {} Hz", spi.clock_hz)
                } else {
                    format!("{} Hz", spi.clock_hz)
                };
                ui.label(theme.muted(format!(
                    "{} · SCK {} · MOSI {} · MISO {} · CS {}",
                    speed, pin_label(spi.sck, prefix), pin_label(spi.mosi, prefix),
                    pin_label(spi.miso, prefix), pin_label(spi.cs, prefix)
                )));
                if spi_clock_claimed {
                    ui.label(theme.muted(format!("Set Arduino D{} to Free to use SPI", spi.sck)));
                }
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("spi_mode")
                        .selected_text(format!("Mode {}", self.spi_mode))
                        .show_ui(ui, |ui| {
                            for mode in 0..=3 {
                                ui.selectable_value(
                                    &mut self.spi_mode,
                                    mode,
                                    format!("Mode {mode}"),
                                );
                            }
                        });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.spi_write)
                            .desired_width(160.0)
                            .hint_text("Transmit bytes (hex)"),
                    );
                    if ui
                        .add_enabled(
                            writable && enabled && !spi_clock_claimed,
                            theme.action("Transfer"),
                        )
                        .clicked()
                    {
                        match parse_hex_bytes(&self.spi_write) {
                            Ok(tx) if (1..=usize::from(spi.max_bytes)).contains(&tx.len()) => {
                                let mode = self.spi_mode;
                                self.request(ui.ctx(), "Transferring SPI…", move |client| {
                                    client
                                        .spi_transfer(mode, &tx)
                                        .map(|bytes| Reply::BusRead("SPI", bytes))
                                });
                            }
                            Ok(_) => self.error(format!("Enter 1–{} SPI bytes", spi.max_bytes)),
                            Err(error) => self.error(error),
                        }
                    }
                });
            });
        }
        if let Some(addresses) = bme280 {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(
                    RichText::new("BME280 environmental sensor")
                        .strong()
                        .size(19.0),
                );
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("bme280_address")
                        .selected_text(format!("0x{:02X}", self.bme280_address))
                        .show_ui(ui, |ui| {
                            for address in addresses {
                                ui.selectable_value(
                                    &mut self.bme280_address,
                                    address,
                                    format!("0x{address:02X}"),
                                );
                            }
                        });
                    if ui
                        .add_enabled(writable && enabled, theme.action("Read sensor"))
                        .clicked()
                    {
                        let address = self.bme280_address;
                        self.request(ui.ctx(), "Reading BME280…", move |client| {
                            client
                                .bme280_sample(address)
                                .map(|sample| Reply::Environment(address, sample))
                        });
                    }
                });
                if let Some((address, sample)) = self.bme280_latest
                    && address == self.bme280_address
                {
                    ui.label(format!(
                        "{:.2} °C · {} Pa · {:.3}% RH",
                        f64::from(sample.temperature_centi) / 100.0,
                        sample.pressure_pa,
                        f64::from(sample.humidity_milli) / 1000.0,
                    ));
                }
            });
        }
        if let Some(display) = ssd1306 {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(RichText::new("SSD1306 status display").strong().size(19.0));
                ui.label(theme.muted(format!(
                    "{} × {} · up to {} ASCII characters per line",
                    display.width, display.height, display.max_text
                )));
                egui::ComboBox::from_id_salt("ssd1306_address")
                    .selected_text(format!("0x{:02X}", self.ssd1306_address))
                    .show_ui(ui, |ui| {
                        for address in display.addresses {
                            ui.selectable_value(
                                &mut self.ssd1306_address,
                                address,
                                format!("0x{address:02X}"),
                            );
                        }
                    });
                for (line, hint) in self
                    .ssd1306_lines
                    .iter_mut()
                    .zip(["First line", "Second line"])
                {
                    ui.add(
                        egui::TextEdit::singleline(line)
                            .char_limit(usize::from(display.max_text))
                            .hint_text(hint),
                    );
                }
                if ui
                    .add_enabled(writable && enabled, theme.action("Update display"))
                    .clicked()
                {
                    let address = self.ssd1306_address;
                    let [first, second] = self.ssd1306_lines.clone();
                    self.request(ui.ctx(), "Updating SSD1306…", move |client| {
                        client
                            .ssd1306_show(address, &first, &second)
                            .map(|()| Reply::DisplayUpdated(address))
                    });
                }
            });
        }
        if let Some(pwm) = pwm {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "PWM · {}", pin_label(pwm.pin, gpio_prefix)
                    ))
                    .strong()
                    .size(19.0),
                );
                ui.label(theme.muted(format!(
                    "{} Hz · {}",
                    pwm.frequency_hz,
                    if pwm.active { "Active" } else { "Idle" }
                )));
                if pwm_pin_claimed {
                    ui.label(theme.muted(format!("Set GPIO {} to Unassigned to use PWM", pwm.pin)));
                }
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut self.pwm_duty, 0..=255).text("Duty"));
                    if ui
                        .add_enabled(writable && enabled && !pwm_pin_claimed, theme.action("Apply PWM"))
                        .clicked()
                    {
                        let duty = self.pwm_duty;
                        self.request(ui.ctx(), "Setting PWM…", move |client| {
                            client.pwm_write(duty).map(Reply::Pwm)
                        });
                    }
                });
            });
        }
        if let Some(adc) = adc {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(
                    RichText::new(if is_avr {
                        "Analog input · Arduino A0".to_owned()
                    } else {
                        format!("Analog input · {}", pin_label(adc.pin, "GPIO "))
                    })
                    .strong()
                    .size(19.0),
                );
                let reference = if target == Some(Target::Stm32f100rb) {
                    "VDDA"
                } else if is_stm32 {
                    "VREF+"
                } else if matches!(target, Some(Target::Esp32C3 | Target::Esp32C6))
                    || target.is_some_and(Target::is_xtensa)
                {
                    "Internal ADC"
                } else if adc.reference == 1 {
                    "AVCC"
                } else {
                    "ADC_AVDD"
                };
                ui.label(theme.muted(format!("{}-bit · {reference} reference", adc.bits)));
                if adc_pin_claimed {
                    ui.label(theme.muted(format!("Set GPIO {} to Unassigned to sample ADC", adc.pin)));
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(enabled && !adc_pin_claimed, theme.action("Sample ADC"))
                        .clicked()
                    {
                        self.request(ui.ctx(), "Sampling ADC…", |client| {
                            client.adc_read().map(Reply::Adc)
                        });
                    }
                    if let Some(sample) = self.adc_latest {
                        ui.label(RichText::new(format!("Raw count {sample}")).monospace());
                    }
                });
            });
        }
    }

    fn parse_i2c(&self, write_limit: u8) -> Result<(u8, Vec<u8>), String> {
        let input = self.i2c_address.trim().trim_start_matches("0x");
        let address =
            u8::from_str_radix(input, 16).map_err(|_| "Enter a hexadecimal I²C address")?;
        if !(0x08..=0x77).contains(&address) {
            return Err("I²C address must be in the range 08–77".into());
        }
        let write = parse_hex_bytes(&self.i2c_write)?;
        if write.len() > usize::from(write_limit) || (write.is_empty() && self.i2c_read == 0) {
            return Err("I²C transfer length is outside the device limits".into());
        }
        Ok((address, write))
    }

    fn debugger(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        self.heading(
            ui,
            "Firmware debugger",
            "Attach to a local GDB stub with the matching firmware ELF.",
        );
        let ready = self.worker.is_none();
        theme.card().show(ui, |ui| {
            if self.debugger.is_none() {
                ui.horizontal(|ui| {
                    ui.label("ELF");
                    ui.add(egui::TextEdit::singleline(&mut self.debug_elf).desired_width(410.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Local GDB port");
                    ui.add(egui::TextEdit::singleline(&mut self.debug_port).desired_width(66.0));
                    if ui.add_enabled(ready, theme.action("Attach")).clicked() {
                        let Ok(port @ 1..) = self.debug_port.parse::<u16>() else {
                            self.error("Enter a valid local GDB port");
                            return;
                        };
                        let elf = self.root.join(self.debug_elf.trim());
                        let executable = self.preferences.gdb.clone();
                        self.start(ui.ctx(), "Attaching GDB…", move || {
                            let debugger = Debugger::attach(&executable, &elf, port)?;
                            Ok(Reply::Debugger(
                                Some(debugger),
                                Ok(format!("GDB attached to localhost:{port}")),
                            ))
                        });
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (label, action) in [
                        ("Registers", Action::Registers),
                        ("Backtrace", Action::Backtrace),
                        ("Step instruction", Action::Step),
                        ("Continue", Action::Resume),
                        ("Halt", Action::Pause),
                        ("Detach", Action::Detach),
                    ] {
                        if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
                            self.debug_action(ui.ctx(), action);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.debug_symbol)
                            .desired_width(150.0)
                            .hint_text("Function symbol"),
                    );
                    if ui
                        .add_enabled(ready, theme.action("Add breakpoint"))
                        .clicked()
                    {
                        self.debug_action(ui.ctx(), Action::Break(self.debug_symbol.clone()));
                    }
                });
            }
        });
    }

    fn debug_action(&mut self, context: &egui::Context, action: Action) {
        if let Some(mut debugger) = self.debugger.take() {
            let detach = matches!(action, Action::Detach);
            self.start(context, "Waiting for GDB…", move || {
                let result = debugger.perform(action);
                let closed = detach && result.is_ok();
                let result = if closed {
                    result.map(|_| "GDB detached".into())
                } else {
                    result
                };
                Ok(Reply::Debugger((!closed).then_some(debugger), result))
            });
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        self.heading(
            ui,
            "Preferences",
            "Customize the desktop workspace and compiler paths.",
        );
        let mut apply = false;
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Appearance").strong().size(19.0));
            ui.horizontal(|ui| {
                apply |= ui
                    .selectable_value(&mut self.preferences.light, false, "Dark")
                    .changed();
                apply |= ui
                    .selectable_value(&mut self.preferences.light, true, "Light")
                    .changed();
                ui.label("Accent");
                apply |= ui
                    .color_edit_button_srgb(&mut self.preferences.accent)
                    .changed();
            });
            apply |= ui
                .add(
                    egui::Slider::new(&mut self.preferences.scale, 0.8..=1.35)
                        .text("Interface scale"),
                )
                .changed();
            ui.add(
                egui::Slider::new(&mut self.preferences.editor_size, 12.0..=24.0)
                    .text("Editor font"),
            );
        });
        if apply {
            self.theme()
                .apply(ui.ctx(), self.preferences.light, self.preferences.scale);
        }
        ui.add_space(12.0);
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Toolchain").strong().size(19.0));
            ui.horizontal(|ui| {
                ui.label("Rust compiler");
                ui.text_edit_singleline(&mut self.preferences.rustc);
            });
            ui.horizontal(|ui| {
                ui.label("Clang compiler");
                ui.text_edit_singleline(&mut self.preferences.clang);
            });
            ui.horizontal(|ui| {
                ui.label("AVR-GCC compiler");
                ui.text_edit_singleline(&mut self.preferences.avr_gcc);
                ui.label("Xtensa GCC");
                ui.text_edit_singleline(&mut self.preferences.xtensa_gcc);
                ui.label("ESP32-S3 GCC");
                ui.text_edit_singleline(&mut self.preferences.xtensa_s3_gcc);
            });
            ui.horizontal(|ui| {
                ui.label("GDB");
                ui.text_edit_singleline(&mut self.preferences.gdb);
                ui.label("Addr2line");
                ui.text_edit_singleline(&mut self.preferences.addr2line);
            });
            ui.label(theme.muted("Workspace"));
            ui.label(RichText::new(self.root.display().to_string()).monospace());
            if ui.add(theme.action("Save preferences")).clicked() {
                let directory = self.root.join("build/studio");
                let result = serde_json::to_vec_pretty(&self.preferences)
                    .map_err(|error| error.to_string())
                    .and_then(|data| {
                        fs::create_dir_all(&directory)
                            .and_then(|()| fs::write(directory.join("settings.json"), data))
                            .map_err(|error| error.to_string())
                    });
                match result {
                    Ok(()) => {
                        self.status = "Preferences saved".into();
                        self.log("INFO", "Preferences saved");
                    }
                    Err(error) => self.error(error),
                }
            }
        });
    }
}

impl eframe::App for Studio {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        if let Some(debugger) = &self.debugger {
            let events: Vec<_> = debugger.events().collect();
            for event in events {
                self.log("DEBUG", event);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        if self.worker.is_none() && self.page == Page::Editor {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S))
                && let Err(error) = self.save_source()
            {
                self.error(error);
            }
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::B)) {
                self.build(ctx);
            }
        }
        self.navigation(ctx);
        self.output(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(self.theme().background)
                    .inner_margin(24),
            )
            .show(ctx, |ui| {
                if self.page == Page::Editor {
                    self.editor(ui);
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| match self.page {
                        Page::Device => self.device(ui),
                        Page::Modules => self.modules(ui),
                        Page::Debugger => self.debugger(ui),
                        Page::Settings => self.settings(ui),
                        Page::Editor => unreachable!(),
                    });
                }
            });
        if let Some(id) = self.confirmation {
            egui::Window::new("Remove application")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(format!("Remove application {id} from this device?"));
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            self.confirmation = None;
                        }
                        if ui
                            .add_enabled(
                                self.worker.is_none(),
                                egui::Button::new("Remove application"),
                            )
                            .clicked()
                        {
                            self.confirmation = None;
                            self.request(ctx, "Removing application…", move |client| {
                                client.remove(id).map(|()| Reply::Removed(id))
                            });
                        }
                    });
                });
        }
        self.poll_activity(ctx);
    }
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Free => "Unassigned",
        Mode::Input => "Digital input",
        Mode::Output => "Digital output",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_records_messages_only_between_start_and_stop() {
        let directory = std::env::temp_dir().join(format!("nrios-studio-record-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Studio::new(&context, directory.clone());
        studio.log("INFO", "Before recording");
        studio.toggle_recording();
        let path = studio.recording.as_ref().unwrap().path.clone();
        studio.log("DEVICE", "Application 2 returned 42");
        studio.error("Application 3 raised HardFault");
        studio.toggle_recording();
        studio.log("INFO", "After recording");

        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("Activity recording started"));
        assert!(text.contains("Application 2 returned 42"));
        assert!(text.contains("Application 3 raised HardFault"));
        assert!(text.contains("Activity recording stopped"));
        assert!(!text.contains("Before recording"));
        assert!(!text.contains("After recording"));
        fs::remove_dir_all(directory).unwrap();
    }
}

fn metric(ui: &mut egui::Ui, theme: Theme, label: &str, value: String) {
    theme.card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme.muted(label).size(12.0));
        ui.label(RichText::new(value).strong().size(23.0));
    });
}

fn syntax(source: &str, font: &egui::FontId, base: Color32, theme: Theme) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for line in source.split_inclusive('\n') {
        let (code, comment) = line.split_once("//").unwrap_or((line, ""));
        for word in code.split_inclusive(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            let token = word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            let keyword = matches!(
                token,
                "fn" | "let"
                    | "const"
                    | "pub"
                    | "unsafe"
                    | "extern"
                    | "use"
                    | "if"
                    | "else"
                    | "return"
                    | "void"
                    | "int"
                    | "loop"
                    | "mut"
            );
            job.append(
                token,
                0.0,
                egui::TextFormat {
                    font_id: font.clone(),
                    color: if keyword { theme.accent } else { base },
                    ..Default::default()
                },
            );
            job.append(
                &word[token.len()..],
                0.0,
                egui::TextFormat::simple(font.clone(), base),
            );
        }
        if !comment.is_empty() || code.len() != line.len() {
            job.append(
                "//",
                0.0,
                egui::TextFormat::simple(font.clone(), theme.muted),
            );
            job.append(
                comment,
                0.0,
                egui::TextFormat::simple(font.clone(), theme.muted),
            );
        }
    }
    job
}

fn parse_hex_bytes(input: &str) -> Result<Vec<u8>, &'static str> {
    input
        .split_ascii_whitespace()
        .map(|byte| u8::from_str_radix(byte.trim_start_matches("0x"), 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "Enter write bytes as space-separated hexadecimal values")
}
