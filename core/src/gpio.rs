use embedded_storage::nor_flash::NorFlash;

use crate::store::SECTOR;
use crate::{crc32, le32};

pub const REGION_LEN: u32 = SECTOR * 2;
pub const PIN_COUNT: usize = 2;
pub const PINS: [u8; PIN_COUNT] = [3, 10];
const RECORD_LEN: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    #[default]
    Free,
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Pull {
    #[default]
    Floating,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub mode: Mode,
    pub initial_high: bool,
    pub pull: Pull,
}

impl Config {
    pub fn from_bytes([mode, high, pull]: [u8; 3]) -> Option<Self> {
        let mode = match mode {
            0 => Mode::Free,
            1 => Mode::Input,
            2 => Mode::Output,
            _ => return None,
        };
        let pull = match pull {
            0 => Pull::Floating,
            1 => Pull::Up,
            2 => Pull::Down,
            _ => return None,
        };
        if high > 1
            || (mode != Mode::Output && high != 0)
            || (mode != Mode::Input && pull != Pull::Floating)
        {
            return None;
        }
        Some(Self {
            mode,
            initial_high: high != 0,
            pull,
        })
    }

    pub fn bytes(self) -> [u8; 3] {
        [
            self.mode as u8,
            u8::from(self.initial_high),
            self.pull as u8,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Flash,
    Conflict,
    Exhausted,
}

#[derive(Clone, Copy, Default)]
pub struct Registry {
    configs: [Config; PIN_COUNT],
    generation: u32,
    bank: usize,
}

impl Registry {
    pub fn configs(&self) -> &[Config; PIN_COUNT] {
        &self.configs
    }

    pub fn load(flash: &mut impl NorFlash, base: u32) -> Result<Self, Error> {
        let a = Self::read(flash, base, 0)?;
        let b = Self::read(flash, base, 1)?;
        match (a, b) {
            (Some(a), Some(b)) if a.generation == b.generation => Err(Error::Conflict),
            (Some(a), Some(b)) => Ok(if a.generation > b.generation { a } else { b }),
            (a, b) => Ok(a.or(b).unwrap_or_default()),
        }
    }

    fn read(flash: &mut impl NorFlash, base: u32, bank: usize) -> Result<Option<Self>, Error> {
        let mut bytes = [0; RECORD_LEN];
        flash
            .read(base + bank as u32 * SECTOR, &mut bytes)
            .map_err(|_| Error::Flash)?;
        let generation = le32(&bytes, 4);
        if &bytes[..4] != b"NRG1" || generation == 0 || crc32(&bytes[..16]) != le32(&bytes, 16) {
            return Ok(None);
        }
        let mut configs = [Config::default(); PIN_COUNT];
        for (index, config) in configs.iter_mut().enumerate() {
            let at = 8 + index * 3;
            let Some(decoded) = Config::from_bytes(bytes[at..at + 3].try_into().unwrap()) else {
                return Ok(None);
            };
            *config = decoded;
        }
        Ok(Some(Self {
            configs,
            generation,
            bank,
        }))
    }

    pub fn save(
        &mut self,
        flash: &mut impl NorFlash,
        base: u32,
        configs: [Config; PIN_COUNT],
    ) -> Result<(), Error> {
        if configs == self.configs {
            return Ok(());
        }
        let generation = self.generation.checked_add(1).ok_or(Error::Exhausted)?;
        let bank = 1 - self.bank;
        let address = base + bank as u32 * SECTOR;
        let mut bytes = [0u8; RECORD_LEN];
        bytes[..4].copy_from_slice(b"NRG1");
        bytes[4..8].copy_from_slice(&generation.to_le_bytes());
        for (index, config) in configs.iter().enumerate() {
            let at = 8 + index * 3;
            bytes[at..at + 3].copy_from_slice(&config.bytes());
        }
        let checksum = crc32(&bytes[..16]);
        bytes[16..].copy_from_slice(&checksum.to_le_bytes());
        flash
            .erase(address, address + SECTOR)
            .map_err(|_| Error::Flash)?;
        flash.write(address, &bytes).map_err(|_| Error::Flash)?;
        let mut check = [0; RECORD_LEN];
        flash.read(address, &mut check).map_err(|_| Error::Flash)?;
        if check != bytes {
            return Err(Error::Flash);
        }
        *self = Self {
            configs,
            generation,
            bank,
        };
        Ok(())
    }
}
