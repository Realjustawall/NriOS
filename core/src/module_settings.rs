//! Two-bank preferences for managed I2C modules, independent of discovery.
use embedded_storage::nor_flash::NorFlash;

use crate::{crc32, le32, store::SECTOR};

pub const REGION_LEN: u32 = SECTOR * 2;
const RECORD: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    bme280: Option<u8>,
    ssd1306: Option<u8>,
    bme_address: u8,
    ssd_address: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self::decode([3, 0x76, 0x3c]).expect("valid factory module settings")
    }
}

impl Settings {
    pub fn decode([flags, bme, ssd]: [u8; 3]) -> Option<Self> {
        if flags > 3 || !(0x76..=0x77).contains(&bme) || !(0x3c..=0x3d).contains(&ssd) {
            return None;
        }
        Some(Self {
            bme280: (flags & 1 != 0).then_some(bme),
            ssd1306: (flags & 2 != 0).then_some(ssd),
            bme_address: bme,
            ssd_address: ssd,
        })
    }

    pub fn bme_address(self) -> Option<u8> {
        self.bme280
    }
    pub fn ssd_address(self) -> Option<u8> {
        self.ssd1306
    }

    pub fn bytes(self) -> [u8; 3] {
        [
            u8::from(self.bme280.is_some()) | (u8::from(self.ssd1306.is_some()) << 1),
            self.bme_address,
            self.ssd_address,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Layout,
    Io,
    Corrupt,
    Conflict,
    Exhausted,
}

#[derive(Default)]
pub struct Registry {
    pub settings: Settings,
    pub generation: u32,
    bank: usize,
}

impl Registry {
    fn check<F: NorFlash>(flash: &F, base: u32) -> Result<(), Error> {
        if F::ERASE_SIZE != SECTOR as usize
            || F::WRITE_SIZE == 0
            || F::READ_SIZE == 0
            || !base.is_multiple_of(SECTOR)
            || !RECORD.is_multiple_of(F::WRITE_SIZE)
            || !RECORD.is_multiple_of(F::READ_SIZE)
            || base
                .checked_add(REGION_LEN)
                .is_none_or(|end| end as usize > flash.capacity())
        {
            return Err(Error::Layout);
        }
        Ok(())
    }

    pub fn load<F: NorFlash>(flash: &mut F, base: u32) -> Result<Self, Error> {
        Self::check(flash, base)?;
        let mut corrupt = false;
        let mut latest: Option<Self> = None;
        for bank in 0..2 {
            let mut bytes = [0; RECORD];
            flash
                .read(base + bank as u32 * SECTOR, &mut bytes)
                .map_err(|_| Error::Io)?;
            if bytes == [0xff; RECORD] {
                continue;
            }
            let generation = le32(&bytes, 4);
            let settings = Settings::decode([bytes[8], bytes[9], bytes[10]]);
            if let Some(settings) = settings
                && &bytes[..4] == b"NRM1"
                && generation != 0
                && bytes[11] == 0
                && crc32(&bytes[..12]) == le32(&bytes, 12)
            {
                if latest
                    .as_ref()
                    .is_some_and(|prior| prior.generation == generation)
                {
                    return Err(Error::Conflict);
                }
                if latest
                    .as_ref()
                    .is_none_or(|prior| prior.generation < generation)
                {
                    latest = Some(Self {
                        settings,
                        generation,
                        bank,
                    });
                }
            } else {
                corrupt = true;
            }
        }
        match latest {
            Some(record) => Ok(record),
            None if corrupt => Err(Error::Corrupt),
            None => Ok(Self::default()),
        }
    }

    pub fn save<F: NorFlash>(
        &mut self,
        flash: &mut F,
        base: u32,
        settings: Settings,
    ) -> Result<(), Error> {
        Self::check(flash, base)?;
        if self.settings == settings {
            return Ok(());
        }
        let generation = self.generation.checked_add(1).ok_or(Error::Exhausted)?;
        let bank = 1 - self.bank;
        let offset = base + bank as u32 * SECTOR;
        let mut bytes = [0u8; RECORD];
        bytes[..4].copy_from_slice(b"NRM1");
        bytes[4..8].copy_from_slice(&generation.to_le_bytes());
        bytes[8..11].copy_from_slice(&settings.bytes());
        let crc = crc32(&bytes[..12]);
        bytes[12..].copy_from_slice(&crc.to_le_bytes());
        flash
            .erase(offset, offset + SECTOR)
            .map_err(|_| Error::Io)?;
        flash.write(offset, &bytes).map_err(|_| Error::Io)?;
        let mut readback = [0; RECORD];
        flash.read(offset, &mut readback).map_err(|_| Error::Io)?;
        if readback != bytes {
            return Err(Error::Io);
        }
        *self = Self {
            settings,
            generation,
            bank,
        };
        Ok(())
    }
}
