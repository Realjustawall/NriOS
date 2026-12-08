//! Fixed-size native app data; the caller must resolve slot and installed identity
//! from the app store, not from caller-provided identifiers.
use embedded_storage::nor_flash::NorFlash;

use crate::store::{Identity, SECTOR, SLOTS};
use crate::{crc32, le32};

pub const REGION_LEN: u32 = SECTOR * 2;
pub const KEYS: usize = 4;
pub const WRITES_PER_SLOT_PER_BOOT: u8 = 4;
const NAMESPACE: usize = 16 + 4 * KEYS;
const RECORD: usize = 8 + NAMESPACE * SLOTS + 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Layout,
    Io,
    Corrupt,
    Conflict,
    Exhausted,
    Invalid,
    Quota,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Namespace {
    identity: Identity,
    entries: [Option<u32>; KEYS],
}

#[derive(Default)]
pub struct Registry {
    namespaces: [Option<Namespace>; SLOTS],
    generation: u32,
    bank: usize,
    attempts: [u8; SLOTS],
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
        if &bytes[..4] != b"NRD1"
            || generation == 0
            || crc32(&bytes[..RECORD - 4]) != le32(&bytes, RECORD - 4)
        {
            return None;
        }
        let mut namespaces = [None; SLOTS];
        for (i, namespace) in namespaces.iter_mut().enumerate() {
            let at = 8 + i * NAMESPACE;
            let block = &bytes[at..at + NAMESPACE];
            if block == [0; NAMESPACE] {
                continue;
            }
            let identity = Identity {
                app_id: le32(block, 0),
                generation: le32(block, 4),
                tag: le32(block, 8),
            };
            let mask = le32(block, 12);
            if identity.app_id == 0 || identity.generation == 0 || mask >= 1 << KEYS || mask == 0 {
                return None;
            }
            let mut entries = [None; KEYS];
            for (key, entry) in entries.iter_mut().enumerate() {
                let value = le32(block, 16 + 4 * key);
                if mask & (1 << key) != 0 {
                    *entry = Some(value);
                } else if value != 0 {
                    return None;
                }
            }
            *namespace = Some(Namespace { identity, entries });
        }
        Some(Self {
            namespaces,
            generation,
            bank,
            attempts: [0; SLOTS],
        })
    }

    fn valid(slot: usize, identity: Identity, key: usize) -> bool {
        slot < SLOTS && identity.app_id != 0 && identity.generation != 0 && key < KEYS
    }

    pub fn read(&self, slot: usize, identity: Identity, key: usize) -> Result<Option<u32>, Error> {
        if !Self::valid(slot, identity, key) {
            return Err(Error::Invalid);
        }
        Ok(self.namespaces[slot]
            .filter(|namespace| namespace.identity == identity)
            .and_then(|namespace| namespace.entries[key]))
    }

    /// Setting a key to None deletes it; deleting a missing key does not consume quota.
    /// The caller must pass the currently installed identity for the supplied slot.
    pub fn write<F: NorFlash>(
        &mut self,
        flash: &mut F,
        base: u32,
        slot: usize,
        identity: Identity,
        key: usize,
        value: Option<u32>,
    ) -> Result<(), Error> {
        Self::check(flash, base)?;
        if self.read(slot, identity, key)? == value {
            return Ok(());
        }
        let generation = self.generation.checked_add(1).ok_or(Error::Exhausted)?;
        if self.attempts[slot] >= WRITES_PER_SLOT_PER_BOOT {
            return Err(Error::Quota);
        }
        let mut namespaces = self.namespaces;
        let mut next = namespaces[slot]
            .filter(|namespace| namespace.identity == identity)
            .unwrap_or(Namespace {
                identity,
                entries: [None; KEYS],
            });
        next.entries[key] = value;
        namespaces[slot] = next.entries.iter().any(Option::is_some).then_some(next);
        let mut bytes = [0; RECORD];
        bytes[..4].copy_from_slice(b"NRD1");
        bytes[4..8].copy_from_slice(&generation.to_le_bytes());
        for (i, namespace) in namespaces.iter().enumerate() {
            let Some(namespace) = namespace else {
                continue;
            };
            let at = 8 + i * NAMESPACE;
            bytes[at..at + 4].copy_from_slice(&namespace.identity.app_id.to_le_bytes());
            bytes[at + 4..at + 8].copy_from_slice(&namespace.identity.generation.to_le_bytes());
            bytes[at + 8..at + 12].copy_from_slice(&namespace.identity.tag.to_le_bytes());
            let mut mask = 0u32;
            for (key, entry) in namespace.entries.iter().enumerate() {
                if let Some(value) = entry {
                    mask |= 1 << key;
                    let offset = at + 16 + 4 * key;
                    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
            bytes[at + 12..at + 16].copy_from_slice(&mask.to_le_bytes());
        }
        let crc = crc32(&bytes[..RECORD - 4]);
        bytes[RECORD - 4..].copy_from_slice(&crc.to_le_bytes());
        let bank = 1 - self.bank;
        let address = base + bank as u32 * SECTOR;
        // A failed attempt can still consume an erase cycle. Charge it before I/O.
        self.attempts[slot] += 1;
        flash
            .erase(address, address + SECTOR)
            .map_err(|_| Error::Io)?;
        flash.write(address, &bytes).map_err(|_| Error::Io)?;
        let mut check = [0; RECORD];
        flash.read(address, &mut check).map_err(|_| Error::Io)?;
        if check != bytes {
            return Err(Error::Io);
        }
        self.namespaces = namespaces;
        self.generation = generation;
        self.bank = bank;
        Ok(())
    }
}
