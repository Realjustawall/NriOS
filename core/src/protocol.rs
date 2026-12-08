use crate::{crc32, le16, le32, package::MAX_INSTALL};

pub const VERSION: u8 = 1;
/// Reserved device identity; the P4 diagnostic port does not expose a native ABI yet.
pub const ARCH_ESP32_P4: u16 = 12;
/// Reserved probe identity; there is no ESP32-S2 deployment support yet.
pub const ARCH_ESP32_S2_PROBE: u16 = 13;
/// Reserved probe identity; there is no ESP8266 deployment support yet.
pub const ARCH_ESP8266_PROBE: u16 = 14;
pub const INFO: u8 = 1;
pub const LIST: u8 = 2;
pub const INSTALL: u8 = 3;
pub const REMOVE: u8 = 4;
pub const RUN: u8 = 5;
pub const GPIO_LIST: u8 = 6;
pub const GPIO_CONFIGURE: u8 = 7;
pub const GPIO_WRITE: u8 = 8;
pub const TASK_LIST: u8 = 9;
pub const TASK_START: u8 = 10;
pub const TASK_STOP: u8 = 11;
pub const SECURITY_INFO: u8 = 12;
pub const I2C_INFO: u8 = 13;
pub const I2C_TRANSFER: u8 = 14;
pub const PWM_INFO: u8 = 15;
pub const PWM_WRITE: u8 = 16;
pub const ADC_INFO: u8 = 17;
pub const ADC_READ: u8 = 18;
pub const STORAGE_INFO: u8 = 19;
pub const LAST_RUN_FAULT: u8 = 20;
pub const SPI_INFO: u8 = 21;
pub const SPI_TRANSFER: u8 = 22;
pub const BME280_INFO: u8 = 23;
pub const BME280_SAMPLE: u8 = 24;
pub const SSD1306_INFO: u8 = 25;
pub const SSD1306_SHOW: u8 = 26;
pub const ECM_INFO: u8 = 27;
pub const LAST_FAULT_LOCATION: u8 = 28;
pub const TASK_START_WEIGHTED: u8 = 29;
pub const CRASH_HISTORY: u8 = 30;
pub const TASK_PAUSE: u8 = 31;
pub const TASK_RESUME: u8 = 32;
pub const TASK_START_RECOVERABLE: u8 = 33;
pub const TASK_RECOVERY_INFO: u8 = 34;
pub const EXPORT_PACKAGE: u8 = 35;
pub const AUTOSTART_LIST: u8 = 36;
pub const AUTOSTART_SET: u8 = 37;
pub const AUTOSTART_SKIP: u8 = 38;
pub const GPIO_OWNERS: u8 = 39;
pub const BUS_OWNERS: u8 = 40;
pub const MODULE_SETTINGS: u8 = 41;
pub const MODULE_SETTINGS_SET: u8 = 42;
pub const BME280_SAMPLE_SAVED: u8 = 43;
pub const SSD1306_SHOW_SAVED: u8 = 44;
pub const BOOT_RETRY_LIST: u8 = 45;
pub const BOOT_RETRY_SET: u8 = 46;
pub const BOOT_RETRY_RECORD: usize = 13;
pub const APP_RENAME: u8 = 47;
pub const APP_DATA_CAPS: u8 = 48;
pub const PERSISTED_FAULTS: u8 = 49;
pub const APP_EVENT_STREAM: u8 = 50;
pub const I2C_MODULE_CATALOG: u8 = 51;
pub const I2C_MODULE_TEMPERATURE: u8 = 52;
pub const TMP102_PROFILE: u8 = 53;
pub const TMP102_SAMPLE_SAVED: u8 = 54;
pub const TASK_STACK_USAGE: u8 = 55;
pub const RESPONSE: u8 = 0x80;

// Response status values are separate from operation IDs.
pub const ADC_CONVERSION_FAILED: u8 = 19;
pub const SPI_TIMEOUT: u8 = 20;
pub const BME280_CHIP_ID: u8 = 21;
pub const BME280_INVALID_DATA: u8 = 22;
pub const BME280_TIMEOUT: u8 = 23;
pub const SSD1306_TIMEOUT: u8 = 24;
pub const SPI_PIN_CONFLICT: u8 = 25;
pub const SPI_BUS_ERROR: u8 = 26;
pub const AVR_FLASH_WRITE_LOCKED: u8 = 27;
pub const STM32_FLASH_WRITE_LOCKED: u8 = 28;
pub const BUS_LEASE_BUSY: u8 = 29;
pub const MODULE_DISABLED: u8 = 30;
pub const APP_REVISION_CHANGED: u8 = 31;
pub const I2C_MODULE_DATA_INVALID: u8 = 32;

// Run-fault kinds are carried inside the response to LAST_RUN_FAULT.
pub const FAULT_RISCV_TRAP: u8 = 4;

pub const MAX_RESPONSE: usize = 65;

pub const EXPORT_HEADER: usize = 8;
pub const EXPORT_CHUNK: usize = MAX_RESPONSE - 1 - EXPORT_HEADER;

