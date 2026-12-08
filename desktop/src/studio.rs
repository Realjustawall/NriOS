use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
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
use crate::build_locations::{BuildLocations, Location};
use crate::debugger::{Action, Debugger};
use crate::device::{self, Client, Endpoint, Gpio, Pin, Snapshot};
use crate::firmware::{self, Firmware};
use crate::theme::Theme;

const MAX_SOURCE: u64 = 512 * 1024;
const TASK_POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Editor,
    Device,
    Resources,
    Boards,
    Modules,
    Debugger,
    Settings,
}

const EDITOR_TARGETS: [Target; 12] = [
    Target::Esp32C3,
    Target::Esp32C6,
    Target::Esp32Xtensa,
    Target::Esp32S3,
    Target::Atmega328p,
    Target::Atmega2560,
    Target::Stm32f100rb,
    Target::Stm32f205Qemu,
    Target::Stm32f405,
    Target::Rp2040,
    Target::Rp2350Arm,
    Target::Rp2350Riscv,
];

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
    llvm_objdump: String,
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
            llvm_objdump: "llvm-objdump".into(),
        }
    }
}

struct Log {
    level: &'static str,
    message: String,
}

enum NativeChange {
    Armed(u16, Box<crate::native_debug::Armed>),
    Hit(u16, Box<crate::native_debug::Armed>, crate::debug_source::Source),
    Cleared,
}

enum Reply {
    ApplicationBuild(Box<ApplicationBuild>),
    NativeListing(crate::native_view::Listing),
    DependencyReport(Box<DependencyReport>),
    Firmware(Firmware),
    InstallPlan(crate::install_plan::Plan),
    BackupReport(Vec<String>),
    DetectedBootloader(String, Target),
    Device(Snapshot),
    Autostart(device::Autostart, String),
    ModulePreferences(device::ModulePreferences),
    SavedEnvironment(device::EnvironmentalSample),
    SavedDisplayUpdated,
    Ownership(device::Ownership, Option<device::BusOwnership>),
    Installed(device::App),
    RenameDialog(device::RenameToken),
    Renamed(device::App),
    Removed(u32),
    Run(u32, device::Execution),
    SourceLocation(String),
    ImportedProject(PathBuf),
    Exported(PathBuf),
    Tasks(device::Scheduler, String),
    CrashHistory(Vec<nrios_core::protocol::CrashRecord>),
    PersistedFaults(Option<device::PersistedFaults>),
    AppEvents(Result<Option<crate::event_view::Page>, String>),
    RecoveryInfo(Vec<(u32, u8, u8)>),
    Activity(Result<Option<device::Scheduler>, String>),
    Pins(Vec<Pin>, String),
    BusRead(&'static str, Vec<u8>),
    Pwm(device::Pwm),
    Adc(u16),
    Environment(u8, device::EnvironmentalSample),
    Tmp102(u8, nrios_core::i2c_modules::Temperature),
    Tmp102Preferences(device::Tmp102Preferences),
    DisplayUpdated(u8),
    Debugger(Option<Debugger>, Result<String, String>),
    DebuggerSource(Debugger, Result<crate::debug_source::Source, String>),
    NativeDebugger(Option<Debugger>, Result<NativeChange, String>),
    Ports(Vec<String>),
}

struct ApplicationBuild {
    result: Result<Artifact, String>,
    installed: Option<Result<device::App, String>>,
    locations: Option<BuildLocations>,
}

struct DependencyReport {
    project: crate::project::Project,
    target: Target,
    catalog: String,
    lines: Vec<String>,
}

type JobResult = (Option<Client>, Result<Reply, String>);

pub struct Studio {
    root: PathBuf,
    preferences: Preferences,
    page: Page,
    project_path: String,
    install_plan_path: String,
    install_plan: Option<crate::install_plan::Plan>,
    backup_path: String,
    backup_report: Vec<String>,
    board_layout: Option<crate::boards::Board>,
    board_position: u8,
    bundle_path: String,
    bundle_destination: String,
    recent_projects: Vec<PathBuf>,
    project: Option<crate::project::Project>,
    dependency_draft: Vec<crate::project::Dependency>,
    dependency_catalog: String,
    dependency_report: Option<Box<DependencyReport>>,
    source_path: String,
    open_path: Option<PathBuf>,
    source: String,
    saved: String,
    language: Language,
    spec: Spec,
    follow_device: bool,
    artifact: Option<Artifact>,
    build_locations: Option<BuildLocations>,
    jump_cursor: Option<usize>,
    native_listing: Option<crate::native_view::Listing>,
    package_path: String,
    task_weight: u8,
    task_restarts: u8,
    persisted_faults: Option<device::PersistedFaults>,
    event_view: crate::event_view::View,
    next_event_poll: Option<Instant>,
    event_status: String,
    serial_mode: bool,
    port: String,
    emulator_port: String,
    ports: Vec<String>,
    bootloader_target: Option<(String, Target)>,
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
    save_bme_enabled: bool,
    save_ssd_enabled: bool,
    bme280_latest: Option<(u8, device::EnvironmentalSample)>,
    tmp102_address: u8,
    tmp102_enabled: bool,
    tmp102_latest: Option<(u8, nrios_core::i2c_modules::Temperature)>,
    ssd1306_address: u8,
    ssd1306_lines: [String; 2],
    debugger: Option<Debugger>,
    debug_port: String,
    debug_elf: String,
    debug_file: String,
    debug_line: u32,
    debug_source: Option<crate::debug_source::Source>,
    native_debug_file: usize,
    native_debug_line: u32,
    native_armed: Option<(u16, Box<crate::native_debug::Armed>)>,
    native_preview: Option<(u16, Box<crate::native_debug::Armed>)>,

    debug_symbol: String,
    worker: Option<Receiver<JobResult>>,
    connect_pending: Option<Endpoint>,
    confirmation: Option<u32>,
    rename_dialog: Option<(device::RenameToken, String)>,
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
            project_path: "apps/my-app/nrios-project.json".into(),
            install_plan_path: String::new(),
            install_plan: None,
            backup_path: String::new(),
            backup_report: Vec::new(),
            board_layout: None,
            board_position: 1,
            bundle_path: String::new(),
            bundle_destination: String::new(),
            project: None,
            dependency_draft: Vec::new(),
            dependency_catalog: String::new(),
            dependency_report: None,
            recent_projects: Vec::new(),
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
            follow_device: true,
            artifact: None,
            build_locations: None,
            jump_cursor: None,
            native_listing: None,
            package_path: String::new(),
            task_weight: 1,
            task_restarts: 0,
            persisted_faults: None,
            event_view: crate::event_view::View::default(),
            next_event_poll: None,
            event_status: String::new(),
            serial_mode: true,
            port: String::new(),
            emulator_port: "5555".into(),
            ports: Vec::new(),
            bootloader_target: None,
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
            save_bme_enabled: true,
            save_ssd_enabled: true,
            bme280_latest: None,
            tmp102_address: 0x48,
            tmp102_enabled: true,
            tmp102_latest: None,
            ssd1306_address: 0x3c,
            ssd1306_lines: Default::default(),
            debugger: None,
            debug_port: "3333".into(),
            debug_elf: "target/riscv32imc-unknown-none-elf/release/nrios-esp32c3".into(),
            debug_file: "firmware/src/main.rs".into(),
            debug_line: 1,
            debug_source: None,
            native_debug_file: 0,
            native_debug_line: 1,
            native_armed: None,
            native_preview: None,

