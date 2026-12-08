//! Development-only append journal. Never erases or rewrites any flash.
//! The caller owns partition verification and must serialize all writes.
use embedded_storage::nor_flash::NorFlash;

use crate::{crc32, le16, le32, protocol, store::SECTOR};

pub const REGION_LEN: u32 = SECTOR;
pub const RETAINED: usize = 2;
pub const MAX_WRITES_PER_BOOT: u8 = 4;
pub const WIRE_LEN: usize = 24;
const ROW: usize = 32;
pub const CAPACITY: u16 = (REGION_LEN as usize / ROW) as u16;
const MAGIC: [u8; 4] = *b"NRF1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fault {
    pub app_id: u32,
    pub version: u32,
    pub code_crc: u32,
    pub cause: u32,
    pub offset: Option<u16>,
    pub kind: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub sequence: u32,
    pub fault: Fault,
}

impl Entry {
    pub fn encode(self) -> [u8; WIRE_LEN] {
        let f = self.fault;
        let mut bytes = [0; WIRE_LEN];
        for (i, value) in [self.sequence, f.app_id, f.version, f.code_crc, f.cause]
            .into_iter()
            .enumerate()
        {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[20..22].copy_from_slice(&f.offset.unwrap_or(u16::MAX).to_le_bytes());
        bytes[22] = f.kind;
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != WIRE_LEN
            || bytes[23] != 0
            || !matches!(bytes[22], 2 | protocol::FAULT_RISCV_TRAP)
            || le32(bytes, 0) == 0
            || le32(bytes, 4) == 0
            || le32(bytes, 8) == 0
        {
            return None;
        }
        let offset = le16(bytes, 20);
        if offset != u16::MAX && usize::from(offset) >= crate::package::MAX_CODE {
            return None;
        }
        Some(Self {
            sequence: le32(bytes, 0),
            fault: Fault {
                app_id: le32(bytes, 4),
                version: le32(bytes, 8),
                code_crc: le32(bytes, 12),
                cause: le32(bytes, 16),
                offset: (offset != u16::MAX).then_some(offset),
                kind: bytes[22],
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Layout,
    Io,
    Corrupt,
    Full,
    Quota,
    Invalid,
}

#[derive(Default)]
pub struct Journal {
    recent: [Option<Entry>; RETAINED],
    next: u16,
    attempts: u8,
    failed: bool,
}

impl Journal {
    fn check<F: NorFlash>(flash: &F, base: u32) -> Result<(), Error> {
        if !base.is_multiple_of(REGION_LEN)
            || F::WRITE_SIZE == 0
            || F::READ_SIZE == 0
            || !4usize.is_multiple_of(F::WRITE_SIZE)
            || !ROW.is_multiple_of(F::READ_SIZE)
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
        let mut journal = Self::default();
        for row in 0..CAPACITY {
            let mut bytes = [0; ROW];
            flash
                .read(base + u32::from(row) * ROW as u32, &mut bytes)
                .map_err(|_| Error::Io)?;
            if bytes == [0xff; ROW] {
                continue;
            }
            journal.next = row + 1;
            // Accept an interrupted write from erased bits, but not a different format.
            if bytes[..4]
                .iter()
                .zip(MAGIC)
                .any(|(&actual, expected)| actual & expected != expected)
            {
                return Err(Error::Corrupt);
            }
            if bytes[..4] == MAGIC
                && le32(&bytes, ROW - 4) == (crc32(&bytes[..ROW - 4]) & 0x7fff_ffff)
            {
                let entry = Entry::decode(&bytes[4..ROW - 4]).ok_or(Error::Corrupt)?;
                if entry.sequence != journal.sequence() + 1 {
                    return Err(Error::Corrupt);
                }
                journal.remember(entry);
            }
        }
        Ok(journal)
    }

    fn sequence(&self) -> u32 {
        self.recent[0].map_or(0, |entry| entry.sequence)
    }

    fn remember(&mut self, entry: Entry) {
        self.recent.rotate_right(1);
        self.recent[0] = Some(entry);
    }

    pub fn newest(&self) -> impl Iterator<Item = Entry> + '_ {
        self.recent.iter().flatten().copied()
    }

    // Remaining complete records and write attempts are independent limits.
    pub fn remaining(&self) -> (u16, u8) {
        (CAPACITY - self.next, MAX_WRITES_PER_BOOT - self.attempts)
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn append<F: NorFlash>(
        &mut self,
        flash: &mut F,
        base: u32,
        fault: Fault,
    ) -> Result<(), Error> {
        Self::check(flash, base)?;
        if self.failed {
            return Err(Error::Io);
        }
        if self.next >= CAPACITY {
            return Err(Error::Full);
        }
        if self.attempts >= MAX_WRITES_PER_BOOT {
            return Err(Error::Quota);
        }
        let entry = Entry {
            sequence: self.sequence() + 1,
            fault,
        };
        let wire = entry.encode();
        if Entry::decode(&wire) != Some(entry) {
            return Err(Error::Invalid);
        }
        let mut bytes = [0; ROW];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4..ROW - 4].copy_from_slice(&wire);
        let crc = (crc32(&bytes[..ROW - 4]) & 0x7fff_ffff).to_le_bytes();
        bytes[ROW - 4..].copy_from_slice(&crc);
        let address = base + u32::from(self.next) * ROW as u32;
        self.attempts += 1;
        let result = (|| {
            let mut check = [0; ROW];
            flash.read(address, &mut check).map_err(|_| Error::Io)?;
            if check != [0xff; ROW] {
                return Err(Error::Corrupt);
            }
            flash
                .write(address, &bytes[..ROW - 4])
                .map_err(|_| Error::Io)?;
            flash.read(address, &mut check).map_err(|_| Error::Io)?;
            if check[..ROW - 4] != bytes[..ROW - 4] || check[ROW - 4..] != [0xff; 4] {
                return Err(Error::Io);
            }
            flash
                .write(address + (ROW - 4) as u32, &crc)
                .map_err(|_| Error::Io)?;
            flash.read(address, &mut check).map_err(|_| Error::Io)?;
            if check != bytes {
                return Err(Error::Io);
            }
            Ok(())
        })();
        if let Err(error) = result {
            // After uncertain I/O, only a new scan can safely resume.
            self.failed = true;
            return Err(error);
        }
        self.next += 1;
        self.remember(entry);
        Ok(())
    }
}
