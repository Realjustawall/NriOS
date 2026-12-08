use crate::{crc32, le16, le32};

pub const ARCH_ESP32_C3: u16 = 1;
pub const ARCH_ATMEGA328P: u16 = 2;
pub const ARCH_ATMEGA2560: u16 = 3;
pub const ARCH_STM32F100RB: u16 = 4;
pub const ARCH_ESP32_C6: u16 = 5;
pub const ARCH_RP2040: u16 = 6;
pub const ARCH_STM32F405: u16 = 7;
pub const ARCH_ESP32_XTENSA: u16 = 8;
pub const ARCH_ESP32_S3: u16 = 9;
pub const ARCH_RP2350_ARM: u16 = 10;
pub const ARCH_RP2350_RISCV: u16 = 11;
/// Netduino2 QEMU only; IDs 12–14 are allocated to serial probes.
pub const ARCH_STM32F205_QEMU: u16 = 15;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Esp32C3,
    Atmega328p,
    Atmega2560,
    Stm32f100rb,
    Stm32f205Qemu,
    Esp32C6,
    Rp2040,
    Stm32f405,
    Esp32Xtensa,
    Esp32S3,
    Rp2350Arm,
    Rp2350Riscv,
}

impl Target {
    pub fn from_architecture(architecture: u16) -> Option<Self> {
        match architecture {
            ARCH_ESP32_C3 => Some(Self::Esp32C3),
            ARCH_ATMEGA328P => Some(Self::Atmega328p),
            ARCH_ATMEGA2560 => Some(Self::Atmega2560),
            ARCH_STM32F100RB => Some(Self::Stm32f100rb),
            ARCH_STM32F205_QEMU => Some(Self::Stm32f205Qemu),
            ARCH_ESP32_C6 => Some(Self::Esp32C6),
            ARCH_RP2040 => Some(Self::Rp2040),
            ARCH_STM32F405 => Some(Self::Stm32f405),
            ARCH_ESP32_XTENSA => Some(Self::Esp32Xtensa),
            ARCH_ESP32_S3 => Some(Self::Esp32S3),
            ARCH_RP2350_ARM => Some(Self::Rp2350Arm),
            ARCH_RP2350_RISCV => Some(Self::Rp2350Riscv),
            _ => None,
        }
    }

    pub const fn architecture(self) -> u16 {
        match self {
            Self::Esp32C3 => ARCH_ESP32_C3,
            Self::Atmega328p => ARCH_ATMEGA328P,
            Self::Atmega2560 => ARCH_ATMEGA2560,
            Self::Stm32f100rb => ARCH_STM32F100RB,
            Self::Stm32f205Qemu => ARCH_STM32F205_QEMU,
            Self::Esp32C6 => ARCH_ESP32_C6,
            Self::Rp2040 => ARCH_RP2040,
            Self::Stm32f405 => ARCH_STM32F405,
            Self::Esp32Xtensa => ARCH_ESP32_XTENSA,
            Self::Esp32S3 => ARCH_ESP32_S3,
            Self::Rp2350Arm => ARCH_RP2350_ARM,
            Self::Rp2350Riscv => ARCH_RP2350_RISCV,
        }
    }

    pub const fn limits(self) -> (usize, usize) {
        match self {
            Self::Esp32C3
            | Self::Esp32C6
            | Self::Rp2040
            | Self::Stm32f405
            | Self::Esp32Xtensa
            | Self::Esp32S3
            | Self::Rp2350Arm
            | Self::Rp2350Riscv => (MAX_CODE, MAX_STACK),
            Self::Atmega328p | Self::Atmega2560 => (384, 256),
            Self::Stm32f100rb | Self::Stm32f205Qemu => (768, 512),
        }
    }

    pub const fn is_thumb(self) -> bool {
        matches!(
            self,
            Self::Stm32f100rb | Self::Stm32f205Qemu | Self::Stm32f405 | Self::Rp2040 | Self::Rp2350Arm
        )
    }