            debug_symbol: "main".into(),
            worker: None,
            connect_pending: None,
            confirmation: None,
            rename_dialog: None,
            status: "No device connected".into(),
            logs: VecDeque::new(),
            recording: None,
            next_task_poll: None,
            log_filter: String::new(),
            show_output: true,
        };
        match crate::workspace::load(&studio.root) {
            Ok(paths) => studio.recent_projects = paths,
            Err(error) => studio.log(
                "ERROR",
                format!("Recent projects could not be loaded: {error}"),
            ),
        }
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
            self.persisted_faults = None;
            self.clear_event_session();
            self.endpoint = None;
            self.snapshot = None;
            self.rename_dialog = None;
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
                    Reply::DependencyReport(report) => {
                        self.dependency_report = Some(report);
                        "Read-only dependency report ready".into()
                    }
                    Reply::NativeListing(listing) => {
                        if self.editor_build().is_some_and(|artifact| artifact.native_elf == listing.elf) {
                            self.native_listing = Some(listing);
                            "Inspected the linked native application".into()
                        } else {
                            "The selected build changed; assembly was not shown".into()
                        }
                    }
                    Reply::ApplicationBuild(report) => {
                        let ApplicationBuild { result, installed, locations } = *report;
                        self.build_locations = locations;
                        self.show_output |= self.build_locations.is_some();
                        match result {
                            Err(error) => {
                                self.error(error);
                                return;
                            }
                            Ok(artifact) => {
                                let built = self.accept_build(artifact);
                                match installed {
                                    Some(Ok(app)) => self.accept_install(app),
                                    Some(Err(error)) => {
                                        self.log("BUILD", built);
                                        self.error(error);
                                        return;
                                    }
                                    None => built,
                                }
                            }
                        }
                    }
                    Reply::Firmware(firmware) => {
                        if !firmware.diagnostics.is_empty() {
                            self.log("BUILD", firmware.diagnostics);
                        }
                        firmware.message
                    }
                    Reply::InstallPlan(plan) => {
                        let description = format!("Verified the local {} image. Nothing written to a device.", plan.target.label());
                        self.install_plan = Some(plan);
                        description
                    }
                    Reply::BackupReport(lines) => {
                        self.backup_report = lines;
                        "Native-app backup report ready".into()
                    }
                    Reply::DetectedBootloader(port, target) => {
                        self.bootloader_target = Some((port, target));
                        format!(
                            "Bootloader identified {}. No firmware was written.",
                            target.label()
                        )
                    }
                    Reply::Device(snapshot) => {
                        if let Some(endpoint) = self.connect_pending.take() {
                            self.rename_dialog = None;
                            self.task_weight = snapshot.kernel.map_or(1, |caps| caps.min_weight);
                            self.task_restarts = 0;
                            self.persisted_faults = None;
                            self.clear_event_session();
                            self.tmp102_latest = None;
                            let tmp102 = snapshot.tmp102_preferences.map(|saved| saved.profile).unwrap_or_default();
                            self.tmp102_address = tmp102.address;
                            self.tmp102_enabled = tmp102.enabled;
                            if let Some(profile) = snapshot.module_preferences {
                                self.use_module_preferences(profile);
                            }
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
                    Reply::ModulePreferences(profile) => {
                        self.use_module_preferences(profile);
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.module_preferences = Some(profile);
                        }
                        format!(
                            "Saved device module settings · generation {}",
                            profile.generation
                        )
                    }
                    Reply::SavedEnvironment(sample) => format!(
                        "Saved BME280: {:.2} °C · {} Pa · {:.3}% RH",
                        f64::from(sample.temperature_centi) / 100.0,
                        sample.pressure_pa,
                        f64::from(sample.humidity_milli) / 1000.0,
                    ),
                    Reply::SavedDisplayUpdated => "Updated the saved SSD1306".into(),
                    Reply::Ownership(owners, buses) => {
                        let count = owners.pins.len();
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.ownership = Some(owners);
                            snapshot.bus_ownership = buses;
                        }
                        format!("Refreshed ownership for {count} GPIOs and available buses")
                    }
                    Reply::Autostart(plan, message) => {
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.autostart = Some(plan);
                        }
                        message
                    }
                    Reply::Installed(app) => self.accept_install(app),
                    Reply::RenameDialog(token) => {
                        let name = token.app.name.clone();
                        self.rename_dialog = Some((token, name));
                        "Verified installed revision; enter its new name".into()
                    }
                    Reply::Renamed(app) => {
                        let message = format!("Renamed application {} to {}", app.id, app.name);
                        self.accept_install(app);
                        message
                    }
                    Reply::Removed(id) => {
                        if let Some(snapshot) = &mut self.snapshot {
                            if let Some(plan) = &mut snapshot.autostart {
                                plan.forget(id);
                            }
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
                    Reply::ImportedProject(path) => match self.open_project_at(&path, false) {
                        Ok(()) => format!("Imported editable source project: {}", path.display()),
                        Err(error) => format!("Imported source to {}. Could not open: {error}", path.display()),
                    },
                    Reply::Exported(path) => format!("Exported native package: {}", path.display()),
                    Reply::Tasks(scheduler, message) => {
                        self.update_scheduler(scheduler);
                        message
                    }
                    Reply::RecoveryInfo(rows) => {
                        for (id, limit, attempts) in &rows {
                            self.log(
                                "RECOVERY",
                                format!(
                                    "Application {id} · {attempts}/{limit} fault restarts attempted"
                                ),
                            );
                        }
                        format!("Read recovery status for {} tasks", rows.len())
                    }
                    Reply::AppEvents(result) => {
                        if self.next_event_poll.is_some() {
                            match result {
                                Ok(Some(page)) => {
                                    if self.recording.is_some() {
                                        if page.reset {
                                            self.log("APP", "Device event stream restarted");
                                        }
                                        if page.dropped > 0 {
                                            self.log("APP", format!("Device event ring skipped {} entries", page.dropped));
                                        }
                                        for event in &page.rows {
                                            self.log("APP", format!(
                                                "boot {:016x} · #{} · {} ms · app {} v{} · value {}",
                                                page.cursor.epoch, event.sequence, event.uptime_ms, event.app_id, event.version, event.value
                                            ));
                                        }
                                    }
                                    self.event_view.accept(page);
                                    self.event_status = if self.event_view.stopped {
                                        self.next_event_poll = None;
                                        "Event sequence exhausted. Reconnect after an authorized device restart.".into()
                                    } else {
                                        "Watching device events".into()
                                    };
                                }
                                Ok(None) => {
                                    self.next_event_poll = None;
                                    self.event_status = "Live app events are unavailable on this firmware.".into();
                                }
                                Err(error) => {
                                    self.next_event_poll = None;
                                    self.event_status = format!("Event capture stopped: {error}");
                                }
                            }
                        }
                        String::new()
                    }
                    Reply::PersistedFaults(report) => {
                        let description = match &report {
                            Some(report) => format!("Read {} saved application faults", report.entries.len()),
                            None => "Persistent fault logging is unavailable on this device image".into(),
                        };
                        self.persisted_faults = report;
                        description
                    }
                    Reply::CrashHistory(records) => {
                        for record in &records {
                            let reason = if record.kind == 2 {
                                "Budget exceeded"
                            } else {
                                "RISC-V trap"
                            };
                            self.log(
                                "FAULT",
                                format!(
                                    "#{}, app {} · {reason} · cause {} · PC {:#010x} · {} slices",
                                    record.sequence,
                                    record.app_id,
                                    record.cause,
                                    record.pc,
                                    record.quanta
                                ),
                            );
                        }
                        format!("Read {} recent kernel faults", records.len())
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
                    Reply::Tmp102Preferences(saved) => {
                        if let Some(snapshot) = &mut self.snapshot {
                            snapshot.tmp102_preferences = Some(saved);
                        }
                        self.tmp102_latest = None;
                        format!("TMP102 preferences saved · revision {}", saved.generation)
                    }
                    Reply::Tmp102(address, sample) => {
                        self.tmp102_latest = Some((address, sample));
                        format!("TMP102 at 0x{address:02X} sampled")
                    }
                    Reply::DisplayUpdated(address) => format!("SSD1306 at 0x{address:02X} updated"),
                    Reply::Adc(value) => {
                        self.adc_latest = Some(value);
                        format!("ADC raw sample {value}")
                    }
                    Reply::NativeDebugger(debugger, change) => {
                        self.debugger = debugger;
                        match change {
                            Ok(NativeChange::Armed(port, armed)) => {
                                self.native_armed = Some((port, armed));
                                "Native dispatch hook armed. Continue and start the selected app separately.".into()
                            }
                            Ok(NativeChange::Hit(port, armed, source)) => {
                                self.native_preview = Some((port, armed));
                                let label = format!("Paused in verified app · {}:{}", source.relative.display(), source.line);
                                self.debug_source = Some(source);
                                label
                            }
                            Ok(NativeChange::Cleared) => "Native dispatch hook cleared".into(),
                            Err(error) => {
                                self.error(error);
                                return;
                            }
                        }
                    }
                    Reply::DebuggerSource(debugger, result) => {
                        self.debugger = Some(debugger);
                        match result {
                            Ok(source) => {
                                self.native_preview = None;
                                let label = format!("Paused source · {}:{}", source.relative.display(), source.line);
                                self.debug_source = Some(source);
                                label
                            }
                            Err(error) => {
                                self.error(error);
                                return;
                            }
                        }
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
                if message.is_empty() { return; }
                self.status = message.clone();
                self.log("INFO", message);
            }
        }
    }

    fn accept_build(&mut self, artifact: Artifact) -> String {
        if !artifact.diagnostics.is_empty() {
            self.log("BUILD", artifact.diagnostics.clone());
        }
        let message = format!(
            "Built {} bytes of native code · {}",
            artifact.code_bytes,
            artifact.path.display()
        );
        self.native_listing = None;
        self.artifact = Some(artifact);
        message
    }

    fn accept_install(&mut self, app: device::App) -> String {
        let message = format!(
            "Installed {} · version {} · ID {}",
            app.name, app.version, app.id
        );
        if let Some(snapshot) = &mut self.snapshot {
            if let Some(plan) = &mut snapshot.autostart {
                plan.forget(app.id);
            }
            snapshot.apps.retain(|entry| entry.id != app.id);
            snapshot.apps.push(app);
            snapshot.apps.sort_by_key(|entry| entry.id);
        }
        message
    }

    fn file_language(&self, path: &std::path::Path) -> Option<Language> {
        if let Some(project) = &self.project {
            project
                .files
                .iter()
                .find(|file| file.path == path)
                .map(|file| file.language)
        } else {
            Language::from_path(path)
        }
    }

    fn project_metadata_dirty(&self) -> bool {
        self.project
            .as_ref()
            .is_some_and(|project| project.spec(self.spec.target) != self.spec || project.dependencies() != self.dependency_draft)
    }

    fn open_project(&mut self, create: bool) -> Result<(), String> {
        if self.project_path.trim().is_empty() {
            return Err("Enter the project manifest path".into());
        }
        let path = self.root.join(self.project_path.trim());
        self.open_project_at(&path, create)
    }

    fn open_project_at(&mut self, path: &std::path::Path, create: bool) -> Result<(), String> {
        if self.source != self.saved || self.project_metadata_dirty() {
            return Err("Save the source and project metadata before switching projects".into());
        }
        let project = if create {
            build::validate(&self.spec)?;
            crate::project::Project::create_example(path, &self.spec)?
        } else {
            crate::project::Project::load(path)?
        };
        let first = &project.files[0];
        let source = Self::read_project_source(&first.path)?;
        let spec = project.spec(self.spec.target);
        self.project_path = project.path.to_string_lossy().into_owned();
        match crate::workspace::remember(&self.root, &project.path) {
            Ok(paths) => self.recent_projects = paths,
            Err(error) => {
                crate::workspace::promote(&mut self.recent_projects, &project.path);
                self.log(
                    "ERROR",
                    format!("Recent projects could not be saved: {error}"),
                );
            }
        }
        self.source_path = first.path.to_string_lossy().into_owned();
        self.open_path = Some(first.path.clone());
        self.language = first.language;
        self.saved = source.clone();
        self.source = source;
        self.spec = spec;
        self.dependency_draft = project.dependencies().to_vec();
        self.dependency_catalog.clear();
        self.dependency_report = None;
        self.project = Some(project);
        self.artifact = None;
        self.status = "Project opened".into();
        Ok(())
    }

    fn transfer_project(&mut self, ctx: &egui::Context, export: bool) {
        if self.source != self.saved || self.project_metadata_dirty() {
            self.error("Save your source and project metadata first");
            return;
        }
        if self.bundle_path.trim().is_empty() {
            self.error("Enter the .nrproj source bundle path");
            return;
        }
        let bundle = self.root.join(self.bundle_path.trim());
        if export {
            let Some(project) = self.project.clone() else { return };
            self.start(ctx, "Exporting project sources…", move || {
                crate::project::export_bundle(&project, &bundle)?;
                Ok(Reply::SourceLocation(format!("Exported source bundle: {}", bundle.display())))
            });
        } else {
            if self.bundle_destination.trim().is_empty() {
                self.error("Enter a new project directory");
                return;
            }
            let destination = self.root.join(self.bundle_destination.trim());
            self.start(ctx, "Importing project sources…", move || {
                let project = crate::project::import_bundle(&bundle, &destination)?;
                Ok(Reply::ImportedProject(project.path))
            });
        }
    }

    fn read_project_source(path: &std::path::Path) -> Result<String, String> {
        let mut source = String::new();
        fs::File::open(path)
            .and_then(|file| file.take(MAX_SOURCE + 1).read_to_string(&mut source))
            .map_err(|error| error.to_string())?;
        if source.len() as u64 > MAX_SOURCE {
            return Err("Project file exceeds the 512 KiB editor limit".into());
        }
        Ok(source)
    }

    fn open_project_file(&mut self, index: usize) -> Result<(), String> {
        if self.source != self.saved {
            return Err("Save the current source before switching files".into());
        }
        let file = self
            .project
            .as_ref()
            .and_then(|project| project.files.get(index))
            .ok_or("Project file no longer exists")?;
        let source = Self::read_project_source(&file.path)?;
        self.source_path = file.path.to_string_lossy().into_owned();
        self.open_path = Some(file.path.clone());
        self.language = file.language;
        self.saved = source.clone();
        self.source = source;
        self.artifact = None;
        self.status = format!("Opened {}", file.label);
        Ok(())
    }

    fn resolved_path(&self) -> PathBuf {
        self.root.join(self.source_path.trim())
    }

    fn open_source(&mut self) -> Result<(), String> {
        if self.source != self.saved {
            return Err("Save the current source before opening another file".into());
        }
        let path = self.resolved_path();
        let language = self
            .file_language(&path)
            .ok_or("Choose a Rust, C, C++, or Assembly source file")?;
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
        let language = self
            .file_language(&path)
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

    fn probed_target(&self) -> Option<Target> {
        self.bootloader_target
            .as_ref()
            .filter(|(port, _)| self.serial_mode && port == self.port.trim())
            .map(|(_, target)| *target)
    }

    fn selected_target(&self) -> Result<Target, &'static str> {
        match self.snapshot.as_ref().filter(|_| self.follow_device) {
            Some(device) => device.info.target().ok_or(
                "The connected processor or ABI is not supported. Select a manual target to build offline.",
            ),
            None => Ok(if self.follow_device {
                self.probed_target().unwrap_or(self.spec.target)
            } else {
                self.spec.target
            }),
        }
    }

    fn editor_target(&self) -> Result<(Target, u16), &'static str> {
        let target = self.selected_target()?;
        let maximum = target.limits().1 as u16;
        let device = self.snapshot.as_ref().filter(|_| self.follow_device);
        let limit = device.map_or(maximum, |device| maximum.min(device.info.stack_bytes));
        let aligned_limit = limit - limit % 16;
        if aligned_limit < 16 {
            return Err("The connected device does not advertise an application stack.");
        }
        Ok((target, aligned_limit))
    }

    fn editor_spec(&self) -> Result<Spec, &'static str> {
        let (target, stack_limit) = self.editor_target()?;
        if self.project.is_some() && self.spec.stack > stack_limit {
            return Err("Project stack budget exceeds the selected device limit");
        }
        Ok(Spec {
            target,
            stack: self.spec.stack.min(stack_limit),
            ..self.spec.clone()
        })
    }

    #[cfg(test)]
    pub(crate) fn detected_build_target(snapshot: Snapshot) -> Target {
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Self::new(&context, PathBuf::new());
        studio.snapshot = Some(snapshot);
        studio.editor_spec().unwrap().target
    }

    fn editor_build(&self) -> Option<&Artifact> {
        if self.source != self.saved || self.project_metadata_dirty() {
            return None;
        }
        let spec = self.editor_spec().ok()?;
        self.artifact.as_ref().filter(|artifact| crate::native_view::matches_editor(artifact, &spec))
    }

    #[cfg(test)]
    pub(crate) fn assert_native_listing_render(root: &std::path::Path, spec: Spec, artifact: Artifact,
                                              listing: crate::native_view::Listing) {
        use egui::epaint::Shape;
        fn contains(shape: &Shape, needle: &str) -> bool {
            match shape {
                Shape::Text(text) => text.galley.text().contains(needle),
                Shape::Vec(children) => children.iter().any(|child| contains(child, needle)),
                _ => false,
            }
        }
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Self::new(&context, root.to_owned());
        studio.follow_device = false;
        studio.spec = spec;
        studio.artifact = Some(artifact);
        studio.native_listing = Some(listing);
        assert!(studio.editor_build().is_some());
        let output = context.egui_ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.native_listing(ui));
        });
        assert!(output.shapes.iter().any(|shape| contains(&shape.shape, "Linked application assembly")));
        studio.spec.version += 1;
        assert!(studio.editor_build().is_none());
    }

    fn inspect_editor_build(&mut self, ctx: &egui::Context) {
        let Some(artifact) = self.editor_build().cloned() else { return };
        let tools = self.build_tools();
        let llvm_objdump = self.preferences.llvm_objdump.clone();
        self.native_listing = None;
        self.start(ctx, "Reading native instructions…", move || {
            crate::native_view::inspect(&artifact, &tools, &llvm_objdump).map(Reply::NativeListing)
        });
    }

    fn native_listing(&self, ui: &mut egui::Ui) {
        let Some(listing) = &self.native_listing else { return };
        if !self.editor_build().is_some_and(|artifact| artifact.native_elf == listing.elf) {
            return;
        }
        egui::CollapsingHeader::new("Linked application assembly").default_open(true).show(ui, |ui| {
            ui.label(&listing.caption);
            ui.label(self.theme().muted(
                "Local build only. Offsets are relative to the application, not device addresses.                  Debug locations are shown when available; this is not recovered source code.",
            ));
            if ui.button("Copy assembly").clicked() {
                ui.ctx().copy_text(listing.instructions.clone());
            }
            egui::ScrollArea::both().id_salt("native-assembly").max_height(280.0).show(ui, |ui| {
                let mut assembly = listing.instructions.as_str();
                ui.add(egui::TextEdit::multiline(&mut assembly).code_editor().desired_width(f32::INFINITY));
            });
        });
    }

    fn can_install_editor_build(&self) -> bool {
        if self.project_metadata_dirty() { return false; }
        self.snapshot
            .as_ref()
            .zip(self.artifact.as_ref())
            .is_some_and(|(device, app)| {
                device.info.target() == Some(app.target)
                    && self
                        .editor_spec()
                        .is_ok_and(|spec| app.target == spec.target)
                    && device.info.slots > 0
                    && !device.app_flash_locked()
                    && !device.security.is_some_and(|policy| policy.signed)
            })
    }

    fn build(&mut self, ctx: &egui::Context) {
        self.compile_application(ctx, false);
    }

    fn can_deploy_project(&self) -> bool {
        self.project.is_some()
            && self.snapshot.as_ref().is_some_and(|snapshot| {
                self.editor_spec()
                    .is_ok_and(|spec| build::supports_project(spec.target)
                        && snapshot.info.target() == Some(spec.target))
                    && snapshot.info.slots > 0
                    && !snapshot.app_flash_locked()
                    && !snapshot.security.is_some_and(|policy| policy.signed)
            })
    }

    fn compile_application(&mut self, ctx: &egui::Context, deploy: bool) {
        if deploy && !self.can_deploy_project() {
            self.error("Connect a writable device matching the project before deploying");
            return;
        }
        self.artifact = None;
        self.build_locations = None;
        self.jump_cursor = None;
        let spec = match self.editor_spec() {
            Ok(spec) => spec,
            Err(error) => {
                self.error(error);
                return;
            }
        };
        if self.project_metadata_dirty() {
            self.error("Save the project metadata before building");
            return;
        }
        if let Some(language) = Language::from_path(&self.resolved_path())
            && !language.supported_on(spec.target)
        {
            self.error(format!(
                "{} apps are not supported on {}. Use C, C++, or Assembly.",
                language.label(),
                spec.target.label()
            ));
            return;
        }
        let path = match self.save_source() {
            Ok(path) => path,
            Err(error) => {
                self.error(error);
                return;
            }
        };
        let project = self.project.clone();
        let root = self.root.clone();
        let language = self.language;
        let tools = self.build_tools();
        let status = format!("Compiling for {}…", spec.target.label());
        let deploy_project = project.clone();
        let compile = move || {
            let capture = BuildLocations::capture(project.as_ref(), &path, spec.target);
            let result = if let Some(project) = &project {
                build::build_project(&root, project, &spec, &tools)
            } else {
                build::build(&root, &path, language, &spec, &tools)
            };
            let output = result.as_ref().map_or_else(String::as_str, |artifact| artifact.diagnostics.as_str());
            let locations = capture.and_then(|capture| capture.prepare(output));
            Box::new(ApplicationBuild { result, installed: None, locations })
        };
        if deploy {
            self.request(ctx, &status, move |client| {
                let mut report = compile();
                if let Ok(artifact) = &report.result {
                    let project = deploy_project.ok_or("No Studio project selected")?;
                    report.installed = Some(client.deploy_project(&artifact.payload, &project));
                }
                Ok(Reply::ApplicationBuild(report))
            });
        } else {
            self.start(ctx, &status, move || Ok(Reply::ApplicationBuild(compile())));
        }
    }

    fn location_context_current(&self) -> bool {
        self.source == self.saved
            && self.open_path.as_ref() == Some(&self.resolved_path())
            && !self.project_metadata_dirty()
            && self.editor_spec().ok().is_some_and(|spec| {
                self.build_locations.as_ref().is_some_and(|locations| {
                    locations.matches_editor(self.project.as_ref(), self.open_path.as_deref(), spec.target)
                })
            })
    }

    fn jump_to_build_location(&mut self, location: Location) -> Result<(), String> {
        if !self.location_context_current() {
            return Err("Save the current source and rebuild before opening this location".into());
        }
        let locations = self.build_locations.as_ref().ok_or("No compiler locations")?;
        let (path, source, cursor) = locations.open(location)?;
        let language = self.file_language(&path).ok_or("Diagnostic target is not an editor source")?;
        if self.project.is_some() {
            self.source_path = path.to_string_lossy().into_owned();
            self.open_path = Some(path);
        }
        self.language = language;
        self.saved = source.clone();
        self.source = source;
        self.jump_cursor = Some(cursor);
        self.page = Page::Editor;
        self.status = format!("Compiler location: {}", locations.label(location));
        Ok(())
    }

    fn build_tools(&self) -> Tools {
        Tools {
            rustc: self.preferences.rustc.clone(),
            clang: self.preferences.clang.clone(),
            avr_gcc: self.preferences.avr_gcc.clone(),
            xtensa_gcc: self.preferences.xtensa_gcc.clone(),
            xtensa_s3_gcc: self.preferences.xtensa_s3_gcc.clone(),
        }
    }

    fn build_firmware(&mut self, ctx: &egui::Context) {
        let target = match self.selected_target() {
            Ok(target) => target,
            Err(error) => {
                self.error(error);
                return;
            }
        };
        let root = self.root.clone();
        let tools = self.build_tools();
        let status = format!("Building system firmware for {}…", target.label());
        self.start(ctx, &status, move || {
            firmware::build(&root, target, &tools).map(Reply::Firmware)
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
        if self.can_install_editor_build()
            && let Some(artifact) = &self.artifact
        {
            let payload = artifact.payload.clone();
            let project = self.project.clone();
            self.request(ctx, "Installing native application…", move |client| {
                if let Some(project) = project {
                    client.deploy_project(&payload, &project).map(Reply::Installed)
                } else {
                    client.install_checked(&payload).map(Reply::Installed)
                }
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
            let location = client
                .last_fault_location()?
                .ok_or("The device has no application-relative location for the last fault")?;
            let source = artifact
                .fault_source(location, &addr2line)?
                .ok_or("No matching source line in the current build's debug ELF")?;
            Ok(Reply::SourceLocation(format!(
                "Application {} · {source}",
                location.app_id
            )))
        });
    }

    fn export_package(&mut self, ctx: &egui::Context, id: u32) {
        let directory = self.root.join("build/exports");
        self.request(ctx, "Exporting native package…", move |client| {
            let bytes = client.export_package(id)?;
            let version = u32::from_le_bytes(bytes[12..16].try_into().expect("validated package"));
            let path = write_export(&directory, id, version, &bytes)?;
            Ok(Reply::Exported(path))
        });
    }

    fn install_package(&mut self, ctx: &egui::Context) {
        let path = self.root.join(self.package_path.trim());
        self.request(
            ctx,
            "Validating and installing application package…",
            move |client| {
                use nrios_core::package::MAX_INSTALL;
                use std::io::Read;
                let mut payload = Vec::with_capacity(MAX_INSTALL);
                fs::File::open(&path)
                    .map_err(|error| error.to_string())?
                    .take(MAX_INSTALL as u64 + 1)
                    .read_to_end(&mut payload)
                    .map_err(|error| error.to_string())?;
                client.install_checked(&payload).map(Reply::Installed)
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
        if self.worker.is_some() || self.debugger.is_some()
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

    fn clear_event_session(&mut self) {
        self.next_event_poll = None;
        self.event_view = crate::event_view::View::default();
        self.event_status.clear();
    }

    fn poll_app_events(&mut self, ctx: &egui::Context) {
        let Some(next) = self.next_event_poll else { return };
        // One small page per interval, only after this frame's foreground actions.
        if self.worker.is_some() || self.debugger.is_some() {
            return;
        }
        let delay = next.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        let Some(mut client) = self.client.take() else {
            self.next_event_poll = None;
            self.event_status = "Device connection is unavailable.".into();
            return;
        };
        self.next_event_poll = Some(Instant::now() + std::time::Duration::from_millis(180));
        let cursor = self.event_view.cursor;
        self.start_job(ctx, None, move || {
            let result = client.app_events(cursor);
            (Some(client), Ok(Reply::AppEvents(result)))
        });
    }

    fn app_event_panel(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        ui.collapsing("Live application events", |ui| {
            ui.label(theme.muted("Numeric events volunteered by apps on this boot. The device buffer is bounded and not a complete log."));
            ui.horizontal_wrapped(|ui| {
                if self.next_event_poll.is_some() {
                    if ui.button("Stop event capture").clicked() {
                        self.next_event_poll = None;
                        self.event_status = "Event capture stopped".into();
                    }
                } else if ui.add_enabled(self.worker.is_none(), egui::Button::new("Watch app events")).clicked() {
                    self.next_event_poll = Some(Instant::now());
                    self.event_status = "Checking the app event stream…".into();
                }
                ui.label("App ID (0 = all)");
                ui.add(egui::DragValue::new(&mut self.event_view.filtered_id));
            });
            ui.label(theme.muted(&self.event_status));
            if self.event_view.lost != 0 {
                ui.label(format!("{} events across all apps were overwritten before reading.", self.event_view.lost));
            }
            if self.event_view.resets != 0 {
                ui.label("Device stream restarted. Showing only the current boot.");
            }
            egui::ScrollArea::vertical().id_salt("app-event-stream").max_height(240.0).show(ui, |ui| {
                for event in self.event_view.visible() {
                    ui.label(format!("#{} · {} ms · app {} v{} · value {}", event.sequence,
                        event.uptime_ms, event.app_id, event.version, event.value));
                }
            });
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
                    (Page::Resources, "Resources & storage"),
                    (Page::Boards, "Board pin map"),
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
                    if self.location_context_current() && let Some(locations) = &self.build_locations {
                        let mut selected = None;
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme.muted("Compiler locations"));
                            for &point in &locations.points {
                                if ui.add(egui::Button::new(locations.label(point)).small()).on_hover_text("Open the verified source at this line").clicked() {
                                    selected = Some(point);
                                }
                            }
                        });
                        if let Some(point) = selected && let Err(error) = self.jump_to_build_location(point) {
                            self.error(error);
                        }
                    }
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

    fn project_task_state(&self, saved: &Spec) -> Result<Option<u8>, String> {
        if self.project_metadata_dirty() {
            return Err("Save the project metadata before controlling the installed app".into());
        }
        let snapshot = self.snapshot.as_ref().ok_or("Connect a device first")?;
        device::check_project_target(snapshot.info, saved.target)?;
        if snapshot.kernel.is_none() {
            return Err("This firmware does not advertise RV32 task controls".into());
        }
        device::check_project_app(&snapshot.apps, saved.id, &saved.name, saved.version)?;
        snapshot.scheduler.as_ref().map(|scheduler| scheduler.state_of(saved.id))
            .ok_or_else(|| "Task state is unavailable on the device".into())
    }

    fn project_task_controls(&mut self, ui: &mut egui::Ui, mut saved: Spec) {
        use device::ProjectTaskAction::{Pause, Resume, Start, Stop};

        let available = self.selected_target().map_err(str::to_owned).and_then(|target| {
            saved.target = target;
            self.project_task_state(&saved)
        });
        let mut selected = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("Installed app");
            for action in [Start, Pause, Resume, Stop] {
                let enabled = self.endpoint.is_some()
                    && available.as_ref().is_ok_and(|state| action.available(*state));
                let button = ui.add_enabled(enabled, egui::Button::new(action.label()));
                if button
                    .on_disabled_hover_text(available.as_ref().err().map(String::as_str)
                        .unwrap_or("Unavailable for the last reported task state; refresh device status"))
                    .on_hover_text("Controls the installed version only; unsaved source is not uploaded.")
                    .clicked()
                {
                    selected = Some(action);
                }
            }
        });
        if let Some(action) = selected {
            self.request(ui.ctx(), "Checking installed project and updating task…", move |client| {
                let scheduler = client.control_project_task(&saved, action)?;
                let state = scheduler.tasks.iter().find(|task| task.id == saved.id)
                    .map_or("No tracked task", device::Task::state_name);
                let message = format!("{} · application {} · {state}", action.label(), saved.id);
                Ok(Reply::Tasks(scheduler, message))
            });
        }
    }

    fn project_dependencies(&mut self, ui: &mut egui::Ui) -> bool {
        use crate::project::{Dependency, MAX_DEPENDENCIES};
        let theme = self.theme();
        let mut changed = false;
        ui.collapsing("Direct app dependencies", |ui| {
            ui.label(theme.muted("Studio checks these on each project deployment. This does not add firmware or raw package enforcement."));
            let mut remove = None;
            let apps = self.snapshot.as_ref().map(|snapshot| &snapshot.apps);
            for (index, dependency) in self.dependency_draft.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("App ID");
                        changed |= ui.add(egui::DragValue::new(&mut dependency.id).range(1..=u32::MAX)).changed();
                        ui.label("Min v");
                        changed |= ui.add(egui::DragValue::new(&mut dependency.min_version).range(1..=u32::MAX)).changed();
                        let mut bounded = dependency.max_version.is_some();
                        if ui.checkbox(&mut bounded, "Max v").changed() {
                            dependency.max_version = bounded.then_some(dependency.min_version);
                            changed = true;
                        }
                        if let Some(maximum) = &mut dependency.max_version {
                            changed |= ui.add(egui::DragValue::new(maximum).range(1..=u32::MAX)).changed();
                        }
                        if ui.button("Remove dependency").clicked() { remove = Some(index); }
                    });
                    let status = match apps {
                        Some(apps) => match crate::project::check_dependencies(self.spec.id, std::slice::from_ref(dependency), apps) {
                            Ok(()) => format!("{} · satisfied on last device read", dependency.requirement()),
                            Err(error) => error,
                        },
                        None => "Connect a device to check installed versions.".into(),
                    };
                    ui.label(theme.muted(status));
                });
            }
            if let Some(index) = remove {
                self.dependency_draft.remove(index);
                changed = true;
            }
            if ui.add_enabled(self.dependency_draft.len() < MAX_DEPENDENCIES, egui::Button::new("Add dependency")).clicked() {
                let id = (1..=MAX_DEPENDENCIES as u32 + 1)
                    .find(|id| *id != self.spec.id && !self.dependency_draft.iter().any(|entry| entry.id == *id))
                    .expect("bounded dependency list has a free placeholder ID");
                self.dependency_draft.push(Dependency { id, min_version: 1, max_version: None });
                changed = true;
            }
        });
        changed
    }

    fn dependency_preflight(&mut self, ui: &mut egui::Ui, target: Option<Target>) {
        let theme = self.theme();
        ui.collapsing("Transitive dependency preflight", |ui| {
            ui.label(theme.muted("Choose a local schema-1 dependency catalog JSON for the saved project. The plan never installs, updates or removes apps."));
            if ui.add(egui::TextEdit::singleline(&mut self.dependency_catalog)
                .hint_text("Local dependency catalog path").desired_width(330.0)).changed()
            {
                self.dependency_report = None;
            }
            let dirty = self.project_metadata_dirty();
            let ready = self.worker.is_none() && !dirty && target.is_some()
                && !self.dependency_catalog.trim().is_empty();
            if dirty {
                ui.label(theme.muted("Save the project metadata before checking the plan."));
            }
            let mut action = None;
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(ready, egui::Button::new("Plan offline")).clicked() {
                    action = Some(false);
                }
                if ui.add_enabled(ready && self.client.is_some(), egui::Button::new("Plan with installed revisions")).clicked() {
                    action = Some(true);
                }
            });
            if let Some(online) = action
                && let (Some(project), Some(target)) = (self.project.clone(), target)
            {
                self.dependency_report = None;
                let catalog = self.dependency_catalog.trim().to_owned();
                let path = self.root.join(&catalog);
                let inspect = move |client: Option<&mut Client>| {
                    if crate::project::Project::load(&project.path)? != project {
                        return Err("Project changed on disk; reopen it before planning".into());
                    }
                    let plan = crate::dependency_plan::read_plan(&project, target, &path)?;
                    let inventory = client.map(|client| crate::dependency_plan::inventory(client, target)).transpose()?;
                    Ok(Reply::DependencyReport(Box::new(DependencyReport {
                        project, target, catalog, lines: plan.lines(inventory.as_deref()),
                    })))
                };
                if online {
                    self.request(ui.ctx(), "Reading installed revisions for the plan…", move |client| inspect(Some(client)));
                } else {
                    self.start(ui.ctx(), "Checking local dependency declarations…", move || inspect(None));
                }
            }
            if let Some(report) = &self.dependency_report
                && Some(report.target) == target && Some(&report.project) == self.project.as_ref()
                && report.catalog == self.dependency_catalog.trim() && !dirty
            {
                ui.label(theme.muted("Last check only. Re-run after catalog or device changes."));
                egui::ScrollArea::vertical().id_salt("dependency-plan").max_height(240.0).show(ui, |ui| {
                    for line in &report.lines {
                        ui.label(line);
                    }
                });
            }
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        let target_profile = self.editor_target().ok();
        let editor_target = self.selected_target().ok();
        let caption = self.editor_spec().map_or_else(
            |error| error.to_owned(),
            |spec| {
                format!(
                    "{} · Native ABI {}",
                    spec.target.label(),
                    nrios_core::package::ABI
                )
            },
        );
        self.heading(ui, "Code editor", caption);
        let enabled = self.worker.is_none();
        let mut changed = false;
        ui.add_enabled_ui(enabled, |ui| {
            theme.card().show(ui, |ui| {
                let mut recent = None;
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.project_path)
                        .hint_text("C/C++ project manifest path").desired_width(270.0));
                    if ui.button("Open project").clicked() && let Err(error) = self.open_project(false) {
                        self.error(error);
                    }
                    if ui.button("New C/C++ project").clicked() && let Err(error) = self.open_project(true) {
                        self.error(error);
                    }
                    ui.add_enabled_ui(!self.recent_projects.is_empty(), |ui| {
                        ui.menu_button("Recent projects", |ui| {
                            for manifest in &self.recent_projects {
                                let active = self.project.as_ref().is_some_and(|p| &p.path == manifest);
                                let label = manifest.strip_prefix(&self.root).unwrap_or(manifest).display();
                                if ui.selectable_label(active, label.to_string()).clicked() {
                                    if !active {
                                        recent = Some(manifest.clone());
                                    }
                                    ui.close();
                                }
                            }
                        });
                    });
                    if self.project.is_some() && ui.button("Close project").clicked() {
                        if self.source != self.saved || self.project_metadata_dirty() {
                            self.error("Save source and metadata before closing the project");
                        } else {
                            self.project = None;
                            self.artifact = None;
                        }
                    }
                });
                if let Some(manifest) = recent && let Err(error) = self.open_project_at(&manifest, false) {
                    self.error(error);
                }
                ui.collapsing("Transfer project sources", |ui| {
                    ui.label(theme.muted("Only declared source and headers. Import does not build or install anything."));
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.bundle_path)
                            .hint_text("Source bundle (.nrproj)").desired_width(240.0));
                        if ui.add_enabled(self.project.is_some(), egui::Button::new("Export sources")).clicked() {
                            self.transfer_project(ui.ctx(), true);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.bundle_destination)
                            .hint_text("New project directory").desired_width(240.0));
                        if ui.button("Import sources").clicked() {
                            self.transfer_project(ui.ctx(), false);
                        }
                    });
                });
                if let Some(project) = &self.project {
                    let saved = project.spec(self.spec.target);
                    ui.label(RichText::new(format!(
                        "{} · ID {} · saved project v{}", saved.name, saved.id, saved.version
                    )).strong());
                    if self.project_metadata_dirty() {
                        ui.label(theme.muted("Unsaved metadata is not used in the comparison below."));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if self.snapshot.is_some() {
                            ui.label("Last device read:");
                        }
                        ui.label(theme.muted(crate::workspace::device_status(
                            &saved, self.selected_target(), self.snapshot.as_ref()
                        )));
                        if ui.add_enabled(self.endpoint.is_some(), egui::Button::new("Refresh device status"))
                            .on_hover_text("Read installed versions and task state from the connected device.")
                            .clicked()
                        {
                            self.request(ui.ctx(), "Refreshing device…", |client| {
                                client.snapshot().map(Reply::Device)
                            });
                        }
                    });
                    self.project_task_controls(ui, saved);
                    let project = self.project.as_ref().expect("project selected");
                    let mut switch = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme.muted("Project files"));
                        for (index, file) in project.files.iter().enumerate() {
                            if ui.selectable_label(self.open_path.as_ref() == Some(&file.path), &file.label).clicked() {
                                switch = Some(index);
                            }
                        }
                    });
                    if let Some(index) = switch && let Err(error) = self.open_project_file(index) {
                        self.error(error);
                    }
                    changed |= self.project_dependencies(ui);
                    self.dependency_preflight(ui, editor_target);
                    if ui.add_enabled(self.project_metadata_dirty(), egui::Button::new("Save project metadata")).clicked() {
                        match self.project.as_mut().expect("project selected").save_configuration(&self.spec, &self.dependency_draft) {
                            Ok(()) => self.status = "Project metadata saved".into(),
                            Err(error) => self.error(error),
                        }
                    }
                }
                ui.horizontal(|ui| {
                    if self.project.is_none() {
                        changed |= ui.add(
                            egui::TextEdit::singleline(&mut self.source_path)
                                .hint_text("Application source path").desired_width(245.0),
                        ).changed();
                        if ui.button("Open").clicked() && let Err(error) = self.open_source() {
                            self.error(error);
                        }
                    }
                    if ui.button("Save").clicked()
                        && let Err(error) = self.save_source()
                    {
                        self.error(error);
                    }
                    if self.project.is_none() {
                    ui.menu_button("New from template", |ui| {
                        for language in [
                            Language::Rust,
                            Language::C,
                            Language::Cpp,
                            Language::Assembly,
                        ] {
                            if ui
                                .add_enabled(
                                    self.source == self.saved
                                        && target_profile.is_some_and(|(target, _)| language.supported_on(target)),
                                    egui::Button::new(language.label()),
                                )
                                .clicked()
                            {
                                let (name, source) = language.template(editor_target.expect("template requires a supported target"));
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
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let signed = self.snapshot.as_ref().and_then(|device| device.security).is_some_and(|policy| policy.signed);
                        if ui
                            .add_enabled(
                                !changed && self.can_install_editor_build(),
                                egui::Button::new("Install"),
                            )
                            .on_disabled_hover_text(if signed {
                                "Sign the built package, then select it on the Device page."
                            } else {
                                "Build for the connected device before installing."
                            })
                            .clicked()
                        {
                            self.install(ui.ctx());
                        }
                        if ui.add_enabled(!changed && self.editor_build().is_some(), egui::Button::new("Inspect assembly"))
                            .on_disabled_hover_text("Build the current source for the selected target first.")
                            .on_hover_text("Disassemble the last linked local application without running it.")
                            .clicked()
                        {
                            self.inspect_editor_build(ui.ctx());
                        }
                        if ui.add(theme.action("Build app")).clicked() {
                            self.build(ui.ctx());
                        }
                        if self.project.is_some()
                            && ui.add_enabled(self.can_deploy_project(), egui::Button::new("Build & install"))
                                .on_hover_text("Install the built project; an existing app with this ID and name is updated without reflashing the system.")
                                .clicked()
                        {
                            self.compile_application(ui.ctx(), true);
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
                    if let Some((_, stack_limit)) = target_profile {
                        let mut blocks = self.spec.stack.min(stack_limit).div_ceil(16);
                        if ui.add(egui::DragValue::new(&mut blocks)
                            .range(1..=stack_limit / 16)
                            .custom_formatter(|blocks, _| format!("{:.0}", blocks * 16.0))
                            .custom_parser(|text| text.trim().parse::<f64>().ok().map(|bytes| (bytes / 16.0).round()))
                        ).changed() {
                            self.spec.stack = blocks * 16;
                            changed = true;
                        }
                    } else {
                        ui.label("Unavailable");
                    }
                    changed |= ui.checkbox(&mut self.follow_device, "Auto target")
                        .on_hover_text("Use the connected processor or the probed ESP bootloader; otherwise use the manual target.")
                        .changed();
                    ui.add_enabled_ui(!self.follow_device || (self.snapshot.is_none() && self.probed_target().is_none()), |ui| {
                        egui::ComboBox::from_id_salt("native-target")
                            .selected_text(editor_target.unwrap_or(self.spec.target).label())
                            .show_ui(ui, |ui| {
                                for target in EDITOR_TARGETS {
                                    changed |= ui.selectable_value(&mut self.spec.target, target, target.label()).changed();
                                }
                            });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(theme.muted(self.language.label()));
                    });
                    if ui.add_enabled(editor_target.is_some(), egui::Button::new("Build firmware"))
                        .on_hover_text("Build the system image for this processor. This does not flash a connected board.")
                        .clicked()
                    {
                        self.build_firmware(ui.ctx());
                    }
                });
            });
            if !changed { self.native_listing(ui); }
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
                    let mut output = egui::TextEdit::multiline(&mut self.source)
                        .id(egui::Id::new("nrios-source"))
                        .code_editor()
                        .font(font.clone())
                        .layouter(&mut layouter)
                        .desired_width(ui.available_width().max(540.0))
                        .desired_rows(15)
                        .show(ui);
                    if let Some(index) = self.jump_cursor.take() {
                        let cursor = egui::text::CCursor::new(index);
                        output.response.request_focus();
                        output.state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
                        output.state.store(ui.ctx(), output.response.id);
                        ui.scroll_to_rect(output.galley.pos_from_cursor(cursor)
                            .translate(output.galley_pos.to_vec2()), Some(Align::Center));
                    }
                    changed |= output.response.changed();
                });
        });
        if changed {
            self.artifact = None;
            self.native_listing = None;
        }
    }

    fn install_plan_card(&mut self, ui: &mut egui::Ui) {
        use crate::install_plan::{self, Observation};
        let theme = self.theme();
        ui.collapsing("First-install preview (read only)", |ui| {
            let target = self.selected_target();
            ui.label(theme.muted("ESP32-C3/C6 only. Select the intended target in the Code editor. No device write is available here."));
            ui.label(match target {
                Ok(target) => format!("Selected target: {}", target.label()),
                Err(error) => error.to_owned(),
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.install_plan_path)
                    .hint_text("Merged .bin path (blank = default build output)").desired_width(295.0));
                if ui.add_enabled(
                    self.worker.is_none() && target.is_ok_and(install_plan::supported),
                    egui::Button::new("Inspect local image"),
                ).clicked() && let Ok(target) = target {
                    self.install_plan = None;
                    let path = if self.install_plan_path.trim().is_empty() {
                        firmware::default_merged_image(&self.root, target)
                    } else {
                        self.root.join(self.install_plan_path.trim())
                    };
                    let observation = if let (Some(snapshot), Some(endpoint)) = (&self.snapshot, &self.endpoint) {
                        let Some(detected) = Target::from_architecture(snapshot.info.architecture) else {
                            self.error("The connected device reports an unknown architecture. Disconnect to inspect an image offline.");
                            return;
                        };
                        Some(Observation {
                            target: detected,
                            source: format!("NriOS management report from {}", endpoint.label()),
                            flash: (snapshot.info.flash != 0).then_some(snapshot.info.flash),
                        })
                    } else {
                        self.probed_target().map(|detected| Observation {
                            target: detected,
                            source: format!("last read-only ESP bootloader probe on {}", self.port.trim()),
                            flash: None,
                        })
                    };
                    self.start(ui.ctx(), "Inspecting local firmware without writing…", move || {
                        install_plan::inspect(&path, target, observation).map(Reply::InstallPlan)
                    });
                }
            });
            if let Some(plan) = &self.install_plan {
                ui.add_space(6.0);
                ui.label(theme.muted("Last preview only. Reinspect after changing the image, target or device."));
                for line in plan.lines() {
                    ui.label(line);
                }
            }
        });
    }

    fn backup_card(&mut self, ui: &mut egui::Ui) {
        use crate::backup::{self, Backup};
        let theme = self.theme();
        ui.collapsing("Native app backup", |ui| {
            ui.label(theme.muted("ESP32-C3/C6 development profiles. Binaries only. The restore plan never writes to the device."));
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.backup_path)
                    .hint_text("Backup file (.nrbk)").desired_width(270.0));
                let idle = self.worker.is_none() && !self.backup_path.trim().is_empty();
                let path = self.root.join(self.backup_path.trim());
                let capture_available = self.endpoint.is_some() && self.snapshot.as_ref().is_some_and(|snapshot| {
                    matches!(snapshot.info.target(), Some(Target::Esp32C3 | Target::Esp32C6))
                        && snapshot.kernel.is_some_and(|kernel| kernel.can_export)
                        && snapshot.security.is_some_and(|policy| !policy.signed)
                });
                if ui.add_enabled(idle && capture_available, egui::Button::new("Save backup")).clicked() {
                    let path = path.clone();
                    self.backup_report.clear();
                    self.request(ui.ctx(), "Reading installed packages…", move |client| {
                        let backup = backup::capture(client)?;
                        backup.save(&path)?;
                        let mut lines = backup.summary();
                        lines.insert(0, format!("Saved {}", path.display()));
                        Ok(Reply::BackupReport(lines))
                    });
                }
                if ui.add_enabled(idle, egui::Button::new("Inspect backup")).clicked() {
                    let path = path.clone();
                    self.backup_report.clear();
                    self.start(ui.ctx(), "Checking backup file…", move || {
                        Ok(Reply::BackupReport(Backup::load(&path)?.summary()))
                    });
                }
                if ui.add_enabled(idle && self.endpoint.is_some(), egui::Button::new("Plan restore (read only)")).clicked() {
                    self.backup_report.clear();
                    self.request(ui.ctx(), "Checking destination without writing…", move |client| {
                        let backup = Backup::load(&path)?;
                        Ok(Reply::BackupReport(backup.restore_plan(&client.snapshot()?)?))
                    });
                }
            });
            if !self.backup_report.is_empty() {
                ui.label(theme.muted("Last backup result; rerun after changes."));
                for line in &self.backup_report {
                    ui.label(line);
                }
            }
        });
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
                            self.persisted_faults = None;
                            self.clear_event_session();
                            self.endpoint = None;
                            self.client = None;
                            self.snapshot = None;
                            self.pin_selection = None;
                            self.adc_latest = None;
                            self.bme280_latest = None;
                            self.tmp102_latest = None;
                            self.rename_dialog = None;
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
                if self.endpoint.is_none() && self.serial_mode {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(!self.port.trim().is_empty(), egui::Button::new("Detect ESP bootloader"))
                            .on_hover_text("Put the board in serial download mode first. This does not flash the board.")
                            .clicked()
                        {
                            self.bootloader_target = None;
                            let port = self.port.trim().to_owned();
                            self.start(ui.ctx(), "Reading ESP ROM bootloader…", move || {
                                firmware::probe_esp_bootloader(&port)
                                    .map(|target| Reply::DetectedBootloader(port, target))
                            });
                        }
                        if let Some(target) = self.probed_target() {
                            ui.label(format!("ESP bootloader · {}", target.label()));
                        }
                    });
                }
            });
        });
        self.install_plan_card(ui);
        self.backup_card(ui);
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
            if let Some(caps) = snapshot.kernel {
                ui.horizontal(|ui| {
                    ui.label("Next task weight");
                    ui.add(egui::DragValue::new(&mut self.task_weight)
                        .range(caps.min_weight..=caps.max_weight))
                        .on_hover_text("Higher weight grants more dispatch turns, without blocking lower-weight peers.");
                    if caps.max_restarts != 0 {
                        ui.label("Fault retries for next start");
                        ui.add(egui::DragValue::new(&mut self.task_restarts).range(0..=caps.max_restarts))
                            .on_hover_text("Starts from a clean stack after native faults. Does not retry execution budget timeouts.");
                    }
                    ui.label(theme.muted(format!("Mailbox: {} messages per task", caps.mailbox_depth)));
                });
            }
            if let Some(plan) = &snapshot.autostart {
                ui.horizontal(|ui| {
                    let state = match plan.state {
                        1 => "waiting",
                        2 => "boot selection dispatched",
                        3 => "skipped this boot",
                        4 => "boot launch failed",
                        _ => "no boot launch",
                    };
                    ui.label(theme.muted(format!("Autostart: {state}")));
                    if plan.state == 1
                        && ui.add_enabled(enabled, egui::Button::new("Skip this boot")).clicked()
                    {
                        self.request(ui.ctx(), "Skipping this boot…", |client| {
                            client.skip_autostart().map(|plan| Reply::Autostart(plan,
                                "Skipped this boot; future boot selection is unchanged".into()))
                        });
                    }
                });
            }
            let tasks = snapshot.scheduler.as_ref();
            for app in snapshot.apps {
                let state = tasks.and_then(|scheduler| {
                    scheduler.tasks.iter().find(|task| task.id == app.id)
                }).map(|task| task.state);
                let active = matches!(state, Some(1 | 6));
                let paused = state == Some(6);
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
                        if snapshot.kernel.is_some_and(|caps| caps.can_rename)
                            && ui.add_enabled(enabled && !active, egui::Button::new("Rename")).clicked()
                        {
                            let shown = app.clone();
                            self.request(ui.ctx(), "Checking installed revision…", move |client| {
                                let token = client.rename_token(shown.id)?;
                                if token.app != shown {
                                    return Err("The app changed since the last read. Refresh before renaming.".into());
                                }
                                Ok(Reply::RenameDialog(token))
                            });
                        }
                        if let Some(plan) = &snapshot.autostart {
                            if let Some(rule) = plan.retries.as_ref().and_then(|rules|
                                rules.iter().find(|rule| rule.id == app.id)).copied()
                            {
                                ui.add_enabled_ui(enabled, |ui| {
                                    ui.menu_button(format!("Boot retries: {}", rule.limit), |ui| {
                                        ui.label("Applies to this installed revision at the next boot.");
                                        for limit in 0..=nrios_core::kernel::MAX_RESTARTS {
                                            let label = if limit == 0 { "Off".into() } else { format!("{limit} retries") };
                                            if ui.selectable_label(rule.limit == limit, label).clicked() {
                                                if limit != rule.limit {
                                                    self.request(ui.ctx(), "Saving boot recovery policy…", move |client| {
                                                        client.set_boot_retry(rule, limit).map(|updated| {
                                                            Reply::Autostart(updated, format!("Saved {limit} boot retries for application {}", rule.id))
                                                        })
                                                    });
                                                }
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                            }
                            let selected = plan.selected.contains(&app.id);
                            let label = if selected { "Disable autostart" } else { "Enable autostart" };
                            if ui.add_enabled(enabled, egui::Button::new(label))
                                .on_hover_text("Select this exact installed revision for future boots. Updates require a new selection.")
                                .clicked()
                            {
                                let id = app.id;
                                self.request(ui.ctx(), "Changing boot selection…", move |client| {
                                    client.set_autostart(id, !selected).map(|plan| {
                                        let state = if selected { "disabled" } else { "enabled" };
                                        Reply::Autostart(plan, format!("Autostart {state} for application {id}"))
                                    })
                                });
                            }
                        }
                        if snapshot.kernel.is_some_and(|caps| caps.can_export)
                            && ui.add_enabled(enabled, egui::Button::new("Export .nra"))
                                .on_hover_text("Save the installed native binary, not editable source. Existing files are not overwritten.")
                                .clicked()
                        {
                            self.export_package(ui.ctx(), app.id);
                        }
                        if active && snapshot.kernel.is_some() && ui.add_enabled(
                            enabled,
                            egui::Button::new(if paused { "Resume" } else { "Pause" }),
                        ).clicked() {
                            let id = app.id;
                            self.request(ui.ctx(), "Updating application task…", move |client| {
                                let scheduler = client.set_paused(id, !paused)?;
                                let action = if paused { "Resumed" } else { "Paused" };
                                Ok(Reply::Tasks(scheduler, format!("{action} application {id}")))
                            });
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
                            let weight = snapshot.kernel.map(|caps| self.task_weight.clamp(caps.min_weight, caps.max_weight));
                            let restarts = snapshot.kernel.map_or(0, |caps| self.task_restarts.min(caps.max_restarts));
                            self.request(ui.ctx(), "Updating application task…", move |client| {
                                let (scheduler, action) = if active {
                                    (client.stop(id)?, "Stopped")
                                } else if let Some(weight) = weight {
                                    let scheduler = if restarts != 0 {
                                        client.start_recoverable(id, weight, restarts)?
                                    } else {
                                        client.start_weighted(id, weight)?
                                    };
                                    (scheduler, "Started")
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
        if matches!(snapshot.info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| self.app_event_panel(ui));
        }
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
                if snapshot.kernel.is_some_and(|caps| caps.max_restarts != 0)
                    && ui.add_enabled(enabled, egui::Button::new("Read fault retry counts")).clicked()
                {
                    self.request(ui.ctx(), "Reading task recovery status…", |client| {
                        client.recovery_info().map(Reply::RecoveryInfo)
                    });
                }
                if snapshot.kernel.is_some() && ui.add_enabled(
                    enabled, egui::Button::new("Read crash history")
                ).on_hover_text("Copy recent crashes into Activity. The device history clears at reboot.")
                .clicked() {
                    self.request(ui.ctx(), "Reading kernel crash history…", |client| {
                        client.crash_history().map(Reply::CrashHistory)
                    });
                }
                if matches!(snapshot.info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
                    if ui.add_enabled(enabled, egui::Button::new("Read saved faults"))
                        .on_hover_text("Read-only. Requires the opt-in fault-journal development image.")
                        .clicked()
                    {
                        self.persisted_faults = None;
                        self.request(ui.ctx(), "Reading persisted faults…", |client| {
                            client.persisted_faults().map(Reply::PersistedFaults)
                        });
                    }
                    if let Some(report) = &self.persisted_faults {
                        ui.label(theme.muted(format!("Saved faults · {} flash entries and {} writes this boot remaining at last read", report.remaining, report.quota)));
                        if report.pending {
                            ui.label("The most recent buffered fault was not yet saved.");
                        }
                        if report.failed {
                            ui.label("Journal writes stopped after a storage error.");
                        }
                        if report.entries.is_empty() {
                            ui.label("No committed faults.");
                        }
                        for entry in &report.entries {
                            let fault = entry.fault;
                            let kind = if fault.kind == 2 { "Budget exceeded" } else { "RISC-V trap" };
                            let location = fault.offset.map_or_else(|| "no code offset".into(), |n| format!("offset +{n:#x}"));
                            ui.label(format!(
                                "#{} · app {} v{} · CRC {:08x} · {kind} · cause {} · {location}",
                                entry.sequence, fault.app_id, fault.version, fault.code_crc, fault.cause,
                            ));
                        }
                    }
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

    fn use_module_preferences(&mut self, profile: device::ModulePreferences) {
        let [flags, bme, ssd] = profile.settings.bytes();
        self.bme280_address = bme;
        self.ssd1306_address = ssd;
        self.save_bme_enabled = flags & 1 != 0;
        self.save_ssd_enabled = flags & 2 != 0;
    }

    fn board_map(&mut self, ui: &mut egui::Ui) {
        use crate::boards::{self, Board, Pin};
        let theme = self.theme();
        self.heading(ui, "Board pin map", "Read-only physical header reference with optional device data.");
        ui.horizontal_wrapped(|ui| {
            ui.label("Board layout");
            egui::ComboBox::from_id_salt("physical_board")
                .selected_text(self.board_layout.map_or("Choose the exact board", Board::label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.board_layout, None, "None");
                    for board in [Board::Pico, Board::Pico2] {
                        ui.selectable_value(&mut self.board_layout, Some(board), board.label());
                    }
                });
            if ui.add_enabled(self.endpoint.is_some() && self.worker.is_none(), egui::Button::new("Refresh device"))
                .clicked()
            {
                self.request(ui.ctx(), "Reading board capabilities…", |client| client.snapshot().map(Reply::Device));
            }
        });
        let Some(board) = self.board_layout else {
            ui.label(theme.muted("Choose a non-wireless Pico board. Processor detection does not identify a board layout."));
            return;
        };
        let profile = board.profile();
        let overlay = board.overlay(self.snapshot.as_ref());
        theme.card().show(ui, |ui| {
            ui.label(RichText::new(format!("{} · hardware specification", board.label())).strong());
            ui.label(format!("{} · {} · up to {} MHz · {} KiB SRAM · {} MiB board flash",
                profile.chip, profile.processors, profile.max_mhz, profile.sram_kib, profile.flash_mib));
            ui.label(format!("26 exposed GPIO · 3 ADC inputs · 2 each UART/I²C/SPI · {} PIO state machines",
                profile.pio_state_machines));
            ui.label(theme.muted("These are board and chip specifications, not resources available to apps."));
            ui.horizontal_wrapped(|ui| {
                ui.hyperlink_to("Manufacturer specifications", boards::PRODUCT_DOC);
                ui.hyperlink_to("Official pin diagram", boards::PINOUT);
                ui.hyperlink_to("GPIO alternate functions", boards::MUX_DOC);
            });
        });
        let overlay_caption = if let Some(snapshot) = overlay {
            format!("Overlay: last {} firmware report. Physical board model has not been detected.", snapshot.info.label())
        } else if self.snapshot.is_some() {
            "Firmware overlay hidden: the reported processor or ABI does not match the selected board.".into()
        } else {
            "No connected device data. Showing the manufacturer's layout only.".into()
        };
        ui.label(theme.muted(overlay_caption));
        theme.card().show(ui, |ui| {
            let pin = boards::pin(self.board_position).expect("selected physical pin");
            ui.label(RichText::new(format!("Physical pin {} · {} · {}", self.board_position, pin.label(), pin.kind())).strong());
            if let Pin::Gpio(gpio) = pin {
                ui.label(format!("Documented mux options: {}", boards::alternate_roles(gpio).join(" · ")));
                if let Some(snapshot) = overlay {
                    let roles = boards::runtime_roles(gpio, snapshot);
                    if roles.is_empty() {
                        ui.label(theme.muted("Firmware did not report a role or owner for this GPIO."));
                    } else {
                        ui.label(format!("Firmware: {}", roles.join(" · ")));
                    }
                }
            } else {
                ui.label(theme.muted("Not a GPIO. Refer to the manufacturer's specifications."));
            }
        });
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Top view · USB connector at the top").strong());
            ui.label(theme.muted("Pin numbers are physical header positions. ● indicates a firmware report for that GPIO."));
            egui::Grid::new("board_pins").spacing([12.0, 3.0]).show(ui, |ui| {
                ui.label("Left header");
                ui.label("");
                ui.label("Right header");
                ui.end_row();
                for left in 1..=20 {
                    let right = 41 - left;
                    for (i, position) in [left, right].into_iter().enumerate() {
                        if i == 1 { ui.label("│"); }
                        let pin = boards::pin(position).expect("header position");
                        let reported = matches!(pin, Pin::Gpio(gpio) if overlay.is_some_and(|s| !boards::runtime_roles(gpio, s).is_empty()));
                        let label = format!("{position:02}   {}{}", pin.label(), if reported { "  ●" } else { "" });
                        let button = egui::Button::new(label)
                            .min_size(egui::vec2(128.0, 22.0))
                            .selected(self.board_position == position);
                        if ui.add(button).on_hover_text(pin.kind()).clicked() {
                            self.board_position = position;
                        }
                    }
                    ui.end_row();
                }
            });
            ui.label(theme.muted("On-board LED GP25 and SWD pads are not physical header pins."));
        });
    }

    #[cfg(test)]
    pub(crate) fn assert_board_map_render(root: &std::path::Path, snapshot: Snapshot, board: crate::boards::Board) {
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Self::new(&context, root.to_owned());
        studio.snapshot = Some(snapshot);
        studio.board_layout = Some(board);
        studio.board_position = 31;
        let output = context.egui_ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.board_map(ui));
        });
        assert!(!output.shapes.is_empty());
    }

    fn resources(&mut self, ui: &mut egui::Ui) {
        use crate::resources::{Report, Slots, endpoint, pin_owner};
        let theme = self.theme();
        self.heading(ui, "Resources & storage", "Reported device data, not hardware utilization estimates.");
        let refresh = ui.add_enabled(
            self.endpoint.is_some() && self.worker.is_none(), egui::Button::new("Refresh resources")
        ).clicked();
        if refresh {
            self.request(ui.ctx(), "Reading device resources…", |client| {
                client.snapshot().map(Reply::Device)
            });
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            ui.label(theme.muted("Connect NriOS in Device & applications to inspect its resources."));
            return;
        };
        let report = Report::from_snapshot(snapshot);
        ui.label(theme.muted(format!("Last device read · {} · ABI {}", snapshot.info.label(), snapshot.info.abi)));
        let total_bytes = |value: Option<u32>| value.map_or("Not reported".into(), |n| format!("{n} B"));
        let limit = |value: Option<u16>| value.map_or("Not reported".into(), |n| format!("{n} B"));
        let slots = match report.slots {
            Slots::Unsupported => "No app slots advertised".into(),
            Slots::Reported { used, total, free } => format!("{used}/{total} occupied · {free} free"),
            Slots::Inconsistent { listed, advertised } => format!("Inconsistent report ({listed} listed / {advertised} slots)"),
        };
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Chip totals and firmware limits").strong());
            if let Some((keys, writes)) = snapshot.data_limits {
                ui.label(format!("App-owned storage: {keys} × 32-bit keys per app · {writes} write attempts per slot per boot"));
            } else {
                ui.label(theme.muted("App-owned storage is not reported."));
            }
            egui::Grid::new("resource_totals").striped(true).show(ui, |ui| {
                for (key, value) in [
                    ("Chip flash", total_bytes(report.chip_flash)),
                    ("Chip SRAM", total_bytes(report.chip_sram)),
                    ("Reported persistent registry region", report.storage_region_bytes.map_or(
                        "No persistent region advertised".into(), |n| format!("{n} B (not free space)")
                    )),
                    ("Native app slots", slots),
                    ("Code limit per app", limit(report.code_limit)),
                    ("Stack declaration limit per app", limit(report.stack_limit)),
                ] {
                    ui.label(key);
                    ui.label(value);
                    ui.end_row();
                }
            });
        });
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Installed application budgets").strong());
            if report.applications.is_empty() {
                ui.label(theme.muted("No installed applications reported."));
                return;
            }
            ui.label(format!("{} B installed code · {} B total declared stack", report.code_bytes, report.declared_stack_bytes));
            ui.label(theme.muted("Code excludes registry overhead. Stack declarations are not measurements of RAM in use."));
            let count = |n: Option<usize>| n.map_or("Not reported".into(), |n| n.to_string());
            egui::Grid::new("resource_apps").striped(true).show(ui, |ui| {
                for heading in ["App", "ID / Version", "Code", "Stack budget", "GPIO leases", "Bus leases"] {
                    ui.label(RichText::new(heading).strong());
                }
                ui.end_row();
                for app in &report.applications {
                    ui.label(&app.name);
                    ui.label(format!("{} / {}", app.id, app.version));
                    ui.label(format!("{} B", app.code_bytes));
                    ui.label(format!("{} B", app.stack_budget));
                    ui.label(count(app.gpio_leases));
                    ui.label(count(app.bus_leases));
                    ui.end_row();
                }
            });
        });
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Active task stack samples").strong());
            ui.label(theme.muted("Sampled at trap boundaries. This is a lower bound on stack-pointer depth, not total RAM use or an overflow check."));
            match &snapshot.stack_usage {
                None => { ui.label(theme.muted("This firmware does not report stack samples.")); }
                Some(rows) if rows.is_empty() => {
                    ui.label(theme.muted("No active application stack slots. Firmware keeps its slots reserved for reuse."));
                }
                Some(rows) => {
                    egui::Grid::new("resource_stack_samples").striped(true).show(ui, |ui| {
                        for heading in ["App / revision", "State", "Assigned slot", "Sampled peak"] {
                            ui.label(RichText::new(heading).strong());
                        }
                        ui.end_row();
                        for row in rows {
                            ui.label(format!("ID {} / v{}", row.id, row.version));
                            ui.label(if row.paused { "Paused" } else { "Runnable" });
                            ui.label(format!("{} B", row.slot_bytes));
                            let mut sample = row.observation.peak.map_or_else(|| "Not observed".into(), |depth| format!("≥ {depth} B"));
                            if row.observation.outside {
                                sample.push_str(" · pointer also seen outside slot");
                            }
                            ui.label(sample);
                            ui.end_row();
                        }
                    });
                }
            }
        });
        theme.card().show(ui, |ui| {
            ui.label(RichText::new("Reported GPIO and bus endpoints").strong());
            ui.label(theme.muted("Numbers are firmware GPIO/aliases, not physical header pins."));
            match &snapshot.ownership {
                Some(ownership) => {
                    if !ownership.app_claims {
                        ui.label(theme.muted("Firmware reports that app GPIO claims are disabled."));
                    }
                    if ownership.pins.is_empty() { ui.label("No GPIO ownership entries reported."); }
                    for (pin, owner) in &ownership.pins {
                        ui.label(format!("GPIO {pin}: {}", pin_owner(*owner)));
                    }
                }
                None => match &snapshot.gpio {
                    Gpio::Supported(pins) => {
                        ui.label(theme.muted("GPIO ownership is not reported; reported configurations only."));
                        for pin in pins {
                            ui.label(format!("GPIO {}: {:?}", pin.number, pin.config.mode));
                        }
                    }
                    Gpio::Unavailable(_) => { ui.label("Managed GPIO is not reported."); }
                },
            }
            if let Some(i2c) = snapshot.i2c {
                ui.label(format!("I²C: SDA {} · SCL {} · max write/read {}/{} B", i2c.sda, i2c.scl, i2c.write_limit, i2c.read_limit));
            }
            if let Some(spi) = snapshot.spi {
                ui.label(format!("SPI: SCK {} · MOSI {} · MISO {} · CS {} · max {} B", spi.sck, spi.mosi, spi.miso, spi.cs, spi.max_bytes));
            }
            if snapshot.i2c.is_none() && snapshot.spi.is_none() {
                ui.label("No I²C/SPI interface reported.");
            }
            if let Some(pwm) = snapshot.pwm {
                ui.label(format!("PWM: GPIO {} · {} Hz · {}", pwm.pin, pwm.frequency_hz,
                    if pwm.active { "active" } else { "inactive" }));
            }
            if let Some(adc) = snapshot.adc {
                ui.label(format!("ADC: GPIO {} · {} bits", adc.pin, adc.bits));
            }
            if let Some(buses) = &snapshot.bus_ownership {
                if buses.app_claims {
                    ui.label(format!("{}/{} application bus leases occupied", buses.leases.len(), buses.capacity));
                } else {
                    ui.label(theme.muted("Firmware reports that app bus claims are disabled."));
                }
                for (key, id) in &buses.leases {
                    ui.label(format!("{}: application {id}", endpoint(*key)));
                }
            } else {
                ui.label(theme.muted("Bus ownership is not reported."));
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn assert_native_operator_gate(
        root: &std::path::Path, snapshot: Snapshot, project: crate::project::Project, artifact: Artifact,
    ) {
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Self::new(&context, root.to_owned());
        studio.spec = project.spec(artifact.target);
        studio.dependency_draft = project.dependencies().to_vec();
        studio.project = Some(project);
        studio.artifact = Some(artifact);
        studio.snapshot = Some(snapshot);
        studio.endpoint = Some(Endpoint::Emulator(32123));
        assert!(studio.native_debug_inputs().is_some());
        studio.endpoint = Some(Endpoint::Serial("test".into()));
        assert!(studio.native_debug_inputs().is_none());
        studio.endpoint = Some(Endpoint::Emulator(32123));
        studio.source.push_str("unsaved edit");
        assert!(studio.native_debug_inputs().is_none());
        studio.source = studio.saved.clone();
        studio.snapshot.as_mut().unwrap().security.as_mut().unwrap().signed = true;
        assert!(studio.native_debug_inputs().is_none());
    }

    #[cfg(test)]
    pub(crate) fn assert_resources_render(root: &std::path::Path, snapshot: Snapshot) {
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Self::new(&context, root.to_owned());
        studio.snapshot = Some(snapshot);
        let output = context.egui_ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.resources(ui));
        });
        assert!(!output.shapes.is_empty());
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
        let pin_ownership = snapshot.ownership.clone();
        let bus_ownership = snapshot.bus_ownership.clone();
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
        let module_preferences = snapshot.module_preferences;
        let tmp102_preferences = snapshot.tmp102_preferences;
        let tmp102 = snapshot.i2c_modules.iter().copied()
            .find(|row| row.chip == nrios_core::i2c_modules::Chip::Tmp102);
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
        let mut refresh_ownership = false;
        if let Some(owners) = &pin_ownership {
            theme.card().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Pin ownership snapshot").strong());
                    if ui
                        .add_enabled(self.worker.is_none(), egui::Button::new("Refresh owners"))
                        .clicked()
                    {
                        refresh_ownership = true;
                    }
                    if !owners.app_claims {
                        ui.label(theme.muted("Application claims disabled on this firmware."));
                    }
                });
                for (pin, owner) in &owners.pins {
                    let owner = crate::resources::pin_owner(*owner);
                    ui.label(theme.muted(format!("GPIO {pin}: {owner}")));
                }
            });
        }
        if let Some(buses) = &bus_ownership {
            theme.card().show(ui, |ui| {
                ui.label(RichText::new("Bus ownership snapshot").strong());
                if !buses.app_claims {
                    ui.label(theme.muted("Application bus claims disabled on this firmware."));
                } else {
                    ui.label(format!(
                        "{}/{} application leases in use",
                        buses.leases.len(),
                        buses.capacity
                    ));
                }
                for (key, app) in &buses.leases {
                    let endpoint = crate::resources::endpoint(*key);
                    ui.label(theme.muted(format!("{endpoint}: application {app}")));
                }
            });
        }
        if refresh_ownership {
            self.request(ui.ctx(), "Reading pin ownership…", |client| {
                let pins = client
                    .pin_owners()?
                    .ok_or("Pin ownership is not available")?;
                let buses = client.bus_owners()?;
                Ok(Reply::Ownership(pins, buses))
            });
            return;
        }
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
        if let Some(saved) = module_preferences {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(RichText::new("Stored device module settings").strong().size(19.0));
                let [flags, bme, ssd] = saved.settings.bytes();
                ui.label(theme.muted(format!("Saved: BME280 {bme:#04x} ({}) · SSD1306 {ssd:#04x} ({}) · generation {}",
                    if flags & 1 != 0 { "enabled" } else { "disabled" },
                    if flags & 2 != 0 { "enabled" } else { "disabled" }, saved.generation)));
                ui.label(theme.muted("Choose addresses below. Saving does not scan for hardware or issue a bus transfer."));
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.save_bme_enabled, "Enable saved BME280");
                    ui.checkbox(&mut self.save_ssd_enabled, "Enable saved SSD1306");
                    let flags = u8::from(self.save_bme_enabled) | (u8::from(self.save_ssd_enabled) << 1);
                    let settings = [flags, self.bme280_address, self.ssd1306_address];
                    if ui.add_enabled(enabled && writable && settings != saved.settings.bytes(),
                        egui::Button::new("Save module settings")).clicked()
                    {
                        self.request(ui.ctx(), "Saving module settings…", move |client| {
                            client.save_module_preferences(settings).map(Reply::ModulePreferences)
                        });
                    }
                    if ui.add_enabled(enabled && settings != saved.settings.bytes(),
                        egui::Button::new("Restore saved choices")).clicked()
                    {
                        self.use_module_preferences(saved);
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
                if ui
                    .add_enabled(
                        enabled
                            && writable
                            && module_preferences
                                .is_some_and(|p| p.settings.bme_address().is_some()),
                        egui::Button::new("Read saved sensor"),
                    )
                    .clicked()
                {
                    self.request(ui.ctx(), "Reading saved sensor…", |client| {
                        client.bme280_saved().map(Reply::SavedEnvironment)
                    });
                }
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
        if let Some(module) = tmp102 {
            ui.add_space(12.0);
            theme.card().show(ui, |ui| {
                ui.label(RichText::new("TMP102 temperature sensor").strong().size(19.0));
                ui.label(theme.muted("Choose the wired address. This does not detect the device or start a conversion. A read may clear an interrupt-mode ALERT."));
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("tmp102_address")
                        .selected_text(format!("0x{:02X}", self.tmp102_address))
                        .show_ui(ui, |ui| {
                            for address in module.first..=module.last {
                                if ui.selectable_value(&mut self.tmp102_address, address, format!("0x{address:02X}")).changed() {
                                    self.tmp102_latest = None;
                                }
                            }
                        });
                    let leased = bus_ownership.as_ref().is_some_and(|ownership| ownership.leases.iter()
                        .any(|(key, _)| *key == nrios_core::resources::BusKey::I2c(self.tmp102_address)));
                    if ui.add_enabled(enabled && writable && !leased, theme.action("Read temperature")).clicked() {
                        let address = self.tmp102_address;
                        self.tmp102_latest = None;
                        self.request(ui.ctx(), "Reading TMP102…", move |client| {
                            client.tmp102(address).map(|sample| Reply::Tmp102(address, sample))
                        });
                    }
                    if leased { ui.label(theme.muted("Address leased by an app.")); }
                });
                if let Some(saved) = tmp102_preferences {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.tmp102_enabled, "Enable saved sensor");
                        let draft = nrios_core::tmp102_profile::Profile {
                            enabled: self.tmp102_enabled, address: self.tmp102_address,
                        };
                        let leased = |address| bus_ownership.as_ref().is_some_and(|ownership| ownership.leases.iter()
                            .any(|(key, _)| *key == nrios_core::resources::BusKey::I2c(address)));
                        if ui.add_enabled(enabled && writable && !leased(draft.address)
                            && draft != saved.profile && saved.remaining > 0,
                            egui::Button::new("Save TMP102 profile")).clicked() {
                            self.request(ui.ctx(), "Saving TMP102 profile…", move |client| {
                                client.save_tmp102(draft).map(Reply::Tmp102Preferences)
                            });
                        }
                        if ui.add_enabled(enabled && writable && saved.profile.enabled && !leased(saved.profile.address),
                            egui::Button::new("Read saved TMP102")).clicked() {
                            let address = saved.profile.address;
                            self.tmp102_latest = None;
                            self.request(ui.ctx(), "Reading saved TMP102…", move |client| {
                                client.tmp102_saved(address).map(|sample| Reply::Tmp102(address, sample))
                            });
                        }
                        ui.label(theme.muted(format!("Saved: 0x{:02X} · {} · {} changes remaining",
                            saved.profile.address, if saved.profile.enabled { "enabled" } else { "disabled" },
                            saved.remaining)));
                    });
                } else {
                    ui.label(theme.muted("Persistent TMP102 settings are unavailable on this device."));
                }
                if let Some((address, sample)) = self.tmp102_latest
                {
                    ui.label(format!("0x{address:02X} · {:.4} °C · last read · {}-bit format",
                        f64::from(sample.sixteenths_c) / 16.0, if sample.extended { 13 } else { 12 }));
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
                if ui
                    .add_enabled(
                        enabled
                            && writable
                            && module_preferences
                                .is_some_and(|p| p.settings.ssd_address().is_some()),
                        egui::Button::new("Update saved display"),
                    )
                    .clicked()
                {
                    let [first, second] = self.ssd1306_lines.clone();
                    self.request(ui.ctx(), "Updating saved display…", move |client| {
                        client
                            .ssd1306_saved(&first, &second)
                            .map(|()| Reply::SavedDisplayUpdated)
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

    fn native_debug_inputs(&self) -> Option<(u16, &crate::project::Project, &Artifact)> {
        let Endpoint::Emulator(port) = self.endpoint.as_ref()? else { return None };
        let snapshot = self.snapshot.as_ref()?;
        let target = snapshot.info.target()?;
        if !matches!(target, Target::Esp32C3 | Target::Esp32C6)
            || snapshot.security.as_ref().is_none_or(|policy| policy.signed)
            || self.source != self.saved || self.project_metadata_dirty()
        {
            return None;
        }
        let project = self.project.as_ref()?;
        let artifact = self.artifact.as_ref()?;
        if artifact.target != target || artifact.project_inputs.is_none()
            || !crate::native_view::matches_editor(artifact, &project.spec(target))
        {
            return None;
        }
        Some((*port, project, artifact))
    }

    fn native_context_current(&self, port: u16, armed: &crate::native_debug::Armed) -> bool {
        self.native_debug_inputs().is_some_and(|(active_port, project, artifact)| {
            active_port == port && armed.matches(project, artifact)
        })
    }

    fn native_arm_current(&self) -> bool {
        self.native_armed.as_ref().is_none_or(|(port, armed)| self.native_context_current(*port, armed))
    }

    fn cancel_native_arm(&mut self, ctx: &egui::Context) {
        if self.worker.is_some() { return; }
        let Some((_, armed)) = self.native_armed.take() else { return };
        self.debug_source = None;
        if let Some(mut debugger) = self.debugger.take() {
            self.start(ctx, "Removing native dispatch hook…", move || {
                let result = armed.cancel(&mut debugger);
                Ok(match result {
                    Ok(()) => Reply::NativeDebugger(Some(debugger), Ok(NativeChange::Cleared)),
                    Err(error) => Reply::NativeDebugger(None, Err(format!("GDB closed to clear the native hook: {error}"))),
                })
            });
        }
    }

    fn native_debug_controls(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("One-shot native app breakpoint (local emulator)", |ui| {
            let ready = self.worker.is_none() && self.debugger.is_some();
            if let Some((_, armed)) = self.native_armed.as_ref() {
                ui.label(armed.selection());
                ui.label("Use Continue, then start the app separately on your emulator. When GDB halts at dispatch, run to the selected line.");
                if ui.add_enabled(ready && self.native_arm_current(), egui::Button::new("Run to selected app line")).clicked()
                    && let (Some((port, armed)), Some(mut debugger)) = (self.native_armed.take(), self.debugger.take())
                {
                    self.debug_source = None;
                    self.start(ui.ctx(), "Validating the live native app and running to line…", move || {
                        Ok(match armed.advance(&mut debugger) {
                            Ok(source) => Reply::NativeDebugger(Some(debugger), Ok(NativeChange::Hit(port, armed, source))),
                            Err(error) => Reply::NativeDebugger(None, Err(format!("Native debug stopped; GDB connection closed: {error}"))),
                        })
                    });
                }
                if ui.add_enabled(ready, egui::Button::new("Cancel app breakpoint")).clicked() {
                    self.cancel_native_arm(ui.ctx());
                }
                return;
            }
            ui.label("Use the opt-in C3/C6 emulator image and its matching ELF. These controls do not install or start apps.");
            let Some((port, project, artifact)) = self.native_debug_inputs()
                .map(|(port, project, artifact)| (port, project.clone(), artifact.clone()))
            else {
                ui.label("Connect a local development emulator and build a saved C/C++ project first.");
                return;
            };
            let files = project.files.iter().filter(|file| file.build_input).collect::<Vec<_>>();
            self.native_debug_file = self.native_debug_file.min(files.len().saturating_sub(1));
            let Some(file) = files.get(self.native_debug_file) else { return; };
            egui::ComboBox::from_id_salt("native-debug-file").selected_text(&file.label).show_ui(ui, |ui| {
                for (i, file) in files.iter().enumerate() {
                    ui.selectable_value(&mut self.native_debug_file, i, &file.label);
                }
            });
            let path = files[self.native_debug_file].path.clone();
            let arm = ui.horizontal(|ui| {
                ui.label("Executable line");
                ui.add(egui::DragValue::new(&mut self.native_debug_line).range(1..=200_000));
                ui.add_enabled(ready, egui::Button::new("Arm app dispatch hook")).clicked()
            }).inner;
            if arm && let Some(mut debugger) = self.debugger.take() {
                let line = self.native_debug_line;
                self.debug_source = None;
                self.native_preview = None;
                self.start(ui.ctx(), "Checking the project and emulator build…", move || {
                    let result = crate::native_debug::Armed::new(&mut debugger, artifact, project, &path, line)
                        .map(|armed| NativeChange::Armed(port, Box::new(armed)));
                    Ok(Reply::NativeDebugger(Some(debugger), result))
                });
            }
        });
    }

    fn debugger(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme();
        self.heading(
            ui,
            "Firmware debugger",
            "Attach to your local emulator with the matching firmware ELF. Source navigation needs debug line information.",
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
                        ("Step into line", Action::StepSource),
                        ("Step over line", Action::NextSource),
                        ("Continue", Action::Resume),
                        ("Halt", Action::Pause),
                        ("Detach", Action::Detach),
                    ] {
                        if ui.add_enabled(ready && (self.native_armed.is_none() || matches!(action, Action::Resume | Action::Pause | Action::Detach)), egui::Button::new(label)).clicked() {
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
                        .add_enabled(ready && self.native_armed.is_none(), theme.action("Add breakpoint"))
                        .clicked()
                    {
                        self.debug_action(ui.ctx(), Action::Break(self.debug_symbol.clone()));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.debug_file)
                        .desired_width(225.0).hint_text("Workspace source path"));
                    ui.add(egui::DragValue::new(&mut self.debug_line).range(1..=200_000));
                    if ui.add_enabled(ready && self.native_armed.is_none(), egui::Button::new("Break at file and line")).clicked() {
                        self.debug_action(ui.ctx(), Action::BreakLine {
                            root: self.root.clone(), path: PathBuf::from(self.debug_file.trim()),
                            line: self.debug_line,
                        });
                    }
                    if ui.add_enabled(ready && self.native_armed.is_none(), egui::Button::new("Show paused source")).clicked()
                        && let Some(mut debugger) = self.debugger.take()
                    {
                        let root = self.root.clone();
                        self.debug_source = None;
                        self.start(ui.ctx(), "Reading the paused GDB frame…", move || {
                            let source = debugger.source_frame(&root);
                            Ok(Reply::DebuggerSource(debugger, source))
                        });
                    }
                });
                self.native_debug_controls(ui);
                if let Some(source) = &self.debug_source {
                    ui.label(format!("{}:{} · local source", source.relative.display(), source.line));
                    egui::ScrollArea::both().id_salt("paused-source").max_height(240.0).show(ui, |ui| {
                        for (number, text) in &source.lines {
                            let row = RichText::new(format!("{number:>5}  {text}")).monospace();
                            ui.label(if *number == source.line { row.strong().color(theme.accent) } else { row });
                        }
                    });
                }
            }
        });
    }

    fn debug_action(&mut self, context: &egui::Context, action: Action) {
        if let Some(mut debugger) = self.debugger.take() {
            if matches!(action, Action::Step | Action::StepSource | Action::NextSource
                | Action::Resume | Action::Pause | Action::Detach)
            {
                self.native_preview = None;
                self.debug_source = None;
            }
            let detach = matches!(action, Action::Detach);
            let armed = if detach { self.native_armed.take() } else { None };
            let source_step = matches!(action, Action::StepSource | Action::NextSource);
            let root = self.root.clone();
            self.start(context, "Waiting for GDB…", move || {
                if let Some((_, armed)) = armed
                    && let Err(error) = armed.cancel(&mut debugger)
                {
                    return Ok(Reply::Debugger(None, Err(format!("GDB closed to clear the native hook: {error}"))));
                }
                let result = debugger.perform(action);
                if source_step && result.is_ok() {
                    let source = debugger.source_frame(&root);
                    return Ok(Reply::DebuggerSource(debugger, source));
                }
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
                ui.label("LLVM objdump (RISC-V/ARM assembly)");
                ui.text_edit_singleline(&mut self.preferences.llvm_objdump);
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
        if !self.native_arm_current() {
            self.cancel_native_arm(ctx);
        }
        if self.native_preview.as_ref().is_some_and(|(port, armed)| !self.native_context_current(*port, armed)) {
            self.native_preview = None;
            self.debug_source = None;
        }
        if let Some(debugger) = &self.debugger {
            let events: Vec<_> = debugger.events().collect();
            for event in events {
                self.native_preview = None;
                self.debug_source = None;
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
                        Page::Resources => self.resources(ui),
                        Page::Boards => self.board_map(ui),
                        Page::Modules => self.modules(ui),
                        Page::Debugger => self.debugger(ui),
                        Page::Settings => self.settings(ui),
                        Page::Editor => unreachable!(),
                    });
                }
            });
        if let Some((token, mut name)) = self.rename_dialog.take() {
            let mut action = None;
            let mut open = true;
            egui::Window::new("Rename installed application")
                .collapsible(false).resizable(false).open(&mut open)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(format!("ID {} · version {} · {}", token.app.id, token.app.version, token.app.name));
                    ui.label("Changes its package identity; existing autostart settings will not follow.");
                    ui.label("If this app has a Studio source project, its manifest is not changed.");
                    ui.add(egui::TextEdit::singleline(&mut name).hint_text("New name"));
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() { action = Some(false); }
                        let valid = (1..=16).contains(&name.len()) && !name.trim().is_empty()
                            && name.bytes().all(|byte| (32..=126).contains(&byte)) && name != token.app.name;
                        if ui.add_enabled(valid && self.worker.is_none() && self.endpoint.is_some(),
                            egui::Button::new("Rename app")).clicked()
                        {
                            action = Some(true);
                        }
                    });
                });
            match action {
                Some(true) => self.request(ctx, "Renaming application…", move |client| {
                    client.rename_application(token, &name).map(Reply::Renamed)
                }),
                None if open => self.rename_dialog = Some((token, name)),
                _ => {}
            }
        }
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
        self.poll_app_events(ctx);
    }
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Free => "Unassigned",
        Mode::Input => "Digital input",
        Mode::Output => "Digital output",
    }
}

