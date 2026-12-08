//! Versioned, read-only hardware observations for deployment review.

pub const SECURE_BOOT_FUSE: u16 = 1 << 0;
pub const SECURE_DEBUG_DISABLE_FUSE: u16 = 1 << 1;
pub const DEBUG_DISABLE_FUSE: u16 = 1 << 2;
pub const DEBUG_OVERRIDE_SET: u16 = 1 << 3;
pub const DEBUG_OVERRIDES_LOCKED: u16 = 1 << 4;
pub const RISCV_DISABLE_FUSE: u16 = 1 << 5;
pub const GLITCH_DETECTOR_FUSE: u16 = 1 << 6;
// Flag bits are scoped by report source.
pub const ESP_FLASH_ENCRYPTION: u16 = 1 << 7;
pub const ESP_USB_JTAG_DISABLE: u16 = 1 << 8;
pub const ESP_SOFT_JTAG_DISABLE: u16 = 1 << 9;
pub const AVR_BOOTRST: u16 = 1 << 7;
pub const AVR_SPIEN: u16 = 1 << 8;
pub const AVR_DEBUG_ENABLE: u16 = 1 << 9;
pub const AVR_LB1: u16 = 1 << 10;
pub const AVR_LB2: u16 = 1 << 11;
pub const AVR_BLB01: u16 = 1 << 12;
pub const AVR_BLB02: u16 = 1 << 13;
pub const AVR_BLB11: u16 = 1 << 14;
pub const AVR_BLB12: u16 = 1 << 15;
pub const STM32_READ_PROTECTION: u16 = 1 << 7;
pub const STM32_PERMANENT_READ_PROTECTION: u16 = 1 << 8;
pub const STM32_APP_FLASH_WRITE_PROTECTION: u16 = 1 << 9;
pub const LENGTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Source {
    Rp2350 = 1,
    An505 = 2,
    AvrNano = 3,
    AvrMega = 4,
    AvrNanoFixture = 5,
    AvrMegaFixture = 6,
    Esp32Efuse = 7,
    Esp32S3Efuse = 8,
    Esp32C3Efuse = 9,
    Esp32C6Efuse = 10,
    Stm32F100Options = 11,
    Stm32F405Options = 12,
    Stm32F100Fixture = 13,
    Stm32F405Fixture = 14,
}

impl Source {
    const fn flags(self) -> u16 {
        match self {
            Self::Rp2350 => 0x007f,
            Self::An505 => 0,
            Self::AvrNano | Self::AvrMega | Self::AvrNanoFixture | Self::AvrMegaFixture => 0xff80,
            Self::Esp32Efuse => SECURE_BOOT_FUSE | DEBUG_DISABLE_FUSE | ESP_FLASH_ENCRYPTION,
            Self::Esp32S3Efuse | Self::Esp32C3Efuse | Self::Esp32C6Efuse => {
                Self::Esp32Efuse.flags() | ESP_USB_JTAG_DISABLE | ESP_SOFT_JTAG_DISABLE
            }
            Self::Stm32F100Options | Self::Stm32F100Fixture => {
                STM32_READ_PROTECTION | STM32_APP_FLASH_WRITE_PROTECTION
            }
            Self::Stm32F405Options | Self::Stm32F405Fixture => {
                Self::Stm32F100Options.flags() | STM32_PERMANENT_READ_PROTECTION
            }
        }
    }
}

/// Decode the F100RB flash option-byte shadow registers.
pub fn stm32f100_options(obr: u32, wrpr: u32) -> Report {
    const OPTION_BYTE_ERROR: u32 = 1 << 0;
    const READ_PROTECTED: u32 = 1 << 1;
    // Pages 64–79 hold the journal. Each active-low WRP bit covers four pages.
    const JOURNAL_GROUPS: u32 = 0x0f << 16;
    let mut report = Report::new(Source::Stm32F100Options);
    if obr & OPTION_BYTE_ERROR == 0 {
        report.record(STM32_READ_PROTECTION, obr & READ_PROTECTED != 0);
        report.record(
            STM32_APP_FLASH_WRITE_PROTECTION,
            wrpr & JOURNAL_GROUPS != JOURNAL_GROUPS,
        );
    }
    report
}

