use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use nrios_core::gpio::Config;
use nrios_core::package::{ABI, Target};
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
            None => format!("Architecture {:#06x}", self.architecture),
        }
    }

    pub fn target(self) -> Option<Target> {
        (self.abi == ABI)
            .then(|| Target::from_architecture(self.architecture))
            .flatten()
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
            _ => "Unknown state",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Scheduler {
    pub isolated: bool,
    pub tasks: Vec<Task>,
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

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub info: Info,
    pub apps: Vec<App>,
    pub gpio: Gpio,
    pub scheduler: Option<Scheduler>,
    pub watchdog_app: Option<u32>,
    pub security: Option<Security>,
    pub ecm: Option<nrios_core::ecm::Report>,
    pub i2c: Option<I2c>,
    pub spi: Option<Spi>,
    pub bme280: Option<[u8; 2]>,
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
                protocol::BME280_INVALID_DATA => "Invalid BME280 calibration or sample",
                protocol::BME280_TIMEOUT => "BME280 measurement timed out",
                protocol::SSD1306_TIMEOUT => "SSD1306 update timed out",
                protocol::SPI_PIN_CONFLICT => "SPI controller or pins are already in use",
                protocol::SPI_BUS_ERROR => "SPI bus error",
                protocol::AVR_FLASH_WRITE_LOCKED => "AVR BLB01 locks application flash writes",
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
    sequence: u16,
    decoder: Decoder,
}

impl Client {
    pub fn open(endpoint: &Endpoint) -> Result<Self, String> {
        Ok(Self {
            transport: endpoint.open()?,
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

    pub fn snapshot(&mut self) -> Result<Snapshot, String> {
        let data = self.request(protocol::INFO, &[])?;
        if data.len() != 21 {
            return Err("Malformed device information".into());
        }
        let info = Info {
            architecture: word(&data, 0),
            abi: word(&data, 2),
            slots: data[4],
            code_bytes: word(&data, 5),
            stack_bytes: word(&data, 7),
            flash: dword(&data, 9),
            sram: dword(&data, 13),
            storage: dword(&data, 17),
        };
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
        let watchdog_app = if matches!(info.target(), Some(Target::Atmega328p | Target::Atmega2560)) {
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
        let security = match self.request(protocol::SECURITY_INFO, &[]) {
            Ok(data) => match data.as_slice() {
                &[signed @ 0..=1, isolated @ 0..=1] => Some(Security {
                    signed: signed == 1,
                    isolated: isolated == 1,
                }),
                _ => return Err("Malformed security response".into()),
            },
            Err(Error::Status(2)) => None,
            Err(error) => return Err(error.into()),
        };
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
        Ok(Snapshot {
            info,
            apps,
            gpio,
            scheduler,
            watchdog_app,
            security,
            ecm,
            i2c,
            spi,
            bme280,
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

    pub fn start(&mut self, id: u32) -> Result<Scheduler, String> {
        scheduler(&self.request(protocol::TASK_START, &id.to_le_bytes())?)
    }

    pub fn scheduler(&mut self) -> Result<Option<Scheduler>, String> {
        match self.request(protocol::TASK_LIST, &[]) {
            Ok(data) => scheduler(&data).map(Some),
            Err(Error::Status(2)) => Ok(None),
            Err(error) => Err(error.into()),
        }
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

    pub fn bme280_sample(&mut self, address: u8) -> Result<EnvironmentalSample, String> {
        let data = self.request(protocol::BME280_SAMPLE, &[address])?;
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
        if [first, second]
            .iter()
            .any(|line| line.len() > 16 || !line.bytes().all(|byte| (b' '..=b'~').contains(&byte)))
        {
            return Err("Enter up to 16 printable ASCII characters per line".into());
        }
        let mut payload = Vec::with_capacity(3 + first.len() + second.len());
        payload.extend_from_slice(&[address, first.len() as u8, second.len() as u8]);
        payload.extend_from_slice(first.as_bytes());
        payload.extend_from_slice(second.as_bytes());
        let reply = self.request(protocol::SSD1306_SHOW, &payload)?;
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