fn write_export(
    directory: &std::path::Path,
    id: u32,
    version: u32,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let path = directory.join(format!("app-{id}-v{version}.nra"));
    let number = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let scratch = directory.join(format!(".export-{}-{number}", std::process::id()));
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&scratch)
        .map_err(|error| error.to_string())?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::hard_link(&scratch, &path));
    let _ = fs::remove_file(scratch);
    result
        .map(|()| path.clone())
        .map_err(|error| format!("Could not export {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires disposable C3/C6 QEMU with two paused stack fixtures"]
    fn stack_usage_studio_qemu() {
        use egui::epaint::Shape;
        fn contains(shape: &Shape, query: &str) -> bool {
            match shape {
                Shape::Text(text) => text.galley.text().contains(query),
                Shape::Vec(children) => children.iter().any(|child| contains(child, query)),
                _ => false,
            }
        }
        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Studio::new(&context, PathBuf::new());
        studio.snapshot = Some(client.snapshot().unwrap());
        let observed = studio.snapshot.as_ref().unwrap().stack_usage.as_ref().unwrap();
        assert_eq!(observed.len(), 2);
        assert!(observed.iter().all(|row| row.paused && row.slot_bytes == 2048));
        let render = |studio: &mut Studio, labels: &[&str]| {
            let frame = context.egui_ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| studio.resources(ui));
            });
            for &label in labels {
                assert!(frame.shapes.iter().any(|shape| contains(&shape.shape, label)), "{label}");
            }
        };
        render(&mut studio, &["Active task stack samples", "2048 B", "≥ 256 B", "≥ 80 B", "lower bound"]);
        studio.snapshot.as_mut().unwrap().stack_usage = None;
        render(&mut studio, &["does not report stack samples"]);
    }

    #[test]
    #[ignore = "requires Clang/LLD and a disposable C3 or C6 QEMU UART"]
    fn build_locations_studio_clang_and_no_bad_deploy() {
        use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, epaint::Shape};
        fn position(shape: &Shape, label: &str) -> Option<Pos2> {
            match shape {
                Shape::Text(text) if text.galley.text() == label => {
                    Some(text.galley.rect.center() + text.pos.to_vec2())
                }
                Shape::Vec(children) => children.iter().find_map(|child| position(child, label)),
                _ => None,
            }
        }
        let finish = |studio: &mut Studio| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while studio.worker.is_some() {
                studio.poll();
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        };
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!("nrios-location-ui-{}-{stamp}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_owned();
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let ctx = &context.egui_ctx;
        let mut studio = Studio::new(&context, root);
        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let endpoint = Endpoint::Emulator(port);
        let mut client = Client::open(&endpoint).unwrap();
        studio.snapshot = Some(client.snapshot().unwrap());
        studio.endpoint = Some(endpoint);
        studio.client = Some(client);
        let manifest = directory.join("project with spaces/nrios-project.json");
        studio.open_project_at(&manifest, true).unwrap();
        let app_id = studio.spec.id;
        let header = manifest.with_file_name("value.h");
        let body = fs::read_to_string(&header).unwrap();
        let invalid = format!("// خط اول\n#error NRIOS_BUILD_LOCATION_FIXTURE\n{body}");
        fs::write(&header, &invalid).unwrap();

        // Run the same worker route as the Build & install button.
        studio.compile_application(ctx, true);
        finish(&mut studio);
        assert!(studio.artifact.is_none());
        assert!(studio.status.contains("Compile main.c"), "{}", studio.status);
        assert!(studio.client.as_mut().unwrap().apps().unwrap().is_empty());
        let locations = studio.build_locations.as_ref().unwrap();
        let point = locations.points.iter().copied().find(|p| locations.label(*p).starts_with("value.h:2:")).unwrap();
        let label = locations.label(point);
        let frame = |studio: &mut Studio, events: Vec<Event>| {
            ctx.run(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 750.0))),
                events,
                ..Default::default()
            }, |ctx| {
                studio.output(ctx);
                egui::CentralPanel::default().show(ctx, |ui| studio.editor(ui));
            })
        };
        frame(&mut studio, vec![]);
        let ui = frame(&mut studio, vec![]);
        let pos = ui.shapes.iter().find_map(|shape| position(&shape.shape, &label)).unwrap();
        frame(&mut studio, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(&mut studio, vec![
                Event::PointerMoved(pos),
                Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
            ]);
        }
        assert_eq!(studio.open_path.as_ref().unwrap(), &header.canonicalize().unwrap(), "status: {}, position: {pos:?}", studio.status);
        let editor = egui::TextEdit::load_state(ctx, egui::Id::new("nrios-source")).unwrap();
        assert_eq!(editor.cursor.char_range().unwrap().primary.index, "// خط اول\n".chars().count());
        studio.source.push_str("// unsaved");
        assert!(studio.jump_to_build_location(point).is_err());
        assert!(studio.source.ends_with("// unsaved"));
        studio.source = studio.saved.clone();
        let other = manifest.with_file_name("value.cpp");
        let other_body = fs::read_to_string(&other).unwrap();
        fs::write(&other, format!("{other_body}\n// changed externally\n")).unwrap();
        assert!(studio.jump_to_build_location(point).unwrap_err().contains("changed"));
        fs::write(&other, other_body).unwrap();

        // A subsequent valid build really installs, and warnings remain linked.
        studio.source = format!("#warning NRIOS_WARNING_LOCATION_FIXTURE\n{body}");
        studio.compile_application(ctx, true);
        finish(&mut studio);
        assert!(studio.artifact.is_some(), "{}", studio.status);
        assert_eq!(studio.client.as_mut().unwrap().apps().unwrap()[0].id, app_id);
        let locations = studio.build_locations.as_ref().unwrap();
        assert!(locations.points.iter().any(|point| locations.label(*point).starts_with("value.h:1:")));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn studio_does_not_discard_unsaved_project_files_when_switching() {
        let directory =
            std::env::temp_dir().join(format!("nrios-project-ui-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Studio::new(&context, directory.clone());
        studio.project_path = "sample/nrios-project.json".into();
        studio.open_project(true).unwrap();
        assert_eq!(studio.project.as_ref().unwrap().files.len(), 3);
        studio.source.push_str("// preserved\n");
        assert!(
            studio
                .open_project_file(2)
                .unwrap_err()
                .contains("Save the current source")
        );
        studio.save_source().unwrap();
        studio.open_project_file(2).unwrap();
        assert!(studio.source.contains("value(void)"));
        assert!(
            fs::read_to_string(directory.join("sample/main.c"))
                .unwrap()
                .ends_with("// preserved\n")
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn studio_restores_recent_projects_and_switches_without_losing_edits() {
        let directory = std::env::temp_dir().join(format!("nrios-studio-workspace-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Studio::new(&context, directory.clone());
        let a = directory.join("project A/nrios-project.json");
        let b = directory.join("project B/nrios-project.json");
        studio.open_project_at(&a, true).unwrap();
        studio.open_project_at(&b, true).unwrap();
        let (a, b) = (a.canonicalize().unwrap(), b.canonicalize().unwrap());
        assert_eq!(studio.recent_projects, [b.clone(), a.clone()]);

        let mut restored = Studio::new(&context, directory.clone());
        assert!(restored.project.is_none());
        assert_eq!(restored.recent_projects, [b.clone(), a.clone()]);
        restored.open_project_at(&b, false).unwrap();
        let unchanged = restored.source.clone();
        restored.source.push_str("// unsaved source");
        assert!(restored.open_project_at(&a, false).is_err());
        assert!(restored.source.ends_with("// unsaved source"));
        restored.source = unchanged;
        restored.spec.version += 1;
        assert!(restored.open_project_at(&a, false).is_err());
        assert_eq!(restored.project.as_ref().unwrap().path, b);
        assert_eq!(restored.spec.version, 2);
        assert_eq!(restored.recent_projects, [b.clone(), a.clone()]);
        let draft = restored.spec.clone();
        restored.project.as_mut().unwrap().save_metadata(&draft).unwrap();
        assert!(restored.open_project_at(&directory.join("missing.json"), false).is_err());
        assert_eq!(restored.project.as_ref().unwrap().path, b);
        restored.open_project_at(&a, false).unwrap();
        assert_eq!(restored.spec.version, 1);
        assert_eq!(restored.recent_projects, [a, b]);
        let frame = context.egui_ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| restored.editor(ui));
        });
        assert!(!frame.shapes.is_empty());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn studio_transfer_requires_saved_edits_and_opens_import_for_editing_only() {
        let directory = std::env::temp_dir().join(format!("nrios-studio-transfer-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Studio::new(&context, directory.clone());
        studio.open_project_at(&directory.join("src/nrios-project.json"), true).unwrap();
        studio.bundle_path = "project.nrproj".into();
        studio.bundle_destination = "imported".into();
        studio.source.push_str("// keep the current unsaved buffer\n");
        studio.transfer_project(&context.egui_ctx, true);
        assert!(studio.worker.is_none());
        assert!(!directory.join("project.nrproj").exists());
        assert!(studio.source.contains("unsaved buffer"));
        studio.save_source().unwrap();
        let finish = |studio: &mut Studio| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while studio.worker.is_some() {
                studio.poll();
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        };
        studio.transfer_project(&context.egui_ctx, true);
        finish(&mut studio);
        studio.transfer_project(&context.egui_ctx, false);
        finish(&mut studio);
        assert!(studio.status.contains("Imported editable source project"), "{}", studio.status);
        assert!(studio.open_path.as_ref().unwrap().ends_with("imported/main.c"));
        assert!(studio.source.contains("unsaved buffer"));
        assert!(studio.artifact.is_none());
        assert!(studio.endpoint.is_none());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn native_export_does_not_replace_an_existing_package() {
        let dir = std::env::temp_dir().join(format!("nrios-test-export-{}", std::process::id()));
        let path = write_export(&dir, 7, 2, b"example").unwrap();
        assert!(write_export(&dir, 7, 2, b"would overwrite").is_err());
        assert_eq!(fs::read(path).unwrap(), b"example");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn auto_target_uses_device_without_overwriting_offline_choice() {
        let context = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut studio = Studio::new(&context, PathBuf::new());
        studio.spec.target = Target::Rp2040;
        assert_eq!(studio.editor_spec().unwrap().target, Target::Rp2040);
        studio.snapshot = Some(Snapshot {
            info: device::Info {
                architecture: Target::Atmega328p.architecture(),
                abi: nrios_core::package::ABI,
                slots: 2,
                code_bytes: 384,
                stack_bytes: 250,
                flash: 0,
                sram: 0,
                storage: 0,
            },
            apps: vec![],
            gpio: Gpio::Unavailable(String::new()),
            scheduler: None,
            stack_usage: None,
            kernel: None,
            autostart: None,
            ownership: None,
            bus_ownership: None,
            module_preferences: None,
            data_limits: None,
            watchdog_app: None,
            security: None,
            ecm: None,
            i2c: None,
            spi: None,
            bme280: None,
            i2c_modules: Vec::new(),
            tmp102_preferences: None,
            ssd1306: None,
            pwm: None,
            adc: None,
        });
        let spec = studio.editor_spec().unwrap();
        assert_eq!(spec.target, Target::Atmega328p);
        assert_eq!(spec.stack, 240);
        assert!(!Language::Rust.supported_on(spec.target));
        studio.snapshot.as_mut().unwrap().info.abi += 1;
        assert!(studio.editor_spec().is_err());
        studio.follow_device = false;
        assert_eq!(studio.editor_spec().unwrap().target, Target::Rp2040);
        studio.follow_device = true;
        studio.snapshot = None;
        assert_eq!(studio.editor_spec().unwrap().stack, 512);
        assert_eq!(studio.editor_spec().unwrap().target, Target::Rp2040);
        studio.port = "COM8".into();
        studio.bootloader_target = Some(("COM8".into(), Target::Esp32C6));
        assert_eq!(studio.editor_spec().unwrap().target, Target::Esp32C6);
        studio.port = "COM9".into();
        assert_eq!(studio.editor_spec().unwrap().target, Target::Rp2040);
    }

    #[test]
    fn studio_records_messages_only_between_start_and_stop() {
        let directory =
            std::env::temp_dir().join(format!("nrios-studio-record-{}", std::process::id()));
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