pub fn export_page(
    package: &crate::package::Package<'_>,
    offset: u16,
    out: &mut [u8],
) -> Result<usize, u8> {
    let bytes = package.as_bytes();
    if usize::from(offset) >= bytes.len() || out.len() <= EXPORT_HEADER {
        return Err(3);
    }
    let from = usize::from(offset);
    let len = (bytes.len() - from)
        .min(EXPORT_CHUNK)
        .min(out.len() - EXPORT_HEADER);
    out[..2].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
    out[2..4].copy_from_slice(&offset.to_le_bytes());
    out[4..8].copy_from_slice(&package.export_tag().to_le_bytes());
    out[8..8 + len].copy_from_slice(&bytes[from..from + len]);
    Ok(8 + len)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CrashRecord {
    pub sequence: u32,
    pub app_id: u32,
    pub cause: u32,
    pub pc: u32,
    pub quanta: u16,
    pub kind: u8,
}

impl CrashRecord {
    pub const LENGTH: usize = 19;

    pub fn encode(self) -> [u8; Self::LENGTH] {
        let mut bytes = [0; Self::LENGTH];
        bytes[0..4].copy_from_slice(&self.sequence.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.app_id.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.cause.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.pc.to_le_bytes());
        bytes[16..18].copy_from_slice(&self.quanta.to_le_bytes());
        bytes[18] = self.kind;
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::LENGTH || !matches!(bytes[18], 2 | FAULT_RISCV_TRAP) {
            return None;
        }
        let sequence = le32(bytes, 0);
        let app_id = le32(bytes, 4);
        if sequence == 0 || app_id == 0 {
            return None;
        }
        Some(Self {
            sequence,
            app_id,
            cause: le32(bytes, 8),
            pc: le32(bytes, 12),
            quanta: le16(bytes, 16),
            kind: bytes[18],
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultLocation {
    pub app_id: u32,
    pub version: u32,
    pub code_crc: u32,
    pub offset: u16,
}

impl FaultLocation {
    pub const LENGTH: usize = 14;

    pub fn encode(self) -> [u8; Self::LENGTH] {
        let mut bytes = [0; Self::LENGTH];
        bytes[..4].copy_from_slice(&self.app_id.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.version.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.code_crc.to_le_bytes());
        bytes[12..].copy_from_slice(&self.offset.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        (bytes.len() == Self::LENGTH).then(|| Self {
            app_id: le32(bytes, 0),
            version: le32(bytes, 4),
            code_crc: le32(bytes, 8),
            offset: le16(bytes, 12),
        })
    }
}

pub const fn encoded_capacity(payload: usize) -> usize {
    2 + 2 * (HEADER + payload + TRAILER)
}

const FLAG: u8 = 0x7e;
const ESC: u8 = 0x7d;
const HEADER: usize = 6;
const TRAILER: usize = 4;

pub struct Frame<'a> {
    pub version: u8,
    pub operation: u8,
    pub request: u16,
    pub payload: &'a [u8],
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Frame,
    Escape,
}

pub type Decoder = BoundedDecoder<{ HEADER + MAX_INSTALL + TRAILER }>;

pub struct BoundedDecoder<const N: usize> {
    bytes: [u8; N],
    len: usize,
    state: State,
}

impl<const N: usize> BoundedDecoder<N> {
    pub const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
            state: State::Idle,
        }
    }

    pub fn reset(&mut self) {
        self.state = State::Idle;
        self.len = 0;
    }

    pub fn push(&mut self, byte: u8) -> Option<Frame<'_>> {
        if byte == FLAG {
            let old_len = self.len;
            let complete = matches!(self.state, State::Frame);
            self.len = 0;
            self.state = State::Frame;
            if !complete || old_len < HEADER + TRAILER {
                return None;
            }
            let bytes = &self.bytes[..old_len];
            let end = old_len - TRAILER;
            let payload = &bytes[HEADER..end];
            if payload.len() != usize::from(le16(bytes, 4))
                || crc32(&bytes[..end]) != le32(bytes, end)
            {
                return None;
            }
            return Some(Frame {
                version: bytes[0],
                operation: bytes[1],
                request: le16(bytes, 2),
                payload,
            });
        }
        let decoded = match self.state {
            State::Idle => return None,
            State::Frame if byte == ESC => {
                self.state = State::Escape;
                return None;
            }
            State::Frame => byte,
            State::Escape if byte == (FLAG ^ 0x20) || byte == (ESC ^ 0x20) => {
                self.state = State::Frame;
                byte ^ 0x20
            }
            State::Escape => {
                self.reset();
                return None;
            }
        };
        if self.len == self.bytes.len() {
            self.reset();
        } else {
            self.bytes[self.len] = decoded;
            self.len += 1;
        }
        None
    }
}

impl<const N: usize> Default for BoundedDecoder<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub fn encode_response<'a>(
    operation: u8,
    request: u16,
    payload: &[u8],
    out: &'a mut [u8; encoded_capacity(MAX_RESPONSE)],
) -> &'a [u8] {
    encode(operation | RESPONSE, request, payload, out).expect("response length is bounded")
}

pub fn encode<'a>(
    operation: u8,
    request: u16,
    payload: &[u8],
    out: &'a mut [u8],
) -> Option<&'a [u8]> {
    if payload.len() > MAX_INSTALL || out.len() < encoded_capacity(payload.len()) {
        return None;
    }
    let request = request.to_le_bytes();
    let length = (payload.len() as u16).to_le_bytes();
    let header = [
        VERSION, operation, request[0], request[1], length[0], length[1],
    ];
    let checksum = crate::crc32_parts([header.as_slice(), payload]).to_le_bytes();
    out[0] = FLAG;
    let mut index = 1;
    for byte in header.iter().chain(payload).chain(&checksum).copied() {
        if byte == FLAG || byte == ESC {
            out[index] = ESC;
            index += 1;
            out[index] = byte ^ 0x20;
        } else {
            out[index] = byte;
        }
        index += 1;
    }
    out[index] = FLAG;
    Some(&out[..=index])
}
