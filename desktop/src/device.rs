use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use nrios_core::gpio::Config;
use nrios_core::package::{ABI, MAX_INSTALL, Package, Target, signed_parts};
use nrios_core::protocol::{self, Decoder};

const TIMEOUT: Duration = Duration::from_secs(3);

trait Transport: Read + Write + Send {}
impl<T: Read + Write + Send> Transport for T {}

#[derive(Clone, Debug)]
pub enum Endpoint {
    Serial(String),
    Emulator(u16),
}

impl Endpoint {
    pub fn label(&self) -> String {
        match self {
            Self::Serial(port) => port.clone(),
            Self::Emulator(port) => format!("QEMU · 127.0.0.1:{port}"),
        }
    }

    fn open(&self) -> Result<Box<dyn Transport>, String> {
        match self {
            Self::Serial(path) => serialport::new(path, 115_200)
                .timeout(Duration::from_millis(150))
                .open()
                .map(|connection| Box::new(connection) as Box<dyn Transport>)
                .map_err(|error| error.to_string()),
            Self::Emulator(port) => {
                let address = SocketAddr::from((Ipv4Addr::LOCALHOST, *port));
                let connect = || -> io::Result<TcpStream> {
                    let stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
                    stream.set_read_timeout(Some(Duration::from_millis(150)))?;
                    stream.set_write_timeout(Some(TIMEOUT))?;
                    stream.set_nodelay(true)?;
                    Ok(stream)
                };
                connect()
                    .map(|connection| Box::new(connection) as Box<dyn Transport>)
                    .map_err(|error| error.to_string())
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub architecture: u16,
    pub abi: u16,
    pub slots: u8,
    pub code_bytes: u16,
    pub stack_bytes: u16,
    pub flash: u32,
    pub sram: u32,
    pub storage: u32,
}

impl Info {
    pub fn label(self) -> String {
        match self.target() {
            Some(target) => target.label().to_owned(),
            None if self.architecture == nrios_core::package::ARCH_STM32F205_QEMU && self.abi == 0 => "STM32F205 · Netduino2 (QEMU probe)".into(),
            None => format!("Architecture {:#06x}", self.architecture),
        }
    }

    pub fn target(self) -> Option<Target> {
        (self.abi == ABI)
            .then(|| Target::from_architecture(self.architecture))
            .flatten()
    }
    fn check_install(self, payload: &[u8], signed: bool) -> Result<(), String> {
        let target = self.target().ok_or("Unsupported processor or native ABI")?;
        if self.slots == 0 {
            return Err("This device does not offer native application slots".into());
        }
        if payload.len() > MAX_INSTALL {
            return Err("Application package exceeds the protocol size limit".into());
        }
        let bytes = if signed {
            signed_parts(payload)
                .ok_or("This device requires a signed NRS2 application package")?
                .1
        } else {
            payload
        };
        let app = Package::parse_for(bytes, target)
            .map_err(|error| format!("Invalid package for {}: {error:?}", target.label()))?;
        if app.metadata.code_len > self.code_bytes || app.metadata.stack > self.stack_bytes {
            return Err(format!(
                "Package uses {} code / {} stack bytes; device allows {} / {}",
                app.metadata.code_len, app.metadata.stack, self.code_bytes, self.stack_bytes
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: u32,
    pub version: u32,
    pub code_bytes: u16,
    pub stack_bytes: u16,
    pub name: String,
}

#[derive(Debug)]
pub struct PersistedFaults {
    pub pending: bool,
    pub failed: bool,
    pub remaining: u16,
    pub quota: u8,
    pub entries: Vec<nrios_core::fault_log::Entry>,
}

fn decode_persisted_faults(data: &[u8]) -> Result<PersistedFaults, String> {
    use nrios_core::fault_log::{self, Entry};
    if data.len() < 6 || data[0] != 1 || data[1] & !3 != 0 {
        return Err("Invalid persisted-fault response schema".into());
    }
    let remaining = u16::from_le_bytes([data[2], data[3]]);
    let quota = data[4];
    let count = usize::from(data[5]);
    if remaining > fault_log::CAPACITY || quota > fault_log::MAX_WRITES_PER_BOOT
        || count > fault_log::RETAINED || data.len() != 6 + count * fault_log::WIRE_LEN
    {
        return Err("Invalid persisted-fault limits or length".into());
    }
    let entries = data[6..].chunks_exact(fault_log::WIRE_LEN)
        .map(|wire| Entry::decode(wire).filter(|entry| entry.sequence <= u32::from(fault_log::CAPACITY))
            .ok_or("Malformed persisted-fault record"))
        .collect::<Result<Vec<_>, _>>()?;
    if entries.windows(2).any(|pair| pair[0].sequence != pair[1].sequence + 1) {
        return Err("Persisted fault records are not contiguous newest-first".into());
    }
    Ok(PersistedFaults {
        pending: data[1] & 1 != 0, failed: data[1] & 2 != 0, remaining, quota, entries,
    })
}

#[derive(Clone, Debug)]
pub struct RenameToken {
    pub app: App,
    generation: u32,
    tag: u32,
}

#[derive(Clone, Debug)]
pub struct Execution {
    pub exit_code: i32,
    pub events: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    pub number: u8,
    pub config: Config,
    pub high: bool,
}

#[derive(Clone, Debug)]
pub enum Gpio {
    Supported(Vec<Pin>),
    Unavailable(String),
}

#[derive(Clone, Debug)]
pub struct Task {
    pub id: u32,
    pub state: u8,
    pub exit_code: i32,
    pub cause: u32,
    pub pc: u32,
    pub address: u32,
    pub quanta: u16,
    pub last_event: Option<u32>,
}

impl Task {
    pub fn state_name(&self) -> &'static str {
        match self.state {
            1 => "Runnable",
            2 => "Exited",
            3 => "Faulted",
            4 => "Stopped",
            5 => "Budget exceeded",
            6 => "Paused",
            _ => "Unknown state",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Scheduler {
    pub isolated: bool,
    pub tasks: Vec<Task>,
}

/// Editor controls operate on the exact selected installed project identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectTaskAction {
    Start,
    Pause,
    Resume,
    Stop,
}

impl ProjectTaskAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Pause => "Pause",
            Self::Resume => "Resume",
            Self::Stop => "Stop",
        }
    }

    pub fn available(self, state: Option<u8>) -> bool {
        match self {
            Self::Start => matches!(state, None | Some(2..=5)),
            Self::Pause => state == Some(1),
            Self::Resume => state == Some(6),
            Self::Stop => matches!(state, Some(1 | 6)),
        }
    }
}

pub fn check_project_target(info: Info, target: Target) -> Result<(), String> {
    if info.target() != Some(target) {
        return Err("Connected device does not match the project target or ABI".into());
    }
    if info.slots == 0 || !matches!(target, Target::Esp32C3 | Target::Esp32C6) {
        return Err("Project task controls currently require ESP32-C3/C6 scheduler firmware".into());
    }
    Ok(())
}

pub fn check_project_app(apps: &[App], id: u32, name: &str, version: u32) -> Result<(), String> {
    let matching = apps.iter().find(|app| app.id == id)
        .ok_or("Project is not installed on this device")?;
    if matching.name != name || matching.version != version {
        return Err(format!("Installed name or version for application {id} differs from the saved project"));
    }
    Ok(())
}

impl Scheduler {
    pub fn state_of(&self, id: u32) -> Option<u8> {
        self.tasks.iter().find(|task| task.id == id).map(|task| task.state)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Security {
    pub signed: bool,
    pub isolated: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct I2c {
    pub sda: u8,
    pub scl: u8,
    pub write_limit: u8,
    pub read_limit: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct Spi {
    pub sck: u8,
    pub mosi: u8,
    pub miso: u8,
    pub cs: u8,
    pub max_bytes: u8,
    pub clock_hz: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Pwm {
    pub pin: u8,
    pub frequency_hz: u16,
    pub duty: u8,
    pub active: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Adc {
    pub pin: u8,
    pub bits: u8,
    pub reference: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct EnvironmentalSample {
    pub temperature_centi: i32,
    pub pressure_pa: u32,
    pub humidity_milli: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Display {
    pub addresses: [u8; 2],
    pub width: u8,
    pub height: u8,
    pub max_text: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct KernelCapabilities {
    pub min_weight: u8,
    pub max_weight: u8,
    pub mailbox_depth: u8,
    pub max_restarts: u8,
    pub can_export: bool,
    pub can_rename: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootRetry {
    pub id: u32,
    pub generation: u32,
    pub tag: u32,
    pub limit: u8,
}

#[derive(Clone, Debug)]
pub struct Autostart {
    pub state: u8,
    pub selected: Vec<u32>,
    // None means the older firmware does not expose persistent retries.
    pub retries: Option<Vec<BootRetry>>,
}

impl Autostart {
    pub fn forget(&mut self, id: u32) {
        self.selected.retain(|entry| *entry != id);
        if let Some(retries) = &mut self.retries {
            retries.retain(|entry| entry.id != id);
        }
    }
}

fn parse_boot_retries(data: &[u8]) -> Result<Autostart, String> {
    let [state @ 0..=4, count @ 0..=2, records @ ..] = data else {
        return Err("Malformed boot retry state".into());
    };
    if records.len() != usize::from(*count) * protocol::BOOT_RETRY_RECORD {
        return Err("Malformed boot retry app list".into());
    }
    let mut selected = Vec::new();
    let mut retries = Vec::new();
    for row in records.chunks_exact(protocol::BOOT_RETRY_RECORD) {
        let entry = BootRetry {
            id: dword(row, 0), generation: dword(row, 4), tag: dword(row, 8), limit: row[12],
        };
        if entry.id == 0 || entry.generation == 0 || entry.limit > nrios_core::kernel::MAX_RESTARTS
            || selected.contains(&entry.id)
        {
            return Err("Invalid boot retry app identity or count".into());
        }
        selected.push(entry.id);
        retries.push(entry);
    }
    Ok(Autostart { state: *state, selected, retries: Some(retries) })
}

fn parse_autostart(data: &[u8]) -> Result<Autostart, String> {
    let [state @ 0..=4, count @ 0..=2, ids @ ..] = data else {
        return Err("Malformed autostart state".into());
    };
    if ids.len() != 4 * usize::from(*count) {
        return Err("Malformed autostart app list".into());
    }
    let mut selected = Vec::new();
    for bytes in ids.chunks_exact(4) {
        let id = dword(bytes, 0);
        if id == 0 || selected.contains(&id) {
            return Err("Invalid autostart application ID".into());
        }
        selected.push(id);
    }
    Ok(Autostart {
        state: *state,
        selected,
        retries: None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinOwner {
    Free,
    Management,
    Pwm,
    Application(u32),
}

#[derive(Clone, Debug)]
pub struct Ownership {
    pub app_claims: bool,
    pub pins: Vec<(u8, PinOwner)>,
}

#[derive(Clone, Debug)]
pub struct BusOwnership {
    pub app_claims: bool,
    pub capacity: u8,
    pub leases: Vec<(nrios_core::resources::BusKey, u32)>,
}

#[derive(Clone, Copy, Debug)]
pub struct ModulePreferences {
    pub settings: nrios_core::module_settings::Settings,
    pub generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tmp102Preferences {
    pub profile: nrios_core::tmp102_profile::Profile,
    pub generation: u16,
    pub remaining: u16,
}

fn tmp102_preferences(data: &[u8]) -> Result<Tmp102Preferences, String> {
    use nrios_core::tmp102_profile::{CAPACITY, Profile};
    let &[enabled, address, gl, gh, rl, rh] = data else {
        return Err("Malformed TMP102 preference response".into());
    };
    let profile = Profile::from_bytes([enabled, address]).ok_or("Malformed saved TMP102 profile")?;
    let generation = u16::from_le_bytes([gl, gh]);
    let remaining = u16::from_le_bytes([rl, rh]);
    if u32::from(generation) + u32::from(remaining) > u32::from(CAPACITY) {
        return Err("Invalid TMP102 journal counters".into());
    }
    Ok(Tmp102Preferences { profile, generation, remaining })
}

fn i2c_module_catalog(data: &[u8]) -> Result<Vec<nrios_core::i2c_modules::Descriptor>, String> {
    use nrios_core::i2c_modules::{CATALOG, CATALOG_SCHEMA, ROW_LEN, SAVED_PREFERENCES};
    let &[schema, count, ref rows @ ..] = data else {
        return Err("Missing I²C module catalog header".into());
    };
    if schema != CATALOG_SCHEMA || rows.len() != usize::from(count) * ROW_LEN || count > 15 {
        return Err("Invalid I²C module catalog shape".into());
    }
    let mut ids = [false; 256];
    let mut listed = Vec::new();
    for row in rows.chunks_exact(ROW_LEN) {
        let [id, first, last, flags] = <[u8; ROW_LEN]>::try_from(row).unwrap();
        if id == 0 || ids[usize::from(id)] || first < 8 || first > last || last > 0x77 {
            return Err("Invalid or duplicate I²C module descriptor".into());
        }
        ids[usize::from(id)] = true;
        if let Some(descriptor) = CATALOG.iter().find(|entry| entry.chip as u8 == id) {
            if (first, last) != (descriptor.first, descriptor.last)
                || flags & !descriptor.flags != 0
                || flags & !SAVED_PREFERENCES != descriptor.flags & !SAVED_PREFERENCES
            {
                return Err("Unsupported I²C module descriptor revision".into());
            }
            listed.push(nrios_core::i2c_modules::Descriptor { flags, ..*descriptor });
        }
    }
    Ok(listed)
}

fn module_preferences(data: &[u8]) -> Result<ModulePreferences, String> {
    let [flags, bme, ssd, 0, a, b, c, d] = data else {
        return Err("Malformed module preference response".into());
    };
    let settings = nrios_core::module_settings::Settings::decode([*flags, *bme, *ssd])
        .ok_or("Malformed saved module configuration")?;
    Ok(ModulePreferences {
        settings,
        generation: u32::from_le_bytes([*a, *b, *c, *d]),
    })
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub info: Info,
    pub apps: Vec<App>,
    pub gpio: Gpio,
    pub scheduler: Option<Scheduler>,
    pub stack_usage: Option<Vec<nrios_core::stack_usage::Row>>,
    pub kernel: Option<KernelCapabilities>,
    pub autostart: Option<Autostart>,
    pub ownership: Option<Ownership>,
    pub bus_ownership: Option<BusOwnership>,
    pub module_preferences: Option<ModulePreferences>,
    pub data_limits: Option<(u8, u8)>,
    pub watchdog_app: Option<u32>,
    pub security: Option<Security>,
    pub ecm: Option<nrios_core::ecm::Report>,
    pub i2c: Option<I2c>,
    pub spi: Option<Spi>,
    pub bme280: Option<[u8; 2]>,
    pub i2c_modules: Vec<nrios_core::i2c_modules::Descriptor>,
    pub tmp102_preferences: Option<Tmp102Preferences>,
    pub ssd1306: Option<Display>,
    pub pwm: Option<Pwm>,
    pub adc: Option<Adc>,
}

impl Snapshot {
    pub fn app_flash_locked(&self) -> bool {
        self.app_flash_lock_reason().is_some()
    }

    pub fn app_flash_lock_reason(&self) -> Option<&'static str> {
        use nrios_core::ecm::{self, Source};

        let report = self.ecm?;
        match report.source {
            Source::AvrNano | Source::AvrMega | Source::AvrNanoFixture | Source::AvrMegaFixture
                if report.flag(ecm::AVR_BLB01) == Some(true) =>
            {
                Some("AVR BLB01 locks application flash writes")
            }
            Source::Stm32F100Options | Source::Stm32F405Options => {
                match report.flag(ecm::STM32_APP_FLASH_WRITE_PROTECTION) {
                    Some(true) => Some("STM32 application flash is write-protected"),
                    None => Some("STM32 application flash protection state is unknown"),
                    Some(false) => None,
                }
            }
            Source::Stm32F100Fixture | Source::Stm32F405Fixture
                if report.flag(ecm::STM32_APP_FLASH_WRITE_PROTECTION) == Some(true) =>
            {
                Some("Modeled STM32 application flash is write-protected")
            }
            _ => None,
        }
    }
}

#[derive(Debug)]
enum Error {
    Status(u8),
    Transport(String),
    Format(&'static str),
}

impl From<Error> for String {
    fn from(error: Error) -> String {
        match error {
            Error::Transport(message) => message,
            Error::Format(message) => message.to_owned(),
            Error::Status(code) => match code {
                1 => "Protocol version mismatch",
                2 => "Operation unavailable on this firmware",
                3 => "Invalid request or application package",
                4 => "Application architecture or ABI is incompatible",
                5 => "Application integrity check failed",
                6 => "Device storage is unavailable or failed",
                7 => "All application slots are occupied",
                8 => "Application is no longer installed",
                9 => "Storage generation is exhausted",
                10 => "GPIO is unavailable for this operation",
                11 => "Application did not exit successfully. Read task diagnostics.",
                12 => "Application is running or task slots are occupied",
                13 => "Operation denied by signed deployment policy",
                14 => "Application version rollback or conflict",
                15 => "I²C bus error",
                16 => "I²C device did not acknowledge",
                17 => "I²C transaction timed out",
                18 => "Required memory isolation is unavailable",
                protocol::ADC_CONVERSION_FAILED => "ADC conversion failed",
                protocol::SPI_TIMEOUT => "SPI transaction timed out",
                protocol::BME280_CHIP_ID => "BME280 chip ID does not match",
                protocol::I2C_MODULE_DATA_INVALID => "Invalid I²C module sample format",
                protocol::BME280_INVALID_DATA => "Invalid BME280 calibration or sample",
                protocol::BME280_TIMEOUT => "BME280 measurement timed out",
                protocol::SSD1306_TIMEOUT => "SSD1306 update timed out",
                protocol::SPI_PIN_CONFLICT => "SPI controller or pins are already in use",
                protocol::SPI_BUS_ERROR => "SPI bus error",
                protocol::AVR_FLASH_WRITE_LOCKED => "AVR BLB01 locks application flash writes",
                protocol::MODULE_DISABLED => "Saved module is disabled".into(),
                protocol::APP_REVISION_CHANGED => "Application revision changed; refresh before retrying".into(),
                protocol::BUS_LEASE_BUSY => "Bus endpoint is leased by a native application".into(),
                protocol::STM32_FLASH_WRITE_LOCKED => {
                    "STM32 application flash is write-protected or its protection state is unknown"
                }
                _ => return format!("Device returned status {code}"),
            }
            .to_owned(),
        }
    }
}

pub struct Client {
    transport: Box<dyn Transport>,
    emulator: bool,
    sequence: u16,
    decoder: Decoder,
}

impl Client {
    pub fn open(endpoint: &Endpoint) -> Result<Self, String> {
        Ok(Self {
            transport: endpoint.open()?,
            emulator: matches!(endpoint, Endpoint::Emulator(_)),
            sequence: 0,
            decoder: Decoder::new(),
        })
    }

    fn request(&mut self, operation: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
        self.sequence = self.sequence.wrapping_add(1);
        let mut wire = vec![0; protocol::encoded_capacity(payload.len())];
        let wire = protocol::encode(operation, self.sequence, payload, &mut wire)
            .ok_or(Error::Format("Payload exceeds the device protocol limit"))?;
        self.transport
            .write_all(wire)
            .map_err(|error| Error::Transport(error.to_string()))?;
        self.transport
            .flush()
            .map_err(|error| Error::Transport(error.to_string()))?;

        let deadline = Instant::now() + TIMEOUT;
        let mut buffer = [0; 512];
        self.decoder.reset();
        while Instant::now() < deadline {
            let count = match self.transport.read(&mut buffer) {
                Ok(0) => return Err(Error::Transport("Device disconnected".into())),
                Ok(count) => count,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(Error::Transport(error.to_string())),
            };
            for &byte in &buffer[..count] {
                if let Some(frame) = self.decoder.push(byte)
                    && frame.operation == operation | protocol::RESPONSE
                    && frame.request == self.sequence
                {
                    if frame.version != protocol::VERSION {
                        return Err(Error::Format(
                            "Device returned a different protocol version",
                        ));
                    }
                    return match frame.payload.split_first() {
                        Some((&0, rest)) => Ok(rest.to_vec()),
                        Some((&status, _)) => Err(Error::Status(status)),
                        None => Err(Error::Format("Device returned an empty frame")),
                    };
                }
            }
        }
        Err(Error::Transport(
            "NriOS did not reply. Refresh the device before retrying a change.".into(),
        ))
    }

    pub(crate) fn info(&mut self) -> Result<Info, String> {
        let data = self.request(protocol::INFO, &[])?;
        if data.len() != 21 {
            return Err("Malformed device information".into());
        }
        let architecture = word(&data, 0);
        if architecture == nrios_core::package::ARCH_STM32F205_QEMU && !self.emulator {
            return Err("The Netduino2 profile is for local QEMU only, not a physical serial device".into());
        }
        Ok(Info {
            architecture,
            abi: word(&data, 2),
            slots: data[4],
            code_bytes: word(&data, 5),
            stack_bytes: word(&data, 7),
            flash: dword(&data, 9),
            sram: dword(&data, 13),
            storage: dword(&data, 17),
        })
    }

    pub(crate) fn security(&mut self) -> Result<Option<Security>, String> {
        match self.request(protocol::SECURITY_INFO, &[]) {
            Ok(data) => match data.as_slice() {
                &[signed @ 0..=1, isolated @ 0..=1] => Ok(Some(Security {
                    signed: signed == 1,
                    isolated: isolated == 1,
                })),
                _ => Err("Malformed security response".into()),
            },
            Err(Error::Status(2)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn snapshot(&mut self) -> Result<Snapshot, String> {
        let info = self.info()?;
        let apps = if info.slots > 0 {
            self.apps()?
        } else {
            Vec::new()
        };
        let gpio = match self.request(protocol::GPIO_LIST, &[]) {
            Ok(data) => Gpio::Supported(pins(&data)?),
            Err(error @ (Error::Status(2) | Error::Status(6))) => Gpio::Unavailable(error.into()),
            Err(error) => return Err(error.into()),
        };
        let scheduler = self.scheduler()?;
        let stack_usage = if matches!(info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
            self.stack_usage(info.stack_bytes)?
        } else { None };
        let kernel = if matches!(
            info.target(),
            Some(Target::Esp32C3 | Target::Esp32C6 | Target::Rp2350Riscv)
        ) {
            self.kernel_capabilities()?
        } else {
            None
        };
        let autostart = if matches!(info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
            self.autostart()?
        } else {
            None
        };
        let ownership = if matches!(info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
            self.pin_owners()?
        } else {
            None
        };
        let bus_ownership = if matches!(info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
            self.bus_owners()?
        } else {
            None
        };
        let module_preferences = if matches!(info.target(), Some(Target::Esp32C3 | Target::Esp32C6))
        {
            self.module_preferences()?
        } else {
            None
        };
        let watchdog_app = if matches!(info.target(), Some(Target::Atmega328p | Target::Atmega2560))
        {
            match self.request(protocol::LAST_RUN_FAULT, &[]) {
                Ok(data) => match data.as_slice() {
                    [] | [_, _, _, _, 2, _, _, _, _] => None,
                    [_, _, _, _, 3, 0, 0, 0, 0] => Some(dword(&data, 0)),
                    _ => return Err("Malformed AVR fault report".into()),
                },
                Err(Error::Status(2)) => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        let security = self.security()?;
        let ecm = match self.request(protocol::ECM_INFO, &[]) {
            Ok(bytes) => Some(
                nrios_core::ecm::Report::decode(&bytes).ok_or("Malformed ECM hardware report")?,
            ),
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
        let i2c = match self.request(protocol::I2C_INFO, &[]) {
            Ok(data) => match data.as_slice() {
                &[sda, scl, write_limit, read_limit, _] => Some(I2c {
                    sda,
                    scl,
                    write_limit,
                    read_limit,
                }),
                _ => return Err("Malformed I²C capability response".into()),
            },
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
        let spi = match self.request(protocol::SPI_INFO, &[]) {
            Ok(data) => match data.as_slice() {
                &[sck, mosi, miso, cs, max_bytes @ 1..=64, _, _, _, _] => Some(Spi {
                    sck,
                    mosi,
                    miso,
                    cs,
                    max_bytes,
                    clock_hz: dword(&data, 5),
                }),
                _ => return Err("Malformed SPI capability response".into()),
            },
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
        let i2c_modules = if i2c.is_some() && matches!(info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
            match self.request(protocol::I2C_MODULE_CATALOG, &[]) {
                Ok(data) => i2c_module_catalog(&data)?,
                Err(Error::Status(2 | 13)) => Vec::new(),
                Err(error) => return Err(error.into()),
            }
        } else {
            Vec::new()
        };
        let tmp102_preferences = if i2c_modules.iter().any(|m| m.chip == nrios_core::i2c_modules::Chip::Tmp102) {
            match self.request(protocol::TMP102_PROFILE, &[]) {
                Ok(data) => Some(tmp102_preferences(&data)?),
                Err(Error::Status(2 | 6 | 13)) => None,
                Err(error) => return Err(error.into()),
            }
        } else { None };
        let bme280 = match self.request(protocol::BME280_INFO, &[]) {
            Ok(data) if data == [0x76, 0x77] => Some([0x76, 0x77]),
            Ok(_) => return Err("Malformed BME280 capability response".into()),
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
        let ssd1306 = match self.request(protocol::SSD1306_INFO, &[]) {
            Ok(data) => match data.as_slice() {
                &[
                    first,
                    second,
                    width @ 1..=128,
                    height @ 1..=64,
                    max_text @ 1..=16,
                ] => Some(Display {
                    addresses: [first, second],
                    width,
                    height,
                    max_text,
                }),
                _ => return Err("Malformed SSD1306 capability response".into()),
            },
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
        let pwm = match self.request(protocol::PWM_INFO, &[]) {
            Ok(data) => Some(pwm(&data)?),
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
        let adc = match self.request(protocol::ADC_INFO, &[]) {
            Ok(data) => match data.as_slice() {
                &[pin, bits @ 1..=16, reference @ 1..=2] => Some(Adc {
                    pin,
                    bits,
                    reference,
                }),
                _ => return Err("Malformed ADC capability response".into()),
            },
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
        let data_limits = if matches!(info.target(), Some(Target::Esp32C3 | Target::Esp32C6)) {
            match self.request(protocol::APP_DATA_CAPS, &[]) {
                Ok(data) => match data.as_slice() {
                    &[keys @ 1..=4, writes @ 1..=4] => Some((keys, writes)),
                    _ => return Err("Invalid application data limits".into()),
                },
                Err(Error::Status(2 | 6 | 13)) => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        Ok(Snapshot {
            info,
            apps,
            gpio,
            scheduler,
            stack_usage,
            kernel,
            autostart,
            ownership,
            bus_ownership,
            module_preferences,
            data_limits,
            watchdog_app,
            security,
            ecm,
            i2c,
            spi,
            bme280,
            i2c_modules,
            tmp102_preferences,
            ssd1306,
            pwm,
            adc,
        })
    }

    pub fn apps(&mut self) -> Result<Vec<App>, String> {
        let data = self.request(protocol::LIST, &[])?;
        let Some((&count, body)) = data.split_first() else {
            return Err("Device returned an empty app list".into());
        };
        if body.len() != usize::from(count) * 30 {
            return Err("Malformed application list".into());
        }
        body.chunks_exact(30).map(app).collect()
    }

    pub fn export_package(&mut self, id: u32) -> Result<Vec<u8>, String> {
        use nrios_core::package::{HEADER_LEN, MAX_PACKAGE};
        let info = self.info()?;
        let target = info.target().ok_or("Unsupported processor or native ABI")?;
        let mut bytes = Vec::new();
        let mut revision = None;
        loop {
            let mut query = [0; 6];
            query[..4].copy_from_slice(&id.to_le_bytes());
            query[4..].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
            let response = self.request(protocol::EXPORT_PACKAGE, &query)?;
            if !(protocol::EXPORT_HEADER + 1..=protocol::MAX_RESPONSE - 1).contains(&response.len())
            {
                return Err("Invalid export chunk length".into());
            }
            let total = usize::from(word(&response, 0));
            let offset = usize::from(word(&response, 2));
            let tag = dword(&response, 4);
            let payload = &response[protocol::EXPORT_HEADER..];
            if !(HEADER_LEN + 4..=MAX_PACKAGE).contains(&total)
                || offset != bytes.len()
                || offset + payload.len() > total
            {
                return Err("Invalid export size or offset".into());
            }
            if revision.is_some_and(|prior| prior != (total, tag)) {
                return Err("Application changed during export; retry".into());
            }
            revision = Some((total, tag));
            bytes.extend_from_slice(payload);
            if bytes.len() == total {
                let package = Package::parse_for(&bytes, target)
                    .map_err(|error| format!("Exported package failed validation: {error:?}"))?;
                if package.metadata.id != id || package.export_tag() != tag {
                    return Err("Exported package was not the requested revision".into());
                }
                return Ok(bytes);
            }
        }
    }

    pub fn rename_token(&mut self, id: u32) -> Result<RenameToken, String> {
        let response = self.request(protocol::APP_RENAME, &id.to_le_bytes())?;
        if response.len() != 42 || dword(&response, 0) != id || dword(&response, 4) == 0 {
            return Err("Malformed application rename identity".into());
        }
        let app = app(&response[12..])?;
        if app.id != id {
            return Err("Rename identity does not match the requested app".into());
        }
        Ok(RenameToken { app, generation: dword(&response, 4), tag: dword(&response, 8) })
    }

    pub fn rename_application(&mut self, token: RenameToken, name: &str) -> Result<App, String> {
        if !(1..=16).contains(&name.len()) || name.bytes().all(|byte| byte == b' ')
            || !name.bytes().all(|byte| (32..=126).contains(&byte))
        {
            return Err("Name must have 1–16 printable ASCII bytes and not be blank".into());
        }
        let mut payload = token.app.id.to_le_bytes().to_vec();
        payload.extend(token.generation.to_le_bytes());
        payload.extend(token.tag.to_le_bytes());
        payload.extend(name.as_bytes());
        let next = app(&self.request(protocol::APP_RENAME, &payload)?)?;
        if next.id != token.app.id || next.version != token.app.version || next.code_bytes != token.app.code_bytes
            || next.stack_bytes != token.app.stack_bytes || next.name != name
        {
            return Err("Rename was not confirmed by the device; refresh the application list".into());
        }
        Ok(next)
    }

    pub fn deploy_project(&mut self, payload: &[u8], project: &crate::project::Project) -> Result<App, String> {
        if crate::project::Project::load(&project.path)? != *project {
            return Err("Project or dependency declarations changed on disk; reopen and build again".into());
        }
        self.install_project_with_dependencies(payload, project.dependencies(), Some(project))
    }

    #[cfg(test)]
    pub fn install_project(&mut self, payload: &[u8]) -> Result<App, String> {
        self.install_project_with_dependencies(payload, &[], None)
    }

    fn install_project_with_dependencies(
        &mut self,
        payload: &[u8],
        dependencies: &[crate::project::Dependency],
        project: Option<&crate::project::Project>,
    ) -> Result<App, String> {
        let info = self.info()?;
        let signed = self.security()?.is_some_and(|policy| policy.signed);
        info.check_install(payload, signed)?;
        let target = info.target().ok_or("Unsupported project target")?;
        let metadata = Package::parse_for(payload, target)
            .map_err(|error| format!("{error:?}"))?
            .metadata;
        let name_len = metadata
            .name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(metadata.name.len());
        let name =
            std::str::from_utf8(&metadata.name[..name_len]).map_err(|error| error.to_string())?;
        if let Some(project) = project {
            let spec = project.spec(target);
            if metadata.id != spec.id || metadata.version != spec.version || metadata.stack != spec.stack
                || name != spec.name
            {
                return Err("The built package does not match the saved project metadata; build again".into());
            }
        }
        let installed = self.apps()?;
        crate::project::check_dependencies(metadata.id, dependencies, &installed)?;
        if installed.iter()
            .any(|app| app.id == metadata.id && app.name != name)
        {
            return Err(format!(
                "Application ID {} already belongs to a different app; assign this project a different ID",
                metadata.id
            ));
        }
        self.install(payload)
    }

    pub fn install_checked(&mut self, payload: &[u8]) -> Result<App, String> {
        let info = self.info()?;
        let signed = self.security()?.is_some_and(|policy| policy.signed);
        info.check_install(payload, signed)?;
        self.install(payload)
    }

    pub fn install(&mut self, payload: &[u8]) -> Result<App, String> {
        app(&self.request(protocol::INSTALL, payload)?)
    }

    pub fn remove(&mut self, id: u32) -> Result<(), String> {
        if self
            .request(protocol::REMOVE, &id.to_le_bytes())?
            .is_empty()
        {
            Ok(())
        } else {
            Err("Malformed remove response".into())
        }
    }

    pub fn run(&mut self, id: u32) -> Result<Execution, String> {
        self.run_with_location(id, false).map_err(|(message, _)| message)
    }

    pub fn run_with_location(
        &mut self,
        id: u32,
        resolve: bool,
    ) -> Result<Execution, (String, Option<protocol::FaultLocation>)> {
        let data = match self.request(protocol::RUN, &id.to_le_bytes()) {
            Ok(data) => data,
            Err(error @ Error::Status(11)) => {
                if let Ok(detail) = self.request(protocol::LAST_RUN_FAULT, &[])
                    && detail.len() == 9
                    && dword(&detail, 0) == id
                {
                    let reason = match detail[4] {
                        1 => {
                            let xtensa =
                                self.request(protocol::INFO, &[]).ok().is_some_and(|info| {
                                    info.len() == 21
                                        && Target::from_architecture(word(&info, 0))
                                            .is_some_and(Target::is_xtensa)
                                });
                            if xtensa {
                                "raised an Xtensa exception"
                            } else {
                                "raised HardFault"
                            }
                        }
                        2 => "exceeded its execution budget",
                        3 => return Err((format!("Application {id} caused a watchdog reset"), None)),
                        protocol::FAULT_RISCV_TRAP => "raised a RISC-V trap",
                        _ => return Err((error.into(), None)),
                    };
                    let pc = dword(&detail, 5);
                    let location = if resolve {
                        self.last_fault_location().ok().flatten().filter(|site| site.app_id == id)
                    } else {
                        None
                    };
                    return Err((format!("Application {id} {reason} at PC 0x{pc:08X}"), location));
                }
                return Err((error.into(), None));
            }
            Err(error) => return Err((error.into(), None)),
        };
        if data.len() < 5 || data.len() != 5 + usize::from(data[4]) * 4 {
            return Err(("Malformed execution results".into(), None));
        }
        Ok(Execution {
            exit_code: dword(&data, 0) as i32,
            events: data[5..]
                .chunks_exact(4)
                .map(|event| dword(event, 0))
                .collect(),
        })
    }

    pub fn last_fault_location(&mut self) -> Result<Option<protocol::FaultLocation>, String> {
        match self.request(protocol::LAST_FAULT_LOCATION, &[]) {
            Ok(bytes) if bytes.is_empty() => Ok(None),
            Ok(bytes) => protocol::FaultLocation::decode(&bytes)
                .map(Some)
                .ok_or_else(|| "Malformed application fault location".into()),
            Err(Error::Status(2)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn bus_owners(&mut self) -> Result<Option<BusOwnership>, String> {
        use nrios_core::resources::BusKey;
        let data = match self.request(protocol::BUS_OWNERS, &[]) {
            Ok(data) => data,
            Err(Error::Status(2)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let [cap @ 0..=1, capacity @ 1..=4, count, rows @ ..] = data.as_slice() else {
            return Err("Malformed bus ownership header".into());
        };
        if count > capacity || rows.len() != 6 * usize::from(*count) {
            return Err("Malformed bus ownership rows".into());
        }
        let mut leases = Vec::new();
        for row in rows.chunks_exact(6) {
            let key = BusKey::from_wire(u32::from(row[0]), u32::from(row[1]))
                .ok_or("Malformed bus endpoint")?;
            let id = dword(row, 2);
            if id == 0 || leases.iter().any(|(prior, _)| *prior == key) {
                return Err("Invalid or duplicate bus owner".into());
            }
            leases.push((key, id));
        }
        Ok(Some(BusOwnership {
            app_claims: *cap == 1,
            capacity: *capacity,
            leases,
        }))
    }

    pub fn pin_owners(&mut self) -> Result<Option<Ownership>, String> {
        let data = match self.request(protocol::GPIO_OWNERS, &[]) {
            Ok(data) => data,
            Err(Error::Status(2)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let [cap @ 0..=1, count, rows @ ..] = data.as_slice() else {
            return Err("Malformed pin ownership header".into());
        };
        if rows.len() != 6 * usize::from(*count) {
            return Err("Malformed pin ownership rows".into());
        }
        let mut pins = Vec::new();
        for row in rows.chunks_exact(6) {
            let pin = row[0];
            let owner = match (row[1], dword(row, 2)) {
                (0, 0) => PinOwner::Free,
                (1, 0) => PinOwner::Management,
                (2, 0) => PinOwner::Pwm,
                (3, app) if app != 0 => PinOwner::Application(app),
                _ => return Err("Unknown or invalid pin owner".into()),
            };
            if pins.iter().any(|(prior, _)| *prior == pin) {
                return Err("Duplicate pin in ownership snapshot".into());
            }
            pins.push((pin, owner));
        }
        Ok(Some(Ownership {
            app_claims: *cap == 1,
            pins,
        }))
    }

    pub fn autostart(&mut self) -> Result<Option<Autostart>, String> {
        match self.request(protocol::BOOT_RETRY_LIST, &[]) {
            Ok(data) => return parse_boot_retries(&data).map(Some),
            Err(Error::Status(2)) => {}
            Err(Error::Status(6 | 13)) => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        match self.request(protocol::AUTOSTART_LIST, &[]) {
            Ok(data) => parse_autostart(&data).map(Some),
            Err(Error::Status(2 | 6 | 13)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn set_autostart(&mut self, id: u32, enabled: bool) -> Result<Autostart, String> {
        let mut payload = [0; 5];
        payload[..4].copy_from_slice(&id.to_le_bytes());
        payload[4] = u8::from(enabled);
        parse_autostart(&self.request(protocol::AUTOSTART_SET, &payload)?)?;
        self.autostart()?.ok_or("Autostart selection is no longer readable".into())
    }

    pub fn set_boot_retry(&mut self, identity: BootRetry, limit: u8) -> Result<Autostart, String> {
        let mut payload = [0; protocol::BOOT_RETRY_RECORD];
        payload[..4].copy_from_slice(&identity.id.to_le_bytes());
        payload[4..8].copy_from_slice(&identity.generation.to_le_bytes());
        payload[8..12].copy_from_slice(&identity.tag.to_le_bytes());
        payload[12] = limit;
        parse_boot_retries(&self.request(protocol::BOOT_RETRY_SET, &payload)?)
    }

    pub fn skip_autostart(&mut self) -> Result<Autostart, String> {
        parse_autostart(&self.request(protocol::AUTOSTART_SKIP, &[])?)?;
        self.autostart()?.ok_or("Autostart selection is no longer readable".into())
    }

    pub fn kernel_capabilities(&mut self) -> Result<Option<KernelCapabilities>, String> {
        match self.request(protocol::TASK_START_WEIGHTED, &[]) {
            Ok(data) => match data.as_slice() {
                &[min_weight, max_weight, mailbox_depth]
                    if nrios_core::kernel::valid_weight(min_weight)
                        && nrios_core::kernel::valid_weight(max_weight)
                        && min_weight <= max_weight
                        && mailbox_depth > 0 =>
                {
                    let max_restarts = match self.request(protocol::TASK_START_RECOVERABLE, &[]) {
                        Ok(data) => match data.as_slice() {
                            &[limit] if (1..=nrios_core::kernel::MAX_RESTARTS).contains(&limit) => {
                                limit
                            }
                            _ => return Err("Invalid task recovery capabilities".into()),
                        },
                        Err(Error::Status(2)) => 0,
                        Err(error) => return Err(error.into()),
                    };
                    let can_export = match self.request(protocol::EXPORT_PACKAGE, &[]) {
                        Ok(data) if data == [1] => true,
                        Ok(_) => return Err("Invalid package export capabilities".into()),
                        Err(Error::Status(2 | 13)) => false,
                        Err(error) => return Err(error.into()),
                    };
                    let can_rename = match self.request(protocol::APP_RENAME, &[]) {
                        Ok(data) if data == [16] => true,
                        Ok(_) => return Err("Invalid application rename capabilities".into()),
                        Err(Error::Status(2 | 6 | 13)) => false,
                        Err(error) => return Err(error.into()),
                    };
                    Ok(Some(KernelCapabilities {
                        max_restarts,
                        can_export,
                        can_rename,
                        min_weight,
                        max_weight,
                        mailbox_depth,
                    }))
                }
                _ => Err("Invalid kernel capabilities".into()),
            },
            Err(Error::Status(2)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn start_weighted(&mut self, id: u32, weight: u8) -> Result<Scheduler, String> {
        let mut payload = [0; 5];
        payload[..4].copy_from_slice(&id.to_le_bytes());
        payload[4] = weight;
        scheduler(&self.request(protocol::TASK_START_WEIGHTED, &payload)?)
    }

    pub fn start_recoverable(
        &mut self,
        id: u32,
        weight: u8,
        restarts: u8,
    ) -> Result<Scheduler, String> {
        let mut payload = [0; 6];
        payload[..4].copy_from_slice(&id.to_le_bytes());
        payload[4..].copy_from_slice(&[weight, restarts]);
        scheduler(&self.request(protocol::TASK_START_RECOVERABLE, &payload)?)
    }

    pub fn recovery_info(&mut self) -> Result<Vec<(u32, u8, u8)>, String> {
        let data = self.request(protocol::TASK_RECOVERY_INFO, &[])?;
        let Some((&count, records)) = data.split_first() else {
            return Err("Missing recovery record count".into());
        };
        if count > 2 || records.len() != usize::from(count) * 6 {
            return Err("Invalid recovery record count".into());
        }
        records
            .chunks_exact(6)
            .map(|row| {
                let id = dword(row, 0);
                let limit = row[4];
                let attempts = row[5];
                if id == 0 || limit > nrios_core::kernel::MAX_RESTARTS || attempts > limit {
                    return Err("Invalid recovery record".into());
                }
                Ok((id, limit, attempts))
            })
            .collect()
    }

    pub fn app_events(&mut self, cursor: crate::event_view::Cursor) -> Result<Option<crate::event_view::Page>, String> {
        let proposal = getrandom::u64().map_err(|error| format!("Cannot label event stream: {error}"))?.max(1);
        match self.request(protocol::APP_EVENT_STREAM, &cursor.encode(proposal)) {
            Ok(data) => crate::event_view::Page::decode(cursor, &data).map(Some),
            Err(Error::Status(2 | 6)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn persisted_faults(&mut self) -> Result<Option<PersistedFaults>, String> {
        match self.request(protocol::PERSISTED_FAULTS, &[]) {
            Ok(data) => decode_persisted_faults(&data).map(Some),
            Err(Error::Status(2 | 6)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn crash_history(&mut self) -> Result<Vec<protocol::CrashRecord>, String> {
        let data = self.request(protocol::CRASH_HISTORY, &[])?;
        let Some((&count, records)) = data.split_first() else {
            return Err("Missing crash history record count".into());
        };
        if usize::from(count) > nrios_core::kernel::CRASH_HISTORY_DEPTH
            || records.len() != usize::from(count) * protocol::CrashRecord::LENGTH
        {
            return Err("Invalid crash history size".into());
        }
        records
            .chunks_exact(protocol::CrashRecord::LENGTH)
            .map(|record| {
                protocol::CrashRecord::decode(record)
                    .ok_or_else(|| "Invalid crash history record".into())
            })
            .collect()
    }

    pub fn control_project_task(
        &mut self,
        spec: &crate::build::Spec,
        action: ProjectTaskAction,
    ) -> Result<Scheduler, String> {
        check_project_target(self.info()?, spec.target)?;
        if self.kernel_capabilities()?.is_none() {
            return Err("The connected firmware does not advertise RV32 task controls".into());
        }
        check_project_app(&self.apps()?, spec.id, &spec.name, spec.version)?;
        let current = self.scheduler()?.ok_or("Task state is unavailable on the device")?;
        if !action.available(current.state_of(spec.id)) {
            return Err(format!("{} is unavailable for the current task state; refresh device status", action.label()));
        }
        match action {
            ProjectTaskAction::Start => self.start(spec.id),
            ProjectTaskAction::Pause => self.set_paused(spec.id, true),
            ProjectTaskAction::Resume => self.set_paused(spec.id, false),
            ProjectTaskAction::Stop => self.stop(spec.id),
        }
    }

    pub fn start(&mut self, id: u32) -> Result<Scheduler, String> {
        scheduler(&self.request(protocol::TASK_START, &id.to_le_bytes())?)
    }

    pub fn stack_usage(&mut self, maximum: u16) -> Result<Option<Vec<nrios_core::stack_usage::Row>>, String> {
        match self.request(protocol::TASK_STACK_USAGE, &[]) {
            Ok(data) => decode_stack_usage(&data, maximum).map(Some),
            Err(Error::Status(2 | 13)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn scheduler(&mut self) -> Result<Option<Scheduler>, String> {
        match self.request(protocol::TASK_LIST, &[]) {
            Ok(data) => scheduler(&data).map(Some),
            Err(Error::Status(2)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn set_paused(&mut self, id: u32, paused: bool) -> Result<Scheduler, String> {
        let op = if paused {
            protocol::TASK_PAUSE
        } else {
            protocol::TASK_RESUME
        };
        scheduler(&self.request(op, &id.to_le_bytes())?)
    }

    pub fn stop(&mut self, id: u32) -> Result<Scheduler, String> {
        scheduler(&self.request(protocol::TASK_STOP, &id.to_le_bytes())?)
    }

    pub fn pwm_write(&mut self, duty: u8) -> Result<Pwm, String> {
        pwm(&self.request(protocol::PWM_WRITE, &[duty])?)
    }

    pub fn adc_read(&mut self) -> Result<u16, String> {
        let data = self.request(protocol::ADC_READ, &[])?;
        if data.len() != 2 {
            return Err("Malformed ADC reading".into());
        }
        Ok(word(&data, 0))
    }

    pub fn i2c_transfer(&mut self, address: u8, write: &[u8], read: u8) -> Result<Vec<u8>, String> {
        let count = u8::try_from(write.len()).map_err(|_| "I²C write is too large")?;
        let mut payload = vec![address, count, read];
        payload.extend_from_slice(write);
        let reply = self.request(protocol::I2C_TRANSFER, &payload)?;
        if reply.len() != usize::from(read) {
            return Err("Malformed I²C transfer response".into());
        }
        Ok(reply)
    }

    pub fn spi_transfer(&mut self, mode: u8, tx: &[u8]) -> Result<Vec<u8>, String> {
        let mut payload = Vec::with_capacity(1 + tx.len());
        payload.push(mode);
        payload.extend_from_slice(tx);
        let reply = self.request(protocol::SPI_TRANSFER, &payload)?;
        if reply.len() != tx.len() {
            return Err("Malformed SPI transfer response".into());
        }
        Ok(reply)
    }

    pub fn module_preferences(&mut self) -> Result<Option<ModulePreferences>, String> {
        match self.request(protocol::MODULE_SETTINGS, &[]) {
            Ok(data) => module_preferences(&data).map(Some),
            Err(Error::Status(2 | 6 | 13)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save_module_preferences(
        &mut self,
        settings: [u8; 3],
    ) -> Result<ModulePreferences, String> {
        module_preferences(&self.request(protocol::MODULE_SETTINGS_SET, &settings)?)
    }

    pub fn save_tmp102(&mut self, profile: nrios_core::tmp102_profile::Profile) -> Result<Tmp102Preferences, String> {
        let saved = tmp102_preferences(&self.request(protocol::TMP102_PROFILE, &profile.bytes())?)?;
        if saved.profile != profile {
            return Err("TMP102 preferences were not confirmed; refresh device".into());
        }
        Ok(saved)
    }

    pub fn tmp102_saved(&mut self, address: u8) -> Result<nrios_core::i2c_modules::Temperature, String> {
        Self::tmp102_reply(&self.request(protocol::TMP102_SAMPLE_SAVED, &[])?, address)
    }

    pub fn tmp102(&mut self, address: u8) -> Result<nrios_core::i2c_modules::Temperature, String> {
        use nrios_core::i2c_modules::{Chip, TMP102};
        if !TMP102.has_address(address) {
            return Err("Invalid TMP102 address".into());
        }
        let data = self.request(protocol::I2C_MODULE_TEMPERATURE, &[Chip::Tmp102 as u8, address])?;
        Self::tmp102_reply(&data, address)
    }

    fn tmp102_reply(data: &[u8], address: u8) -> Result<nrios_core::i2c_modules::Temperature, String> {
        use nrios_core::i2c_modules::{Chip, Temperature};
        let &[chip, from, mode, lo, hi] = data else {
            return Err("Malformed TMP102 temperature response".into());
        };
        if (chip, from) != (Chip::Tmp102 as u8, address) {
            return Err("TMP102 reply does not match the selected module address".into());
        }
        Temperature::from_wire([mode, lo, hi]).ok_or("Malformed TMP102 temperature response".into())
    }

    pub fn bme280_saved(&mut self) -> Result<EnvironmentalSample, String> {
        Self::environment(&self.request(protocol::BME280_SAMPLE_SAVED, &[])?)
    }

    pub fn bme280_sample(&mut self, address: u8) -> Result<EnvironmentalSample, String> {
        Self::environment(&self.request(protocol::BME280_SAMPLE, &[address])?)
    }

    fn environment(data: &[u8]) -> Result<EnvironmentalSample, String> {
        if data.len() != 12 {
            return Err("Malformed BME280 sample response".into());
        }
        Ok(EnvironmentalSample {
            temperature_centi: dword(&data, 0) as i32,
            pressure_pa: dword(&data, 4),
            humidity_milli: dword(&data, 8),
        })
    }

    pub fn ssd1306_show(&mut self, address: u8, first: &str, second: &str) -> Result<(), String> {
        self.display(Some(address), first, second)
    }

    pub fn ssd1306_saved(&mut self, first: &str, second: &str) -> Result<(), String> {
        self.display(None, first, second)
    }

    fn display(&mut self, address: Option<u8>, first: &str, second: &str) -> Result<(), String> {
        if [first, second]
            .iter()
            .any(|line| line.len() > 16 || !line.bytes().all(|byte| (b' '..=b'~').contains(&byte)))
        {
            return Err("Enter up to 16 printable ASCII characters per line".into());
        }
        let mut payload = Vec::with_capacity(3 + first.len() + second.len());
        payload.extend(address);
        payload.extend_from_slice(&[first.len() as u8, second.len() as u8]);
        payload.extend_from_slice(first.as_bytes());
        payload.extend_from_slice(second.as_bytes());
        let op = if address.is_some() {
            protocol::SSD1306_SHOW
        } else {
            protocol::SSD1306_SHOW_SAVED
        };
        let reply = self.request(op, &payload)?;
        if !reply.is_empty() {
            return Err("Malformed SSD1306 update response".into());
        }
        Ok(())
    }

    pub fn configure(&mut self, pin: u8, config: Config) -> Result<Vec<Pin>, String> {
        let [mode, initial, pull] = config.bytes();
        pins(&self.request(protocol::GPIO_CONFIGURE, &[pin, mode, initial, pull])?)
    }

    pub fn write_gpio(&mut self, pin: u8, high: bool) -> Result<Vec<Pin>, String> {
        pins(&self.request(protocol::GPIO_WRITE, &[pin, u8::from(high)])?)
    }
}

fn pwm(data: &[u8]) -> Result<Pwm, String> {
    match data {
        &[pin, hertz_lo, hertz_hi, duty, active @ 0..=1] => Ok(Pwm {
            pin,
            frequency_hz: u16::from_le_bytes([hertz_lo, hertz_hi]),
            duty,
            active: active == 1,
        }),
        _ => Err("Malformed PWM response".into()),
    }
}

fn decode_stack_usage(bytes: &[u8], maximum: u16) -> Result<Vec<nrios_core::stack_usage::Row>, String> {
    use nrios_core::stack_usage::{HEADER_LEN, MAX_ROWS, ROW_LEN, Row, SCHEMA};
    let &[schema, count, ref body @ ..] = bytes else { return Err("Malformed task stack report".into()); };
    let count = usize::from(count);
    if schema != SCHEMA || count > MAX_ROWS || bytes.len() != HEADER_LEN + count * ROW_LEN {
        return Err("Malformed task stack report".into());
    }
    let mut result: Vec<Row> = Vec::with_capacity(count);
    for chunk in body.chunks_exact(ROW_LEN) {
        let row = Row::decode(chunk, maximum).ok_or("Malformed task stack record")?;
        if result.iter().any(|old| old.id == row.id) {
            return Err("Duplicate task ID in stack report".into());
        }
        result.push(row);
    }
    Ok(result)
}

fn scheduler(bytes: &[u8]) -> Result<Scheduler, String> {
    if bytes.len() < 2 || bytes[1] > 1 || bytes.len() != 2 + usize::from(bytes[0]) * 28 {
        return Err("Malformed scheduler response".into());
    }
    let tasks = bytes[2..]
        .chunks_exact(28)
        .map(|item| Task {
            id: dword(item, 0),
            state: item[4],
            exit_code: dword(item, 5) as i32,
            cause: dword(item, 9),
            pc: dword(item, 13),
            address: dword(item, 17),
            quanta: word(item, 21),
            last_event: (item[23] == 1).then(|| dword(item, 24)),
        })
        .collect();
    Ok(Scheduler {
        isolated: bytes[1] == 1,
        tasks,
    })
}

fn app(bytes: &[u8]) -> Result<App, String> {
    if bytes.len() != 30 {
        return Err("Malformed application metadata".into());
    }
    let raw = &bytes[14..30];
    let len = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let name = std::str::from_utf8(&raw[..len])
        .map_err(|_| "Invalid application name")?
        .to_owned();
    Ok(App {
        id: dword(bytes, 0),
        version: dword(bytes, 4),
        code_bytes: word(bytes, 8),
        stack_bytes: word(bytes, 12),
        name,
    })
}

fn pins(bytes: &[u8]) -> Result<Vec<Pin>, String> {
    let Some((&count, body)) = bytes.split_first() else {
        return Err("Device returned an empty GPIO response".into());
    };
    if body.len() != usize::from(count) * 5 {
        return Err("Malformed GPIO response".into());
    }
    body.chunks_exact(5)
        .map(|pin| {
            let config = Config::from_bytes([pin[1], pin[2], pin[3]])
                .ok_or("Unsupported GPIO configuration")?;
            if pin[4] > 1 {
                return Err("Invalid GPIO level".into());
            }
            Ok(Pin {
                number: pin[0],
                config,
                high: pin[4] == 1,
            })
        })
        .collect()
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

#[cfg(test)]
mod install_tests {
    #[test]
    fn stack_decoder_rejects_malformed_and_duplicate_rows() {
        use nrios_core::stack_usage::{Observation, Row};
        use super::decode_stack_usage;
        let item = Row {
            id: 21, version: 3, paused: true, slot_bytes: 2048,
            observation: Observation { peak: Some(0), outside: false },
        };
        let mut bytes = vec![1, 1];
        bytes.extend(item.encode());
        assert_eq!(decode_stack_usage(&bytes, 2048).unwrap(), [item]);
        assert!(decode_stack_usage(&bytes, 1024).is_err());
        assert!(decode_stack_usage(&bytes[..bytes.len() - 1], 2048).is_err());
        bytes[1] = 2;
        bytes.extend(item.encode());
        assert!(decode_stack_usage(&bytes, 2048).unwrap_err().contains("Duplicate"));
        bytes[0] = 2;
        assert!(decode_stack_usage(&bytes, 2048).is_err());
        assert!(decode_stack_usage(&[1, 0], 2048).unwrap().is_empty());
    }

    #[test]
    fn tmp102_preferences_reject_invalid_profile_or_journal_counters() {
        use super::tmp102_preferences;
        let saved = tmp102_preferences(&[0, 0x4b, 1, 0, 254, 0]).unwrap();
        assert_eq!((saved.profile.enabled, saved.profile.address, saved.generation, saved.remaining),
                   (false, 0x4b, 1, 254));
        for bad in [[2, 0x49, 0, 0, 0, 1], [1, 0x47, 0, 0, 0, 1],
                    [1, 0x49, 1, 0, 0, 1], [1, 0x49, 0xff, 0xff, 1, 0]] {
            assert!(tmp102_preferences(&bad).is_err());
        }
        assert!(tmp102_preferences(&[1, 0x49]).is_err());
    }

    #[test]
    #[ignore = "requires disposable ESP32-C3/C6 QEMU with TMP102 profile storage"]
    fn tmp102_studio_client_qemu() {
        use super::{Client, Endpoint};
        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let phase = std::env::var("NRIOS_TMP102_TEST_PHASE").unwrap();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        let initial = client.snapshot().unwrap().tmp102_preferences.unwrap();
        let desired = nrios_core::tmp102_profile::Profile { address: 0x4b, enabled: false };
        if phase == "save" {
            assert_eq!(initial.generation, 0);
            let saved = client.save_tmp102(desired).unwrap();
            assert_eq!((saved.generation, saved.remaining), (1, 255));
            assert_eq!(saved.profile, desired);
        } else {
            assert_eq!(phase, "reopen");
            assert_eq!((initial.generation, initial.remaining), (1, 255));
            assert_eq!(initial.profile, desired);
        }
        assert!(client.tmp102_saved(desired.address).unwrap_err().contains("disabled"));
    }

    #[test]
    fn catalog_exposes_only_recognized_current_module_descriptors() {
        use super::i2c_module_catalog;
        let catalog = [1, 2, 3, 0x48, 0x4b, 2, 99, 0x29, 0x29, 0];
        let listed = i2c_module_catalog(&catalog).unwrap();
        assert_eq!(listed, [nrios_core::i2c_modules::TMP102]);
        let mut bad = catalog;
        bad[6] = 3;
        assert!(i2c_module_catalog(&bad).unwrap_err().contains("duplicate"));
        bad = catalog;
        bad[5] = 3;
        assert!(i2c_module_catalog(&bad).unwrap_err().contains("revision"));
        assert!(i2c_module_catalog(&catalog[..9]).is_err());
    }

    #[test]
    fn persisted_fault_history_rejects_malformed_and_stale_order() {
        use nrios_core::fault_log::{Entry, Fault};
        use super::decode_persisted_faults;
        let fault = Fault { app_id: 7, version: 3, code_crc: 9, cause: 2, offset: Some(12), kind: 4 };
        let latest = Entry { sequence: 2, fault };
        let prior = Entry { sequence: 1, fault };
        let mut bytes = vec![1, 1, 126, 0, 2, 2];
        bytes.extend(latest.encode());
        bytes.extend(prior.encode());
        let report = decode_persisted_faults(&bytes).unwrap();
        assert_eq!(report.entries, [latest, prior]);
        assert!(report.pending && !report.failed);
        assert!(decode_persisted_faults(&bytes[..bytes.len() - 1]).is_err());
        let mut bad = bytes.clone();
        bad[1] = 4;
        assert!(decode_persisted_faults(&bad).is_err());
        bad = bytes;
        bad[6] = 1;
        assert!(decode_persisted_faults(&bad).is_err());
    }

    #[test]
    fn project_actions_match_only_known_task_transitions() {
        use super::ProjectTaskAction::*;
        assert!(Start.available(None));
        for state in 2..=5 {
            assert!(Start.available(Some(state)));
        }
        assert!(!Start.available(Some(1)));
        assert!(!Start.available(Some(6)));
        assert!(Pause.available(Some(1)));
        assert!(!Pause.available(Some(6)));
        assert!(Resume.available(Some(6)));
        assert!(!Resume.available(Some(1)));
        assert!(Stop.available(Some(1)));
        assert!(Stop.available(Some(6)));
        for action in [Start, Pause, Resume, Stop] {
            assert!(!action.available(Some(0)));
            assert!(!action.available(Some(255)));
        }
    }

    use super::*;
    use nrios_core::crc32;

    fn package(target: Target, stack: u16) -> Vec<u8> {
        let code = [0; 8];
        let mut bytes = vec![0; 48];
        bytes[..4].copy_from_slice(b"NRA1");
        bytes[4..6].copy_from_slice(&target.architecture().to_le_bytes());
        bytes[6..8].copy_from_slice(&ABI.to_le_bytes());
        bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
        bytes[16..18].copy_from_slice(&8u16.to_le_bytes());
        bytes[20..22].copy_from_slice(&stack.to_le_bytes());
        bytes[24] = b'A';
        bytes[40..44].copy_from_slice(&crc32(&code).to_le_bytes());
        let header_crc = crc32(&bytes[..44]);
        bytes[44..48].copy_from_slice(&header_crc.to_le_bytes());
        bytes.extend(code);
        bytes
    }

    #[test]
    fn preflight_checks_target_capacity_and_signed_envelope() {
        let info = Info {
            architecture: Target::Esp32C3.architecture(),
            abi: ABI,
            slots: 2,
            code_bytes: 8,
            stack_bytes: 64,
            flash: 0,
            sram: 0,
            storage: 0,
        };
        let matching = package(Target::Esp32C3, 64);
        assert!(info.check_install(&matching, false).is_ok());
        let mismatched = package(Target::Esp32C6, 64);
        assert!(
            info.check_install(&mismatched, false)
                .unwrap_err()
                .contains("Incompatible")
        );
        assert!(
            info.check_install(&package(Target::Esp32C3, 80), false)
                .is_err()
        );
        assert!(
            Info {
                code_bytes: 4,
                ..info
            }
            .check_install(&matching, false)
            .is_err()
        );
        assert!(
            Info {
                abi: ABI + 1,
                ..info
            }
            .check_install(&matching, false)
            .is_err()
        );
        assert!(
            Info { slots: 0, ..info }
                .check_install(&matching, false)
                .is_err()
        );
        assert!(
            info.check_install(&matching, true)
                .unwrap_err()
                .contains("signed NRS2")
        );
        let mut envelope = b"NRS2".to_vec();
        envelope.extend([0; 64]); // Cryptographic verification is performed by firmware.
        envelope.extend(matching);
        assert!(info.check_install(&envelope, true).is_ok());
        assert!(info.check_install(&envelope, false).is_err());
    }
}
