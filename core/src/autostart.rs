//! Two-bank boot selection journal; never changes the application journal.
use embedded_storage::nor_flash::NorFlash;

use crate::kernel::MAX_RESTARTS;
use crate::store::{Identity, SECTOR, SLOTS};
use crate::{crc32, le32};

pub const REGION_LEN: u32 = SECTOR * 2;
const LEGACY_RECORD: usize = 8 + SLOTS * 12 + 4;
const RECORD: usize = 8 + SLOTS * 16 + 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Layout,
    Io,
    Corrupt,
    Conflict,
    Exhausted,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub identity: Identity,
    pub retries: u8,
}

#[derive(Default)]
pub struct Registry {
    entries: [Option<Rule>; SLOTS],
    generation: u32,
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
            if let Some(record) = Self::decode(bytes, bank) {
                if latest
                    .as_ref()
                    .is_some_and(|prior| prior.generation == record.generation)
                {
                    return Err(Error::Conflict);
                }
                if latest
                    .as_ref()
                    .is_none_or(|prior| prior.generation < record.generation)
                {
                    latest = Some(record);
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

    fn decode(bytes: [u8; RECORD], bank: usize) -> Option<Self> {
        let generation = le32(&bytes, 4);
        let (width, length) = match &bytes[..4] {
            b"NRB1" if bytes[LEGACY_RECORD..].iter().all(|byte| *byte == 0xff) => {
                (12, LEGACY_RECORD)
            }
            b"NRB2" => (16, RECORD),
            _ => return None,
        };
        if generation == 0 || crc32(&bytes[..length - 4]) != le32(&bytes, length - 4) {
            return None;
        }
        let mut entries = [None; SLOTS];
        for (i, entry) in entries.iter_mut().enumerate() {
            let at = 8 + width * i;
            let (app_id, generation, tag) =
                (le32(&bytes, at), le32(&bytes, at + 4), le32(&bytes, at + 8));
            let retries = if width == 16 {
                if bytes[at + 13..at + 16] != [0, 0, 0] {
                    return None;
                }
                bytes[at + 12]
            } else {
                0
            };
            if app_id == 0 && generation == 0 && tag == 0 && retries == 0 {
                continue;
            }
            if app_id == 0 || generation == 0 || retries > MAX_RESTARTS {
                return None;
            }
            *entry = Some(Rule {
                identity: Identity {
                    app_id,
                    generation,
                    tag,
                },
                retries,
            });
        }
        Some(Self {
            entries,
            bank,
            generation,
        })
    }

    pub fn selected(&self, installed: [Option<Identity>; SLOTS]) -> [Option<Rule>; SLOTS] {
        core::array::from_fn(|i| {
            self.entries[i].filter(|entry| Some(entry.identity) == installed[i])
        })
    }

    pub fn save<F: NorFlash>(
        &mut self,
        flash: &mut F,
        base: u32,
        entries: [Option<Rule>; SLOTS],
    ) -> Result<(), Error> {
        Self::check(flash, base)?;
        if entries.iter().flatten().any(|rule| {
            rule.identity.app_id == 0
                || rule.identity.generation == 0
                || rule.retries > MAX_RESTARTS
        }) {
            return Err(Error::Invalid);
        }
        if self.entries == entries {
            return Ok(());
        }
        let generation = self.generation.checked_add(1).ok_or(Error::Exhausted)?;
        let bank = 1 - self.bank;
        let address = base + bank as u32 * SECTOR;
        let mut bytes = [0; RECORD];
        bytes[..4].copy_from_slice(b"NRB2");
        bytes[4..8].copy_from_slice(&generation.to_le_bytes());
        for (i, entry) in entries.iter().enumerate() {
            if let Some(rule) = entry {
                let at = 8 + 16 * i;
                bytes[at..at + 4].copy_from_slice(&rule.identity.app_id.to_le_bytes());
                bytes[at + 4..at + 8].copy_from_slice(&rule.identity.generation.to_le_bytes());
                bytes[at + 8..at + 12].copy_from_slice(&rule.identity.tag.to_le_bytes());
                bytes[at + 12] = rule.retries;
            }
        }
        let crc = crc32(&bytes[..RECORD - 4]);
        bytes[RECORD - 4..].copy_from_slice(&crc.to_le_bytes());
        flash
            .erase(address, address + SECTOR)
            .map_err(|_| Error::Io)?;
        flash.write(address, &bytes).map_err(|_| Error::Io)?;
        let mut check = [0; RECORD];
        flash.read(address, &mut check).map_err(|_| Error::Io)?;
        if check != bytes {
            return Err(Error::Io);
        }
        *self = Self {
            entries,
            generation,
            bank,
        };
        Ok(())
    }
}