/// Decode the F405 1 MiB flash option control register.
pub fn stm32f405_options(optcr: u32) -> Report {
    // nWRP is active low. Sectors 8–11 hold the app journal.
    const JOURNAL_SECTORS: u32 = 0x0f << (16 + 8);
    let rdp = (optcr >> 8) as u8;
    let mut report = Report::new(Source::Stm32F405Options);
    report.record(STM32_READ_PROTECTION, rdp != 0xaa);
    report.record(STM32_PERMANENT_READ_PROTECTION, rdp == 0xcc);
    report.record(
        STM32_APP_FLASH_WRITE_PROTECTION,
        optcr & JOURNAL_SECTORS != JOURNAL_SECTORS,
    );
    report
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Boot {
    Normal = 1,
    Bootsel = 2,
    RamImage = 3,
    FlashUpdate = 4,
    PcSp = 5,
}

/// Decode the RP2350 Boot ROM's boot-type byte, including its chained flag.
pub fn rp2350_boot_type(raw: u8) -> (Option<Boot>, bool) {
    let boot = match raw & 0x7f {
        0 => Some(Boot::Normal),
        2 => Some(Boot::Bootsel),
        3 => Some(Boot::RamImage),
        4 => Some(Boot::FlashUpdate),
        0x0d => Some(Boot::PcSp),
        _ => None,
    };
    (boot, raw & 0x80 != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub source: Source,
    pub boot: Option<Boot>,
    pub chained: Option<bool>,
    known: u16,
    set: u16,
}

impl Report {
    pub const fn new(source: Source) -> Self {
        Self {
            source,
            boot: None,
            chained: None,
            known: 0,
            set: 0,
        }
    }

    pub fn record(&mut self, flag: u16, value: bool) {
        debug_assert!(flag.is_power_of_two() && flag & self.source.flags() != 0);
        self.known |= flag;
        self.set = (self.set & !flag) | if value { flag } else { 0 };
    }

    pub fn flag(self, flag: u16) -> Option<bool> {
        (self.known & flag != 0).then_some(self.set & flag != 0)
    }

    pub fn encode(self) -> [u8; LENGTH] {
        let known = self.known.to_le_bytes();
        let set = self.set.to_le_bytes();
        [
            1,
            self.source as u8,
            known[0],
            known[1],
            set[0],
            set[1],
            self.boot.map_or(0, |boot| boot as u8),
            self.chained.map_or(0, |value| 1 + u8::from(value)),
        ]
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let &[1, source, known_lo, known_hi, set_lo, set_hi, boot, chained] = bytes else {
            return None;
        };
        let source = match source {
            1 => Source::Rp2350,
            2 => Source::An505,
            3 => Source::AvrNano,
            4 => Source::AvrMega,
            5 => Source::AvrNanoFixture,
            6 => Source::AvrMegaFixture,
            7 => Source::Esp32Efuse,
            8 => Source::Esp32S3Efuse,
            9 => Source::Esp32C3Efuse,
            10 => Source::Esp32C6Efuse,
            11 => Source::Stm32F100Options,
            12 => Source::Stm32F405Options,
            13 => Source::Stm32F100Fixture,
            14 => Source::Stm32F405Fixture,
            _ => return None,
        };
        let known = u16::from_le_bytes([known_lo, known_hi]);
        let set = u16::from_le_bytes([set_lo, set_hi]);
        if known & !source.flags() != 0 || set & !known != 0 {
            return None;
        }
        let boot = match boot {
            0 => None,
            1 => Some(Boot::Normal),
            2 => Some(Boot::Bootsel),
            3 => Some(Boot::RamImage),
            4 => Some(Boot::FlashUpdate),
            5 => Some(Boot::PcSp),
            _ => return None,
        };
        let chained = match chained {
            0 => None,
            1 => Some(false),
            2 => Some(true),
            _ => return None,
        };
        if source != Source::Rp2350 && (boot.is_some() || chained.is_some()) {
            return None;
        }
        Some(Self {
            source,
            known,
            set,
            boot,
            chained,
        })
    }
}