    pub const fn is_xtensa(self) -> bool {
        matches!(self, Self::Esp32Xtensa | Self::Esp32S3)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Esp32C3 => "ESP32-C3 · RV32IMC",
            Self::Atmega328p => "ATmega328P · AVR5",
            Self::Atmega2560 => "ATmega2560 · AVR6",
            Self::Stm32f100rb => "STM32F100RB · Cortex-M3",
            Self::Stm32f205Qemu => "STM32F205 · Netduino2 (QEMU only)",
            Self::Esp32C6 => "ESP32-C6 · RV32IMAC",
            Self::Rp2040 => "RP2040 · Cortex-M0+",
            Self::Stm32f405 => "STM32F405 · Cortex-M4",
            Self::Esp32Xtensa => "ESP32 · Xtensa LX6",
            Self::Esp32S3 => "ESP32-S3 · Xtensa LX7",
            Self::Rp2350Arm => "RP2350 · Cortex-M33",
            Self::Rp2350Riscv => "RP2350 · Hazard3 (RV32IMAC)",
        }
    }
}
pub const ABI: u16 = 1;
pub const HEADER_LEN: usize = 48;
pub const MAX_CODE: usize = 2048;
pub const MAX_STACK: usize = 2048;
pub const MAX_PACKAGE: usize = HEADER_LEN + MAX_CODE;
pub const SIGNED_MAGIC: &[u8; 4] = b"NRS2";
pub const SIGNED_HEADER: usize = 68;
pub const MAX_INSTALL: usize = MAX_PACKAGE + SIGNED_HEADER;

pub fn signed_parts(bytes: &[u8]) -> Option<(&[u8; 64], &[u8])> {
    if bytes.len() < SIGNED_HEADER || !bytes.starts_with(SIGNED_MAGIC) {
        return None;
    }
    Some((
        bytes[4..SIGNED_HEADER].try_into().ok()?,
        &bytes[SIGNED_HEADER..],
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Incompatible,
    Integrity,
    Signature,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub id: u32,
    pub version: u32,
    pub code_len: u16,
    pub entry: u16,
    pub stack: u16,
    pub name: [u8; 16],
}

pub struct Package<'a> {
    pub metadata: Metadata,
    pub code: &'a [u8],
    raw: &'a [u8],
}

impl<'a> Package<'a> {
    /// Original validated inner NRA1 package, never a signing envelope.
    pub fn as_bytes(&self) -> &'a [u8] {
        self.raw
    }

    /// Development export revision marker. Omit the embedded CRCs so the
    /// marker is not determined by the CRC residue of those fields.
    pub fn export_tag(&self) -> u32 {
        crate::crc32_parts([&self.raw[..40], self.code])
    }

    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        Self::parse_for(bytes, Target::Esp32C3)
    }

    pub fn parse_for(bytes: &'a [u8], target: Target) -> Result<Self, Error> {
        let (max_code, max_stack) = target.limits();
        Self::parse_layout(
            bytes,
            target.architecture(),
            max_code,
            max_stack,
            if target.is_xtensa() { 4 } else { 2 },
        )
    }

    /// Validate stored data for the ESP32-P4 flash fixture. This does not
    /// authorize executing a binary or register P4 as a supported target.
    pub fn parse_esp32p4_fixture(bytes: &'a [u8]) -> Result<Self, Error> {
        Self::parse_layout(
            bytes,
            crate::protocol::ARCH_ESP32_P4,
            MAX_CODE,
            MAX_STACK,
            2,
        )
    }

    fn parse_layout(
        bytes: &'a [u8],
        architecture: u16,
        max_code: usize,
        max_stack: usize,
        entry_alignment: u16,
    ) -> Result<Self, Error> {
        if bytes.len() < HEADER_LEN || &bytes[..4] != b"NRA1" {
            return Err(Error::Invalid);
        }
        if crc32(&bytes[..44]) != le32(bytes, 44) {
            return Err(Error::Integrity);
        }
        if le16(bytes, 4) != architecture || le16(bytes, 6) != ABI || le16(bytes, 22) != 0 {
            return Err(Error::Incompatible);
        }
        let code = &bytes[HEADER_LEN..];
        let id = le32(bytes, 8);
        let version = le32(bytes, 12);
        let code_len = le16(bytes, 16);
        let entry = le16(bytes, 18);
        let stack = le16(bytes, 20);
        let mut name = [0; 16];
        name.copy_from_slice(&bytes[24..40]);
        let name_len = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        if id == 0
            || version == 0
            || code.len() != usize::from(code_len)
            || !(4..=max_code).contains(&code.len())
            || !code.len().is_multiple_of(4)
            || !entry.is_multiple_of(entry_alignment)
            || usize::from(entry) + 2 > code.len()
            || !(16..=max_stack).contains(&usize::from(stack))
            || !usize::from(stack).is_multiple_of(16)
            || name_len == 0
            || !name[..name_len]
                .iter()
                .all(|b| b.is_ascii_graphic() || *b == b' ')
            || name[name_len..].iter().any(|&b| b != 0)
        {
            return Err(Error::Invalid);
        }
        if crc32(code) != le32(bytes, 40) {
            return Err(Error::Integrity);
        }
        Ok(Self {
            metadata: Metadata {
                id,
                version,
                code_len,
                entry,
                stack,
                name,
            },
            code,
            raw: bytes,
        })
    }
}
